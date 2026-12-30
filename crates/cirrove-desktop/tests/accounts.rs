#![allow(clippy::unwrap_used)]
use cirrove_desktop::{
    demo,
    model::{ConnectionState, Overview, ServiceFailure, SettingsFailure},
};
use cirrove_service::accounts::{Settings, set_enabled_by_id};

#[test]
fn desired_state_is_not_mount_acknowledgement_and_lost_service_is_not_ready() {
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings.as_mut().unwrap().accounts[0].enabled = false;
    let overview = Overview::from_snapshot(snapshot);
    assert_eq!(overview.accounts[0].state, ConnectionState::Unmounting);
    assert!(overview.accounts[0].mounted);
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.status = Err(ServiceFailure::Io(std::io::ErrorKind::NotFound));
    let overview = Overview::from_snapshot(snapshot);
    assert_eq!(overview.accounts.len(), 2);
    assert!(overview.accounts.iter().all(|a| !a.mounted
        && !a.controls_available
        && a.state == ConnectionState::ServiceUnavailable));
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings.as_mut().unwrap().accounts[1].enabled = true;
    assert_eq!(
        Overview::from_snapshot(snapshot).accounts[1].state,
        ConnectionState::Mounting
    );
}

#[test]
fn old_services_and_reused_names_cannot_confirm_another_account() {
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.status.as_mut().unwrap().protocol_version = 0;
    for account in &mut snapshot.status.as_mut().unwrap().accounts {
        account.account_id.clear();
    }
    let overview = Overview::from_snapshot(snapshot);
    assert_eq!(
        overview.service_error,
        Some(ServiceFailure::Incompatible {
            expected: cirrove_service::STATUS_PROTOCOL_VERSION,
            actual: 0
        })
    );
    assert!(
        overview
            .accounts
            .iter()
            .all(|a| !a.controls_available && a.state == ConnectionState::IncompatibleService)
    );
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings.as_mut().unwrap().accounts[0].id =
        "00000000-0000-4000-8000-000000000099".into();
    let overview = Overview::from_snapshot(snapshot);
    assert!(!overview.accounts[0].mounted);
    assert_eq!(
        overview.accounts[0].state,
        ConnectionState::WaitingForService
    );
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings.as_mut().unwrap().accounts[0].mount_path = "/different/location".into();
    assert!(!Overview::from_snapshot(snapshot).accounts[0].mounted);
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings.as_mut().unwrap().accounts[0].drive.id = "different-library".into();
    assert!(!Overview::from_snapshot(snapshot).accounts[0].mounted);
}

#[tokio::test]
async fn unreadable_invalid_and_recovered_settings_keep_distinct_causes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("accounts.json");
    let socket = temp.path().join("missing.sock");
    std::fs::create_dir(&path).unwrap();
    let read = || cirrove_desktop::model::snapshot(temp.path().into(), socket.clone());
    let view = Overview::from_snapshot(read().await);
    assert_eq!(
        view.settings_error,
        Some(SettingsFailure::Read(std::io::ErrorKind::IsADirectory))
    );
    assert_eq!(
        view.service_error,
        Some(ServiceFailure::Io(std::io::ErrorKind::NotFound))
    );
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(
        &path,
        br#"{"version":"PRIVATE INVALID CONTENT","accounts":[]}"#,
    )
    .unwrap();
    let view = Overview::from_snapshot(read().await);
    assert!(matches!(
        view.settings_error,
        Some(SettingsFailure::InvalidFormat { line: 1, .. })
    ));
    assert!(!format!("{view:?}").contains("PRIVATE"));
    std::fs::write(&path, br#"{"version":999,"accounts":[]}"#).unwrap();
    assert_eq!(
        Overview::from_snapshot(read().await).settings_error,
        Some(SettingsFailure::InvalidConfiguration)
    );
    std::fs::write(
        &path,
        serde_json::to_vec(&demo::snapshot().unwrap().settings.unwrap()).unwrap(),
    )
    .unwrap();
    let view = Overview::from_snapshot(read().await);
    assert!(view.settings_error.is_none() && view.settings_available);
    assert_eq!(view.accounts.len(), 2);
    assert!(
        view.accounts
            .iter()
            .all(|a| !a.controls_available && !a.mounted)
    );
}

