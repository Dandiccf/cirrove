#![allow(clippy::unwrap_used)]
//! What `local-data` reports, and the one thing `--discard-removed` must never
//! touch.
//!
//! An uninstall deliberately leaves the person's data alone, which is right,
//! and until now left them with no way to find out what that cost or to get any
//! of it back: `forget` moves a removed connection's data into `removed/` and
//! nothing ever looks at it again. On a real machine that was 2.6 GB whose only
//! documented remedy was `rm -rf` on a path from the guide.
//!
//! The dangerous version of this feature is one that can be talked into
//! deleting a drive someone is still using, so that is what these assert.

use cirrove_service::accounts::{discard_set_aside, local_data};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn state_with(live: &[(&str, usize)], removed: &[(&str, usize)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    // A real state directory is 0700 and the config lock insists on it, so the
    // fixture has to be one too.
    fs::set_permissions(state, fs::Permissions::from_mode(0o700)).unwrap();
    for (id, bytes) in live {
        let account = state.join("accounts").join(id);
        fs::create_dir_all(&account).unwrap();
        fs::write(account.join("cache.bin"), vec![7u8; *bytes]).unwrap();
    }
    if !removed.is_empty() {
        cirrove_service::private_dir(&state.join("removed")).unwrap();
    }
    for (name, bytes) in removed {
        let aside = state.join("removed").join(name);
        fs::create_dir_all(&aside).unwrap();
        fs::write(aside.join("cache.bin"), vec![7u8; *bytes]).unwrap();
    }
    dir
}

#[test]
fn set_aside_data_is_reported_and_is_the_part_that_can_be_reclaimed() {
    let dir = state_with(
        &[("00000000-0000-4000-8000-000000000001", 4096)],
        &[("00000000-0000-4000-8000-000000000002-1700000000", 8192)],
    );
    let data = local_data(dir.path()).unwrap();
    assert_eq!(
        data.set_aside.len(),
        1,
        "the removed connection must be listed"
    );
    assert_eq!(data.set_aside[0].bytes, 8192);
    assert_eq!(
        data.set_aside[0].removed_at, 1_700_000_000,
        "the stamp comes off the name"
    );
    assert_eq!(
        data.reclaimable_bytes(),
        8192,
        "only the set-aside data counts as reclaimable; a live account's does not"
    );
    assert!(data.total_bytes() >= 4096 + 8192);
}

#[test]
fn discarding_removed_data_never_reaches_a_live_account() {
    let dir = state_with(
        &[("00000000-0000-4000-8000-000000000001", 4096)],
        &[("00000000-0000-4000-8000-000000000002-1700000000", 8192)],
    );
    let (count, bytes) = discard_set_aside(dir.path()).unwrap();
    assert_eq!((count, bytes), (1, 8192));
    assert!(
        !dir.path()
            .join("removed")
            .join("00000000-0000-4000-8000-000000000002-1700000000")
            .exists(),
        "the set-aside data should be gone"
    );
    assert!(
        dir.path()
            .join("accounts")
            .join("00000000-0000-4000-8000-000000000001")
            .join("cache.bin")
            .exists(),
        "a connection still in use must be untouched -- this is the whole safety property"
    );
}

#[test]
fn a_state_directory_with_nothing_set_aside_deletes_nothing_and_does_not_fail() {
    let dir = state_with(&[("00000000-0000-4000-8000-000000000001", 4096)], &[]);
    assert_eq!(discard_set_aside(dir.path()).unwrap(), (0, 0));
    assert!(
        dir.path()
            .join("accounts")
            .join("00000000-0000-4000-8000-000000000001")
            .join("cache.bin")
            .exists()
    );
}

#[test]
fn discard_refuses_symlinked_removed_directory_and_non_set_aside_entries() {
    use std::os::unix::fs::symlink;

    // Case A: removed/ symlinked to an outside victim directory.
    let outside = tempfile::tempdir().unwrap();
    let victim_sub = outside
        .path()
        .join("00000000-0000-4000-8000-000000000099-1700000000");
    fs::create_dir_all(&victim_sub).unwrap();
    fs::write(victim_sub.join("precious.bin"), b"keep").unwrap();

    let dir_a = state_with(&[("00000000-0000-4000-8000-000000000001", 128)], &[]);
    symlink(outside.path(), dir_a.path().join("removed")).unwrap();
    assert!(
        discard_set_aside(dir_a.path()).is_err(),
        "symlinked removed/ pointing outside state must be refused"
    );
    assert!(
        victim_sub.join("precious.bin").exists(),
        "outside directory contents must survive untouched"
    );

    // Case B: removed/ symlinked to accounts/ (active account data).
    let dir_b = state_with(&[("00000000-0000-4000-8000-000000000001", 256)], &[]);
    symlink(dir_b.path().join("accounts"), dir_b.path().join("removed")).unwrap();
    assert!(
        discard_set_aside(dir_b.path()).is_err(),
        "symlinked removed/ pointing to accounts/ must be refused"
    );
    assert!(
        dir_b
            .path()
            .join("accounts")
            .join("00000000-0000-4000-8000-000000000001")
            .join("cache.bin")
            .exists(),
        "active account data must survive untouched"
    );

    // Case E: unrelated directory name inside removed/ must not be deleted.
    let dir_e = state_with(
        &[("00000000-0000-4000-8000-000000000001", 128)],
        &[("unrelated-folder", 64)],
    );
    assert!(
        discard_set_aside(dir_e.path()).is_err(),
        "non-<uuid>-<timestamp> entry inside removed/ must be refused"
    );
    assert!(
        dir_e
            .path()
            .join("removed")
            .join("unrelated-folder")
            .join("cache.bin")
            .exists(),
        "unrelated folder must not be deleted"
    );
}

#[test]
fn settings_refuse_mount_paths_inside_or_enclosing_state_directory() {
    use cirrove_auth::{AccessMode, AppRegistration, Identity};
    use cirrove_core::CollectionInfo;
    use cirrove_service::accounts::{Account, Settings};

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();

    for bad_mount in [
        state.clone(),
        state.join("removed").join("drive"),
        state.join("accounts").join("drive"),
        temp.path().to_path_buf(),
    ] {
        let settings = Settings {
            version: 2,
            accounts: vec![Account {
                id: "00000000-0000-4000-8000-000000000001".into(),
                label: "work".into(),
                registration: AppRegistration::ICloud,
                identity: Identity {
                    tenant_id: String::new(),
                    subject: "sub-1".into(),
                    username: "user@example.test".into(),
                    display_name: String::new(),
                    graph_user_id: String::new(),
                },
                credential_id: "00000000-0000-4000-8000-000000000010".into(),
                access: AccessMode::ReadOnly,
                drive: CollectionInfo {
                    id: "drive".into(),
                    name: "iCloud Drive".into(),
                    drive_type: "icloud_drive".into(),
                    web_url: String::new(),
                },
                root_id: "FOLDER::com.apple.CloudDocs::root".into(),
                mount_path: bad_mount.clone(),
                enabled: false,
                poll_seconds: 60,
                cache_bytes: 64 * 1024 * 1024,
            }],
        };
        fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        assert!(
            Settings::load(&state).is_err(),
            "mount_path {} overlapping state {} must be refused",
            bad_mount.display(),
            state.display()
        );
    }
}

#[test]
fn mountinfo_guard_refuses_mounts_at_or_beneath_removed() {
    use cirrove_service::accounts::ensure_no_mounts_under_removed;
    use std::path::Path;

    let removed = Path::new("/home/alice/.local/state/cirrove/removed");
    let clean_mountinfo = "\
36 25 0:32 / /home/alice/Cloud/Cirrove-OneDrive rw,nosuid,nodev,relatime - fuse.cirrove cirrove rw\n\
37 25 0:33 / /home/alice/.local/state/cirrove/removed_other rw - ext4 /dev/sda1 rw\n\
45 25 0:50 / /tmp/empty_source_tmpfs rw,relatime - tmpfs  rw\n";
    assert!(ensure_no_mounts_under_removed(clean_mountinfo, removed).is_ok());

    for active in [
        "38 25 0:34 / /home/alice/.local/state/cirrove/removed rw - fuse.cirrove cirrove rw\n",
        "46 25 0:51 / /home/alice/.local/state/cirrove/removed rw,relatime - tmpfs  rw\n",
        "39 25 0:34 / /home/alice/.local/state/cirrove/removed/00000000-0000-4000-8000-000000000002-1700000000 rw - ext4 /dev/sda1 rw\n",
        "40 25 0:34 / /home/alice/.local/state/cirrove/removed/My\\040Drive rw - fuse.cirrove cirrove rw\n",
        "41 25 0:34 /My\u{00a0}Files /home/alice/.local/state/cirrove/removed/00000000-0000-4000-8000-000000000002-1700000000/sub rw - btrfs /dev/sda1 rw\n",
        "42 25 0:34 /My\u{3000}Files /home/alice/.local/state/cirrove/removed/00000000-0000-4000-8000-000000000002-1700000000/sub rw - btrfs /dev/sda1 rw\n",
        "43 25 0:34 /My\x0bFiles /home/alice/.local/state/cirrove/removed/00000000-0000-4000-8000-000000000002-1700000000/sub rw - btrfs /dev/sda1 rw\n",
        "unparseable mountinfo line without separator\n",
    ] {
        assert!(
            ensure_no_mounts_under_removed(active, removed).is_err(),
            "mount inside removed/ or malformed mountinfo must be refused: {active:?}"
        );
    }
}

#[test]
fn settings_refuse_dangling_symlink_pointing_into_state_directory() {
    use cirrove_auth::{AccessMode, AppRegistration, Identity};
    use cirrove_core::CollectionInfo;
    use cirrove_service::accounts::{Account, Settings};
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let alias = temp.path().join("dangling-mount");
    symlink(state.join("removed").join("future-drive"), &alias).unwrap();

    let settings = Settings {
        version: 2,
        accounts: vec![Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            label: "work".into(),
            registration: AppRegistration::ICloud,
            identity: Identity {
                tenant_id: String::new(),
                subject: "sub-1".into(),
                username: "user@example.test".into(),
                display_name: String::new(),
                graph_user_id: String::new(),
            },
            credential_id: "00000000-0000-4000-8000-000000000010".into(),
            access: AccessMode::ReadOnly,
            drive: CollectionInfo {
                id: "drive".into(),
                name: "iCloud Drive".into(),
                drive_type: "icloud_drive".into(),
                web_url: String::new(),
            },
            root_id: "FOLDER::com.apple.CloudDocs::root".into(),
            mount_path: alias,
            enabled: false,
            poll_seconds: 60,
            cache_bytes: 64 * 1024 * 1024,
        }],
    };
    fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    assert!(
        Settings::load(&state).is_err(),
        "dangling symlink mount_path targeting state/removed/ must be refused"
    );
}

