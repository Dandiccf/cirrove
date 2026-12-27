//! Safe post-update restart coordination for `cirroved`, `cirrove-tray` and `cirrove-desktop`.
//!
//! Updating native packages replaces `/usr/bin/cirrove*` on disk while leaving running
//! processes on their deleted inodes. Restarting `cirroved.service` unmounts and remounts
//! active FUSE drives, which is invisible when nothing is touching the mounts and
//! disruptive when an editor, shell or transfer is using them. This module inspects active
//! mount users via `/proc` symlink targets (without issuing FUSE `getattr` calls) alongside
//! daemon transfer state so idle updates can switch to the new version immediately while
//! busy sessions stay undisturbed until files are closed.

use crate::jobs::JobState;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeSet, HashSet},
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::process::Command;

const DELETED_SUFFIX: &[u8] = b" (deleted)";
const CIRROVE_COMMS: &[&str] = &["cirroved", "cirrove", "cirrove-desktop", "cirrove-tray"];

/// Extract the installed absolute executable path from a `/proc/<pid>/exe` link target
/// ending in `" (deleted)"`.
pub fn exe_link_replaced_path(target: &str) -> Option<&str> {
    let stripped = target.strip_suffix(" (deleted)")?;
    stripped.starts_with('/').then_some(stripped)
}

/// Return the on-disk replacement executable path when the current process's own binary
/// was replaced on disk and a regular file now exists at that path.
pub fn replaced_executable_path() -> Option<PathBuf> {
    let link = std::fs::read_link("/proc/self/exe").ok()?;
    let bytes = link.as_os_str().as_bytes();
    let stripped = bytes.strip_suffix(DELETED_SUFFIX)?;
    if stripped.first() != Some(&b'/') {
        return None;
    }
    let candidate = PathBuf::from(OsStr::from_bytes(stripped));
    std::fs::metadata(&candidate)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|_| candidate)
}

/// Reasons an automatic service restart must wait rather than unmount live drives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestartBlockers {
    pub inspection_incomplete: bool,
    /// An external observer cannot fence FUSE opens across a systemd restart.
    pub mounted: bool,
    /// Sanitized process names (`comm`) holding an open file descriptor, memory map,
    /// or working/root directory inside a mounted Cirrove drive.
    pub mount_users: Vec<String>,
    /// Count of local uploads or unconfirmed operations currently in flight.
    pub active_uploads: u64,
    /// Count of background jobs (`Running` or `Stopping`) currently executing.
    pub active_jobs: u64,
}

impl RestartBlockers {
    pub fn is_idle(&self) -> bool {
        !self.inspection_incomplete
            && !self.mounted
            && self.mount_users.is_empty()
            && self.active_uploads == 0
            && self.active_jobs == 0
    }

    pub fn app_list(&self) -> String {
        const LIMIT: usize = 5;
        if self.mount_users.len() <= LIMIT {
            self.mount_users.join(", ")
        } else {
            format!("{}, …", self.mount_users[..LIMIT].join(", "))
        }
    }

    pub fn summary(&self) -> String {
        self.summary_localized(false)
    }

    pub fn summary_localized(&self, german: bool) -> String {
        let mut parts = Vec::new();
        if self.inspection_incomplete {
            parts.push(
                if german {
                    "Aktivität konnte nicht geprüft werden"
                } else {
                    "activity could not be verified"
                }
                .to_owned(),
            );
        }
        if self.mounted {
            parts.push(
                if german {
                    "eingehängte Laufwerke"
                } else {
                    "mounted drives"
                }
                .to_owned(),
            );
        }
        if !self.mount_users.is_empty() {
            if german {
                parts.push(format!("offene Dateien oder Ordner in {}", self.app_list()));
            } else {
                parts.push(format!("open files or folders in {}", self.app_list()));
            }
        }
        if self.active_uploads > 0 || self.active_jobs > 0 {
            parts.push(if german {
                "aktive Übertragungen".to_owned()
            } else {
                "active transfers".to_owned()
            });
        }
        parts.join(if german { " sowie " } else { " and " })
    }
}

fn strip_deleted_path(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    if let Some(stripped) = bytes.strip_suffix(DELETED_SUFFIX) {
        PathBuf::from(OsStr::from_bytes(stripped))
    } else {
        path.to_path_buf()
    }
}

