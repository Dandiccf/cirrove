use super::{
    DropboxProvider, Entry, MAX_ID, MAX_PATH, ROOT_ID, SharingMetadata, parent_path, valid_id,
};
use cirrove_core::{CancellationToken, Priority, ProviderError, TokenSource};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

const MAX_DISCOVERY_PAGES: usize = 10_000;
const MAX_MOUNTED_SHARES: usize = 4096;

/// A mounted shared-folder carrier discovered inside the account's home.
/// The carrier file ID and the share namespace identify different API objects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MountedShare {
    pub namespace: String,
    pub mount_id: String,
    pub name: String,
    pub path: String,
}

pub(super) struct Binding {
    pub(super) home_namespace: String,
    mount_id: String,
}

pub fn valid_share_namespace(namespace: &str) -> bool {
    !namespace.is_empty()
        && namespace.len() <= MAX_ID
        && namespace
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}

pub fn valid_share_mount_id(mount_id: &str) -> bool {
    valid_id(mount_id).is_ok()
}

impl DropboxProvider {
    /// Bind an explicit mounted share to the original OAuth account and home.
    /// Use `verify_mounted_share` before persisting a newly discovered binding.
    pub fn new_mounted_share(
        account: String,
        home_namespace: String,
        namespace: String,
        mount_id: String,
        tokens: Arc<dyn TokenSource>,
    ) -> Result<Self, ProviderError> {
        Self::new(account, home_namespace, tokens)?.bind_share(namespace, mount_id)
    }

    pub(super) fn bind_share(
        mut self,
        namespace: String,
        mount_id: String,
    ) -> Result<Self, ProviderError> {
        self.require_home()?;
        if !valid_share_namespace(&namespace)
            || !valid_share_mount_id(&mount_id)
            || namespace == self.scope.collection
        {
            return Err(ProviderError::Protocol(
                "invalid Dropbox mounted share binding",
            ));
        }
        self.write_access = false;
        self.mounted_share = Some(Binding {
            home_namespace: std::mem::replace(&mut self.scope.collection, namespace),
            mount_id,
        });
        Ok(self)
    }

    pub fn root_id(&self) -> &str {
        self.mounted_share
            .as_ref()
            .map_or(ROOT_ID, |binding| binding.mount_id.as_str())
    }

    pub(super) fn share_namespace(&self) -> Option<&str> {
        self.mounted_share
            .as_ref()
            .map(|_| self.scope.collection.as_str())
    }

    pub(super) fn require_home(&self) -> Result<(), ProviderError> {
        if self.mounted_share.is_some() {
            return Err(ProviderError::Permission);
        }
        Ok(())
    }

    pub(super) fn require_write(&self) -> Result<(), ProviderError> {
        self.write_access
            .then_some(())
            .ok_or(ProviderError::Permission)
    }

    pub(super) async fn check_write_carrier(&self) -> Result<(), ProviderError> {
        self.require_write()?;
        if self.carrier().await?.is_some_and(|(_, writable)| !writable) {
            return Err(ProviderError::Permission);
        }
        Ok(())
    }

    pub(super) fn check_location(&self, sharing: &SharingMetadata) -> Result<(), ProviderError> {
        sharing
            .is_in(self.share_namespace())
            .then_some(())
            .ok_or(ProviderError::NotFound)
    }

    pub(super) async fn check_mounted_carrier(&self) -> Result<(), ProviderError> {
        self.mounted_carrier_share().await.map(|_| ())
    }

    pub(super) async fn mounted_carrier_share(
        &self,
    ) -> Result<Option<MountedShare>, ProviderError> {
        Ok(self.carrier().await?.map(|(share, _)| share))
    }

    pub(super) async fn carrier(&self) -> Result<Option<(MountedShare, bool)>, ProviderError> {
        let Some(binding) = &self.mounted_share else {
            return Ok(None);
        };
        let entry: Entry = self
            .rpc_in_namespace(
                &binding.home_namespace,
                "get_metadata",
                &json!({"path": binding.mount_id}),
            )
            .await
            .map_err(|error| match error {
                ProviderError::NotFound => ProviderError::Permission,
                other => other,
            })?;
        if entry.item().id != binding.mount_id {
            return Err(ProviderError::Permission);
        }
        let share = entry.mounted_share()?.ok_or(ProviderError::Permission)?;
        if share.namespace != self.scope.collection {
            return Err(ProviderError::Permission);
        }
        Ok(Some((share, entry.item().sharing.check_writable().is_ok())))
    }

