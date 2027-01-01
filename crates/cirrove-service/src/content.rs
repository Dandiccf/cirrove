//! Version-keyed, bounded on-demand block cache. A cache block is published only
//! after the provider proves the requested version and the file is durable.
#[cfg(test)]
mod durability;
mod sessions;
mod windows;
use crate::private_dir;
use cirrove_core::{CancellationToken, Node, ProviderError, ReadProvider, Scope};
use cirrove_store::BlockIndex;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, Weak},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Mutex, Semaphore},
};
pub use windows::WindowStats;

pub const BLOCK_SIZE: u32 = 4 * 1024 * 1024;
/// Every cached block carries its own SHA-256 ahead of the body.
pub const BLOCK_DIGEST: u64 = 32;

/// What a file of this size occupies in the cache once it is fetched.
///
/// A reservation made in logical bytes is short by one digest per block, and
/// pinned blocks are the ones eviction may not take -- so the shortfall is not
/// recovered later, it simply lets the cache sit that far over its budget. Small
/// per block, and exact is the only thing a reservation is for.
pub fn stored_bytes(size: u64) -> u64 {
    size.saturating_add(size.div_ceil(BLOCK_SIZE as u64) * BLOCK_DIGEST)
}
const MEMORY_BLOCKS: usize = 8;
const RANGE_TIMEOUT: Duration = Duration::from_secs(30);
type MemoryBlocks = HashMap<String, (Arc<Vec<u8>>, Instant)>;
/// What pinning claims from the cache, kept beside the cache rather than inside
/// it so that eviction needs no database handle of its own.
///
/// `reserved` shrinks the budget the ordinary cache may fill; `protected` names
/// blocks eviction must not take. Both are needed: a reservation alone would let
/// eviction remove the very blocks it reserved room for, and a protected set
/// alone would let unpinned content fill the budget and then find nothing it is
/// allowed to evict.
#[derive(Default)]
pub struct Reservations {
    pub protected: std::collections::HashSet<String>,
    pub reserved: u64,
}
pub struct ContentCache {
    path: PathBuf,
    blocks: PathBuf,
    quota: u64,
    reservations: Arc<StdMutex<Reservations>>,
    pub(crate) reservation_refresh: Mutex<()>,
    fetching: StdMutex<HashMap<String, usize>>,
    gates: StdMutex<HashMap<String, Weak<Mutex<()>>>>,
    memory: StdMutex<MemoryBlocks>,
    failures: StdMutex<HashMap<String, (ProviderError, Instant)>>,
    loaders: Semaphore,
    artifact_stagers: Semaphore,
    publish: Mutex<()>,
    sessions: sessions::Sessions,
    staging: Arc<windows::Staging>,
    /// Held for the cache's lifetime so that per-operation connections are
    /// never the last one, which would checkpoint and unlink the log.
    _keeper: StdMutex<BlockIndex>,
}
// A file and its parent folder can be fetched concurrently. Hold each
// block until the durable pin set is published or the job is dropped.
pub(crate) struct PendingBlock<'a> {
    cache: &'a ContentCache,
    pub(crate) key: String,
}

impl Drop for PendingBlock<'_> {
    fn drop(&mut self) {
        if let Ok(mut fetching) = self.cache.fetching.lock()
            && let Some(count) = fetching.get_mut(&self.key)
        {
            *count -= 1;
            if *count == 0 {
                fetching.remove(&self.key);
            }
        }
    }
}

impl ContentCache {
    pub fn new(path: PathBuf, blocks: PathBuf, quota: u64) -> anyhow::Result<Self> {
        Self::new_reserving(path, blocks, quota, Reservations::default())
    }
    /// Build a cache that already knows what pinning claims.
    ///
    /// The reconcile pass evicts to fit the quota before any engine exists to
    /// publish reservations, so a cache constructed without them would delete
    /// pinned blocks at every mount and leave the registry saying they were
    /// kept. Passing them in is the only point early enough to matter.
    pub fn new_reserving(
        path: PathBuf,
        blocks: PathBuf,
        quota: u64,
        reservations: Reservations,
    ) -> anyhow::Result<Self> {
        private_dir(&path)?;
        if quota < BLOCK_SIZE as u64 + 32 {
            anyhow::bail!("cache quota must fit one block");
        }
        let staging = Arc::new(windows::Staging::new(path.clone(), quota));
        let quota = quota - staging.capacity() as u64;
        reconcile(&path, &blocks, quota, &reservations)?;
        let keeper = BlockIndex::open(&blocks)?;
        Ok(Self {
            path,
            blocks,
            quota,
            reservations: Arc::new(StdMutex::new(reservations)),
            reservation_refresh: Mutex::new(()),
            fetching: StdMutex::new(HashMap::new()),
            gates: StdMutex::new(HashMap::new()),
            memory: StdMutex::new(HashMap::new()),
            failures: StdMutex::new(HashMap::new()),
            loaders: Semaphore::new(4),
            artifact_stagers: Semaphore::new(2),
            publish: Mutex::new(()),
            sessions: sessions::Sessions::with_staging(staging.clone()),
            staging,
            _keeper: StdMutex::new(keeper),
        })
    }
    /// Disk block capacity after setting aside streamed read windows.
    pub(crate) fn block_capacity(&self) -> u64 {
        self.quota
    }