fn sanitize_comm(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || CIRROVE_COMMS.contains(&trimmed) {
        return None;
    }
    let clean: String = trimmed
        .chars()
        .filter(|ch| !ch.is_control())
        .take(32)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn is_benign_proc_skip(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
    ) || err.raw_os_error() == Some(libc::ESRCH)
}

fn link_hits_mounts(link_path: &Path, mounts: &[PathBuf]) -> std::io::Result<bool> {
    let target = match std::fs::read_link(link_path) {
        Ok(target) => target,
        Err(err) if is_benign_proc_skip(&err) => return Ok(false),
        Err(err) => return Err(err),
    };
    let cleaned = strip_deleted_path(&target);
    Ok(mounts.iter().any(|mount| cleaned.starts_with(mount)))
}

fn dir_links_hit_mounts(dir_path: &Path, mounts: &[PathBuf]) -> std::io::Result<bool> {
    let entries = match std::fs::read_dir(dir_path) {
        Ok(entries) => entries,
        Err(err) if is_benign_proc_skip(&err) => return Ok(false),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) if is_benign_proc_skip(&err) => continue,
            Err(err) => return Err(err),
        };
        if link_hits_mounts(&entry.path(), mounts)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only read links inside procfs. Following targets could issue FUSE requests.
/// Kernel-protected non-dumpable same-UID daemons (such as `systemd --user` or
/// `gpg-agent`) return `EACCES` on `/proc/<pid>/{cwd,fd}` and exiting tasks
/// return `ENOENT`/`ESRCH`; `cirroved` itself enforces zero open FUSE handles.
pub fn inspect_proc_mount_users(
    proc_root: &Path,
    mounts: &[PathBuf],
    ignore_pids: &HashSet<u32>,
) -> Result<Vec<String>> {
    if mounts.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(mounts.iter().all(|m| m.is_absolute()), "invalid mount path");
    let uid = std::fs::metadata("/proc/self")?.uid();
    let mut users = BTreeSet::new();
    let mut saw_pid = false;
    for entry in std::fs::read_dir(proc_root)? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        saw_pid = true;
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) if is_benign_proc_skip(&err) => continue,
            Err(err) => return Err(err.into()),
        };
        if ignore_pids.contains(&pid) || meta.uid() != uid {
            continue;
        }
        let dir = entry.path();
        let raw = match std::fs::read_to_string(dir.join("comm")) {
            Ok(raw) => raw,
            Err(err) if is_benign_proc_skip(&err) => continue,
            Err(err) => return Err(err.into()),
        };
        let Some(comm) = sanitize_comm(&raw) else {
            continue;
        };
        if link_hits_mounts(&dir.join("cwd"), mounts)?
            || link_hits_mounts(&dir.join("root"), mounts)?
            || dir_links_hit_mounts(&dir.join("fd"), mounts)?
            || dir_links_hit_mounts(&dir.join("map_files"), mounts)?
        {
            users.insert(comm);
        }
    }
    if proc_root == Path::new("/proc") {
        ensure!(saw_pid, "procfs exposed no process entries");
    }
    Ok(users.into_iter().collect())
}

fn unescape_mountinfo_field(raw: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\'
            && i + 3 < raw.len()
            && raw[i + 1].is_ascii_digit()
            && raw[i + 2].is_ascii_digit()
            && raw[i + 3].is_ascii_digit()
        {
            let val = ((raw[i + 1] - b'0') as u32) * 64
                + ((raw[i + 2] - b'0') as u32) * 8
                + ((raw[i + 3] - b'0') as u32);
            if let Ok(byte) = u8::try_from(val) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    PathBuf::from(OsStr::from_bytes(&out))
}

/// Extract all `fuse.cirrove` mount target paths from `/proc/self/mountinfo` bytes.
pub fn fuse_cirrove_mounts_from_mountinfo(mountinfo: &[u8]) -> Result<Vec<PathBuf>> {
    let mut mounts = BTreeSet::new();
    for line in mountinfo.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let mut sep = None;
        let fields: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
        for (idx, field) in fields.iter().enumerate().skip(6) {
            if *field == b"-" {
                sep = Some(idx);
                break;
            }
        }
        let sep_idx = sep.context("malformed mountinfo")?;
        ensure!(fields.len() > sep_idx + 3, "incomplete mountinfo");
        let mount_point = fields[4];
        let fstype = fields[sep_idx + 1];
        if fstype == b"fuse.cirrove" {
            let decoded = unescape_mountinfo_field(mount_point);
            ensure!(decoded.is_absolute(), "invalid mount path");
            mounts.insert(decoded);
        }
    }
    ensure!(!mountinfo.is_empty(), "empty mountinfo");
    Ok(mounts.into_iter().collect())
}

