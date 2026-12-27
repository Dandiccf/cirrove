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
    os::unix::ffi::OsStrExt,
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
        self.mount_users.is_empty() && self.active_uploads == 0 && self.active_jobs == 0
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

fn link_hits_mounts(link_path: &Path, mounts: &[PathBuf]) -> bool {
    let Ok(target) = std::fs::read_link(link_path) else {
        return false;
    };
    let cleaned = strip_deleted_path(&target);
    mounts
        .iter()
        .any(|mount| !mount.as_os_str().is_empty() && cleaned.starts_with(mount))
}

fn dir_links_hit_mounts(dir_path: &Path, mounts: &[PathBuf]) -> bool {
    let Ok(entries) = std::fs::read_dir(dir_path) else {
        return false;
    };
    for entry in entries.flatten() {
        if link_hits_mounts(&entry.path(), mounts) {
            return true;
        }
    }
    false
}

/// Scan a `/proc`-shaped directory for non-Cirrove processes referencing any path in `mounts`.
///
/// Uses `read_link` exclusively so inspecting open descriptors never triggers FUSE `getattr`
/// or network hydration on a mounted cloud drive.
pub fn inspect_proc_mount_users(
    proc_root: &Path,
    mounts: &[PathBuf],
    ignore_pids: &HashSet<u32>,
) -> Vec<String> {
    let active_mounts: Vec<PathBuf> = mounts.iter().filter(|m| m.is_absolute()).cloned().collect();
    if active_mounts.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut users = BTreeSet::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if ignore_pids.contains(&pid) {
            continue;
        }
        let pid_dir = entry.path();
        let Ok(raw_comm) = std::fs::read_to_string(pid_dir.join("comm")) else {
            continue;
        };
        let Some(comm) = sanitize_comm(&raw_comm) else {
            continue;
        };
        let uses_mount = link_hits_mounts(&pid_dir.join("cwd"), &active_mounts)
            || link_hits_mounts(&pid_dir.join("root"), &active_mounts)
            || dir_links_hit_mounts(&pid_dir.join("fd"), &active_mounts)
            || dir_links_hit_mounts(&pid_dir.join("map_files"), &active_mounts);
        if uses_mount {
            users.insert(comm);
        }
    }
    users.into_iter().collect()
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
pub fn fuse_cirrove_mounts_from_mountinfo(mountinfo: &[u8]) -> Vec<PathBuf> {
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
        let Some(sep_idx) = sep else {
            continue;
        };
        if fields.len() <= sep_idx + 2 {
            continue;
        }
        let mount_point = fields[4];
        let fstype = fields[sep_idx + 1];
        if fstype == b"fuse.cirrove" {
            let decoded = unescape_mountinfo_field(mount_point);
            if decoded.is_absolute() {
                mounts.insert(decoded);
            }
        }
    }
    mounts.into_iter().collect()
}

/// Inspect live mount users and active transfers for the daemon behind `socket`.
pub async fn inspect_live_blockers(socket: &Path) -> RestartBlockers {
    let mut mount_set = BTreeSet::new();
    if let Ok(bytes) = tokio::fs::read("/proc/self/mountinfo").await {
        for path in fuse_cirrove_mounts_from_mountinfo(&bytes) {
            mount_set.insert(path);
        }
    }
    let mut active_uploads = 0u64;
    let mut active_jobs = 0u64;
    if let Ok(status) = crate::status(socket).await {
        let mut mounted_labels = Vec::new();
        for account in &status.accounts {
            if account.mounted && account.mount_path.is_absolute() {
                mount_set.insert(account.mount_path.clone());
                mounted_labels.push(account.label.clone());
            }
            active_uploads = active_uploads.saturating_add(account.unconfirmed_changes);
            let running = account
                .jobs
                .iter()
                .filter(|job| matches!(job.state, JobState::Running | JobState::Stopping))
                .count() as u64;
            active_jobs = active_jobs.saturating_add(running);
        }
        for label in mounted_labels {
            if let Ok(recent) =
                crate::recent(socket, &crate::RecentRequest { label, limit: 50 }).await
            {
                let in_flight = recent
                    .local
                    .iter()
                    .filter(|entry| {
                        matches!(
                            entry.state.as_str(),
                            "preparing" | "pending" | "uploading" | "verifying"
                        )
                    })
                    .count() as u64;
                active_uploads = active_uploads.saturating_add(in_flight);
            }
        }
    }
    let mounts: Vec<PathBuf> = mount_set.into_iter().collect();
    let self_pid = std::process::id();
    let mount_users = tokio::task::spawn_blocking(move || {
        let ignore = HashSet::from([self_pid]);
        inspect_proc_mount_users(Path::new("/proc"), &mounts, &ignore)
    })
    .await
    .unwrap_or_default();
    RestartBlockers {
        mount_users,
        active_uploads,
        active_jobs,
    }
}

/// Reload user units, restart `cirroved.service` when active, and wait for its control socket.
///
/// Returns `Ok(true)` when `cirroved.service` was active and restarted onto the on-disk binary,
/// or `Ok(false)` when `cirroved.service` was not active.
pub async fn restart_service_with(systemctl: &Path, socket: &Path) -> Result<bool> {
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

    let restart = Command::new(systemctl)
        .args(["--user", "restart", "cirroved.service"])
        .output()
        .await
        .context("failed to restart cirroved.service")?;
    if !restart.status.success() {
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

        let users = inspect_proc_mount_users(&proc_root, &[mount], &HashSet::from([107]));
        assert_eq!(users, vec!["evince", "nvim", "soffice.bin", "zsh"]);
    }

    #[test]
    fn mountinfo_extracts_escaped_fuse_cirrove_mount_paths() {
        let sample = b"412 29 0:58 / /home/alice/Cloud/My\\040OneDrive rw,nosuid,nodev,relatime shared:245 - fuse.cirrove cirrove:123 rw,user_id=1000,group_id=1000\n\
                       413 29 0:59 / /tmp/other rw - tmpfs tmpfs rw\n";
        let mounts = fuse_cirrove_mounts_from_mountinfo(sample);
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
}
