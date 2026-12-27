//! Discover the public regular release. No account data or authentication is sent.
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

const RELEASES: &str = "https://github.com/Dandiccf/cirrove/releases";
const LATEST: &str = "https://api.github.com/repos/Dandiccf/cirrove/releases/latest";
const METADATA_LIMIT: usize = 2 * 1024 * 1024;
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<PublishedAsset>,
}

#[derive(Debug, Deserialize)]
pub struct PublishedAsset {
    pub name: String,
    state: String,
    pub size: u64,
    digest: Option<String>,
}

impl PublishedAsset {
    pub fn sha256(&self) -> Result<&str> {
        ensure!(self.state == "uploaded", "package upload is incomplete");
        ensure!(
            (1..=MAX_PACKAGE_BYTES).contains(&self.size),
            "package size is outside the supported range"
        );
        self.digest
            .as_deref()
            .and_then(|value| value.strip_prefix("sha256:"))
            .filter(|value| is_lower_hex(value, 64))
            .context("GitHub does not report a valid package digest")
    }
}

#[derive(Debug)]
pub struct Update {
    version: Version,
    pub assets: Vec<PublishedAsset>,
}

impl Update {
    fn newer_release(bytes: &[u8], installed: &str) -> Result<Option<Self>> {
        let release: GitHubRelease = serde_json::from_slice(bytes)?;
        ensure!(
            !release.draft && !release.prerelease,
            "no regular release is available"
        );
        let version: Version = release
            .tag_name
            .strip_prefix('v')
            .context("unexpected release tag")?
            .parse()?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "unexpected release version"
        );
        let installed: Version = installed.parse()?;
        Ok((version > installed).then_some(Self {
            version,
            assets: release.assets,
        }))
    }

    pub fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    pub fn version_string(&self) -> String {
        self.version.to_string()
    }

    pub fn release_url(&self) -> String {
        format!("{RELEASES}/tag/{}", self.tag())
    }

    pub async fn download_package(
        &self,
        asset: &PublishedAsset,
        directory: &Path,
    ) -> Result<PathBuf> {
        let expected = asset.sha256()?;
        ensure!(asset.name.starts_with("cirrove") && asset.name.bytes().all(|byte|
            matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_')
        ), "invalid release package filename");
        let client = reqwest::Client::builder()
            .user_agent("Cirrove package update")
            .https_only(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::custom(|redirect| {
                if redirect.previous().len() <= 3 && release_host(redirect.url()) {
                    redirect.follow()
                } else {
                    redirect.error("unexpected release download destination")
                }
            }))
            .build()?;
        let mut response = client
            .get(format!("{RELEASES}/download/{}/{}", self.tag(), asset.name))
            .send()
            .await
            .map_err(|error| error.without_url())?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "package download failed"
        );

        let path = directory.join(&asset.name);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await?;
        let mut download = DownloadDigest::new(asset.size);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| error.without_url())?
        {
            download.add(&chunk)?;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        download.verify(expected)?;
        Ok(path)
    }
}

fn release_host(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

struct DownloadDigest {
    hash: Sha256,
    remaining: u64,
}

impl DownloadDigest {
    fn new(size: u64) -> Self {
        Self {
            hash: Sha256::new(),
            remaining: size,
        }
    }

    fn add(&mut self, bytes: &[u8]) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .context("downloaded package exceeds its declared size")?;
        self.hash.update(bytes);
        Ok(())
    }

    fn verify(self, expected: &str) -> Result<()> {
        ensure!(self.remaining == 0, "downloaded package is incomplete");
        ensure!(
            hex::encode(self.hash.finalize()) == expected,
            "downloaded package checksum differs"
        );
        Ok(())
    }
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Accept only canonical stable release tags (`vMAJOR.MINOR.PATCH` with ASCII digits).
pub fn is_strict_release_tag(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix('v') else {
        return false;
    };
    let Ok(parsed) = rest.parse::<Version>() else {
        return false;
    };
    parsed.pre.is_empty() && parsed.build.is_empty() && tag == format!("v{parsed}")
}

pub async fn available(installed: &str) -> Result<Option<Update>> {
    let client = reqwest::Client::builder()
        .user_agent("Cirrove release check")
        .timeout(Duration::from_secs(10))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut response = client
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "unexpected GitHub response"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > METADATA_LIMIT {
            bail!("GitHub release metadata is too large");
        }
        bytes.extend(chunk);
    }
    Update::newer_release(&bytes, installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": prerelease,
            "assets": [],
        }))
        .expect("encode release")
    }

    #[test]
    fn only_a_newer_regular_release_can_be_offered() {
        let raw = release("v0.10.0", false);
        let update = Update::newer_release(&raw, "0.9.9")
            .expect("release")
            .expect("update");
        assert_eq!(
            update.release_url(),
            "https://github.com/Dandiccf/cirrove/releases/tag/v0.10.0"
        );
        assert!(
            Update::newer_release(&raw, "0.10.0")
                .expect("valid")
                .is_none()
        );
        assert!(
            Update::newer_release(&raw, "1.0.0")
                .expect("valid")
                .is_none()
        );
        for (tag, prerelease) in [
            ("v1.0.0", true),
            ("v1.0.0-canary.1", false),
            ("v1.0.0/../../", false),
        ] {
            assert!(Update::newer_release(&release(tag, prerelease), "0.9.9").is_err());
        }
    }

    #[test]
    fn incomplete_or_changed_downloads_fail_verification() {
        let expected = hex::encode(Sha256::digest(b"package"));
        let mut correct = DownloadDigest::new(7);
        correct.add(b"pack").expect("first part");
        correct.add(b"age").expect("rest");
        correct.verify(&expected).expect("matching bytes");
        let mut different = DownloadDigest::new(7);
        different.add(b"changed").expect("same size");
        assert!(different.verify(&expected).is_err());
        let mut partial = DownloadDigest::new(7);
        assert!(partial.add(b"too long").is_err());
        partial.add(b"pa").expect("partial download");
        assert!(partial.verify(&expected).is_err());
    }

    #[test]
    fn only_official_https_download_hosts_are_allowed() {
        for (host, allowed) in [
            ("https://release-assets.githubusercontent.com/file", true),
            ("https://github.com/file", true),
            ("https://github.com.example.org/file", false),
            ("http://github.com/file", false),
        ] {
            assert_eq!(release_host(&host.parse().expect("URL")), allowed);
        }
    }

    #[test]
    fn strict_release_tag_rejects_prereleases_and_shell_metacharacters() {
        assert!(is_strict_release_tag("v0.6.0"));
        assert!(is_strict_release_tag("v1.0.0"));
        for rejected in [
            "",
            "0.6.0",
            "v0.6",
            "v01.6.0",
            "v0.6.0-rc.1",
            "v0.6.0+build1",
            "v0.6.0;id",
            "v0.6.0 $(whoami)",
            "v0.6.0\n",
        ] {
            assert!(!is_strict_release_tag(rejected), "must reject {rejected:?}");
        }
    }
}