#[tokio::test]
async fn malformed_and_stalled_status_responses_are_distinct_and_do_not_echo_bodies() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    let temp = tempfile::tempdir().unwrap();
    for (name, stalled, expected) in [
        ("malformed", false, ServiceFailure::InvalidResponse),
        ("stalled", true, ServiceFailure::TimedOut),
    ] {
        let socket = temp.path().join(name);
        let server = UnixListener::bind(&socket).unwrap();
        let task = tokio::spawn(async move {
            let (mut client, _) = server.accept().await.unwrap();
            let mut command = [0; 7];
            client.read_exact(&mut command).await.unwrap();
            if stalled {
                std::future::pending::<()>().await;
            } else {
                client
                    .write_all(br#"{"protocol_version":"PRIVATE SIGNED URL"}"#)
                    .await
                    .unwrap();
            }
        });
        let view = Overview::from_snapshot(
            cirrove_desktop::model::snapshot(temp.path().into(), socket).await,
        );
        assert_eq!(view.service_error, Some(expected));
        assert!(!format!("{view:?}").contains("PRIVATE"));
        task.abort();
        let _ = task.await;
    }
    // Version mismatch remains visible even when no accounts have been saved.
    let mut sample = demo::snapshot().unwrap();
    sample.settings.as_mut().unwrap().accounts.clear();
    sample.status.as_mut().unwrap().protocol_version = 999;
    let view = Overview::from_snapshot(sample);
    assert!(view.accounts.is_empty());
    assert_eq!(
        view.service_error,
        Some(ServiceFailure::Incompatible {
            expected: cirrove_service::STATUS_PROTOCOL_VERSION,
            actual: 999
        })
    );
}

#[test]
fn library_errors_are_visible_without_rendering_raw_provider_messages() {
    let mut snapshot = demo::snapshot().unwrap();
    let account = &mut snapshot.status.as_mut().unwrap().accounts[0];
    account.feeds[0].state = "throttled".into();
    account.feeds[0].message = Some("PRIVATE SIGNED URL".into());
    let overview = Overview::from_snapshot(snapshot);
    assert_eq!(overview.accounts[0].state, ConnectionState::Limited);
    assert!(!format!("{overview:?}").contains("PRIVATE"));
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.status.as_mut().unwrap().accounts[0].feeds[0].state = "sign_in_required".into();
    assert_eq!(
        Overview::from_snapshot(snapshot).accounts[0].state,
        ConnectionState::SignInRequired
    );
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.settings = Err(SettingsFailure::InvalidConfiguration);
    let overview = Overview::from_snapshot(snapshot);
    assert!(!overview.settings_available);
    assert!(overview.accounts.is_empty());
}

#[test]
fn uuid_mount_action_survives_label_change_and_refuses_removed_identity_or_busy_account() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("state");
    cirrove_service::private_dir(&directory).unwrap();
    let state = directory.as_path();
    let mut settings = demo::snapshot().unwrap().settings.unwrap();
    let original = settings.accounts[0].id.clone();
    let save = |settings: &Settings| {
        std::fs::write(
            state.join("accounts.json"),
            serde_json::to_vec(settings).unwrap(),
        )
        .unwrap()
    };
    settings.accounts[0].label = "renamed".into();
    settings.accounts[1].label = "work".into();
    save(&settings);
    set_enabled_by_id(state, &original, false).unwrap();
    let after = Settings::load(state).unwrap();
    assert!(!after.accounts[0].enabled);
    assert!(!after.accounts[1].enabled);
    let busy = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join(format!("operation-{original}.lock")))
        .unwrap();
    fs2::FileExt::try_lock_exclusive(&busy).unwrap();
    assert!(set_enabled_by_id(state, &original, true).is_err());
    drop(busy);
    let lock = cirrove_service::accounts::config_lock(state).unwrap();
    assert!(set_enabled_by_id(state, &original, true).is_err());
    drop(lock);
    settings.accounts.remove(0);
    save(&settings);
    assert!(set_enabled_by_id(state, &original, true).is_err());
    assert!(!Settings::load(state).unwrap().accounts[0].enabled);
}

