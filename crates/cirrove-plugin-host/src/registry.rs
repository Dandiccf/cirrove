//! Discovery is separate from trust. Only a pinned, enabled installation can run.
use crate::protocol::{MAX_HEADER_BYTES, PluginManifest, is_valid_plugin_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryEntry {
    pub provider_id: String,
    pub manifest_path: PathBuf,
    pub executable_path: PathBuf,
    pub sha256: String,
    pub enabled: bool,
}

fn euid() -> Result<u32> {
    let status = fs::read_to_string("/proc/self/status")?;
    Ok(status
        .lines()
        .find_map(|s| s.strip_prefix("Uid:"))
        .and_then(|s| s.split_whitespace().nth(1))
        .context("missing effective uid")?
        .parse()?)
}
fn check(path: &Path, uid: u32, directory: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.uid() == uid && m.mode() & 0o022 == 0 && if directory { m.is_dir() } else { m.is_file() },
        "untrusted plugin permissions"
    );
    Ok(m)
}

// Walk from the filesystem root before canonicalization so no symlink or
// writable ancestor can disappear from the path being checked.
fn verification_owner(dir: &Path) -> Result<u32> {
    let user = euid()?;
    let mut path = PathBuf::new();
    let mut owner = user;
    for component in std::path::absolute(dir)?.components() {
        ensure!(
            component != std::path::Component::ParentDir,
            "plugin path traversal"
        );
        path.push(component);
        let meta = fs::symlink_metadata(&path)?;
        owner = meta.uid();
        ensure!(
            meta.is_dir() && (owner == 0 || owner == user) && meta.mode() & 0o022 == 0,
            "untrusted plugin directory"
        );
    }
    Ok(owner)
}

fn inspect(
    dir: &Path,
    uid: u32,
    mut snapshot: Option<&mut File>,
) -> Result<(PluginManifest, RegistryEntry)> {
    check(dir, uid, true)?;
    let dir = dir.canonicalize()?;
    let manifest_path = dir.join("manifest.json");
    check(&manifest_path, uid, false)?;
    let mut bytes = Vec::new();
    File::open(&manifest_path)?
        .take(MAX_HEADER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_HEADER_BYTES, "oversized manifest");
    let manifest: PluginManifest =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid plugin manifest"))?;
    manifest.validate()?;
    let executable_path = dir.join(&manifest.executable);
    ensure!(
        check(&executable_path, uid, false)?.mode() & 0o111 != 0
            && executable_path.canonicalize()? == executable_path,
        "invalid plugin executable"
    );
    let mut hash = Sha256::new();
    let mut binary = File::open(&executable_path)?;
    let mut buf = [0; 65536];
    loop {
        let n = binary.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        if let Some(out) = &mut snapshot {
            out.write_all(&buf[..n])?;
        }
    }
    let entry = RegistryEntry {
        provider_id: manifest.provider_id.clone(),
        manifest_path,
        executable_path,
        sha256: hex::encode(hash.finalize()),
        enabled: true,
    };
    Ok((manifest, entry))
}

