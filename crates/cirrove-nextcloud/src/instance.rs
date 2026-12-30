use cirrove_core::ProviderError;
use reqwest::Url;

const MAX_PATH: usize = 8192;

/// A normalized Nextcloud base URL. Requests are built relative to this URL so
/// a server hosted below an install prefix retains that prefix.
#[derive(Clone, PartialEq, Eq)]
pub struct Instance(Url);

impl Instance {
    pub fn parse(value: &str) -> Result<Self, ProviderError> {
        Self::parse_inner(value, false)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn parse_loopback(value: &str) -> Result<Self, ProviderError> {
        Self::parse_inner(value, true)
    }

    fn parse_inner(value: &str, loopback: bool) -> Result<Self, ProviderError> {
        let url = parse_absolute(value)?;
        let test_http = loopback
            && url.scheme() == "http"
            && url
                .host_str()
                .and_then(|host| host.parse::<std::net::Ipv4Addr>().ok())
                .is_some_and(|host| host.is_loopback());
        if url.scheme() != "https" && !test_http {
            return Err(ProviderError::Protocol("Nextcloud instance must use HTTPS"));
        }
        let path = decoded_path(absolute_path(value)?)?;
        let instance = Self(url);
        let mut base = instance.0.clone();
        let mut segments = base
            .path_segments_mut()
            .map_err(|_| ProviderError::Protocol("invalid Nextcloud instance path"))?;
        segments
            .clear()
            .extend(path.iter().map(String::as_str))
            .push("");
        drop(segments);
        Ok(Self(base))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Match the exact canonical base, including its trailing slash. Check
    /// the raw suffix so URL normalization cannot erase traversal or userinfo.
    pub fn is_browser_url(&self, raw: &str) -> bool {
        cirrove_core::sharing::valid_raw_https_url(raw) && self.is_file_page(raw)
    }

    pub fn is_sharing_url(&self, raw: &str) -> bool {
        self.is_browser_url(raw)
    }

    pub(super) fn is_file_page(&self, raw: &str) -> bool {
        raw.strip_prefix(self.as_str())
            .and_then(|path| {
                path.strip_prefix("f/")
                    .or_else(|| path.strip_prefix("index.php/f/"))
            })
            .is_some_and(super::valid_id)
    }

    pub fn endpoint(&self, segments: &[&str]) -> Result<Url, ProviderError> {
        let mut url = self.0.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| ProviderError::Protocol("invalid Nextcloud endpoint base"))?;
            path.pop_if_empty();
            for (index, segment) in segments.iter().enumerate() {
                if !(valid_segment(segment) || (segment.is_empty() && index == segments.len() - 1))
                {
                    return Err(ProviderError::Protocol(
                        "invalid Nextcloud endpoint segment",
                    ));
                }
                path.push(segment);
            }
        }
        Ok(url)
    }

    pub(crate) fn upload_url(
        &self,
        user: &str,
        transfer: &str,
        part: &str,
    ) -> Result<Url, ProviderError> {
        self.endpoint(&["remote.php", "dav", "uploads", user, transfer, part])
    }

    /// Decode a DAV href without allowing URL parsing to normalize away a
    /// dot segment. Credentials are only ever sent to endpoints rebuilt from
    /// our configured origin and verified DAV home relative path.
    pub(crate) fn href_path(&self, href: &str, home: &Url) -> Result<Vec<String>, ProviderError> {
        let path = if href.starts_with('/') && !href.starts_with("//") {
            href
        } else {
            let url = parse_absolute(href)?;
            if url.origin() != self.0.origin() {
                return Err(ProviderError::Permission);
            }
            absolute_path(href)?
        };
        let full = decoded_path(path)?;
        let home = decoded_path(home.path())?;
        full.strip_prefix(home.as_slice())
            .map(<[String]>::to_vec)
            .ok_or(ProviderError::Permission)
    }
}

fn absolute_path(url: &str) -> Result<&str, ProviderError> {
    let (_, tail) = url
        .split_once("://")
        .ok_or(ProviderError::Protocol("Nextcloud URL must be absolute"))?;
    let path = tail.find('/').map_or("/", |start| &tail[start..]);
    Ok(path)
}

fn parse_absolute(value: &str) -> Result<Url, ProviderError> {
    if value.len() > MAX_PATH
        || value.contains('\\')
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ProviderError::Protocol("invalid Nextcloud URL"));
    }
    let url = Url::parse(value).map_err(|_| ProviderError::Protocol("invalid Nextcloud URL"))?;
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ProviderError::Protocol(
            "invalid Nextcloud URL origin or suffix",
        ));
    }
    Ok(url)
}

pub(crate) fn valid_segment(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_control)
}

fn decoded_path(path: &str) -> Result<Vec<String>, ProviderError> {
    if path.len() > MAX_PATH || path.contains(['?', '#', '\\']) || path.starts_with("//") {
        return Err(ProviderError::Protocol("invalid Nextcloud path"));
    }
    let relative = path
        .strip_prefix('/')
        .ok_or(ProviderError::Protocol("Nextcloud path must be absolute"))?;
    if relative.is_empty() {
        return Ok(Vec::new());
    }
    relative
        .strip_suffix('/')
        .unwrap_or(relative)
        .split('/')
        .map(decode_segment)
        .collect()
}

fn decode_segment(raw: &str) -> Result<String, ProviderError> {
    let mut bytes = raw.bytes();
    let mut output = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(|b| char::from(b).to_digit(16));
            let low = bytes.next().and_then(|b| char::from(b).to_digit(16));
            let (Some(high), Some(low)) = (high, low) else {
                return Err(ProviderError::Protocol(
                    "invalid percent-encoded Nextcloud path",
                ));
            };
            output.push((high * 16 + low) as u8);
        } else {
            output.push(byte);
        }
    }
    let value = String::from_utf8(output)
        .map_err(|_| ProviderError::Protocol("invalid UTF-8 Nextcloud path"))?;
    if !valid_segment(&value) {
        return Err(ProviderError::Protocol("invalid Nextcloud path segment"));
    }
    Ok(value)
}
