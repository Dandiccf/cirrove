//! `cirrove open-in-browser`: name an item by its path in a mounted drive.
use anyhow::{Context, Result, bail};
use cirrove_service::{
    SelectedMountRequest, Status,
    browser_url::{self, ItemWebUrlRequest},
};
use std::{
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

/// The drive holding a path, bound to the mount the daemon reports right now.
fn select(status: &Status, path: &Path) -> Result<ItemWebUrlRequest> {
    // The innermost mount wins. Never fall back to the drive around it.
    let account = status
        .accounts
        .iter()
        .filter(|account| account.mounted && path.starts_with(&account.mount_path))
        .max_by_key(|account| account.mount_path.components().count())
        .context("this path is not inside a mounted Cirrove drive")?;
    if account.recovery_only {
        bail!("{}", browser_url::Refusal::RecoveryOnly);
    }
    let relative = path
        .strip_prefix(&account.mount_path)?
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

/// Follow links that lead into a drive, but still name an item whose drive
/// cannot answer a lookup right now.
fn absolute(path: &Path) -> Result<PathBuf> {
    if let Ok(path) = std::fs::canonicalize(path) {
        return Ok(path);
    }
    let path = std::path::absolute(path)?;
    if path.components().any(|part| part == Component::ParentDir) {
        bail!("this path does not exist");
    }
    Ok(path)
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
    let path = absolute(path)?;
    let status = cirrove_service::status(socket).await?;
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