#[derive(Clone)]
pub struct TrustedPlugin {
    pub(crate) entry: RegistryEntry,
    pub(crate) manifest: PluginManifest,
    uid: u32,
    check_ancestors: bool,
}
impl TrustedPlugin {
    pub fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    pub fn entry(&self) -> &RegistryEntry {
        &self.entry
    }
    /// Pin a reviewed user or package bundle for a single verification run.
    /// This does not enroll a system executable in the user registry.
    pub fn for_verification(dir: &Path) -> Result<Self> {
        let uid = verification_owner(dir)?;
        let (manifest, entry) = inspect(dir, uid, None)?;
        Ok(Self {
            manifest,
            entry,
            uid,
            check_ancestors: true,
        })
    }
    pub fn from_entry(entry: RegistryEntry) -> Result<Self> {
        Self::verify(entry, euid()?, None)
    }
    fn verify(entry: RegistryEntry, uid: u32, snapshot: Option<&mut File>) -> Result<Self> {
        ensure!(entry.enabled, "plugin disabled");
        let (manifest, actual) = inspect(
            entry
                .manifest_path
                .parent()
                .context("missing plugin directory")?,
            uid,
            snapshot,
        )?;
        ensure!(
            entry.provider_id == actual.provider_id
                && entry.manifest_path == actual.manifest_path
                && entry.executable_path == actual.executable_path
                && bool::from(entry.sha256.as_bytes().ct_eq(actual.sha256.as_bytes())),
            "plugin integrity check failed"
        );
        Ok(Self {
            entry,
            manifest,
            uid,
            check_ancestors: false,
        })
    }
    /// Execute a private copy of the exact bytes hashed. Reopening the enrolled
    /// path after verification would allow an atomic replacement between checks.
    pub(crate) fn stage(&self, path: &Path) -> Result<()> {
        if self.check_ancestors {
            let dir = self
                .entry
                .manifest_path
                .parent()
                .context("missing plugin directory")?;
            ensure!(verification_owner(dir)? == self.uid, "plugin owner changed");
        }
        let mut out = File::create_new(path)?;
        ensure!(
            Self::verify(self.entry.clone(), self.uid, Some(&mut out))?.manifest == self.manifest,
            "plugin manifest changed"
        );
        out.set_permissions(fs::Permissions::from_mode(0o500))?;
        Ok(())
    }
}

impl RegistryEntry {
    /// Explicit enrollment only. Never recalculate a pin to recover from failed verification.
    pub fn enroll(dir: &Path) -> Result<Self> {
        Ok(inspect(dir, euid()?, None)?.1)
    }
}
pub fn discover_system() -> Result<Vec<TrustedPlugin>> {
    discover(Path::new("/usr/lib/cirrove/plugins"), 0)
}
pub fn discover_for_test(root: &Path) -> Result<Vec<TrustedPlugin>> {
    discover(root, euid()?)
}
fn discover(root: &Path, uid: u32) -> Result<Vec<TrustedPlugin>> {
    if !root.try_exists()? {
        return Ok(vec![]);
    }
    check(root, uid, true)?;
    let mut plugins = vec![];
    for child in fs::read_dir(root)? {
        let child = child?;
        let id = child.file_name();
        if !id.to_str().is_some_and(is_valid_plugin_id) {
            continue;
        }
        let (manifest, entry) = inspect(&child.path(), uid, None)?;
        ensure!(
            id == manifest.provider_id.as_str(),
            "plugin directory identity mismatch"
        );
        plugins.push(TrustedPlugin {
            manifest,
            entry,
            uid,
            check_ancestors: uid == 0,
        });
    }
    Ok(plugins)
}
pub fn save_registry(state: &Path, entries: &[RegistryEntry]) -> Result<()> {
    check(state, euid()?, true)?;
    let mut tmp = tempfile::NamedTempFile::new_in(state)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    serde_json::to_writer(&mut tmp, entries)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(state.join("plugins.json"))?;
    File::open(state)?.sync_all()?;
    Ok(())
}
pub fn load_registry(state: &Path) -> Result<Vec<RegistryEntry>> {
    let uid = euid()?;
    check(state, uid, true)?;
    let path = state.join("plugins.json");
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(
        check(&path, uid, false)?.mode() & 0o077 == 0,
        "registry is not private"
    );
    let entries: Vec<RegistryEntry> =
        serde_json::from_reader(File::open(path)?.take(4 * 1024 * 1024))
            .map_err(|_| anyhow::anyhow!("invalid plugin registry"))?;
    let mut ids = std::collections::HashSet::new();
    ensure!(
        entries
            .iter()
            .all(|e| is_valid_plugin_id(&e.provider_id) && ids.insert(&e.provider_id)),
        "invalid registry identity"
    );
    Ok(entries)
}
