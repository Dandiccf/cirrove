//! Per-installation desktop preferences shared by the window and tray.
use std::{fs, io::ErrorKind, os::unix::fs::OpenOptionsExt, path::Path};

const HIDDEN: &str = "hide-recent-activity";

pub(crate) fn show_activity(state: &Path) -> bool {
    // Default to visible only when the marker is definitely absent.
    fs::symlink_metadata(state.join(HIDDEN)).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

pub(crate) fn set_activity(state: &Path, visible: bool) -> anyhow::Result<()> {
    set_marker(state, HIDDEN, !visible)
}

pub(crate) fn set_marker(state: &Path, name: &str, enabled: bool) -> anyhow::Result<()> {
    cirrove_service::private_dir(state)?;
    let path = state.join(name);
    if enabled {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map(|_| ())
            .or_else(|error| match error.kind() {
                ErrorKind::AlreadyExists
                    if fs::symlink_metadata(&path).is_ok_and(|entry| entry.is_file()) =>
                {
                    Ok(())
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_can_be_hidden_independently_of_daily_checks() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        assert!(show_activity(&state));
        set_activity(&state, false)?;
        set_activity(&state, false)?;
        crate::daily_updates::set_enabled(&state, true)?;
        assert!(!show_activity(&state));
        set_activity(&state, true)?;
        assert!(show_activity(&state));
        assert!(crate::daily_updates::enabled(&state));
        Ok(())
    }
}