/// Inspect live mount users and active transfers for the daemon behind `socket`.
pub async fn inspect_live_blockers(socket: &Path) -> RestartBlockers {
    inspect_live_blockers_with(
        socket,
        Path::new("/proc/self/mountinfo"),
        Path::new("/proc"),
    )
    .await
    .0
}

async fn inspect_live_blockers_with(
    socket: &Path,
    mountinfo_path: &Path,
    proc_root: &Path,
) -> (RestartBlockers, bool) {
    let mut blockers = RestartBlockers::default();
    let mut mounts = BTreeSet::new();
    match tokio::fs::read(mountinfo_path)
        .await
        .map_err(anyhow::Error::from)
        .and_then(|bytes| fuse_cirrove_mounts_from_mountinfo(&bytes))
    {
        Ok(paths) => mounts.extend(paths),
        Err(_) => blockers.inspection_incomplete = true,
    }
    let supports_quiesce = match crate::capabilities(socket).await {
        Ok(reply) => {
            reply
                .capabilities
                .get("quiesce-for-restart")
                .copied()
                .unwrap_or(0)
                >= 1
        }
        Err(_) => {
            blockers.inspection_incomplete = true;
            false
        }
    };
    match crate::status(socket).await {
        Ok(status) if status.protocol_version == crate::STATUS_PROTOCOL_VERSION => {
            if !supports_quiesce {
                blockers.mounted = status.active_mounts != 0;
            }
            for account in status.accounts {
                if account.mounted {
                    if !supports_quiesce {
                        blockers.mounted = true;
                    }
                    mounts.insert(account.mount_path);
                }
                let jobs = account
                    .jobs
                    .iter()
                    .filter(|job| matches!(job.state, JobState::Running | JobState::Stopping))
                    .count() as u64;
                let Some(activity) = account.activity else {
                    blockers.inspection_incomplete = true;
                    continue;
                };
                for count in [
                    activity.pending_uploads,
                    activity.pending_mutations,
                    activity.dirty_working_files,
                    activity.open_file_handles,
                    activity.verifying.max(account.unconfirmed_changes),
                ] {
                    blockers.active_uploads = blockers.active_uploads.saturating_add(count);
                }
                blockers.active_jobs = blockers
                    .active_jobs
                    .saturating_add(jobs.max(activity.active_jobs));
            }
        }
        _ => blockers.inspection_incomplete = true,
    }
    if !supports_quiesce {
        blockers.mounted |= !mounts.is_empty();
    }
    if !mounts.is_empty() {
        let mounts = mounts.into_iter().collect::<Vec<_>>();
        let ignore = HashSet::from([std::process::id()]);
        let proc_dir = proc_root.to_path_buf();
        match tokio::task::spawn_blocking(move || {
            inspect_proc_mount_users(&proc_dir, &mounts, &ignore)
        })
        .await
        {
            Ok(Ok(users)) => blockers.mount_users = users,
            _ => blockers.inspection_incomplete = true,
        }
    }
    (blockers, supports_quiesce)
}