#[tokio::test]
async fn snapshot_reads_local_socket_and_settings_without_a_cloud_provider() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    let temp = tempfile::tempdir().unwrap();
    let sample = demo::snapshot().unwrap();
    std::fs::write(
        temp.path().join("accounts.json"),
        serde_json::to_vec(&sample.settings.unwrap()).unwrap(),
    )
    .unwrap();
    let socket = temp.path().join("status.sock");
    let server = UnixListener::bind(&socket).unwrap();
    let task = tokio::spawn(async move {
        let (mut client, _) = server.accept().await.unwrap();
        let mut request = [0; 7];
        client.read_exact(&mut request).await.unwrap();
        assert_eq!(&request, b"status\n");
        client
            .write_all(&serde_json::to_vec(&sample.status.unwrap()).unwrap())
            .await
            .unwrap();
    });
    let view = Overview::from_snapshot(
        cirrove_desktop::model::snapshot(temp.path().into(), socket.clone()).await,
    );
    task.await.unwrap();
    assert_eq!(view.accounts[0].state, ConnectionState::Connected);
    let view =
        Overview::from_snapshot(cirrove_desktop::model::snapshot(temp.path().into(), socket).await);
    assert!(!view.service_reachable);
    assert_eq!(view.accounts.len(), 2);
}

/// An upgrade replaces the daemon's binary and leaves the old process running,
/// so the person keeps using the version they just replaced with nothing
/// saying so. Measured on Fedora 44: after `dnf upgrade` the pid was unchanged
/// and `/proc/<pid>/exe` read `/usr/bin/cirroved (deleted)`. The window is
/// where that has to surface, because the tray is one of the stale processes.
#[test]
fn a_daemon_running_a_replaced_binary_asks_for_a_restart_in_the_window() {
    let snapshot = demo::snapshot().unwrap();
    assert!(
        !Overview::from_snapshot(snapshot).restart_required,
        "nothing should ask for a restart when no upgrade has happened"
    );

    let mut snapshot = demo::snapshot().unwrap();
    snapshot.status.as_mut().unwrap().restart_required = true;
    assert!(
        Overview::from_snapshot(snapshot).restart_required,
        "a daemon whose binary was replaced must reach the window"
    );

    let desktop_replaced =
        Overview::from_snapshot_with_desktop_replaced(demo::snapshot().unwrap(), true);
    assert!(
        desktop_replaced.desktop_restart_required
            && !desktop_replaced.service_restart_required
            && desktop_replaced.restart_required,
        "a replaced desktop binary must also mark restart_required even after the daemon restarted"
    );
}

/// An older daemon has no such field and deserializes it as false, which is
/// the only answer it can give. Taking that as "no upgrade pending" from a
/// daemon we cannot otherwise talk to would be reading meaning into a default.
#[test]
fn an_incompatible_daemon_is_never_read_as_saying_no_restart_is_needed() {
    let mut snapshot = demo::snapshot().unwrap();
    let status = snapshot.status.as_mut().unwrap();
    status.restart_required = true;
    status.protocol_version = cirrove_service::STATUS_PROTOCOL_VERSION + 1;
    let overview = Overview::from_snapshot(snapshot);
    assert!(
        !overview.restart_required,
        "a daemon we cannot read must not drive this banner"
    );
    assert!(
        overview.service_error.is_some(),
        "and it must still be reported as incompatible, which is the louder problem"
    );
}

/// The activity list had names and states but never times, so after a restart
/// -- when the remote ring is empty by design -- it was a column of saves
/// against nothing, with no way to tell this morning's from last week's.
#[test]
fn how_long_ago_is_coarse_and_never_reads_the_future_as_the_past() {
    use cirrove_desktop::model::how_long_ago;
    let now = 1_000_000_000;
    assert_eq!(how_long_ago(now, now).as_deref(), Some("just now"));
    assert_eq!(how_long_ago(now, now - 59).as_deref(), Some("just now"));
    assert_eq!(how_long_ago(now, now - 60).as_deref(), Some("1 minute ago"));
    assert_eq!(
        how_long_ago(now, now - 25 * 60).as_deref(),
        Some("25 minutes ago")
    );
    assert_eq!(how_long_ago(now, now - 3600).as_deref(), Some("1 hour ago"));
    assert_eq!(
        how_long_ago(now, now - 5 * 3600).as_deref(),
        Some("5 hours ago")
    );
    assert_eq!(
        how_long_ago(now, now - 26 * 3600).as_deref(),
        Some("yesterday")
    );
    assert_eq!(
        how_long_ago(now, now - 3 * 86400).as_deref(),
        Some("3 days ago")
    );
    assert_eq!(
        how_long_ago(now, now - 30 * 86400).as_deref(),
        Some("more than a week ago")
    );
    // A clock that went backwards, or a record written a moment into the
    // future, must not come out as a very long time ago.
    assert_eq!(how_long_ago(now, now + 10), None);
}

