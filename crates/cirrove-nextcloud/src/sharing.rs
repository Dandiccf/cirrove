//! Nextcloud Depth-0 DAV item-sharing inquiry.
//!
//! Nextcloud's OCS Share API v1 (`POST /ocs/v2.php/apps/files_sharing/api/v1/shares`)
//! addresses target items only by mutable server path (`path=/...`) without an
//! `oc:fileid` or `If-Match` precondition. Because concurrent moves and path
//! reuse could attach a public link to a different file, Cirrove verifies the
//! item's `oc:fileid` and returns its configured browser address while
//! refusing direct OCS link creation.
use super::*;
use cirrove_core::sharing::{
    PreparedShareLink, ProviderSharingInquiry, ShareError, ShareLinkParams, ShareRestrictionCode,
};

pub const NEXTCLOUD_PATH_SHARING_RESTRICTION: &str = "Nextcloud's sharing API addresses items by path rather than immutable file ID, so Cirrove does not create Nextcloud sharing links directly. Open this item in Nextcloud in your browser to manage sharing safely.";

impl NextcloudProvider {
    fn file_page(&self, id: &str) -> Result<String, ProviderError> {
        let url = if self.index_php_urls {
            self.instance.endpoint(&["index.php", "f", id])?
        } else {
            self.instance.endpoint(&["f", id])?
        };
        if !self.valid_instance_sharing_url(url.as_str())
            || !self.instance.is_file_page(url.as_str())
        {
            return Err(ProviderError::Permission);
        }
        Ok(url.into())
    }

    fn valid_instance_sharing_url(&self, raw: &str) -> bool {
        if !raw.starts_with(self.instance.as_str()) {
            return false;
        }
        if cirrove_core::sharing::valid_raw_https_url(raw) {
            return true;
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.instance.as_str().starts_with("http://127.") {
            return !raw.is_empty()
                && raw.len() <= cirrove_core::sharing::MAX_SHARING_URL_BYTES
                && !raw
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '\\');
        }
        false
    }

    pub(super) async fn inquire_item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<ProviderSharingInquiry, ShareError> {
        self.check_scope(scope)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled.into()),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                if id == ROOT_ID {
                    let root = self.stat(&[], true).await?;
                    if !root.collection {
                        return Err(ProviderError::Protocol("Nextcloud home is not a collection").into());
                    }
                    let url = String::from(self.instance.endpoint(&["apps", "files", ""])?);
                    if !self.valid_instance_sharing_url(&url) {
                        return Err(ShareError::UntrustedUrl);
                    }
                    return Ok(ProviderSharingInquiry {
                        item_name: "Nextcloud".into(),
                        url: Some(url),
                        native: None,
                        restriction: Some(
                            "Sharing links apply to a specific file or folder. Open Nextcloud Files in your browser."
                                .into(),
                        ),
                        restriction_code: Some(ShareRestrictionCode::MountRoot),
                    });
                }
                if !valid_id(id) {
                    return Err(ProviderError::Protocol("invalid Nextcloud file ID").into());
                }
                let entry = self.resolve(id).await?;
                let item_name = entry
                    .path
                    .last()
                    .cloned()
                    .ok_or(ProviderError::Protocol("Nextcloud entry lacks a name"))?;
                let url = self.file_page(id).map_err(|_| ShareError::UntrustedUrl)?;
                Ok(ProviderSharingInquiry {
                    item_name,
                    url: Some(url),
                    native: None,
                    restriction: Some(NEXTCLOUD_PATH_SHARING_RESTRICTION.into()),
                    restriction_code: Some(ShareRestrictionCode::NextcloudMutablePath),
                })
            } => result,
        }
    }

    pub(super) async fn prepare_item_share_link(
        &self,
        scope: &Scope,
        _params: &ShareLinkParams,
        _cancel: &CancellationToken,
    ) -> Result<Box<dyn PreparedShareLink>, ShareError> {
        self.check_scope(scope)?;
        Err(ShareError::PolicyRestricted)
    }
}