async fn fence_idle_mounts(
    socket: &Path,
    mountinfo: &Path,
    proc_root: &Path,
    lease_token: &mut Option<String>,
) -> Result<()> {
    // Charge both the RPC and the scan against the earliest possible start
    // of the daemon's lease, including when talking to an older daemon.
    let started = Instant::now();
    let reply = crate::quiesce_for_restart(socket)
        .await
        .context("failed to fence idle Cirrove mounts before restart")?;
    ensure!(
        reply.quiesced,
        "cannot confirm idle drives ({})",
        reply
            .refusal
            .as_deref()
            .unwrap_or("files or transfers became active")
    );
    *lease_token = reply.lease_token.clone();
    let lease = Duration::from_millis(reply.lease_ms.unwrap_or(10_000));
    let mut mounts: BTreeSet<PathBuf> = reply.mounts.into_iter().collect();
    mounts.extend(fuse_cirrove_mounts_from_mountinfo(
        &tokio::fs::read(mountinfo).await?,
    )?);
    if !mounts.is_empty() {
        let paths = mounts.iter().cloned().collect::<Vec<_>>();
        let proc_dir = proc_root.to_path_buf();
        let users = tokio::task::spawn_blocking(move || {
            inspect_proc_mount_users(&proc_dir, &paths, &HashSet::from([std::process::id()]))
        })
        .await??;
        ensure!(
            users.is_empty(),
            "open files or folders on Cirrove drives ({}), close them before restarting",
            users.join(", ")
        );
    }
    ensure!(
        started.elapsed() < lease,
        "restart fence expired during mount inspection"
    );
    let renewal = Instant::now();
    let renewed = crate::quiesce_for_restart_with_token(socket, lease_token.as_deref())
        .await
        .context("failed to renew restart fence")?;
    ensure!(
        renewed.quiesced && renewed.mounts.iter().all(|path| mounts.contains(path)),
        "drives changed or became active during restart inspection"
    );
    if renewed.lease_token.is_some() {
        *lease_token = renewed.lease_token;
    }
    ensure!(
        started.elapsed() < lease
            && renewal.elapsed() < Duration::from_millis(renewed.lease_ms.unwrap_or(10_000)),
        "restart fence expired during renewal"
    );
    Ok(())
}

/// Recheck after daemon-reload and is-active, immediately before restarting.
pub async fn restart_if_idle_with(systemctl: &Path, socket: &Path) -> Result<bool> {
    restart_with(
        systemctl,
        socket,
        true,
        Path::new("/proc/self/mountinfo"),
        Path::new("/proc"),
    )
    .await
}

/// Reload user units, restart `cirroved.service` when active, and wait for its control socket.
///
/// Returns `Ok(true)` when `cirroved.service` was active and restarted onto the on-disk binary,
/// or `Ok(false)` when `cirroved.service` was not active.
pub async fn restart_service_with(systemctl: &Path, socket: &Path) -> Result<bool> {
    restart_with(
        systemctl,
        socket,
        false,
        Path::new("/proc/self/mountinfo"),
        Path::new("/proc"),
    )
    .await
}