/// A count says something is wrong; it does not say what. Fourteen folder
/// removals went missing on a live drive and the only trace was the number 14,
/// which nobody could act on. The window now names them.
#[test]
fn refused_changes_are_named_and_not_only_counted() {
    let snapshot = demo::snapshot().unwrap();
    let card = &Overview::from_snapshot(snapshot).accounts[0];
    assert_eq!(
        card.refused_paths,
        vec![
            "Accounts/2024/Old invoices".to_owned(),
            "Projects/Q3 drafts".to_owned()
        ],
        "the refused changes should arrive with the paths the daemon resolved"
    );
    // Saves that never reached the cloud are a separate list, because the
    // remedies differ: discarding a folder removal the cloud refused loses
    // nothing, and discarding a failed save loses what the person wrote.
    assert_eq!(
        card.failed_paths,
        vec!["Projects/Quarterly report.odt — 24,312 bytes, changed 2026-09-16".to_owned()],
        "a save that failed must arrive with its path and with what the cloud has \
         instead: a conflict where only your side is described is a choice made \
         blind"
    );
    // And the two kinds are told apart, because the answer differs: the folder
    // removal is a conflict the cloud decided about; the folder creation and
    // the save merely failed. Only those two are offered a second try.
    assert_eq!(
        card.retryable, 2,
        "a conflict and a failure must not be counted as the same thing, and a          failed save is a failure like any other"
    );

    // A daemon too old to name them leaves the lists empty, and the counts must
    // still stand on their own rather than the rows going blank.
    let mut snapshot = demo::snapshot().unwrap();
    for (_, reply) in snapshot.activity.iter_mut() {
        reply.stuck.clear();
        reply.failed.clear();
    }
    let card = &Overview::from_snapshot(snapshot).accounts[0];
    assert!(card.refused_paths.is_empty());
    assert!(card.failed_paths.is_empty());
}

fn plugin_card(access: cirrove_auth::AccessMode) -> cirrove_desktop::model::AccountCard {
    let mut snapshot = demo::snapshot().unwrap();
    let account = &mut snapshot.settings.as_mut().unwrap().accounts[0];
    account.registration = cirrove_auth::AppRegistration::Plugin {
        provider_id: "ext.test.store".into(),
        display_name: "Store & Archive".into(),
        config: Default::default(),
    };
    account.access = access;
    let status = &mut snapshot.status.as_mut().unwrap().accounts[0];
    status.provider = "ext.test.store".into();
    status.state = "sign_in_required".into();
    Overview::from_snapshot(snapshot).accounts.remove(0)
}

#[test]
fn plugin_identity_uses_the_registered_display_name() {
    let card = plugin_card(cirrove_auth::AccessMode::ReadOnly);
    assert_eq!(card.provider_id, "ext.test.store");
    assert_eq!(card.identity_title(), "Store & Archive");
}

#[test]
fn plugin_sign_in_warning_keeps_mount_controls_without_offering_sign_in() {
    let card = plugin_card(cirrove_auth::AccessMode::ReadOnly);
    assert_eq!(card.state, ConnectionState::SignInRequired);
    assert!(card.controls_available && card.mounted);
    assert_eq!(card.action_label(), "Unmount");
    assert!(!card.show_sign_in());
}

#[test]
fn plugin_access_is_displayed_without_an_oauth_mode_change() {
    use cirrove_auth::AccessMode::{ReadOnly, ReadWrite};
    for access in [ReadOnly, ReadWrite] {
        let card = plugin_card(access);
        assert_eq!(card.writable, access == ReadWrite);
        assert!(!card.supports_writes);
        assert_eq!(card.access_change(), None);
    }
}