#[test]
fn dangling_external_mount_symlink_on_one_account_does_not_block_loading_disabling_or_forgetting() {
    use cirrove_auth::{AccessMode, AppRegistration, Identity};
    use cirrove_core::CollectionInfo;
    use cirrove_service::accounts::{Account, Settings, forget, set_enabled};
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();

    let healthy_mount = temp.path().join("healthy-mount");
    fs::create_dir_all(&healthy_mount).unwrap();
    let usb_link = temp.path().join("usb-link");
    symlink(temp.path().join("unplugged-disk"), &usb_link).unwrap();

    let mk_account = |id: &str, label: &str, cred: &str, mount_path: std::path::PathBuf| Account {
        id: id.into(),
        label: label.into(),
        registration: AppRegistration::ICloud,
        identity: Identity {
            tenant_id: String::new(),
            subject: format!("sub-{label}"),
            username: format!("{label}@example.test"),
            display_name: String::new(),
            graph_user_id: String::new(),
        },
        credential_id: cred.into(),
        access: AccessMode::ReadOnly,
        drive: CollectionInfo {
            id: "drive".into(),
            name: "iCloud Drive".into(),
            drive_type: "icloud_drive".into(),
            web_url: String::new(),
        },
        root_id: "FOLDER::com.apple.CloudDocs::root".into(),
        mount_path,
        enabled: true,
        poll_seconds: 60,
        cache_bytes: 64 * 1024 * 1024,
    };

    let settings = Settings {
        version: 2,
        accounts: vec![
            mk_account(
                "00000000-0000-4000-8000-000000000001",
                "work",
                "00000000-0000-4000-8000-000000000011",
                healthy_mount.clone(),
            ),
            mk_account(
                "00000000-0000-4000-8000-000000000002",
                "usb",
                "00000000-0000-4000-8000-000000000012",
                usb_link.join("Cirrove"),
            ),
        ],
    };
    fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();

    let loaded = Settings::load(&state)
        .expect("a broken external disk symlink on one account must not take all accounts offline");
    assert_eq!(loaded.accounts.len(), 2);

    set_enabled(&state, "usb", false).expect("CLI/UI must be able to disable the broken account");
    forget(&state, "usb", false).expect("CLI/UI must be able to remove the broken account");

    let remaining = Settings::load(&state).unwrap();
    assert_eq!(remaining.accounts.len(), 1);
    assert_eq!(remaining.accounts[0].label, "work");
    assert!(remaining.accounts[0].enabled);
}