async fn restart_with(
    systemctl: &Path,
    socket: &Path,
    automatic: bool,
    mountinfo_path: &Path,
    proc_root: &Path,
) -> Result<bool> {
    ensure!(
        systemctl.is_file(),
        "systemctl is not available at {}",
        systemctl.display()
    );
    let reload = Command::new(systemctl)
        .args(["--user", "daemon-reload"])
        .output()
        .await
        .context("failed to run systemctl --user daemon-reload")?;
    if !reload.status.success() {
        let detail = String::from_utf8_lossy(&reload.stderr).trim().to_owned();
        bail!(
            "systemctl --user daemon-reload failed{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
    }

    let active = Command::new(systemctl)
        .args(["--user", "is-active", "--quiet", "cirroved.service"])
        .status()
        .await
        .context("failed to query cirroved.service state")?;
    if !active.success() {
        return Ok(false);
    }

    let mut restart_lease_token = None;
    let fenced_for_restart = if automatic {
        let (blockers, supports_quiesce) =
            inspect_live_blockers_with(socket, mountinfo_path, proc_root).await;
        ensure!(
            blockers.is_idle(),
            "cannot confirm idle drives, close files and restart Cirrove manually"
        );
        if supports_quiesce
            && let Err(error) =
                fence_idle_mounts(socket, mountinfo_path, proc_root, &mut restart_lease_token).await
        {
            let _ = crate::unquiesce_for_restart_with_token(socket, restart_lease_token.as_deref())
                .await;
            return Err(error);
        }
        supports_quiesce
    } else {
        false
    };
    let restart = Command::new(systemctl)
        .args(["--user", "restart", "cirroved.service"])
        .output()
        .await;
    let restart = match restart {
        Ok(output) => output,
        Err(error) => {
            if fenced_for_restart {
                let _ =
                    crate::unquiesce_for_restart_with_token(socket, restart_lease_token.as_deref())
                        .await;
            }
            return Err(error).context("failed to restart cirroved.service");
        }
    };
    if !restart.status.success() {
        if fenced_for_restart {
            let _ = crate::unquiesce_for_restart_with_token(socket, restart_lease_token.as_deref())
                .await;
        }
        let detail = String::from_utf8_lossy(&restart.stderr).trim().to_owned();
        bail!(
            "systemctl --user restart cirroved.service failed{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
    }

    if let Ok(tray_active) = Command::new(systemctl)
        .args(["--user", "is-active", "--quiet", "cirrove-tray.service"])
        .output()
        .await
        && tray_active.status.success()
    {
        let _ = Command::new(systemctl)
            .args(["--user", "try-restart", "cirrove-tray.service"])
            .output()
            .await;
    }

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Ok(status) = crate::status(socket).await
            && !status.restart_required
        {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            bail!("restarted cirroved.service did not become ready on its control socket in time");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[tokio::test]
    async fn failed_daemon_inspection_is_never_idle() {
        let temp = tempfile::tempdir().unwrap();
        let blockers = inspect_live_blockers(&temp.path().join("missing.sock")).await;
        assert!(!blockers.is_idle(), "unreachable daemon classified as idle");
    }

    #[test]
    fn exe_link_replaced_path_extracts_only_absolute_deleted_targets() {
        assert_eq!(
            exe_link_replaced_path("/usr/bin/cirrove-desktop (deleted)"),
            Some("/usr/bin/cirrove-desktop")
        );
        assert_eq!(exe_link_replaced_path("/usr/bin/cirrove-desktop"), None);
        assert_eq!(exe_link_replaced_path("relative/bin (deleted)"), None);
    }

    #[test]
    fn proc_scanner_detects_open_files_deleted_fds_cwds_and_ignores_siblings_and_cirrove() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        std::fs::create_dir_all(&proc_root).unwrap();
        let mount = PathBuf::from("/home/alice/Cloud/Cirrove-OneDrive");

        let make_proc = |pid: u32, comm: &str, cwd: &str, fds: &[&str], maps: &[&str]| {
            let dir = proc_root.join(pid.to_string());
            std::fs::create_dir_all(dir.join("fd")).unwrap();
            std::fs::create_dir_all(dir.join("map_files")).unwrap();
            std::fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            symlink(cwd, dir.join("cwd")).unwrap();
            symlink("/", dir.join("root")).unwrap();
            for (idx, target) in fds.iter().enumerate() {
                symlink(target, dir.join("fd").join(idx.to_string())).unwrap();
            }
            for (idx, target) in maps.iter().enumerate() {
                symlink(target, dir.join("map_files").join(format!("1000-{idx}"))).unwrap();
            }
        };

        // 1. Editor holding an open file inside the mount.
        make_proc(
            101,
            "nvim",
            "/home/alice",
            &["/home/alice/Cloud/Cirrove-OneDrive/Docs/plan.md"],
            &[],
        );
        // 2. Shell whose cwd sits inside the mount (no open fd!).
        make_proc(
            102,
            "zsh",
            "/home/alice/Cloud/Cirrove-OneDrive/Projects",
            &["/dev/pts/0"],
            &[],
        );
        // 3. Viewer holding a deleted-inode open file inside the mount.
        make_proc(
            103,
            "evince",
            "/home/alice",
            &["/home/alice/Cloud/Cirrove-OneDrive/Report.pdf (deleted)"],
            &[],
        );
        // 4. Memory-mapped file after close(fd).
        make_proc(
            104,
            "soffice.bin",
            "/home/alice",
            &[],
            &["/home/alice/Cloud/Cirrove-OneDrive/Budget.xlsx"],
        );
        // 5. Sibling directory with shared string prefix must NOT match!
        make_proc(
            105,
            "code",
            "/home/alice/Cloud/Cirrove-OneDrive-Backup",
            &["/home/alice/Cloud/Cirrove-OneDrive-Backup/file.txt"],
            &[],
        );
        // 6. Cirrove's own daemon and desktop processes must be ignored.
        make_proc(
            106,
            "cirroved",
            "/home/alice/Cloud/Cirrove-OneDrive",
            &["/home/alice/Cloud/Cirrove-OneDrive/internal"],
            &[],
        );
        // 7. Explicitly ignored caller PID.
        make_proc(
            107,
            "caller",
            "/home/alice/Cloud/Cirrove-OneDrive",
            &[],
            &[],
        );

        let users = inspect_proc_mount_users(&proc_root, &[mount], &HashSet::from([107])).unwrap();
        assert_eq!(users, vec!["evince", "nvim", "soffice.bin", "zsh"]);
    }

    #[test]
    fn mountinfo_extracts_escaped_fuse_cirrove_mount_paths() {
        let sample = b"412 29 0:58 / /home/alice/Cloud/My\\040OneDrive rw,nosuid,nodev,relatime shared:245 - fuse.cirrove cirrove:123 rw,user_id=1000,group_id=1000\n\
                       413 29 0:59 / /tmp/other rw - tmpfs tmpfs rw\n";
        let mounts = fuse_cirrove_mounts_from_mountinfo(sample).unwrap();
        assert_eq!(mounts, vec![PathBuf::from("/home/alice/Cloud/My OneDrive")]);
    }

    #[tokio::test]
    async fn restart_service_with_reloads_restarts_and_waits_for_fresh_daemon() {
        let temp = tempfile::tempdir().unwrap();
        let socket = temp.path().join("control.sock");
        let log_file = temp.path().join("systemctl.log");
        let flag_file = temp.path().join("restarted.flag");
        let script = temp.path().join("fake-systemctl");

        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$*\" >> \"{}\"\nif [ \"$2\" = \"is-active\" ] && [ \"$4\" = \"cirrove-tray.service\" ]; then exit 4; fi\nif [ \"$2\" = \"restart\" ]; then touch \"{}\"; fi\nexit 0\n",
                log_file.display(),
                flag_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let flag_clone = flag_file.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let restarted = flag_clone.exists();
                tokio::spawn(async move {
                    let mut buf = [0u8; 64];
                    let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
                    let reply = crate::Status {
                        protocol_version: crate::STATUS_PROTOCOL_VERSION,
                        version: "0.6.0-dev".into(),
                        milestone: "writable-preview".into(),
                        indexed_feeds: 0,
                        indexed_items: 0,
                        active_mounts: 0,
                        accounts: vec![],
                        allocator_trims: 0,
                        free_arena_bytes: 0,
                        retained_bytes: 0,
                        restart_required: !restarted,
                    };
                    let bytes = serde_json::to_vec(&reply).unwrap();
                    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &bytes).await;
                });
            }
        });

        let restarted = restart_service_with(&script, &socket).await.unwrap();
        assert!(restarted);
        server.abort();

        let calls = std::fs::read_to_string(&log_file).unwrap();
        assert!(calls.contains("--user daemon-reload"), "{calls}");
        assert!(
            calls.contains("--user is-active --quiet cirroved.service"),
            "{calls}"
        );
        assert!(calls.contains("--user restart cirroved.service"), "{calls}");
        assert!(
            !calls.contains("try-restart cirrove-tray.service"),
            "inactive/absent optional cirrove-tray.service must not invoke try-restart: {calls}"
        );
    }

    #[tokio::test]
    async fn idle_mounted_daemon_with_quiesce_capability_auto_restarts_while_legacy_mounted_blocks()
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        for (supports_quiesce, late_shell_user) in [(false, false), (true, false), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let socket = temp.path().join("control.sock");
            let log_file = temp.path().join("systemctl.log");
            let flag_file = temp.path().join("restarted.flag");
            let quiesced_flag = temp.path().join("quiesced.flag");
            let unquiesced_flag = temp.path().join("unquiesced.flag");
            let script = temp.path().join("fake-systemctl");
            let mount_dir = temp.path().join("idle-mount");
            let proc_root = temp.path().join("proc");
            let mountinfo = temp.path().join("mountinfo");
            std::fs::create_dir_all(&mount_dir).unwrap();
            std::fs::create_dir_all(&proc_root).unwrap();
            std::fs::write(
                &mountinfo,
                format!(
                    "412 29 0:58 / {} rw,nosuid,nodev,relatime shared:245 - fuse.cirrove cirrove:123 rw,user_id=1000,group_id=1000\n",
                    mount_dir.display()
                ),
            )
            .unwrap();

            // Simulate a non-dumpable same-UID daemon (e.g. systemd --user / gpg-agent)
            // whose cwd symlink is unreadable (0o000 parent dir) alongside normal idle apps.
            let idle_pid = proc_root.join("200");
            std::fs::create_dir_all(idle_pid.join("fd")).unwrap();
            std::fs::create_dir_all(idle_pid.join("map_files")).unwrap();
            std::fs::write(idle_pid.join("comm"), "firefox\n").unwrap();
            symlink("/home/alice", idle_pid.join("cwd")).unwrap();
            symlink("/", idle_pid.join("root")).unwrap();

            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho \"$*\" >> \"{}\"\nif [ \"$2\" = \"is-active\" ] && [ \"$4\" = \"cirrove-tray.service\" ]; then exit 4; fi\nif [ \"$2\" = \"restart\" ]; then touch \"{}\"; fi\nexit 0\n",
                    log_file.display(),
                    flag_file.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

            let listener = tokio::net::UnixListener::bind(&socket).unwrap();
            let flag_clone = flag_file.clone();
            let quiesced_clone = quiesced_flag.clone();
            let unquiesced_clone = unquiesced_flag.clone();
            let mount_clone = mount_dir.clone();
            let proc_clone = proc_root.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let restarted = flag_clone.exists();
                    let quiesced_out = quiesced_clone.clone();
                    let unquiesced_out = unquiesced_clone.clone();
                    let mnt = mount_clone.clone();
                    let prc = proc_clone.clone();
                    tokio::spawn(async move {
                        let mut reader = tokio::io::BufReader::new(stream);
                        let mut line = String::new();
                        let _ = reader.read_line(&mut line).await;
                        let verb = line.trim();
                        let bytes = if verb == "capabilities" {
                            let mut caps = std::collections::BTreeMap::new();
                            if supports_quiesce {
                                caps.insert("quiesce-for-restart".to_string(), 1u32);
                            }
                            serde_json::to_vec(&crate::Capabilities { capabilities: caps }).unwrap()
                        } else if verb == "quiesce-for-restart" && supports_quiesce {
                            std::fs::write(&quiesced_out, b"1").unwrap();
                            if late_shell_user {
                                let shell_pid = prc.join("300");
                                std::fs::create_dir_all(shell_pid.join("fd")).unwrap();
                                std::fs::create_dir_all(shell_pid.join("map_files")).unwrap();
                                std::fs::write(shell_pid.join("comm"), "zsh\n").unwrap();
                                symlink(&mnt, shell_pid.join("cwd")).unwrap();
                                symlink("/", shell_pid.join("root")).unwrap();
                            }
                            serde_json::to_vec(&serde_json::json!({
                                "quiesced": true,
                                "mounts": [mnt],
                            }))
                            .unwrap()
                        } else if verb == "unquiesce-for-restart" {
                            std::fs::write(&unquiesced_out, b"1").unwrap();
                            serde_json::to_vec(&serde_json::json!({
                                "quiesced": false,
                                "mounts": [],
                            }))
                            .unwrap()
                        } else {
                            let reply = crate::Status {
                                protocol_version: crate::STATUS_PROTOCOL_VERSION,
                                version: "0.6.0".into(),
                                milestone: "writable-preview".into(),
                                indexed_feeds: 1,
                                indexed_items: 10,
                                active_mounts: 1,
                                accounts: vec![crate::manager::AccountStatus {
                                    mounted: true,
                                    enabled: true,
                                    mount_path: mnt,
                                    activity: Some(crate::manager::MountActivity::default()),
                                    ..Default::default()
                                }],
                                allocator_trims: 0,
                                free_arena_bytes: 0,
                                retained_bytes: 0,
                                restart_required: !restarted,
                            };
                            serde_json::to_vec(&reply).unwrap()
                        };
                        let _ = reader.get_mut().write_all(&bytes).await;
                    });
                }
            });

            let (blockers, _) = inspect_live_blockers_with(&socket, &mountinfo, &proc_root).await;
            if !supports_quiesce {
                assert!(
                    !blockers.is_idle() && blockers.mounted,
                    "legacy daemon without quiesce capability must block auto-restart when mounted"
                );
                assert!(
                    restart_with(&script, &socket, true, &mountinfo, &proc_root)
                        .await
                        .is_err()
                );
                assert!(!flag_file.exists());
            } else if late_shell_user {
                assert!(blockers.is_idle());
                assert!(
                    restart_with(&script, &socket, true, &mountinfo, &proc_root)
                        .await
                        .is_err(),
                    "late cwd user detected after quiesce must abort restart"
                );
                assert!(quiesced_flag.exists());
                assert!(
                    unquiesced_flag.exists(),
                    "aborted restart must lift the FUSE quiesce fence immediately"
                );
                assert!(!flag_file.exists());
            } else {
                assert!(
                    blockers.is_idle(),
                    "idle mounted daemon with quiesce capability must report idle, got {blockers:?}"
                );
                assert!(
                    restart_with(&script, &socket, true, &mountinfo, &proc_root)
                        .await
                        .unwrap()
                );
                assert!(
                    quiesced_flag.exists(),
                    "restart_if_idle_with must fence FUSE opens via quiesce-for-restart before restarting"
                );
                assert!(!unquiesced_flag.exists());
                assert!(flag_file.exists());
            }
            server.abort();
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum FenceFault {
        LostExchange,
        BusyRenewal,
        Expired,
    }

    async fn assert_restart_refused(fault: FenceFault) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let temp = tempfile::tempdir().unwrap();
        let socket = temp.path().join("control.sock");
        let script = temp.path().join("fake-systemctl");
        let log = temp.path().join("calls");
        let mountinfo = temp.path().join("mountinfo");
        let mount = temp.path().join("idle");
        std::fs::write(
            &mountinfo,
            format!(
                "1 0 0:1 / {} rw - fuse.cirrove cirrove rw\n",
                mount.display()
            ),
        )
        .unwrap();
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let released = temp.path().join("released");
        let marker = released.clone();
        let server = tokio::spawn(async move {
            let mut inspected = false;
            let mut fenced = false;
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let reply = match line.trim() {
                    "capabilities" | "quiesce-for-restart"
                        if inspected && fault == FenceFault::LostExchange =>
                    {
                        continue;
                    }
                    "capabilities" => serde_json::json!({"capabilities":{"quiesce-for-restart":1}}),
                    "quiesce-for-restart" => {
                        let busy = fenced && fault == FenceFault::BusyRenewal;
                        fenced = true;
                        serde_json::json!({"quiesced":!busy,"mounts":[mount],"lease_ms":if fault == FenceFault::Expired {0} else {30_000}})
                    }
                    "unquiesce-for-restart" => {
                        std::fs::write(&marker, b"").unwrap();
                        serde_json::json!({"quiesced":false})
                    }
                    _ => {
                        inspected = true;
                        serde_json::json!({
                            "protocol_version":crate::STATUS_PROTOCOL_VERSION, "version":"fixture", "milestone":"fixture",
                            "indexed_feeds":0, "indexed_items":0, "active_mounts":1, "restart_required":false,
                            "accounts":[crate::manager::AccountStatus { enabled:true, mounted:true,
                                mount_path:mount.clone(),activity:Some(Default::default()), ..Default::default() }]
                        })
                    }
                };
                reader
                    .get_mut()
                    .write_all(&serde_json::to_vec(&reply).unwrap())
                    .await
                    .unwrap();
            }
        });
        let result = restart_with(&script, &socket, true, &mountinfo, temp.path()).await;
        server.abort();
        let calls = std::fs::read_to_string(log).unwrap();
        assert!(
            !calls.contains("--user restart cirroved.service"),
            "automatic restart bypassed the quiescence fence"
        );
        assert!(result.is_err());
        assert!(released.exists(), "failed fence must be released");
    }

    #[tokio::test]
    async fn restart_fence_lost_exchange_after_mounted_inspection() {
        assert_restart_refused(FenceFault::LostExchange).await;
    }

    #[tokio::test]
    async fn restart_fence_busy_after_proc_scan() {
        assert_restart_refused(FenceFault::BusyRenewal).await;
    }

    #[tokio::test]
    async fn restart_fence_expired_during_inspection() {
        assert_restart_refused(FenceFault::Expired).await;
    }
}