#[test]
fn google_accounts_have_their_own_identity_and_offer_write_consent() {
    for provider in ["googledrive", "onedrive"] {
        let mut sample = cirrove_desktop::demo::snapshot().unwrap();
        let account = &mut sample.settings.as_mut().unwrap().accounts[0];
        account.registration = cirrove_auth::AppRegistration::Google {
            client_id: "123-example.apps.googleusercontent.com".into(),
        };
        account.identity.tenant_id.clear();
        account.access = cirrove_auth::AccessMode::ReadOnly;
        let status = &mut sample.status.as_mut().unwrap().accounts[0];
        status.tenant.clear();
        status.provider = provider.into();
        let view = cirrove_desktop::model::Overview::from_snapshot(sample);
        assert!(view.accounts[0].title.starts_with("Google Drive"));
        assert!(view.accounts[0].supports_writes);
        assert_eq!(
            view.accounts[0].state == cirrove_desktop::model::ConnectionState::WaitingForService,
            provider != "googledrive"
        );
    }
}

#[test]
fn uncertain_upload_activity_describes_inspection_instead_of_transfer_progress() {
    for state in ["verifyrequired", "verify_required", "verifying"] {
        let reply: cirrove_service::RecentReply = serde_json::from_value(serde_json::json!({
            "local":[{"sequence":1,"name":"Owned.txt","state":state,"size":100,"transferred":100}]
        }))
        .unwrap();
        let rows = cirrove_desktop::model::ActivityEntry::from_reply("Fixture", &reply);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].what, "saved here · checking cloud confirmation");
        assert!(!rows[0].warning);
    }
}

#[test]
fn recovery_exports_are_not_presented_as_offline_pinning_jobs() {
    let mut sample = cirrove_desktop::demo::snapshot().unwrap();
    sample.status.as_mut().unwrap().accounts[0].jobs[0].kind =
        cirrove_service::jobs::JobKind::ExportLocal;
    let view = cirrove_desktop::model::Overview::from_snapshot(sample);
    assert!(view.accounts[0].running.is_empty());
}

#[test]
fn icloud_write_controls_preserve_explicit_account_mode() {
    for access in [
        cirrove_auth::AccessMode::ReadOnly,
        cirrove_auth::AccessMode::ReadWrite,
    ] {
        let mut snapshot = demo::snapshot().unwrap();
        let account = &mut snapshot.settings.as_mut().unwrap().accounts[0];
        account.registration = cirrove_auth::AppRegistration::ICloud;
        account.access = access;
        snapshot.status.as_mut().unwrap().accounts[0].provider = "icloud".into();
        let view = Overview::from_snapshot(snapshot);
        let card = &view.accounts[0];
        assert!(
            card.supports_writes,
            "the explicit mode-change action is available"
        );
        assert_eq!(card.writable, access == cirrove_auth::AccessMode::ReadWrite);
    }
}

#[test]
fn dropbox_share_access_changes_require_writable_share_support_in_both_directions() {
    use cirrove_auth::AccessMode::{ReadOnly, ReadWrite};
    for supported in [false, true] {
        for (access, wanted) in [(ReadOnly, ReadWrite), (ReadWrite, ReadOnly)] {
            let mut sample = demo::snapshot().unwrap();
            let account = &mut sample.settings.as_mut().unwrap().accounts[0];
            account.registration = cirrove_auth::AppRegistration::Dropbox {
                client_id: cirrove_auth::dropbox::default_client_id().into(),
            };
            account.drive.drive_type = "dropbox_shared_folder".into();
            account.access = access;
            sample.status.as_mut().unwrap().accounts[0].provider = "dropbox".into();
            if !supported {
                sample
                    .capabilities
                    .capabilities
                    .remove(cirrove_service::DROPBOX_WRITABLE_MOUNTED_SHARES_CAPABILITY);
            }
            let view = Overview::from_snapshot(sample);
            let card = &view.accounts[0];
            assert!(view.dropbox_mounted_shares && card.controls_available);
            assert_eq!(card.writable, access == ReadWrite);
            assert_eq!(card.supports_writes, supported);
            assert_eq!(card.access_change(), supported.then_some(wanted));
        }
    }
}

