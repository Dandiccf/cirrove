//! Opt-in release checks for the graphical session, independent of drive state.

use cirrove_service::package_update::{self, Update};
use gtk::glib;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::{Instant, MissedTickBehavior};

const PREFERENCE: &str = "daily-update-check";
const HISTORY: &str = "daily-update-history.json";
const DAY: Duration = Duration::from_secs(86_400);
const RETRY: Duration = Duration::from_secs(3_600);

pub(crate) fn enabled(state: &Path) -> bool {
    fs::symlink_metadata(state.join(PREFERENCE)).is_ok_and(|entry| entry.is_file())
}

pub(crate) fn set_enabled(state: &Path, enabled: bool) -> anyhow::Result<()> {
    cirrove_service::private_dir(state)?;
    let path = state.join(PREFERENCE);
    if enabled {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map(|_| ())
            .or_else(|error| match error.kind() {
                ErrorKind::AlreadyExists if self::enabled(state) => Ok(()),
                _ => Err(error),
            })?;
    } else {
        match fs::remove_file(path) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
struct History {
    checked_at: Option<u64>,
    announced: Option<String>,
}

impl History {
    fn due(&self, now: u64) -> bool {
        self.checked_at
            .and_then(|checked| now.checked_sub(checked))
            .is_none_or(|elapsed| elapsed >= DAY.as_secs())
    }
}

pub(crate) async fn watch(state: PathBuf, connection: zbus::Connection) {
    let path = state.join(HISTORY);
    let mut history: History = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut retry_at = Instant::now();
    let mut poll = tokio::time::interval(Duration::from_secs(60));
    poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        poll.tick().await;
        if !enabled(&state) || Instant::now() < retry_at {
            continue;
        }
        let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            continue;
        };
        let now = elapsed.as_secs();
        if !history.due(now) {
            continue;
        }
        retry_at = Instant::now() + RETRY;
        let Ok(update) = package_update::available(env!("CARGO_PKG_VERSION")).await else {
            continue;
        };
        if !enabled(&state) {
            continue;
        }
        if let Some(update) = update {
            let tag = update.tag();
            if history.announced.as_ref() != Some(&tag) {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(10), announce(&connection, &update))
                        .await,
                    Ok(Ok(()))
                ) {
                    continue;
                }
                history.announced = Some(tag);
            }
        }
        history.checked_at = Some(now);
        if let Err(error) = save_history(&path, &history) {
            eprintln!("cirrove-tray: could not save the update check history: {error}");
        }
    }
}

fn save_history(path: &Path, history: &History) -> anyhow::Result<()> {
    glib::file_set_contents_full(
        path,
        &serde_json::to_vec(history)?,
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )?;
    Ok(())
}

async fn announce(connection: &zbus::Connection, update: &Update) -> zbus::Result<()> {
    let notifications = zbus::Proxy::new(
        connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    let desktop = "io.github.Dandiccf.Cirrove";
    let hints = HashMap::from([("desktop-entry", zbus::zvariant::Value::from(desktop))]);
    let _: u32 = notifications
        .call(
            "Notify",
            &(
                "Cirrove",
                0u32,
                desktop,
                format!("Cirrove {}", update.tag()),
                update.release_url(),
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_successful_check_is_remembered_across_sessions() -> anyhow::Result<()> {
        let state = tempfile::tempdir()?;
        let path = state.path().join(HISTORY);
        let history = History {
            checked_at: Some(100),
            announced: Some("v1.2.3".into()),
        };
        save_history(&path, &history)?;
        let restored: History = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(restored.announced.as_deref(), Some("v1.2.3"));
        assert!(!restored.due(100 + DAY.as_secs() - 1));
        assert!(restored.due(100 + DAY.as_secs()));
        assert!(restored.due(99));
        assert!(History::default().due(100));
        Ok(())
    }
}