#[test]
fn symlink_parent_traversal_follows_intermediate_symlinks_before_dotdot() {
    use cirrove_auth::{AccessMode, AppRegistration, Identity};
    use cirrove_core::CollectionInfo;
    use cirrove_service::accounts::{
        Account, Settings, discard_set_aside, ensure_mount_outside_state,
    };
    use std::os::unix::fs::symlink;

    let mk_settings = |mount_path: std::path::PathBuf| Settings {
        version: 2,
        accounts: vec![Account {
            id: "00000000-0000-4000-8000-000000000001".into(),
            label: "work".into(),
            registration: AppRegistration::ICloud,
            identity: Identity {
                tenant_id: String::new(),
                subject: "sub-1".into(),
                username: "user@example.test".into(),
                display_name: String::new(),
                graph_user_id: String::new(),
            },
            credential_id: "00000000-0000-4000-8000-000000000010".into(),
            access: AccessMode::ReadOnly,
            drive: CollectionInfo {
                id: "drive".into(),
                name: "iCloud Drive".into(),
                drive_type: "icloud_drive".into(),
                web_url: String::new(),
            },
            root_id: "FOLDER::com.apple.CloudDocs::root".into(),
            mount_path,
            enabled: false,
            poll_seconds: 60,
            cache_bytes: 64 * 1024 * 1024,
        }],
    };

    // 1–4. Four shapes where `hop/..` inside a symlink target resolves into or
    // encloses `state` once the kernel follows `hop` before applying `..`.
    for (case, build) in [
        (
            "relative symlink/.. into live state/accounts",
            (|d: &std::path::Path, s: &std::path::Path| {
                fs::create_dir_all(s.join("removed")).unwrap();
                fs::create_dir_all(s.join("accounts")).unwrap();
                let mnt = d.join("mnt");
                fs::create_dir_all(&mnt).unwrap();
                symlink(s.join("removed"), mnt.join("hop")).unwrap();
                let link = mnt.join("l");
                symlink("hop/../accounts", &link).unwrap();
                link
            }) as fn(&std::path::Path, &std::path::Path) -> std::path::PathBuf,
        ),
        (
            "relative symlink/.. into dangling state/removed/victim",
            (|d, s| {
                let mnt = d.join("mnt");
                fs::create_dir_all(&mnt).unwrap();
                symlink(s.join("removed"), mnt.join("hop")).unwrap();
                let link = mnt.join("l");
                symlink("hop/../removed/victim", &link).unwrap();
                link
            }) as fn(&std::path::Path, &std::path::Path) -> std::path::PathBuf,
        ),
        (
            "absolute symlink/.. into state/removed/victim",
            (|d, s| {
                let mnt = d.join("mnt");
                fs::create_dir_all(&mnt).unwrap();
                let hop = mnt.join("hop");
                symlink(s.join("accounts"), &hop).unwrap();
                let link = mnt.join("l");
                symlink(format!("{}/../removed/victim", hop.display()), &link).unwrap();
                link
            }) as fn(&std::path::Path, &std::path::Path) -> std::path::PathBuf,
        ),
        (
            "relative symlink/.. enclosing state",
            (|d, s| {
                let mnt = d.join("mnt");
                fs::create_dir_all(&mnt).unwrap();
                symlink(s, mnt.join("hop")).unwrap();
                let link = mnt.join("l");
                symlink("hop/..", &link).unwrap();
                link
            }) as fn(&std::path::Path, &std::path::Path) -> std::path::PathBuf,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        cirrove_service::private_dir(&state).unwrap();
        let bad_mount = build(temp.path(), &state);
        assert!(
            ensure_mount_outside_state(&state, &bad_mount).is_err(),
            "ensure_mount_outside_state must refuse {case}"
        );
        fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(&mk_settings(bad_mount)).unwrap(),
        )
        .unwrap();
        assert!(
            Settings::load(&state).is_err(),
            "Settings::load must refuse {case}"
        );
    }

    // 5. Opposite direction: `hop` inside `state` points outside to `ext/deep`,
    // so `<state>/hop/../drive` resolves in the kernel to `<d>/ext/drive`
    // outside `state` and must not take `accounts.json` offline.
    {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        cirrove_service::private_dir(&state).unwrap();
        let deep = temp.path().join("ext").join("deep");
        fs::create_dir_all(&deep).unwrap();
        symlink(&deep, state.join("hop")).unwrap();
        let mnt = temp.path().join("mnt");
        fs::create_dir_all(&mnt).unwrap();
        let link = mnt.join("l");
        symlink(format!("{}/hop/../drive", state.display()), &link).unwrap();
        fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(&mk_settings(link)).unwrap(),
        )
        .unwrap();
        assert!(
            Settings::load(&state).is_ok(),
            "link resolving outside state after symlink/.. must not break Settings::load"
        );
    }

    // 6. State path itself spelled through a `symlink/..` alias (or direct `..`)
    // must still detect overlap with a real mount path inside the resolved state.
    {
        let temp = tempfile::tempdir().unwrap();
        let deep = temp.path().join("ext").join("deep");
        fs::create_dir_all(&deep).unwrap();
        let real_state = temp.path().join("ext").join("state");
        cirrove_service::private_dir(&real_state).unwrap();
        symlink(&deep, temp.path().join("hop")).unwrap();
        symlink("hop/..", temp.path().join("plink")).unwrap();
        let odd_state = temp.path().join("plink").join("state");
        let inside_mount = real_state.join("removed-x").join("drive");
        assert!(
            ensure_mount_outside_state(&odd_state, &inside_mount).is_err(),
            "state path traversing symlink/.. must refuse mount inside real state"
        );
        let dotdot_state = temp.path().join("hop").join("..").join("state");
        assert!(
            ensure_mount_outside_state(&dotdot_state, &inside_mount).is_err(),
            "state path containing hop/.. must refuse mount inside real state"
        );
    }

    // 7. An unrelated account with an external cyclic symlink (`ELOOP`) must not
    // prevent `discard_set_aside` from cleaning up genuine set-aside entries.
    {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        cirrove_service::private_dir(&state).unwrap();
        let mnt = temp.path().join("mnt");
        fs::create_dir_all(&mnt).unwrap();
        symlink("b", mnt.join("a")).unwrap();
        symlink("a", mnt.join("b")).unwrap();
        fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(&mk_settings(mnt.join("a").join("Cloud"))).unwrap(),
        )
        .unwrap();
        let entry = state
            .join("removed")
            .join("00000000-0000-4000-8000-000000000002-1700000000");
        cirrove_service::private_dir(&state.join("removed")).unwrap();
        cirrove_service::private_dir(&entry).unwrap();
        fs::write(entry.join("blob"), b"bye").unwrap();
        let (count, bytes) = discard_set_aside(&state)
            .expect("external cyclic symlink must not block set-aside disposal");
        assert_eq!((count, bytes), (1, 3));
        assert!(!entry.exists());
    }
}