#[test]
fn nextcloud_write_controls_follow_the_running_daemon_capability() {
    for supported in [false, true] {
        let mut snapshot = demo::snapshot().unwrap();
        snapshot.settings.as_mut().unwrap().accounts[0].registration =
            cirrove_auth::AppRegistration::Nextcloud {
                server: "https://nextcloud.example.invalid/".into(),
            };
        snapshot.status.as_mut().unwrap().accounts[0].provider = "nextcloud".into();
        if !supported {
            snapshot
                .capabilities
                .capabilities
                .remove(cirrove_service::NEXTCLOUD_WRITES_CAPABILITY);
        }
        let view = Overview::from_snapshot(snapshot);
        assert_eq!(view.nextcloud_writes, supported);
        assert_eq!(view.accounts[0].supports_writes, supported);
        assert!(!view.accounts[0].writable);
    }
}

#[test]
fn unavailable_linked_updates_keep_the_main_drive_visible() {
    let mut snapshot = demo::snapshot().unwrap();
    let account = &mut snapshot.status.as_mut().unwrap().accounts[0];
    account.state = "linked_updates_unavailable".into();
    let mut linked = account.feeds[0].clone();
    linked.collection = "linked".into();
    linked.state = "unavailable".into();
    linked.message = Some("PRIVATE".into());
    account.feeds.push(linked);
    let overview = Overview::from_snapshot(snapshot);
    let card = &overview.accounts[0];
    assert!(card.mounted && card.state.warning());
    assert_eq!(card.state.label(), "Linked library updates unavailable");
    assert!(!format!("{overview:?}").contains("PRIVATE"));
}

#[test]
fn replacement_activity_distinguishes_reported_restrictions_from_generic_failure() {
    use cirrove_desktop::model::ActivityEntry;
    let reply: cirrove_service::RecentReply = serde_json::from_value(serde_json::json!({
        "local":[
            {"sequence":10,"name":"preflight","state":"failed","creation_failure":"permission_before_dispatch"},
            {"sequence":9,"name":"no-add","state":"failed","creation_failure":"missing_add_right"},
            {"sequence":8,"name":"create","state":"failed","creation_failure":"permission"},
            {"sequence":7,"name":"held","state":"failed","replacement_failure":{"stage":"begin","reason":"permission","missing_edit_right":true}},
            {"sequence":6,"name":"generic","state":"failed","replacement_failure":{"stage":"range","reason":"permission"}},
            {"sequence":5,"name":"legacy","state":"failed"},
            {"sequence":4,"name":"completed","state":"uploaded","replacement_failure":{"stage":"begin","reason":"permission","missing_edit_right":true}},
            {"sequence":3,"name":"checked","state":"failed","replacement_failure":{"stage":"range","reason":"checkout"}},
            {"sequence":2,"name":"restricted","state":"failed","replacement_failure":{"stage":"commit","reason":"content_restricted"}},
            {"sequence":1,"name":"unavailable","state":"failed","replacement_failure":{"stage":"begin","reason":"retention_unavailable"}}
        ]
    })).unwrap();
    let rows = ActivityEntry::from_reply("Fixture", &reply);
    assert_eq!(
        rows.iter().map(|r| r.what.as_str()).collect::<Vec<_>>(),
        [
            "saved here · permission check failed before upload",
            "saved here · no permission to add files",
            "saved here · permission error",
            "saved here · no edit permission",
            "saved here · upload failed",
            "saved here · upload failed",
            "saved here · in the cloud",
            "saved here · blocked by checkout",
            "saved here · blocked by retention policy",
            "saved here · retention check unavailable",
        ]
    );
    for row in rows {
        assert_eq!(row.warning, row.name != "completed");
    }
}

#[test]
fn newer_local_formats_explain_how_to_preserve_data() {
    for (state, label) in [
        ("newer_metadata_schema", "Newer local index"),
        ("newer_journal_schema", "Newer upload journal"),
        ("account_start_failed", "Connection needs attention"),
    ] {
        let mut snapshot = demo::snapshot().unwrap();
        let row = &mut snapshot.status.as_mut().unwrap().accounts[0];
        row.state = state.into();
        row.mounted = false;
        row.feeds.clear();
        let view = Overview::from_snapshot(snapshot);
        let card = &view.accounts[0];
        assert!(!card.mounted && card.state.warning() && !card.state.busy());
        assert_eq!(card.state.label(), label);
        assert_eq!(
            card.state.description().contains("Keep your local data"),
            state != "account_start_failed"
        );
    }
}