    pub fn window_stats(&self) -> WindowStats {
        self.staging.stats()
    }
    fn gate(&self, key: &str) -> Result<Arc<Mutex<()>>, ProviderError> {
        let mut gates = self.gates.lock().map_err(|_| ProviderError::Unavailable)?;
        if let Some(g) = gates.get(key).and_then(Weak::upgrade) {
            return Ok(g);
        }
        gates.retain(|_, v| v.strong_count() > 0);
        let gate = Arc::new(Mutex::new(()));
        gates.insert(key.into(), Arc::downgrade(&gate));
        Ok(gate)
    }
    fn remember(&self, key: String, bytes: Arc<Vec<u8>>) -> Result<(), ProviderError> {
        let mut memory = self.memory.lock().map_err(|_| ProviderError::Unavailable)?;
        if memory.len() >= MEMORY_BLOCKS
            && !memory.contains_key(&key)
            && let Some(oldest) = memory
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| k.clone())
        {
            memory.remove(&oldest);
        }
        memory.insert(key, (bytes, Instant::now()));
        Ok(())
    }
    fn recalled(&self, key: &str) -> Result<Option<Arc<Vec<u8>>>, ProviderError> {
        let mut memory = self.memory.lock().map_err(|_| ProviderError::Unavailable)?;
        Ok(memory.get_mut(key).map(|(bytes, time)| {
            *time = Instant::now();
            bytes.clone()
        }))
    }
    pub async fn read(
        &self,
        provider: &dyn ReadProvider,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        if length > 8 * 1024 * 1024 {
            return Err(ProviderError::Protocol("read exceeds memory budget"));
        }
        if node.size == 0 {
            tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = tokio::time::timeout(
                    provider.content_read_timeout(node).min(Duration::from_secs(360)),
                    provider.validate_empty_read(scope, node, cancel),
                ) => result.map_err(|_| ProviderError::Unavailable)??,
            }
        }
        if offset >= node.size {
            return Ok(vec![]);
        }
        let length = (node.size - offset).min(length as u64);
        let mut output = Vec::with_capacity(length as usize);
        let end = offset + length;
        let mut position = offset;
        while position < end {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let start = position / BLOCK_SIZE as u64 * BLOCK_SIZE as u64;
            let bytes = self.block(provider, scope, node, start, cancel).await?;
            let within = (position - start) as usize;
            let amount = (end - position).min(bytes.len().saturating_sub(within) as u64) as usize;
            if amount == 0 {
                return Err(ProviderError::Unavailable);
            }
            output.extend_from_slice(&bytes[within..within + amount]);
            position += amount as u64;
        }
        Ok(output)
    }
    /// Publish provider-generated bytes under the same verified block keys used
    /// by ordinary reads. This is called before the corresponding derived node
    /// becomes visible, so a generated artifact cannot disappear with a small
    /// adapter scratch cache after its exact size and revision were announced.
    pub async fn stage(
        &self,
        scope: &Scope,
        node: &Node,
        bytes: &[u8],
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        if bytes.len() as u64 != node.size || node.content_revision().is_none() {
            return Err(ProviderError::Protocol(
                "staged content does not match its node",
            ));
        }
        for (index, chunk) in bytes.chunks(BLOCK_SIZE as usize).enumerate() {
            self.stage_block(
                scope,
                node,
                index as u64 * u64::from(BLOCK_SIZE),
                chunk,
                cancel,
            )
            .await?;
        }
        Ok(())
    }

    /// Copy a complete provider-validated artifact from private storage before
    /// its metadata is published. Provider reads occur outside cache locks.
    /// Two concurrent transfers and one block per read bound scratch buffers.
    pub async fn stage_session(
        &self,
        scope: &Scope,
        node: &Node,
        session: &dyn cirrove_core::reads::ReadSession,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        if session.identity() != &cirrove_core::reads::ReadIdentity::new(scope, node)? {
            return Err(ProviderError::VersionChanged);
        }
        let _slot = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            slot = self.artifact_stagers.acquire() => slot.map_err(|_| ProviderError::Unavailable)?,
        };
        let mut start = 0;
        while start < node.size {
            let count = (node.size - start).min(BLOCK_SIZE as u64) as u32;
            let chunk = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = tokio::time::timeout(RANGE_TIMEOUT, session.read_range(start, count, cancel)) => result.unwrap_or(Err(ProviderError::Unavailable))?,
            };
            if chunk.len() != count as usize {
                return Err(ProviderError::Protocol("incomplete staged artifact block"));
            }
            self.stage_block(scope, node, start, &chunk, cancel).await?;
            start += u64::from(count);
        }
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        Ok(())
    }

    async fn stage_block(
        &self,
        scope: &Scope,
        node: &Node,
        start: u64,
        chunk: &[u8],
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let key = block_key(scope, node, start).ok_or(ProviderError::Unavailable)?;
        let gate = self.gate(&key)?;
        let _guard = gate.lock().await;
        let path = self.path.join(&key);
        if let Some(existing) = read_verified(&path, chunk.len()).await {
            self.touch(key.clone(), existing.len() as u64 + BLOCK_DIGEST)
                .await?;
            self.remember(key, Arc::new(existing))?;
            return Ok(());
        }
        let _publish = self.publish.lock().await;
        let tmp = self
            .path
            .join(format!("{key}.{}.tmp", uuid::Uuid::new_v4()));
        let cleanup = TemporaryBlock(tmp.clone());
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .await?;
            file.write_all(&Sha256::digest(chunk)).await?;
            file.write_all(chunk).await?;
            tokio::fs::rename(&tmp, &path).await?;
            Ok::<_, std::io::Error>(())
        }
        .await;
        result.map_err(|_| ProviderError::Unavailable)?;
        drop(cleanup);
        self.touch(key.clone(), chunk.len() as u64 + BLOCK_DIGEST)
            .await?;
        self.evict(&key).await?;
        self.remember(key, Arc::new(chunk.to_vec()))?;
        Ok(())
    }
    pub(crate) async fn keep_block(
        &self,
        provider: &dyn ReadProvider,
        scope: &Scope,
        node: &Node,
        start: u64,
        cancel: &CancellationToken,
    ) -> Result<PendingBlock<'_>, ProviderError> {
        let key = block_key(scope, node, start)
            .ok_or(ProviderError::Protocol("file has no version tag"))?;
        {
            // Let any eviction using an earlier snapshot finish first.
            let _publish = self.publish.lock().await;
            let mut fetching = self
                .fetching
                .lock()
                .map_err(|_| ProviderError::Unavailable)?;
            *fetching.entry(key.clone()).or_default() += 1;
        }
        let pending = PendingBlock { cache: self, key };
        if let Some(bytes) = self.recalled(&pending.key)? {
            // An ordinary read can outlive its disk copy in memory.
            self.stage_block(scope, node, start, &bytes, cancel).await?;
        } else {
            self.block(provider, scope, node, start, cancel).await?;
        }
        Ok(pending)
    }

    async fn block(
        &self,
        provider: &dyn ReadProvider,
        scope: &Scope,
        node: &Node,
        start: u64,
        cancel: &CancellationToken,
    ) -> Result<Arc<Vec<u8>>, ProviderError> {
        // Checked here rather than left to block_key so the caller still gets the
        // reason. A file without a version tag cannot be cached at all, and
        // reporting that as a generic failure would send anyone debugging it
        // looking at the cache instead of at the provider response.
        node.content_revision()
            .ok_or(ProviderError::Protocol("file has no version tag"))?;
        let key = block_key(scope, node, start).ok_or(ProviderError::Unavailable)?;
        if let Some(bytes) = self.recalled(&key)? {
            return Ok(bytes);
        }
        let gate = self.gate(&key)?;
        let _guard = tokio::select! {biased;_=cancel.cancelled()=>return Err(ProviderError::Cancelled),g=gate.lock()=>g};
        if let Some(bytes) = self.recalled(&key)? {
            return Ok(bytes);
        }
        {
            let mut failures = self
                .failures
                .lock()
                .map_err(|_| ProviderError::Unavailable)?;
            failures.retain(|_, (_, until)| *until > Instant::now());
            if let Some((error, _)) = failures.get(&key) {
                return Err(error.clone());
            }
        }
        let _loader = tokio::select! {biased;_=cancel.cancelled()=>return Err(ProviderError::Cancelled),p=self.loaders.acquire()=>p.map_err(|_|ProviderError::Unavailable)?};
        let path = self.path.join(&key);
        let expected = (node.size - start).min(BLOCK_SIZE as u64) as usize;
        if let Some(bytes) = read_verified(&path, expected).await {
            let bytes = Arc::new(bytes);
            self.remember(key.clone(), bytes.clone())?;
            self.touch(key, expected as u64 + 32).await?;
            return Ok(bytes);
        }
        // Enforce cancellation/deadlines at the shared service boundary even if
        // an adapter ignores the supplied token. Only provider I/O is abandoned;
        // the subsequent local cache publication is awaited to completion.
        let received = tokio::select! { biased;
            _=cancel.cancelled()=>Err(ProviderError::Cancelled),
            result=tokio::time::timeout(provider.content_read_timeout(node).min(Duration::from_secs(360)),self.sessions.read(provider,scope,node,start,BLOCK_SIZE,cancel))=>
                result.unwrap_or(Err(ProviderError::Unavailable)),
        };
        let bytes = match received {
            Ok(bytes) => bytes,
            Err(error) => {
                if !matches!(error, ProviderError::Cancelled) {
                    let delay = match &error {
                        ProviderError::Throttled(delay) => *delay,
                        _ => Duration::from_secs(2),
                    };
                    let mut failures = self
                        .failures
                        .lock()
                        .map_err(|_| ProviderError::Unavailable)?;
                    failures.retain(|_, (_, until)| *until > Instant::now());
                    if failures.len() < 256 {
                        failures.insert(key, (error.clone(), Instant::now() + delay));
                    }
                }
                return Err(error);
            }
        };
        if bytes.len() != expected {
            return Err(ProviderError::Protocol(
                "provider returned an incomplete block",
            ));
        }
        let _publish = self.publish.lock().await;
        let tmp = self
            .path
            .join(format!("{key}.{}.tmp", uuid::Uuid::new_v4()));
        let cleanup = TemporaryBlock(tmp.clone());
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .await?;
            file.write_all(&Sha256::digest(&bytes)).await?;
            file.write_all(&bytes).await?;
            // No fsync here, and none of the directory afterwards. Every read
            // checks the block's length and its leading SHA-256 through
            // read_verified, so a block that a power failure left short or
            // unwritten is rejected and downloaded again, exactly like a block
            // that was never cached. Paying two durable syncs per 4 MiB block
            // would buy nothing but would congest the filesystem that cached
            // navigation shares. Local edits are durable in a separate journal.
            tokio::fs::rename(&tmp, &path).await?;
            Ok::<_, std::io::Error>(())
        }
        .await;
        result.map_err(|_| ProviderError::Unavailable)?;
        drop(cleanup);
        self.touch(key.clone(), bytes.len() as u64 + 32).await?;
        self.evict(&key).await?;
        let bytes = Arc::new(bytes);
        self.remember(key, bytes.clone())?;
        Ok(bytes)
    }
    async fn touch(&self, key: String, size: u64) -> Result<(), ProviderError> {
        let blocks = self.blocks.clone();
        tokio::task::spawn_blocking(move || BlockIndex::open(blocks)?.touch(&key, size))
            .await
            .map_err(|_| ProviderError::Unavailable)?
            .map_err(|_| ProviderError::Unavailable)
    }
    /// The shared view of what pinning claims. The engine updates it when pins
    /// change; eviction reads it on every pass.
    pub fn reservations(&self) -> Arc<StdMutex<Reservations>> {
        self.reservations.clone()
    }
    /// Bring the cache back within its budget now, keeping nothing back.
    ///
    /// `evict` has exactly one caller -- the publish path, after a download -- so
    /// releasing a reservation used to free no bytes at all: they sat on disk
    /// until some unrelated read happened to trigger a pass. An unpin that leaves
    /// the disk exactly as full as it was is not what the word means.
    pub async fn reclaim(&self) -> Result<(), ProviderError> {
        let _publish = self.publish.lock().await;
        self.evict("").await
    }
    async fn evict(&self, keep: &str) -> Result<(), ProviderError> {
        let index = self.blocks.clone();
        let blocks = tokio::task::spawn_blocking(move || BlockIndex::open(index)?.oldest())
            .await
            .map_err(|_| ProviderError::Unavailable)?
            .map_err(|_| ProviderError::Unavailable)?;
        let mut protected = self
            .fetching
            .lock()
            .map_err(|_| ProviderError::Unavailable)?
            .keys()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        let reserved = {
            let view = self
                .reservations
                .lock()
                .map_err(|_| ProviderError::Unavailable)?;
            protected.extend(view.protected.iter().cloned());
            view.reserved
        };
        let budget = eviction_budget(self.quota, reserved, &protected, &blocks);
        let mut total: u64 = blocks.iter().map(|(_, size)| size).sum();
        for (key, size) in blocks {
            if total <= budget {
                break;
            }
            if key == keep || protected.contains(&key) {
                continue;
            }
            match tokio::fs::remove_file(self.path.join(&key)).await {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err(ProviderError::Unavailable),
            }
            let index = self.blocks.clone();
            tokio::task::spawn_blocking(move || BlockIndex::open(index)?.forget(&key))
                .await
                .map_err(|_| ProviderError::Unavailable)?
                .map_err(|_| ProviderError::Unavailable)?;
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}
// The eviction total already includes pinned blocks on disk. Set aside
// only the unfilled part of their reservation, never more than the quota.
fn eviction_budget(
    quota: u64,
    reserved: u64,
    protected: &std::collections::HashSet<String>,
    blocks: &[(String, u64)],
) -> u64 {
    let mut unfilled = reserved;
    for (key, size) in blocks {
        if unfilled == 0 {
            break;
        }
        if protected.contains(key) {
            unfilled = unfilled.saturating_sub(*size);
        }
    }
    quota.saturating_sub(unfilled)
}

/// The cache key for one block of one revision of one file.
///
/// Pinning has to name the blocks it protects, and naming them any other way
/// than the cache does would protect keys nothing ever writes. Deriving both
/// from here is what keeps a protected set from silently covering nothing.
pub fn block_key(scope: &Scope, node: &Node, start: u64) -> Option<String> {
    let version = node.content_revision()?;
    let identity = serde_json::to_vec(&(scope, &node.id, version, node.size, start)).ok()?;
    Some(hex::encode(Sha256::digest(&identity)))
}
/// Every block key a file's content occupies, in order.
pub fn block_keys(scope: &Scope, node: &Node) -> Option<Vec<String>> {
    let mut keys = Vec::new();
    let mut start = 0;
    while start < node.size {
        keys.push(block_key(scope, node, start)?);
        start += BLOCK_SIZE as u64;
    }
    Some(keys)
}
fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// Reconcile publication interrupted between rename and the LRU transaction.
/// Only Cirrove's block names and temporary files are touched.
fn reconcile(
    path: &Path,
    blocks: &Path,
    quota: u64,
    reservations: &Reservations,
) -> anyhow::Result<()> {
    let mut store = BlockIndex::open(blocks)?;
    let mut found = std::collections::HashSet::new();
    let indexed: std::collections::HashSet<_> =
        store.oldest()?.into_iter().map(|(key, _)| key).collect();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        if valid_key(name) {
            found.insert(name.to_owned());
            if !indexed.contains(name) {
                store.touch(name, entry.metadata()?.len())?;
            }
        } else if let Some((key, suffix)) = name.split_once('.')
            && valid_key(key)
            && suffix
                .strip_suffix(".tmp")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    for key in indexed.difference(&found) {
        store.forget(key)?;
    }
    let blocks = store.oldest()?;
    let budget = eviction_budget(
        quota,
        reservations.reserved,
        &reservations.protected,
        &blocks,
    );
    let mut total: u64 = blocks.iter().map(|(_, size)| size).sum();
    for (key, size) in blocks {
        if total <= budget {
            break;
        }
        if reservations.protected.contains(&key) {
            continue;
        }
        std::fs::remove_file(path.join(&key))?;
        store.forget(&key)?;
        total = total.saturating_sub(size);
    }
    Ok(())
}
struct TemporaryBlock(PathBuf);
impl Drop for TemporaryBlock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
async fn read_verified(path: &Path, expected: usize) -> Option<Vec<u8>> {
    let file = tokio::fs::File::open(path).await.ok()?;
    if file.metadata().await.ok()?.len() != expected as u64 + 32 {
        return None;
    }
    let mut body = Vec::with_capacity(expected + 32);
    file.take(expected as u64 + 33)
        .read_to_end(&mut body)
        .await
        .ok()?;
    if body.len() != expected + 32 || Sha256::digest(&body[32..])[..] != body[..32] {
        return None;
    }
    Some(body.split_off(32))
}

#[cfg(test)]
mod tests;
