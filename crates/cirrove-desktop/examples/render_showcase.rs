#![allow(clippy::unwrap_used)]
//! Headless GTK4 / Libadwaita screenshot showcase renderer.
//!
//! Renders Cirrove's real `Window` and `ShareWindow` widgets at native display
//! scale against an in-process synthetic control socket and synthetic account
//! settings — never reading or modifying real user accounts, keyrings or mounts.

use adw::prelude::*;
use anyhow::{Context, Result, ensure};
use cirrove_auth::{AccessMode, AppRegistration, CredentialVault, Identity};
use cirrove_core::CollectionInfo;
use cirrove_core::sharing::{
    NativeSharingOptions, ShareAccess, ShareAudience, ShareConfirmation, ShareTargetKind,
};
use cirrove_desktop::ui::{Backend, Window, share::ShareWindow};
use cirrove_service::{
    Capabilities, RecentReply, Status,
    accounts::{Account, Settings},
    engine::{FeedHealth, PinStatus},
    jobs::{Job, JobKind, JobState},
    manager::AccountStatus,
    recent::{LocalChange, RemoteChange, StuckChange},
    sharing::{CreateShareLinkReply, ItemSharingReply},
};
use futures_util::future::BoxFuture;
use gtk::{gio, glib};
use secrecy::SecretString;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
struct MemoryVault(Mutex<HashMap<String, SecretString>>);

impl CredentialVault for MemoryVault {
    fn load<'a, 'b, 'f>(&'a self, key: &'b str) -> BoxFuture<'f, Result<Option<SecretString>>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move { Ok(self.0.lock().unwrap().get(key).cloned()) })
    }

    fn save<'a, 'b, 'f>(&'a self, key: &'b str, value: SecretString) -> BoxFuture<'f, Result<()>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move {
            self.0.lock().unwrap().insert(key.into(), value);
            Ok(())
        })
    }

    fn remove<'a, 'b, 'f>(&'a self, key: &'b str) -> BoxFuture<'f, Result<()>>
    where
        'a: 'f,
        'b: 'f,
        Self: 'f,
    {
        Box::pin(async move {
            self.0.lock().unwrap().remove(key);
            Ok(())
        })
    }
}

struct SharedState {
    status: Status,
    recent: HashMap<String, RecentReply>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_798_790_000)
}