#[path = "support/plugin.rs"]
mod plugin_fixture;

#[tokio::test]
async fn plugin_controls_require_a_trusted_manifest_and_daemon_support() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let mut settings = demo::snapshot().unwrap().settings.unwrap();
    for (account, writable) in settings.accounts.iter_mut().zip([true, false]) {
        account.access = cirrove_auth::AccessMode::ReadOnly;
        let provider_id = format!("ext.test.{}", account.label);
        let dir = tmp.path().join(&account.label);
        plugin_fixture::bundle(&dir, &provider_id, writable);
        cirrove_service::accounts::plugin::install(&state, &dir).unwrap();
        account.registration = cirrove_auth::AppRegistration::Plugin {
            provider_id,
            display_name: "Store & Archive".into(),
            config: Default::default(),
        };
    }
    std::fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let load = || cirrove_desktop::model::snapshot(state.clone(), state.join("control.sock"));
    for supported in [true, false] {
        let mut snapshot = load().await;
        snapshot.status = demo::snapshot().unwrap().status;
        if supported {
            snapshot.capabilities = cirrove_service::Capabilities::current();
        }
        let cards = Overview::from_snapshot(snapshot).accounts;
        assert_eq!(cards[0].supports_reauthentication, supported);
        assert_eq!(cards[0].supports_writes, supported);
        assert_eq!(cards[1].supports_reauthentication, supported);
        assert!(!cards[1].supports_writes);
    }
    assert!(Overview::from_snapshot(load().await).accounts[0].supports_reauthentication);
    std::fs::write(tmp.path().join("work/run"), "changed").unwrap();
    let cards = Overview::from_snapshot(load().await).accounts;
    assert_eq!(cards.len(), 2);
    assert!(!cards[0].supports_reauthentication && !cards[0].supports_writes);
    assert!(
        cards[1].supports_reauthentication,
        "unrelated plugin remains usable"
    );
}

#[test]
fn incompatible_protocol_disables_plugins_even_with_current_capabilities() {
    let mut snapshot = demo::snapshot().unwrap();
    snapshot.status.as_mut().unwrap().protocol_version = 0;
    snapshot.capabilities = cirrove_service::Capabilities::current();
    assert!(!Overview::from_snapshot(snapshot).external_plugins_supported);
}

#[test]
fn oauth_plugin_can_only_downgrade_even_if_it_declares_writes() {
    use cirrove_auth::AccessMode::{ReadOnly, ReadWrite};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugin");
    let id = "ext.test.oauth";
    plugin_fixture::bundle(&dir, id, true);
    let path = dir.join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["auth"] = serde_json::json!({"kind":"oauth2_pkce",
        "authorization_endpoint":"https://example.invalid/auth",
        "token_endpoint":"https://example.invalid/token", "read_scopes":["read"]});
    for writable in [true, false] {
        manifest["capabilities"]["write_create"] = writable.into();
        std::fs::write(&path, manifest.to_string()).unwrap();
        let mut snapshot = demo::snapshot().unwrap();
        snapshot.capabilities = cirrove_service::Capabilities::current();
        snapshot.plugins = vec![
            cirrove_plugin_host::TrustedPlugin::from_entry(
                cirrove_plugin_host::RegistryEntry::enroll(&dir).unwrap(),
            )
            .unwrap(),
        ];
        for (account, access) in snapshot
            .settings
            .as_mut()
            .unwrap()
            .accounts
            .iter_mut()
            .zip([ReadOnly, ReadWrite])
        {
            account.access = access;
            account.registration = cirrove_auth::AppRegistration::Plugin {
                provider_id: id.into(),
                display_name: "Store".into(),
                config: Default::default(),
            };
        }
        let cards = Overview::from_snapshot(snapshot).accounts;
        assert!(!cards[0].supports_writes);
        assert!(cards[1].supports_writes);
        assert!(cards.iter().all(|card| !card.supports_reauthentication));
    }
}