    /// Verify both the carrier in the original home and the selected API root.
    pub async fn verify_mounted_share(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        if self.mounted_share.is_none() {
            return Err(ProviderError::Permission);
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                self.list(self.root_id(), None).await?;
                Ok(())
            } => result,
        }
    }

    /// Discover mounted shares with the existing Files metadata scope. The
    /// recursive home listing includes carriers without walking their content.
    pub async fn mounted_shares(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<MountedShare>, ProviderError> {
        self.require_home()?;
        let mut shares: BTreeMap<String, MountedShare> = BTreeMap::new();
        let mut page: Option<String> = None;
        for _ in 0..MAX_DISCOVERY_PAGES {
            let listing = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = async {
                    let _permit = self.budget.acquire(Priority::Background, cancel).await?;
                    self.list_entries("", page.as_deref(), true, false).await
                } => result?,
            };
            for entry in listing.entries {
                if let Some(share) = entry.mounted_share()? {
                    if share.namespace == self.scope.collection {
                        continue;
                    }
                    if shares
                        .get(&share.namespace)
                        .is_some_and(|existing| existing.mount_id != share.mount_id)
                    {
                        return Err(ProviderError::Protocol("ambiguous Dropbox mounted share"));
                    }
                    shares.insert(share.namespace.clone(), share);
                    if shares.len() > MAX_MOUNTED_SHARES {
                        return Err(ProviderError::Protocol("Dropbox mounted share limit"));
                    }
                }
            }
            if !listing.has_more {
                let mut shares: Vec<_> = shares.into_values().collect();
                shares.sort_by(|left, right| left.path.cmp(&right.path));
                return Ok(shares);
            }
            page = Some(listing.cursor);
        }
        Err(ProviderError::Protocol(
            "Dropbox mounted share discovery page limit",
        ))
    }
}

impl Entry {
    fn mounted_share(&self) -> Result<Option<MountedShare>, ProviderError> {
        let Self::Folder { item } = self else {
            return Ok(None);
        };
        let Some(namespace) = item.sharing.mounted_namespace() else {
            return Ok(None);
        };
        let Some(path) = item.path_lower.as_deref() else {
            return Ok(None);
        };
        valid_id(&item.id)?;
        parent_path(Some(path))?;
        if matches!(item.name.as_str(), "" | "." | "..")
            || item.name.len() > MAX_PATH
            || item.name.contains(['/', '\0'])
        {
            return Err(ProviderError::Protocol(
                "invalid Dropbox mounted share name",
            ));
        }
        let display = item
            .path_display
            .as_deref()
            .filter(|display| parent_path(Some(display)).is_ok());
        Ok(Some(MountedShare {
            namespace: namespace.to_owned(),
            mount_id: item.id.clone(),
            name: item.name.clone(),
            path: display.unwrap_or(path).to_owned(),
        }))
    }
}

impl SharingMetadata {
    fn own_namespaces(&self) -> [Option<&str>; 2] {
        [
            self.shared_folder_id.as_deref(),
            self.sharing_info
                .as_ref()
                .and_then(|info| info.shared_folder_id.as_deref()),
        ]
    }

    fn parent_namespaces(&self) -> [Option<&str>; 2] {
        [
            self.parent_shared_folder_id.as_deref(),
            self.sharing_info
                .as_ref()
                .and_then(|info| info.parent_shared_folder_id.as_deref()),
        ]
    }

    pub(super) fn check_writable(&self) -> Result<(), ProviderError> {
        if !self.readable()
            || self
                .sharing_info
                .as_ref()
                .is_some_and(|info| info.read_only)
        {
            return Err(ProviderError::Permission);
        }
        Ok(())
    }

    fn readable(&self) -> bool {
        self.sharing_info
            .as_ref()
            .is_none_or(|info| !info.no_access && !info.traverse_only)
    }

    fn mounted_namespace(&self) -> Option<&str> {
        if !self.readable() || self.parent_namespaces().into_iter().any(|id| id.is_some()) {
            return None;
        }
        let mut namespaces = self.own_namespaces().into_iter().flatten();
        let namespace = namespaces.next()?;
        (valid_share_namespace(namespace) && namespaces.all(|id| id == namespace))
            .then_some(namespace)
    }

    pub(super) fn is_in(&self, namespace: Option<&str>) -> bool {
        let Some(namespace) = namespace else {
            return self.is_home();
        };
        if !self.readable() || self.own_namespaces().into_iter().any(|id| id.is_some()) {
            return false;
        }
        let mut parents = self.parent_namespaces().into_iter().flatten();
        parents.next() == Some(namespace) && parents.all(|id| id == namespace)
    }
}
