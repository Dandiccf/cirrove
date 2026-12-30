//! S3 uses the encoded path as sent, without path normalization or double escaping.
use ring::hmac;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(crate) type Headers = BTreeMap<&'static str, String>;

pub(crate) fn sha256(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn encode(value: &str, path: bool) -> String {
    let mut out = String::new();
    const HEX: &[u8] = b"0123456789ABCDEF";
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (path && b == b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
    out
}

pub(crate) fn query(values: &[(&str, &str)]) -> String {
    let mut pairs: Vec<_> = values
        .iter()
        .map(|(k, v)| (encode(k, false), encode(v, false)))
        .collect();
    pairs.sort_unstable();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) struct Signer {
    pub access: String,
    pub secret: SecretString,
    pub token: Option<SecretString>,
    pub region: String,
}

impl Signer {
    pub fn sign(
        &self,
        method: &str,
        url: &url::Url,
        date: &str,
        body: &[u8],
        mut headers: Headers,
    ) -> Headers {
        use url::Position::{AfterPort, BeforeHost};
        headers.insert("host", url[BeforeHost..AfterPort].into());
        headers.insert("x-amz-date", date.into());
        let hash = sha256(body);
        headers.insert("x-amz-content-sha256", hash.clone());
        if let Some(token) = &self.token {
            headers.insert("x-amz-security-token", token.expose_secret().into());
        }
        let signed = headers.keys().copied().collect::<Vec<_>>().join(";");
        let mut canonical = format!(
            "{method}\n{}\n{}\n",
            url.path(),
            url.query().unwrap_or_default()
        );
        for (name, value) in &headers {
            canonical.push_str(name);
            canonical.push(':');
            canonical.push_str(&value.split_ascii_whitespace().collect::<Vec<_>>().join(" "));
            canonical.push('\n');
        }
        canonical.push_str(&format!("\n{signed}\n{hash}"));
        let day = &date[..8];
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let message = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", sha256(canonical));
        let seed = SecretString::from(format!("AWS4{}", self.secret.expose_secret()));
        let mut key = hmac::Key::new(hmac::HMAC_SHA256, seed.expose_secret().as_bytes());
        for field in [day, &self.region, "s3", "aws4_request"] {
            key = hmac::Key::new(
                hmac::HMAC_SHA256,
                hmac::sign(&key, field.as_bytes()).as_ref(),
            );
        }
        let signature = hex::encode(hmac::sign(&key, message.as_bytes()).as_ref());
        headers.insert(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
                self.access
            ),
        );
        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // https://docs.aws.amazon.com/AmazonS3/latest/developerguide/sig-v4-header-based-auth.html
    #[test]
    fn aws_published_signatures() {
        let signer = Signer {
            region: "us-east-1".into(),
            access: "AKIAIOSFODNN7EXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            token: None,
        };
        for (target, headers, sig) in [
            (
                "test.txt",
                Headers::from([("range", "bytes=0-9".into())]),
                "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
            ),
            (
                "?lifecycle=",
                Headers::new(),
                "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
            ),
            (
                "?max-keys=2&prefix=J",
                Headers::new(),
                "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
            ),
        ] {
            let url = url::Url::parse(&format!("https://examplebucket.s3.amazonaws.com/{target}"))
                .expect("url");
            assert!(
                signer.sign("GET", &url, "20130524T000000Z", &[], headers)["authorization"]
                    .ends_with(sig)
            );
        }
    }
    #[test]
    fn s3_encoding() {
        assert_eq!(encode("a z/é+%?#~", true), "a%20z/%C3%A9%2B%25%3F%23~");
        assert_eq!(
            query(&[("z", "="), ("a", "/"), ("a", "+")]),
            "a=%2B&a=%2F&z=%3D"
        );
    }
}
