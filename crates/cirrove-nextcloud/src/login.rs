//! Nextcloud Login Flow v2. The browser authorizes one revocable app password.
use crate::Instance;
use cirrove_core::{CancellationToken, ProviderError};
use reqwest::{Client, Response, StatusCode, Url, header};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, de::DeserializeOwned};
use std::time::Duration;

const MAX_REPLY_BYTES: usize = 64 * 1024;

pub struct PendingLogin {
    instance: Instance,
    client: Client,
    browser: Url,
    poll: Url,
    token: SecretString,
}

pub struct Profile {
    pub login_name: String,
    pub user_id: String,
    pub display_name: String,
}

impl PendingLogin {
    pub async fn new(instance: Instance) -> Result<Self, ProviderError> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Cirrove/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| ProviderError::Unavailable)?;
        let endpoint = instance.endpoint(&["index.php", "login", "v2"])?;
        let reply: Flow = json(send(client.post(endpoint)).await?).await?;
        let browser = flow_url(&instance, &reply.login, FlowRoute::Browser)?;
        let poll = flow_url(&instance, &reply.poll.endpoint, FlowRoute::Poll)?;
        if reply.poll.token.is_empty() || reply.poll.token.len() > 1024 {
            return Err(ProviderError::Protocol("invalid Nextcloud sign-in token"));
        }
        Ok(Self {
            instance,
            client,
            browser,
            poll,
            token: SecretString::from(reply.poll.token),
        })
    }

    /// Open directly in the browser. The URL grants access to the pending flow.
    pub fn authorization_url(&self) -> &Url {
        &self.browser
    }

    pub async fn finish(
        self,
        cancel: &CancellationToken,
    ) -> Result<(Profile, SecretString), ProviderError> {
        tokio::select! {
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(20 * 60), self.poll()) => {
                result.map_err(|_| ProviderError::Protocol("Nextcloud sign-in timed out"))?
            }
        }
    }

    async fn poll(self) -> Result<(Profile, SecretString), ProviderError> {
        let reply: CredentialReply = loop {
            let request = self
                .client
                .post(self.poll.clone())
                .form(&[("token", self.token.expose_secret())]);
            let response = send(request).await?;
            if response.status() == StatusCode::NOT_FOUND {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            break json(response).await?;
        };
        let server = approved_url(&self.instance, &reply.server)?;
        if server.path().trim_end_matches('/')
            != base_url(&self.instance)?.path().trim_end_matches('/')
            || !valid_id(&reply.login_name)
            || reply.login_name.contains(':')
            || reply.app_password.is_empty()
            || reply.app_password.len() > 1024
        {
            return Err(ProviderError::Protocol(
                "invalid Nextcloud account credential",
            ));
        }
        let password = SecretString::from(reply.app_password);
        let profile = profile(&self.client, &self.instance, reply.login_name, &password).await?;
        Ok((profile, password))
    }
}

#[derive(Deserialize)]
struct Flow {
    login: String,
    poll: Poll,
}
#[derive(Deserialize)]
struct Poll {
    endpoint: String,
    token: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialReply {
    server: String,
    login_name: String,
    app_password: String,
}

async fn profile(
    client: &Client,
    instance: &Instance,
    login_name: String,
    password: &SecretString,
) -> Result<Profile, ProviderError> {
    #[derive(Deserialize)]
    struct Response {
        ocs: Ocs,
    }
    #[derive(Deserialize)]
    struct Ocs {
        data: User,
    }
    #[derive(Deserialize)]
    struct User {
        id: String,
        #[serde(rename = "display-name")]
        display_name: Option<String>,
        displayname: Option<String>,
    }
    let endpoint = instance.endpoint(&["ocs", "v1.php", "cloud", "user"])?;
    let request = client
        .get(endpoint)
        .header("OCS-APIRequest", "true")
        .query(&[("format", "json")])
        .basic_auth(&login_name, Some(password.expose_secret()));
    let reply: Response = json(send(request).await?).await?;
    let user = reply.ocs.data;
    if !valid_id(&user.id) {
        return Err(ProviderError::Protocol("invalid Nextcloud user ID"));
    }
    let display_name = user
        .display_name
        .or(user.displayname)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| login_name.clone());
    Ok(Profile {
        login_name,
        user_id: user.id,
        display_name,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && !matches!(id, "." | "..")
        && !id
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
}

enum FlowRoute {
    Browser,
    Poll,
}

fn base_url(instance: &Instance) -> Result<Url, ProviderError> {
    Url::parse(instance.as_str()).map_err(|_| ProviderError::Protocol("invalid Nextcloud instance"))
}

fn approved_url(instance: &Instance, raw: &str) -> Result<Url, ProviderError> {
    let base = base_url(instance)?;
    let url =
        Url::parse(raw).map_err(|_| ProviderError::Protocol("invalid Nextcloud sign-in URL"))?;
    if url.origin() != base.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ProviderError::Protocol(
            "Nextcloud sign-in changed the configured instance",
        ));
    }
    Ok(url)
}