fn write_private(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(mode)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn ensure_showcase_plugins(state: &Path, scratch: &Path) -> Result<()> {
    let bundles = [
        (
            "ext.cirrove.webdav",
            "cirrove-provider-webdav",
            include_str!("../../cirrove-webdav/manifest.json"),
        ),
        (
            "ext.cirrove.s3",
            "cirrove-provider-s3",
            include_str!("../../cirrove-s3/manifest.json"),
        ),
    ];
    for (provider_id, exe_name, manifest_json) in bundles {
        if Path::new("/usr/lib/cirrove/plugins")
            .join(provider_id)
            .exists()
        {
            continue;
        }
        let dir = scratch.join(provider_id);
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        write_private(&dir.join("manifest.json"), manifest_json.as_bytes(), 0o600)?;
        write_private(&dir.join(exe_name), b"#!/bin/sh\nexit 0\n", 0o700)?;
        cirrove_service::accounts::plugin::install(state, &dir)?;
    }
    Ok(())
}

fn build_accounts(cloud_root: &Path) -> Settings {
    let mut webdav_cfg = BTreeMap::new();
    webdav_cfg.insert(
        "endpoint".into(),
        "https://dav.observatory.example/deep-space".into(),
    );
    webdav_cfg.insert("username".into(), "dr.ada".into());
    webdav_cfg.insert("root_path".into(), "2027-anomaly-hunt".into());

    let mut s3_cfg = BTreeMap::new();
    s3_cfg.insert("endpoint".into(), "https://s3.eu-central.example".into());
    s3_cfg.insert("region".into(), "eu-central-1".into());
    s3_cfg.insert("bucket".into(), "offsite-cold-vault".into());
    s3_cfg.insert("access_key_id".into(), "AKIAEXAMPLEVAULT".into());

    Settings {
        version: 2,
        accounts: vec![
            Account {
                id: "00000000-0000-4000-8000-000000000101".into(),
                label: "northwind".into(),
                registration: AppRegistration::Microsoft {
                    client_id: cirrove_auth::microsoft::default_client_id().to_owned(),
                    authority: "common".into(),
                },
                identity: Identity {
                    tenant_id: "00000000-0000-4000-8000-000000000201".into(),
                    subject: "ada-northwind".into(),
                    username: "ada@northwind.example".into(),
                    graph_user_id: "ada-graph-1".into(),
                    display_name: "Dr. Ada Lovelace".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000301".into(),
                access: AccessMode::ReadWrite,
                drive: CollectionInfo {
                    id: "drive-northwind".into(),
                    name: "Northwind Field Lab".into(),
                    drive_type: "business".into(),
                    web_url: "https://northwind.sharepoint.com/sites/lab".into(),
                },
                root_id: "root".into(),
                mount_path: cloud_root.join("Northwind-Lab"),
                enabled: true,
                poll_seconds: 30,
                cache_bytes: 8 * 1024 * 1024 * 1024,
            },
            Account {
                id: "00000000-0000-4000-8000-000000000102".into(),
                label: "alpine".into(),
                registration: AppRegistration::Google {
                    client_id: "1234567890-synthetic.apps.googleusercontent.com".into(),
                },
                identity: Identity {
                    tenant_id: "alpine-ux.example".into(),
                    subject: "google-sub-alpine".into(),
                    username: "studio@alpine-ux.example".into(),
                    graph_user_id: "google-sub-alpine".into(),
                    display_name: "Alpine Design Studio".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000302".into(),
                access: AccessMode::ReadWrite,
                drive: CollectionInfo {
                    id: "drive-alpine".into(),
                    name: "Alpine Design Studio".into(),
                    drive_type: "shared_drive".into(),
                    web_url: "https://drive.google.com/drive/folders/drive-alpine".into(),
                },
                root_id: "drive-alpine".into(),
                mount_path: cloud_root.join("Alpine-Studio"),
                enabled: true,
                poll_seconds: 30,
                cache_bytes: 6 * 1024 * 1024 * 1024,
            },
            Account {
                id: "00000000-0000-4000-8000-000000000106".into(),
                label: "orchard".into(),
                registration: AppRegistration::ICloud,
                identity: Identity {
                    tenant_id: String::new(),
                    subject: "icloud:ada@orchard.example".into(),
                    username: "ada@orchard.example".into(),
                    graph_user_id: String::new(),
                    display_name: "iCloud Drive".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000306".into(),
                access: AccessMode::ReadWrite,
                drive: CollectionInfo {
                    id: "drive".into(),
                    name: "iCloud Drive".into(),
                    drive_type: "icloud_drive".into(),
                    web_url: "https://www.icloud.com/iclouddrive".into(),
                },
                root_id: "FOLDER::com.apple.CloudDocs::root".into(),
                mount_path: cloud_root.join("Orchard-iCloud"),
                enabled: true,
                poll_seconds: 60,
                cache_bytes: 5 * 1024 * 1024 * 1024,
            },
            Account {
                id: "00000000-0000-4000-8000-000000000103".into(),
                label: "homelab".into(),
                registration: AppRegistration::Nextcloud {
                    server: "https://attic.homelab.example/".into(),
                },
                identity: Identity {
                    tenant_id: String::new(),
                    subject: "ada".into(),
                    username: "ada@attic.homelab.example".into(),
                    graph_user_id: "ada".into(),
                    display_name: "Ada Homelab".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000303".into(),
                access: AccessMode::ReadWrite,
                drive: CollectionInfo {
                    id: "ada".into(),
                    name: "Homelab Attic".into(),
                    drive_type: "nextcloud_home".into(),
                    web_url: "https://attic.homelab.example/apps/files".into(),
                },
                root_id: "nextcloud-root".into(),
                mount_path: cloud_root.join("Homelab-Attic"),
                enabled: true,
                poll_seconds: 30,
                cache_bytes: 4 * 1024 * 1024 * 1024,
            },
            Account {
                id: "00000000-0000-4000-8000-000000000104".into(),
                label: "observatory".into(),
                registration: AppRegistration::Plugin {
                    provider_id: "ext.cirrove.webdav".into(),
                    display_name: "WebDAV · Observatory Logs".into(),
                    config: webdav_cfg,
                },
                identity: Identity {
                    tenant_id: String::new(),
                    subject: "dr.ada@https://dav.observatory.example/deep-space".into(),
                    username: "dr.ada@dav.observatory.example".into(),
                    graph_user_id: String::new(),
                    display_name: "Observatory WebDAV".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000304".into(),
                access: AccessMode::ReadWrite,
                drive: CollectionInfo {
                    id: "collection-observatory".into(),
                    name: "Observatory Logs".into(),
                    drive_type: "webdav".into(),
                    web_url: "https://dav.observatory.example/deep-space".into(),
                },
                root_id: "d:".into(),
                mount_path: cloud_root.join("Observatory-Logs"),
                enabled: true,
                poll_seconds: 60,
                cache_bytes: 6 * 1024 * 1024 * 1024,
            },
            Account {
                id: "00000000-0000-4000-8000-000000000105".into(),
                label: "coldvault".into(),
                registration: AppRegistration::Plugin {
                    provider_id: "ext.cirrove.s3".into(),
                    display_name: "S3 · Offsite Cold Vault".into(),
                    config: s3_cfg,
                },
                identity: Identity {
                    tenant_id: "eu-central-1".into(),
                    subject: "s3://offsite-cold-vault".into(),
                    username: "offsite-cold-vault · eu-central-1".into(),
                    graph_user_id: String::new(),
                    display_name: "Offsite Cold Vault".into(),
                },
                credential_id: "00000000-0000-4000-8000-000000000305".into(),
                access: AccessMode::ReadOnly,
                drive: CollectionInfo {
                    id: "offsite-cold-vault".into(),
                    name: "Offsite Cold Vault".into(),
                    drive_type: "s3".into(),
                    web_url: "https://s3.eu-central.example/offsite-cold-vault".into(),
                },
                root_id: "d:".into(),
                mount_path: cloud_root.join("Cold-Vault"),
                enabled: true,
                poll_seconds: 60,
                cache_bytes: 4 * 1024 * 1024 * 1024,
            },
        ],
    }
}

fn build_status(
    settings: &Settings,
    conflict_scene: bool,
) -> (Status, HashMap<String, RecentReply>) {
    let now = now_unix();
    let accounts = settings
        .accounts
        .iter()
        .enumerate()
        .map(|(idx, a)| {
            let is_northwind = idx == 0;
            AccountStatus {
                activity: None,
                writable_mount: Some(a.access == AccessMode::ReadWrite),
                local_recovery: a.enabled,
                recovery_only: false,
                wastebasket: None,
                account_id: a.id.clone(),
                provider: a.registration.provider_id().into(),
                drive_id: a.drive.id.clone(),
                root_id: a.root_id.clone(),
                enabled: a.enabled,
                label: a.label.clone(),
                account: a.identity.username.clone(),
                tenant: a.identity.tenant_id.clone(),
                drive: a.drive.name.clone(),
                mount_path: a.mount_path.clone(),
                mounted: true,
                state: "ready".into(),
                feeds: vec![FeedHealth {
                    collection: a.drive.id.clone(),
                    state: "ready".into(),
                    last_success: Some(now.saturating_sub(12)),
                    retry_at: None,
                    message: None,
                    notifications: Default::default(),
                }],
                directory_freshness: Default::default(),
                read_path: None,
                save_refusal: None,
                stuck_changes: 0,
                failed_uploads: u64::from(conflict_scene && is_northwind),
                unconfirmed_changes: 0,
                pin_budget: Default::default(),
                pins: if is_northwind {
                    vec![PinStatus {
                        collection: a.drive.id.clone(),
                        item: "pin-dns-runbook".into(),
                        path: Some("Runbooks/it-was-dns-again.md".into()),
                        recursive: false,
                        reserved: 4_404_019,
                        resident: 4_404_019,
                        blocks: 2,
                    }]
                } else {
                    Vec::new()
                },
                kept_generation: 1,
                jobs: if is_northwind {
                    vec![Job {
                        id: "job-svalbard".into(),
                        kind: JobKind::KeepOffline,
                        name: "Expeditions/Svalbard-Field-Kit".into(),
                        files_total: 240,
                        files_done: 184,
                        bytes_total: 859_832_320,
                        bytes_done: 641_728_512,
                        started_at: now.saturating_sub(35),
                        state: JobState::Running,
                        issue: None,
                        export: None,
                        native_import: None,
                        native_replace: None,
                        native_trash: None,
                        native_abandon: None,
                        working_export: None,
                    }]
                } else {
                    Vec::new()
                },
                indexed_feeds: 1,
                indexed_items: 14_820,
            }
        })
        .collect();

    let mut recent = HashMap::new();
    recent.insert(
        "northwind".into(),
        RecentReply {
            remote: Vec::new(),
            local: vec![LocalChange {
                operation: None,
                sequence: 9,
                name: "why-full-disk-sync-ate-my-nvme.md".into(),
                item: None,
                state: "uploaded".into(),
                size: 18_432,
                saved_at: Some(now.saturating_sub(120)),
                replacement_failure: None,
                creation_failure: None,
                transferred: 18_432,
            }],
            stuck: Vec::new(),
            failed: if conflict_scene {
                vec![StuckChange {
                    replacement_failure: None,
                    creation_failure: None,
                    operation: None,
                    sequence: None,
                    size: None,
                    what: "save".into(),
                    name: "final-architecture-v7-REAL-FINAL.md".into(),
                    path: Some("Specs/final-architecture-v7-REAL-FINAL.md".into()),
                    state: "conflict".into(),
                    instead: Some("remote ETag updated 3m ago while offline".into()),
                }]
            } else {
                Vec::new()
            },
            refusal: None,
        },
    );
    recent.insert(
        "observatory".into(),
        RecentReply {
            remote: Vec::new(),
            local: vec![LocalChange {
                operation: None,
                sequence: 4,
                name: "deep-space-telemetry-not-aliens.parquet".into(),
                item: None,
                state: "uploading".into(),
                size: 146_800_640,
                saved_at: Some(now.saturating_sub(18)),
                replacement_failure: None,
                creation_failure: None,
                transferred: 88_080_384,
            }],
            stuck: Vec::new(),
            failed: Vec::new(),
            refusal: None,
        },
    );
    recent.insert(
        "alpine".into(),
        RecentReply {
            remote: vec![RemoteChange {
                at_unix: now.saturating_sub(14 * 60),
                id: "remote-etag-note".into(),
                parent_id: None,
                name: "meeting-that-could-have-been-an-etag.pdf".into(),
                kind: "file".into(),
                size: 312_400,
                removed: false,
            }],
            local: Vec::new(),
            stuck: Vec::new(),
            failed: Vec::new(),
            refusal: None,
        },
    );
    recent.insert(
        "homelab".into(),
        RecentReply {
            remote: Vec::new(),
            local: vec![LocalChange {
                operation: None,
                sequence: 2,
                name: "budget-2027-post-mechanical-keyboard.ods".into(),
                item: None,
                state: "uploaded".into(),
                size: 49_152,
                saved_at: Some(now.saturating_sub(3800)),
                replacement_failure: None,
                creation_failure: None,
                transferred: 49_152,
            }],
            stuck: Vec::new(),
            failed: Vec::new(),
            refusal: None,
        },
    );

    let status = Status {
        protocol_version: 1,
        version: "0.9.3".into(),
        milestone: "writable-preview".into(),
        indexed_feeds: 6,
        indexed_items: 88_920,
        active_mounts: 6,
        accounts,
        restart_required: false,
        allocator_trims: 0,
        free_arena_bytes: 0,
        retained_bytes: 0,
    };
    (status, recent)
}

fn spawn_showcase_socket(
    runtime: &tokio::runtime::Runtime,
    socket_path: &Path,
    shared: Arc<Mutex<SharedState>>,
) -> tokio::task::JoinHandle<()> {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    let capabilities = serde_json::to_vec(&Capabilities::current()).unwrap();
    let listener = {
        let _enter = runtime.enter();
        UnixListener::bind(socket_path).unwrap()
    };
    runtime.spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let shared = shared.clone();
            let capabilities = capabilities.clone();
            tokio::spawn(async move {
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let mut stream = reader.into_inner();
                let trimmed = line.trim_end();
                let payload = if trimmed == "status" {
                    serde_json::to_vec(&shared.lock().unwrap().status).unwrap()
                } else if trimmed == "capabilities" {
                    capabilities
                } else if let Some(raw) = trimmed.strip_prefix("recent ") {
                    let req: cirrove_service::RecentRequest =
                        serde_json::from_str(raw).unwrap_or_default();
                    let reply = shared
                        .lock()
                        .unwrap()
                        .recent
                        .get(&req.label)
                        .cloned()
                        .unwrap_or_default();
                    serde_json::to_vec(&reply).unwrap()
                } else if trimmed.starts_with("item-sharing ") {
                    let reply = ItemSharingReply {
                        item_name: Some("who-ran-rm-rf-on-friday.pdf".into()),
                        url: Some(
                            "https://northwind.sharepoint.com/sites/lab/Shared%20Documents/Postmortems/who-ran-rm-rf-on-friday.pdf"
                                .into(),
                        ),
                        server: None,
                        native: Some(NativeSharingOptions {
                            confirmation: ShareConfirmation {
                                collection: "drive-northwind".into(),
                                item_id: "item-friday-postmortem".into(),
                                revision: Some("etag-v4".into()),
                                kind: ShareTargetKind::File,
                            },
                            audiences: vec![ShareAudience::Organization, ShareAudience::Anyone],
                            access_levels: vec![ShareAccess::View, ShareAccess::Edit],
                            supports_expiration: true,
                            expiration_required: false,
                            max_expiration_days: Some(90),
                        }),
                        restriction: None,
                        restriction_code: None,
                        code: None,
                        refusal: None,
                    };
                    serde_json::to_vec(&reply).unwrap()
                } else if trimmed.starts_with("create-share-link ") {
                    let reply = CreateShareLinkReply {
                        url: Some(
                            "https://northwind.sharepoint.com/:b:/s/lab/EsyntheticFriday2027"
                                .into(),
                        ),
                        server: None,
                        code: None,
                        refusal: None,
                    };
                    serde_json::to_vec(&reply).unwrap()
                } else {
                    b"{}".to_vec()
                };
                let _ = stream.write_all(&payload).await;
                let _ = stream.write_all(b"\n").await;
            });
        }
    })
}

fn pump_for(duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn pump_until(phase: &str, mut predicate: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !predicate() {
        ensure!(
            Instant::now() < deadline,
            "timed out waiting for GTK state: {phase}"
        );
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

fn find_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.is_mapped()
        && (button.label().as_deref() == Some(label)
            || button.tooltip_text().as_deref() == Some(label))
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_button(&current, label) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_combo_row(widget: &gtk::Widget, title: &str) -> Option<adw::ComboRow> {
    if let Some(row) = widget.downcast_ref::<adw::ComboRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_combo_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_entry_row(widget: &gtk::Widget, title_prefix: &str) -> Option<adw::EntryRow> {
    if let Some(row) = widget.downcast_ref::<adw::EntryRow>()
        && row.title().starts_with(title_prefix)
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_entry_row(&current, title_prefix) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_action_row(widget: &gtk::Widget, title: &str) -> Option<adw::ActionRow> {
    if let Some(row) = widget.downcast_ref::<adw::ActionRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_action_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn collect_expanders(widget: &gtk::Widget, out: &mut Vec<adw::ExpanderRow>) {
    if let Some(row) = widget.downcast_ref::<adw::ExpanderRow>() {
        out.push(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_expanders(&current, out);
        child = current.next_sibling();
    }
}

fn set_version_badge(widget: &gtk::Widget, version_label: &str) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.text().starts_with("Version ")
    {
        label.set_label(&format!("Version {version_label}"));
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        set_version_badge(&current, version_label);
        child = current.next_sibling();
    }
}

fn clear_entry_selections(widget: &gtk::Widget) {
    if let Some(text) = widget.downcast_ref::<gtk::Text>() {
        let len = text.text().chars().count() as i32;
        text.select_region(len, len);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        clear_entry_selections(&current);
        child = current.next_sibling();
    }
}

fn displays_text_containing(widget: &gtk::Widget, needle: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && label.text().contains(needle)
    {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if displays_text_containing(&current, needle) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}

fn capture_window(window: &adw::ApplicationWindow, path: &Path) -> Result<()> {
    clear_entry_selections(window.upcast_ref());
    gtk::prelude::GtkWindowExt::set_focus(window, gtk::Widget::NONE);
    gtk::prelude::GtkWindowExt::set_focus_visible(window, false);
    pump_for(Duration::from_millis(250));

    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snapshot = gtk::Snapshot::new();
    let (width, height) = (window.width(), window.height());
    ensure!(width > 0 && height > 0, "window has not been allocated");
    let scale = (window.scale_factor().max(1)) as f32;
    snapshot.scale(scale, scale);
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot.to_node().context("window has no render node")?;
    let renderer = window.renderer().context("window renderer unavailable")?;
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(
            0.0,
            0.0,
            (width as f32) * scale,
            (height as f32) * scale,
        )),
    );
    texture
        .save_to_png(path)
        .with_context(|| format!("could not save {}", path.display()))?;
    Ok(())
}

fn parse_args() -> Result<(PathBuf, String)> {
    let mut out_dir: Option<PathBuf> = None;
    let mut display_version = String::from("0.9.3");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out-dir" => {
                out_dir = Some(PathBuf::from(
                    args.next().context("--out-dir requires a directory path")?,
                ));
            }
            "--display-version" => {
                display_version = args
                    .next()
                    .context("--display-version requires a version string")?;
            }
            other => anyhow::bail!("unexpected argument: {other}"),
        }
    }
    let out = out_dir.context("pass --out-dir <DIR>")?;
    fs::create_dir_all(&out)?;
    Ok((out, display_version))
}

fn main() -> Result<()> {
    let (out_dir, display_version) = parse_args()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let tmp = tempfile::tempdir()?;
    let state_dir = tmp.path().join("state");
    cirrove_service::private_dir(&state_dir)?;
    let plugin_scratch = tmp.path().join("plugin-bundles");
    fs::create_dir_all(&plugin_scratch)?;
    ensure_showcase_plugins(&state_dir, &plugin_scratch)?;

    let cloud_root = glib::home_dir().join("Cloud");
    fs::create_dir_all(&cloud_root)?;
    let settings = build_accounts(&cloud_root);
    write_private(
        &state_dir.join("accounts.json"),
        &serde_json::to_vec_pretty(&settings)?,
        0o600,
    )?;
    // Verify the synthetic settings pass Cirrove's real loader and schema checks.
    let _verified = Settings::load(&state_dir)?;

    let (initial_status, initial_recent) = build_status(&settings, false);
    let shared = Arc::new(Mutex::new(SharedState {
        status: initial_status,
        recent: initial_recent,
    }));
    let socket_path = tmp.path().join("control.sock");
    let server_task = spawn_showcase_socket(&runtime, &socket_path, shared.clone());

    gtk::init()?;
    adw::init()?;
    cirrove_desktop::i18n::init();
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);

    let app = adw::Application::builder()
        .application_id("io.github.Dandiccf.Cirrove")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE)?;

    let vault = Arc::new(MemoryVault::default());
    let fallback_bundle = plugin_scratch.join("ext.cirrove.webdav");
    let ui = Window::new_with_plugin_services(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state_dir.clone(),
            socket: socket_path.clone(),
        },
        vault,
        Box::new(move |_, selected| selected(gio::File::for_path(&fallback_bundle))),
    );
    let window = ui.window.upgrade().context("main window missing")?;
    window.set_default_size(760, 800);
    window.set_size_request(760, 800);
    set_version_badge(window.upcast_ref(), &display_version);

    let root: &gtk::Widget = window.upcast_ref();
    pump_until("6 mounted drives rendered", || {
        displays_text_containing(root, "6 of 6 mounted")
            && displays_text_containing(root, "why-full-disk-sync-ate-my-nvme.md")
    })?;
    pump_for(Duration::from_millis(350));

    // Scene 1: Multi-cloud overview + live recent activity.
    capture_window(&window, &out_dir.join("raw-gtk4-drives-overview.png"))?;

    // Scene 2: Expanded drive showing conflict preservation + active Keep Offline transfer.
    {
        let (conflict_status, conflict_recent) = build_status(&settings, true);
        let mut guard = shared.lock().unwrap();
        guard.status = conflict_status;
        guard.recent = conflict_recent;
    }
    ui.refresh();
    pump_until("conflict warning rendered", || {
        displays_text_containing(root, "Changes need attention")
    })?;
    let mut expanders = Vec::new();
    collect_expanders(root, &mut expanders);
    if let Some(first_account) = expanders.first() {
        first_account.set_expanded(true);
        let mut nested = Vec::new();
        collect_expanders(first_account.upcast_ref(), &mut nested);
        for exp in nested.into_iter().skip(1) {
            exp.set_expanded(true);
        }
    }
    window.set_default_size(780, 965);
    window.set_size_request(780, 965);
    pump_for(Duration::from_millis(450));
    pump_until("recovery buttons mapped", || {
        find_button(root, "Keep both copies").is_some()
            && displays_text_containing(root, "final-architecture-v7-REAL-FINAL.md")
    })?;
    capture_window(&window, &out_dir.join("raw-gtk4-conflict-recovery.png"))?;

    // Scene 3: Declarative GTK4 External Plugin Wizard (WebDAV).
    {
        let (clean_status, clean_recent) = build_status(&settings, false);
        let mut guard = shared.lock().unwrap();
        guard.status = clean_status;
        guard.recent = clean_recent;
    }
    let mut expanders = Vec::new();
    collect_expanders(root, &mut expanders);
    for exp in expanders {
        exp.set_expanded(false);
    }
    ui.refresh();
    window.set_default_size(860, 980);
    window.set_size_request(860, 980);
    pump_for(Duration::from_millis(350));

    find_button(root, "Connect a drive")
        .context("Connect a drive button not found")?
        .emit_clicked();
    pump_until("Connect dialog opened", || {
        window.visible_dialog().is_some()
    })?;
    let dialog = window.visible_dialog().context("Connect dialog missing")?;
    dialog.set_follows_content_size(true);
    dialog.set_content_width(560);
    dialog.set_content_height(880);
    dialog.set_size_request(560, 880);
    let dlg_root: &gtk::Widget = dialog.upcast_ref();
    pump_until("plugin discovery in Connect dialog", || {
        find_action_row(dlg_root, "Install plugin folder…").is_some_and(|r| r.is_sensitive())
    })?;
    let provider_combo =
        find_combo_row(dlg_root, "Provider").context("Provider selector missing")?;
    let model = provider_combo
        .model()
        .context("Provider model missing")?
        .downcast::<gtk::StringList>()
        .unwrap();
    let webdav_idx = (0..model.n_items())
        .find(|&i| {
            model
                .string(i)
                .is_some_and(|s| s.contains("ext.cirrove.webdav"))
        })
        .context("ext.cirrove.webdav missing from Provider list")?;
    provider_combo.set_selected(webdav_idx);
    pump_for(Duration::from_millis(200));

    find_entry_row(dlg_root, "Name")
        .context("Name row missing")?
        .set_text("Telescope-Dome");
    find_entry_row(dlg_root, "HTTPS WebDAV URL")
        .context("HTTPS WebDAV URL row missing")?
        .set_text("https://dav.observatory.example/deep-space");
    find_entry_row(dlg_root, "Username")
        .context("Username row missing")?
        .set_text("dr.ada");
    find_entry_row(dlg_root, "Password or app password")
        .context("Password row missing")?
        .set_text("synthetic-observatory-token");
    find_entry_row(dlg_root, "Subfolder path")
        .context("Subfolder path row missing")?
        .set_text("2027-definitely-not-aliens");

    pump_until("Connect button sensitive", || {
        find_button(dlg_root, "Connect").is_some_and(|b| b.is_sensitive())
    })?;
    clear_entry_selections(dlg_root);
    capture_window(&window, &out_dir.join("raw-gtk4-plugin-wizard.png"))?;

    if let Some(dialog) = window.visible_dialog() {
        dialog.force_close();
    }
    window.close();
    pump_for(Duration::from_millis(150));

    // Scene 4: Manage Sharing confirmation window with created link.
    let share_target = cloud_root
        .join("Northwind-Lab")
        .join("Postmortems")
        .join("who-ran-rm-rf-on-friday.pdf");
    let share_ui = ShareWindow::open_with_launcher(
        &app,
        runtime.handle().clone(),
        socket_path,
        share_target,
        Rc::new(|_| true),
    );
    let share_win = share_ui.window.upgrade().context("ShareWindow missing")?;
    share_win.set_default_size(620, 710);
    share_win.set_size_request(620, 710);
    let share_root: &gtk::Widget = share_win.upcast_ref();
    pump_until("ShareWindow options loaded", || {
        find_button(share_root, "Create Sharing Link").is_some_and(|b| b.is_sensitive())
    })?;
    if let Some(exp) = find_entry_row(share_root, "Expiration date") {
        exp.set_text("2027-03-01");
    }
    pump_for(Duration::from_millis(150));
    find_button(share_root, "Create Sharing Link")
        .context("Create Sharing Link missing")?
        .emit_clicked();
    pump_until("Confirmed sharing link rendered", || {
        find_button(share_root, "Copy Link").is_some()
    })?;
    capture_window(&share_win, &out_dir.join("raw-gtk4-manage-sharing.png"))?;

    share_win.close();
    pump_for(Duration::from_millis(100));
    server_task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}
