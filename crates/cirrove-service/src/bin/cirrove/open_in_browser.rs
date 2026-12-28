//! `cirrove open-in-browser`: name an item by its path in a mounted drive.
use anyhow::{Context, Result, bail};
use cirrove_service::{
    SelectedMountRequest, Status,
    browser_url::{self, ItemWebUrlRequest},
};
use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The drive holding a path, bound to the mount the daemon reports right now.
fn select(status: &Status, path: &Path) -> Result<ItemWebUrlRequest> {
    // The innermost mount wins. Never fall back to the drive around it.
    let account = status
        .accounts
        .iter()
        .filter(|account| {
            account.mounted && path.starts_with(normalize_lexical(&account.mount_path))
        })
        .max_by_key(|account| normalize_lexical(&account.mount_path).components().count())
        .context("this path is not inside a mounted Cirrove drive")?;
    if account.recovery_only {
        bail!("{}", browser_url::Refusal::RecoveryOnly);
    }
    let mount = normalize_lexical(&account.mount_path);
    let relative = path
        .strip_prefix(&mount)?
        .to_str()
        .context("this path is not valid UTF-8")?;
    Ok(ItemWebUrlRequest {
        selection: SelectedMountRequest {
            label: account.label.clone(),
            account: account.account_id.clone(),
            provider: account.provider.clone(),
            drive: account.drive_id.clone(),
            root: account.root_id.clone(),
            mount: account.mount_path.clone(),
        },
        path: relative.to_owned(),
    })
}

#[derive(Clone)]
enum Step {
    Root(OsString),
    Parent,
    Normal(OsString),
}

fn push_steps(path: &Path, front: bool, queue: &mut VecDeque<Step>) {
    let steps: Vec<Step> = path
        .components()
        .filter_map(|component| match component {
            Component::Prefix(p) => Some(Step::Root(p.as_os_str().to_owned())),
            Component::RootDir => Some(Step::Root(Component::RootDir.as_os_str().to_owned())),
            Component::CurDir => None,
            Component::ParentDir => Some(Step::Parent),
            Component::Normal(part) => Some(Step::Normal(part.to_owned())),
        })
        .collect();
    if front {
        for step in steps.into_iter().rev() {
            queue.push_front(step);
        }
    } else {
        queue.extend(steps);
    }
}

/// Follow host symlinks outside mounted Cirrove drives, then resolve components
/// inside a mount purely lexically so cold FUSE package exports are never woken.
fn resolve_outside_mounts(path: &Path, mounts: &[PathBuf]) -> Result<PathBuf> {
    let raw = std::path::absolute(path)?;
    let inside_mount = |candidate: &Path| {
        mounts
            .iter()
            .any(|mount| candidate == mount || candidate.starts_with(mount))
    };
    let mut queue = VecDeque::new();
    push_steps(&raw, false, &mut queue);
    let mut resolved = PathBuf::new();
    let mut followed = 0usize;
    while let Some(step) = queue.pop_front() {
        match step {
            Step::Root(root) => resolved.push(root),
            Step::Parent => {
                resolved.pop();
            }
            Step::Normal(part) => {
                resolved.push(part);
                if !inside_mount(&resolved)
                    && let Ok(meta) = std::fs::symlink_metadata(&resolved)
                    && meta.file_type().is_symlink()
                {
                    followed += 1;
                    if followed > 40 {
                        bail!("too many symbolic links while resolving path");
                    }
                    let target = std::fs::read_link(&resolved)?;
                    if target.is_absolute() {
                        resolved.clear();
                    } else {
                        resolved.pop();
                    }
                    push_steps(&target, true, &mut queue);
                }
            }
        }
    }
    Ok(resolved)
}

/// The caller has verified an `https://` address, so it cannot be an option.
fn open(url: &str) -> Result<()> {
    for (program, arguments) in [("gio", &["open"][..]), ("xdg-open", &[])] {
        let started = Command::new(program)
            .args(arguments)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if started.is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    bail!("no browser could be started, repeat with --print-only to show the address")
}

pub async fn run(socket: &Path, path: &Path, print_only: bool) -> Result<()> {
    let status = cirrove_service::status(socket).await?;
    let mounts: Vec<PathBuf> = status
        .accounts
        .iter()
        .filter(|account| account.mounted)
        .map(|account| normalize_lexical(&account.mount_path))
        .collect();
    let path = resolve_outside_mounts(path, &mounts)?;
    let request = select(&status, &path)?;
    let url = browser_url::item_web_url(socket, &request).await?;
    if print_only {
        println!("{url}");
        return Ok(());
    }
    open(url.as_str())?;
    println!("opened in the browser");
    Ok(())
}