fn flow_url(instance: &Instance, raw: &str, route: FlowRoute) -> Result<Url, ProviderError> {
    let url = approved_url(instance, raw)?;
    let base = base_url(instance)?;
    let path = url
        .path()
        .strip_prefix(base.path().trim_end_matches('/'))
        .and_then(|path| path.strip_prefix('/'))
        .ok_or(ProviderError::Protocol(
            "Nextcloud sign-in left the configured path",
        ))?;
    let path = path.strip_prefix("index.php/").unwrap_or(path);
    let valid = match route {
        FlowRoute::Poll => path == "login/v2/poll",
        FlowRoute::Browser => path.strip_prefix("login/v2/flow/").is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }),
    };
    if !valid {
        return Err(ProviderError::Protocol("unexpected Nextcloud sign-in path"));
    }
    Ok(url)
}

async fn send(request: reqwest::RequestBuilder) -> Result<Response, ProviderError> {
    request
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| ProviderError::Unavailable)
}

async fn json<T: DeserializeOwned>(mut response: Response) -> Result<T, ProviderError> {
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err(ProviderError::Authentication),
        StatusCode::FORBIDDEN => return Err(ProviderError::Permission),
        StatusCode::TOO_MANY_REQUESTS => {
            let delay = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(30);
            return Err(ProviderError::Throttled(Duration::from_secs(delay.max(1))));
        }
        status if status.is_server_error() => return Err(ProviderError::Unavailable),
        _ => {
            return Err(ProviderError::Protocol(
                "unexpected Nextcloud sign-in status",
            ));
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| ProviderError::Unavailable)?
    {
        if chunk.len() > MAX_REPLY_BYTES.saturating_sub(body.len()) {
            return Err(ProviderError::Protocol(
                "oversized Nextcloud sign-in response",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| ProviderError::Protocol("invalid Nextcloud sign-in response"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn flow_targets_are_bound_to_the_approved_instance_path() {
        let instance = Instance::parse("https://cloud.example.test/nextcloud").unwrap();
        let browser = "https://cloud.example.test/nextcloud/index.php/login/v2/flow/fixture";
        let poll = "https://cloud.example.test/nextcloud/login/v2/poll";
        assert!(flow_url(&instance, browser, FlowRoute::Browser).is_ok());
        assert!(flow_url(&instance, poll, FlowRoute::Poll).is_ok());
        for url in [
            "https://other.example.test/nextcloud/login/v2/poll",
            "https://cloud.example.test/nextcloud-other/login/v2/poll",
            "https://cloud.example.test/nextcloud/login/v2/poll?forward=1",
            "https://alice@cloud.example.test/nextcloud/login/v2/poll",
            "https://cloud.example.test/nextcloud/login/v2/flow/fixture",
            "http://cloud.example.test/nextcloud/login/v2/poll",
        ] {
            assert!(flow_url(&instance, url, FlowRoute::Poll).is_err());
        }
    }
}
