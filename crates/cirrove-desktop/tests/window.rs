#![allow(clippy::unwrap_used)]
//! The window, driven against a daemon that is only a socket. Needs a display.
//!
//! Not under libtest: GTK binds to the first thread that initialises it and
//! refuses every other, and libtest runs each test on its own thread. `main`
//! below runs the scenarios in order on one thread and speaks enough of
//! libtest's dialect -- `--ignored`, filters, the summary line -- that CI's
//! invocation and a developer's `cargo test` both do what they did.
use adw::prelude::*;
use cirrove_desktop::{
    demo,
    model::{ConnectionState, ServiceFailure, SettingsFailure},
    ui::{Backend, Window},
};
use cirrove_service::Status;
use gtk::{gio, glib};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn pump_until(phase: &str, mut predicate: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !predicate() {
        assert!(
            Instant::now() < until,
            "native desktop condition timed out: {phase}"
        );
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    buttons(widget, label).into_iter().next()
}
/// Every mapped button with this label or tooltip, in tree order -- which for
/// per-account controls is account order.
fn buttons(widget: &gtk::Widget, label: &str) -> Vec<gtk::Button> {
    let mut found = Vec::new();
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.is_mapped()
        && (button.label().as_deref() == Some(label)
            || button.tooltip_text().as_deref() == Some(label))
    {
        found.push(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        found.extend(buttons(&current, label));
        child = current.next_sibling();
    }
    found
}

fn no_added_hyphens(label: &gtk::Label) -> bool {
    use gtk::pango::{AttrInt, AttrType};
    label
        .layout()
        .attributes()
        .and_then(|list| list.iterator().get(AttrType::InsertHyphens))
        .and_then(|attr| attr.downcast::<AttrInt>().ok())
        .is_some_and(|attr| attr.value() == 0)
}

fn mapped_labels(widget: &gtk::Widget) -> Vec<gtk::Label> {
    let mut labels = Vec::new();
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && !label.text().is_empty()
    {
        labels.push(label.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        labels.extend(mapped_labels(&current));
        child = current.next_sibling();
    }
    labels
}

fn provider_selector(widget: &gtk::Widget) -> Option<adw::ComboRow> {
    combo_row(widget, "Provider")
}
fn combo_row(widget: &gtk::Widget, title: &str) -> Option<adw::ComboRow> {
    if let Some(row) = widget.downcast_ref::<adw::ComboRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = combo_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}
fn entry_row(widget: &gtk::Widget, title: &str) -> Option<adw::EntryRow> {
    if let Some(row) = widget.downcast_ref::<adw::EntryRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = entry_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}
fn action_row(widget: &gtk::Widget, title: &str) -> Option<adw::ActionRow> {
    if let Some(row) = widget.downcast_ref::<adw::ActionRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = action_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}
fn displays_text(widget: &gtk::Widget, text: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && label.text().as_str() == text
    {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if displays_text(&current, text) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}
fn displays_text_containing(widget: &gtk::Widget, text: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && label.text().contains(text)
    {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if displays_text_containing(&current, text) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}
fn displays_icon(widget: &gtk::Widget, name: &str) -> bool {
    if let Some(image) = widget.downcast_ref::<gtk::Image>()
        && image.is_mapped()
        && image.icon_name().as_deref() == Some(name)
    {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if displays_icon(&current, name) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}
/// Every mapped button of ours that shows an icon and no text. GTK's own
/// window controls -- the close button it draws when there is no compositor
/// to draw one, as under Xvfb -- are not ours to name and are skipped.
/// Every mapped control that shows an icon and no words, with the icon it
/// shows, so a caller can name the ones that carry no name.
///
/// GtkButton and GtkMenuButton both, because they are not the same type and a
/// check that knew only the first quietly stopped covering a control the moment
/// one became the other.
fn icon_only_buttons(widget: &gtk::Widget) -> Vec<(gtk::Widget, String)> {
    let mut found = Vec::new();
    if widget.is::<gtk::WindowControls>() {
        return found;
    }
    let icon_and_label = if let Some(button) = widget.downcast_ref::<gtk::Button>() {
        Some((button.icon_name(), button.label()))
    } else {
        widget
            .downcast_ref::<gtk::MenuButton>()
            .map(|button| (button.icon_name(), button.label()))
    };
    if let Some((Some(icon), None)) = icon_and_label
        && widget.is_mapped()
        // libadwaita's header draws the window buttons itself under Xvfb and
        // does not put them in a GtkWindowControls; they carry GTK's
        // `titlebutton` class and a `window-*` icon, and are not ours.
        && !widget.has_css_class("titlebutton")
        && !icon.starts_with("window-")
    {
        found.push((widget.clone(), icon.to_string()));
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        found.extend(icon_only_buttons(&current));
        child = current.next_sibling();
    }
    found
}
/// Rows inside a collapsed expander are not mapped; open every account.
fn expand_all(widget: &gtk::Widget) {
    if let Some(row) = widget.downcast_ref::<adw::ExpanderRow>() {
        row.set_expanded(true);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        expand_all(&current);
        child = current.next_sibling();
    }
}

/// A daemon that is only a socket: answers `status` from a shared value and
/// records every other request, answering `discard-stuck` the way the daemon
/// would after discarding everything -- and making the next `status` agree.
struct FakeService {
    socket: PathBuf,
    response: Arc<Mutex<Status>>,
    hold_next: Arc<AtomicBool>,
    working_supported: Arc<AtomicBool>,
    retryable_fixture: Arc<AtomicBool>,
    unknown_add: Arc<AtomicBool>,
    long_versions: Arc<AtomicBool>,
    failed_first: Arc<AtomicBool>,
    native_import_enabled: Arc<AtomicBool>,
    native_imports: Arc<Mutex<Vec<cirrove_service::journal::NativeImportSelection>>>,
    native_drop_status: Arc<AtomicBool>,
    reply_gate: Arc<tokio::sync::Semaphore>,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
fn fake_service(runtime: &tokio::runtime::Runtime, dir: &Path, status: Status) -> FakeService {
    fake_service_with_capabilities(
        runtime,
        dir,
        status,
        cirrove_service::Capabilities::current(),
    )
}

fn fake_service_with_capabilities(
    runtime: &tokio::runtime::Runtime,
    dir: &Path,
    status: Status,
    capabilities: cirrove_service::Capabilities,
) -> FakeService {
    let capabilities = serde_json::to_vec(&capabilities).unwrap();
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    let socket = dir.join("control.sock");
    let server = {
        let _context = runtime.enter();
        UnixListener::bind(&socket).unwrap()
    };
    let response = Arc::new(Mutex::new(status));
    let replies = response.clone();
    let retryable_fixture = Arc::new(AtomicBool::new(false));
    let retryable = retryable_fixture.clone();
    let unknown_add = Arc::new(AtomicBool::new(false));
    let unknown = unknown_add.clone();
    let long_versions = Arc::new(AtomicBool::new(false));
    let versions = long_versions.clone();
    let failed_first = Arc::new(AtomicBool::new(false));
    let omit_first_conflict = failed_first.clone();
    let working_supported = Arc::new(AtomicBool::new(true));
    let working_support = working_supported.clone();
    let hold_next = Arc::new(AtomicBool::new(false));
    let hold = hold_next.clone();
    let reply_gate = Arc::new(tokio::sync::Semaphore::new(0));
    let gate = reply_gate.clone();
    let native_import_enabled = Arc::new(AtomicBool::new(false));
    let native_enabled = native_import_enabled.clone();
    let native_imports = Arc::new(Mutex::new(Vec::<
        cirrove_service::journal::NativeImportSelection,
    >::new()));
    let native_saved = native_imports.clone();
    let native_drop_status = Arc::new(AtomicBool::new(false));
    let native_drop = native_drop_status.clone();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let task = runtime.spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = server.accept() => {
                    let (stream, _) = accepted.unwrap();
                    let capabilities = capabilities.clone();
                    let replies = replies.clone();
                    let hold = hold.clone();
                    let gate = gate.clone();
                    let seen = seen.clone();
                    let working_support = working_support.clone();
                    let retryable = retryable.clone();
                    let unknown = unknown.clone();
                    let versions = versions.clone();
                    let omit_first_conflict = omit_first_conflict.clone();
                    let native_enabled=native_enabled.clone();let native_saved=native_saved.clone();let native_drop=native_drop.clone();
                    clients.spawn(async move {
                        let mut reader = tokio::io::BufReader::new(stream);
                        let mut line = String::new();
                        reader.read_line(&mut line).await.unwrap();
                        let mut stream = reader.into_inner();
                        let data = if line == "status\n" {
                            if hold.swap(false, Ordering::SeqCst) {
                                gate.acquire().await.unwrap().forget();
                            }
                            // A slow service must not block native GTK events.
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            if native_drop.swap(false,Ordering::SeqCst) {Vec::new()}
                            else {serde_json::to_vec(&*replies.lock().unwrap()).unwrap()}
                        } else if line == "capabilities\n" {
                            capabilities
                        } else if let Some(body) = line.strip_prefix("item-access ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let mut inquiry: serde_json::Value = serde_json::from_str(body).unwrap();
                            if inquiry["path"] == "stale.txt" {
                                inquiry["selection"]["drive"] = "other".into();
                            }
                            let instance = "10101010-1010-4010-8010-101010101010";
                            serde_json::to_vec(&serde_json::json!({
                                "inquiry":inquiry, "engine_instance":instance, "writable_mount":true,
                                "versioned_file":true, "direct_role":"write", "target":{
                                    "engine_instance":instance, "path":inquiry["path"],
                                    "scope":{"provider":"onedrive","account":inquiry["selection"]["account"],"collection":"linked"},
                                    "item":"selected","version":"v1"
                                }
                            })).unwrap()
                        } else if line.starts_with("import-native-package ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            if native_enabled.load(Ordering::SeqCst) {
                                let request:cirrove_service::ImportNativePackageRequest=serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                                let saved=native_saved.lock().unwrap().iter().find(|row|row.name==request.name).cloned().unwrap();
                                let job=cirrove_service::jobs::Job {id:"native-submitted-job".into(),kind:cirrove_service::jobs::JobKind::ImportNativePackage,
                                    name:request.name,files_total:1,bytes_total:10,native_import:Some(cirrove_service::jobs::NativeImportProgress {operation:saved.operation,remote:None}),..Default::default()};
                                replies.lock().unwrap().accounts[0].jobs.push(job.clone());
                                serde_json::to_vec(&cirrove_service::ImportNativePackageReply {job:Some(job),refusal:None}).unwrap()
                            } else {serde_json::to_vec(&cirrove_service::ImportNativePackageReply { job:None, refusal:Some("synthetic import refusal".into()) }).unwrap()}
                        } else if line.starts_with("list-native-imports ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let request:cirrove_service::ListNativeImportsRequest=serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let reply=if request.after.is_none() {cirrove_service::ListNativeImportsReply {next:Some(1),..Default::default()}}
                                else {cirrove_service::ListNativeImportsReply {operations:native_saved.lock().unwrap().clone(),next:None,refusal:None}};
                            serde_json::to_vec(&reply).unwrap()
                        } else if line.starts_with("watch-native-import ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let request:cirrove_service::WatchNativeImportRequest=serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let saved=native_saved.lock().unwrap().iter().find(|row|row.operation==request.operation).cloned().unwrap();
                            let job=cirrove_service::jobs::Job {id:"native-observer-job".into(),kind:cirrove_service::jobs::JobKind::ImportNativePackage,
                                name:saved.name,files_total:1,bytes_total:10,native_import:Some(cirrove_service::jobs::NativeImportProgress {operation:saved.operation,remote:None}),..Default::default()};
                            replies.lock().unwrap().accounts[0].jobs.push(job.clone());
                            serde_json::to_vec(&cirrove_service::ImportNativePackageReply {job:Some(job),refusal:None}).unwrap()
                        } else if line.starts_with("recent ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            // One thing from the cloud and one saved here,
                            // for the "work" account only.
                            let reply = if line.contains("\"work\"") {
                                cirrove_service::RecentReply {
                                    remote: vec![cirrove_service::recent::RemoteChange {
                                        at_unix: 1,
                                        id: "r1".into(),
                                        parent_id: None,
                                        name: "Quarterly report.docx".into(),
                                        kind: "file".into(),
                                        size: 10,
                                        removed: false,
                                    }],
                                    local: if omit_first_conflict.load(Ordering::SeqCst) {
                                        Vec::new()
                                    } else {
                                        vec![cirrove_service::recent::LocalChange {
                            operation: Some("00000000-0000-4000-8000-000000000001".parse().unwrap()),
                                            sequence: 1,
                                            name: "Notes.txt".into(),
                                            item: None,
                                            state: "conflict".into(),
                                            size: 3,
                                            // None on purpose: a journal written
                                            // before saves carried a time, which
                                            // must render without a time rather
                                            // than as 1970.
                                            saved_at: None,
                                            replacement_failure: None,
                                            creation_failure: None,
                                            transferred: 0,
                                        }]
                                    },
                                    // Named, so the window scenario exercises
                                    // the path a person actually reads rather
                                    // than only the count.
                                    stuck: vec![cirrove_service::recent::StuckChange {
                                        replacement_failure: None,
                                        creation_failure: None,
                                        operation: None,
                                        sequence: None,
                                        size: None,
                                        what: "delete folder".into(),
                                        name: "Old invoices".into(),
                                        path: Some("Accounts/Old invoices".into()),
                                        state: if retryable.load(Ordering::SeqCst) { "failed" } else { "conflict" }.into(),
                                        instead: None,
                                    }],
                                    failed: if versions.load(Ordering::SeqCst) {
                                        [3, 2, 4].into_iter().map(|sequence| cirrove_service::recent::StuckChange {
                                            replacement_failure: None,
                                            creation_failure: match sequence {
                                                3 => Some(cirrove_service::journal::CreationFailure::Permission),
                                                2 => Some(cirrove_service::journal::CreationFailure::PermissionBeforeDispatch),
                                                _ => None,
                                            },
                                            operation: Some(format!("00000000-0000-4000-8000-00000000000{sequence}").parse().unwrap()),
                                            sequence: Some(sequence),
                                            size: Some(sequence * 100),
                                            what: "save new file".into(),
                                            name: recovery_filename(),
                                            path: None,
                                            state: "failed".into(),
                                            instead: None,
                                        }).collect()
                                    } else { Vec::new() },
                                    refusal: None,
                                }
                            } else {
                                cirrove_service::RecentReply::default()
                            };
                            serde_json::to_vec(&reply).unwrap()
                        } else if line.starts_with("recovery-working ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            if !working_support.load(Ordering::SeqCst) {
                                br#"{"error":"unknown request"}"#.to_vec()
                            } else {
                                let request: cirrove_service::RecoveryWorkingRequest = serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                                let first = "00000000-0000-4000-8000-000000000001".parse().unwrap();
                                let second = "00000000-0000-4000-8000-000000000002".parse().unwrap();
                                let (files,next) = match request.after {
                                    None => (Vec::new(), Some(first)),
                                    Some(id) if id == first => (Vec::new(), Some(second)),
                                    _ => (vec![sample_working_recovery()], None),
                                };
                                serde_json::to_vec(&cirrove_service::RecoveryWorkingReply { files, next, refusal:None }).unwrap()
                            }
                        } else if line.starts_with("export-working ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let request: cirrove_service::ExportWorkingRequest = serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            if request.generation != 9 {
                                serde_json::to_vec(&cirrove_service::ExportSaveReply { job:None, refusal:Some("working version changed".into()) }).unwrap()
                            } else {
                                let job = cirrove_service::jobs::Job { id:"working-recovery-job".into(), kind:cirrove_service::jobs::JobKind::ExportLocal,
                                    name:request.destination.to_string_lossy().into_owned(), bytes_total:3, ..Default::default() };
                                replies.lock().unwrap().accounts[0].jobs.push(job.clone());
                                serde_json::to_vec(&cirrove_service::ExportSaveReply { job:Some(job), refusal:None }).unwrap()
                            }
                        } else if line.starts_with("export-save ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let request: cirrove_service::ExportSaveRequest = serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let job = cirrove_service::jobs::Job {
                                id: "recovery-job".into(), kind: cirrove_service::jobs::JobKind::ExportLocal,
                                name: request.destination.to_string_lossy().into_owned(), bytes_total: 3,
                                ..Default::default()
                            };
                            replies.lock().unwrap().accounts[0].jobs.push(job.clone());
                            serde_json::to_vec(&cirrove_service::ExportSaveReply { job: Some(job), refusal: None }).unwrap()
                        } else if line.starts_with("unpin-recorded ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let body: cirrove_service::RecordedPinRequest =
                                serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let mut status = replies.lock().unwrap();
                            let mut accepted = false;
                            for account in &mut status.accounts {
                                if account.account_id == body.account && account.label == body.label {
                                    let before = account.pins.len();
                                    account.pins.retain(|p| {
                                        p.collection != body.collection || p.item != body.item
                                    });
                                    accepted = account.pins.len() < before;
                                }
                            }
                            serde_json::to_vec(&cirrove_service::PinReply {
                                accepted,
                                item: body.item,
                                complete: true,
                                ..Default::default()
                            }).unwrap()
                        } else if line.starts_with("pin-selected ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let body: cirrove_service::SelectedPinRequest =
                                serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let mut status = replies.lock().unwrap();
                            let mut accepted = false;
                            for account in &mut status.accounts {
                                if account.label != body.label || account.account_id != body.account ||
                                    account.drive_id != body.drive || account.root_id != body.root ||
                                    account.mount_path != body.mount || account.provider != body.provider {
                                    continue;
                                }
                                let path = body.path.clone();
                                account.pins.push(cirrove_service::engine::PinStatus {
                                    collection: account.drive_id.clone(),
                                    item: format!("id-of-{path}"),
                                    path: Some(path.clone()),
                                    recursive: body.recursive,
                                    reserved: 4096,
                                    resident: 4096,
                                    blocks: 1,
                                });
                                // A real daemon answers before it has
                                // fetched anything and reports the fetch as
                                // a job. The window must draw that.
                                account.jobs.push(cirrove_service::jobs::Job {
                                    id: "job-1".into(),
                                    kind: cirrove_service::jobs::JobKind::KeepOffline,
                                    name: path,
                                    files_total: 4,
                                    files_done: 1,
                                    bytes_total: 4096,
                                    bytes_done: 1024,
                                    started_at: 0,
                                    state: cirrove_service::jobs::JobState::Running,
                                    issue: None,
                                    export: None,
                                    native_import: None, native_replace: None, native_trash: None, native_abandon: None, working_export: None,
                                });
                                accepted = true;
                            }
                            serde_json::to_vec(&cirrove_service::PinReply {
                                accepted,
                                item: format!("id-of-{}",body.path),
                                reserved: 4096,
                                files: 0,
                                complete: true,
                                job: accepted.then(|| "job-1".to_owned()),
                                refusal: None,
                            })
                            .unwrap()
                        } else if line.starts_with("keep-both-check-selected ") || line.starts_with("keep-both-confirm ") ||
                            line.starts_with("keep-both-selected ") ||
                            line.starts_with("retry-stuck-selected ") ||
                            line.starts_with("discard-stuck-selected ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let (verb, raw) = line.split_once(' ').unwrap();
                            let mut selected: serde_json::Value = serde_json::from_str(raw).unwrap();
                            if verb=="keep-both-confirm" {
                                assert_eq!(selected["revision"],serde_json::json!(vec![42;32]));
                                selected=selected["selection"].take();
                            }
                            let mut status = replies.lock().unwrap();
                            let work = &mut status.accounts[0];
                            let expected = serde_json::json!({
                                "label": work.label, "account": work.account_id,
                                "provider": work.provider, "drive": work.drive_id,
                                "root": work.root_id, "mount": work.mount_path,
                            });
                            let reply = if selected != expected || work.recovery_only || !work.mounted {
                                serde_json::json!({"refusal": "synthetic mount changed"})
                            } else if verb == "keep-both-check-selected" {
                                let missing = u64::from(unknown.swap(false, Ordering::SeqCst));
                                let mismatch = if std::env::var_os("CIRROVE_TEST_LOCATION_MISMATCH").is_some() { missing } else { 0 };
                                serde_json::json!({"revision":vec![42;32],"considered":work.failed_uploads, "passed":work.failed_uploads.saturating_sub(missing), "location_mismatch":mismatch, "add_unknown":missing-mismatch, "add_denied":0, "owner_fallback":0})
                            } else if verb == "keep-both-confirm" && unknown.swap(false, Ordering::SeqCst) {
                                serde_json::json!({"considered": 1, "kept": 0, "add_unknown": 1})
                            } else if verb == "keep-both-confirm" {
                                let kept = std::mem::take(&mut work.failed_uploads);
                                serde_json::json!({"considered": kept, "kept": kept})
                            } else if verb == "keep-both-selected" {
                                if work.provider == "icloud" && work.failed_uploads > 1 {
                                    let considered = work.failed_uploads;
                                    let kept = considered - 1;
                                    work.failed_uploads = 1;
                                    serde_json::json!({"considered": considered, "kept": kept})
                                } else {
                                    let kept = std::mem::take(&mut work.failed_uploads);
                                    serde_json::json!({"considered": kept, "kept": kept})
                                }
                            } else if verb == "retry-stuck-selected" {
                                retryable.store(false, Ordering::SeqCst);
                                work.stuck_changes = work.stuck_changes.saturating_sub(1);
                                serde_json::json!({"queued": 1, "conflicts": work.stuck_changes})
                            } else {
                                let discarded = std::mem::take(&mut work.stuck_changes);
                                serde_json::json!({"discarded": discarded, "remaining": 0})
                            };
                            serde_json::to_vec(&reply).unwrap()
                        } else if line.starts_with("stop-job ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let body: cirrove_service::StopJobRequest =
                                serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let mut status = replies.lock().unwrap();
                            let mut stopped = false;
                            for account in &mut status.accounts {
                                let before = account.jobs.len();
                                account.jobs.retain(|job| job.id != body.id);
                                // The daemon releases the pin the fetch was
                                // filling; the fake does the same, or the window
                                // would be tested against a kinder service than
                                // the one it talks to.
                                if account.jobs.len() < before {
                                    account.pins.clear();
                                    stopped = true;
                                }
                            }
                            serde_json::to_vec(&cirrove_service::StopJobReply {
                                stopped,
                                already_ended: false,
                                refusal: None,
                            })
                            .unwrap()
                        } else {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let mut status = replies.lock().unwrap();
                            let mut discarded = 0;
                            for account in &mut status.accounts {
                                discarded += account.stuck_changes;
                                account.stuck_changes = 0;
                            }
                            serde_json::to_vec(&cirrove_service::DiscardReply {
                                discarded,
                                remaining: 0,
                                refusal: None,
                            })
                            .unwrap()
                        };
                        let _ = stream.write_all(&data).await;
                    });
                },
                _ = clients.join_next(), if !clients.is_empty() => {},
            }
        }
    });
    FakeService {
        socket,
        response,
        hold_next,
        working_supported,
        retryable_fixture,
        unknown_add,
        long_versions,
        failed_first,
        native_import_enabled,
        native_imports,
        native_drop_status,
        reply_gate,
        requests,
        task,
    }
}
fn write_settings(state: &Path, settings: &cirrove_service::accounts::Settings) {
    std::fs::write(
        state.join("accounts.json"),
        serde_json::to_vec(settings).unwrap(),
    )
    .unwrap();
}
/// One application per scenario, each under its own id: GApplication refuses
/// to register the same id twice in one process, and the scenarios share one.
///
/// The id is checked here rather than left to GLib. An invalid one -- a space
/// in the scenario name was enough -- does not fail: GApplication logs a
/// critical nobody reads, keeps the id NULL, and registers anonymously at
/// /org/gtk/Application/anonymous. The first scenario to do that works and the
/// second dies with "an object is already exported", which is a message about
/// the wrong thing entirely, in a scenario that has nothing to do with the one
/// that broke it. That cost a red CI run on 2026-09-15, and it only showed
/// there: the scenario with the invalid id declines to assert under Wayland
/// and so never got as far as registering on the development machine.
fn application(scenario: &str) -> adw::Application {
    let id = format!("io.github.Dandiccf.Cirrove.Test.{scenario}");
    assert!(
        gio::Application::id_is_valid(&id),
        "{id:?} is not a valid application id; GLib would register this anonymously \
         and take the next scenario down with it"
    );
    let app = adw::Application::builder()
        .application_id(&id)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    app
}

fn native_window_keeps_focus_and_waits_for_service_mount_acknowledgement() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let settings = sample.settings.unwrap();
    let first = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    let response = service.response.clone();
    let hold_next = service.hold_next.clone();
    let reply_gate = service.reply_gate.clone();
    let socket = service.socket.clone();
    let app = application("Focus");
    let pulse = Rc::new(Cell::new(0));
    let count = pulse.clone();
    let timer = glib::timeout_add_local(Duration::from_millis(10), move || {
        count.set(count.get() + 1);
        glib::ControlFlow::Continue
    });
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: socket.clone(),
        },
    );
    pump_until("initial snapshot", || {
        ui.current()
            .is_some_and(|view| view.accounts[0].state == ConnectionState::Connected)
    });
    // Window creation/rendering may outlast a fixed server delay on software
    // rendering. Hold a later response explicitly so GTK must make progress
    // while service I/O is still outstanding, independent of startup speed.
    hold_next.store(true, Ordering::SeqCst);
    ui.refresh();
    pump_until("service accepted held refresh", || {
        !hold_next.load(Ordering::SeqCst)
    });
    let before = pulse.get();
    pump_until("GTK events while service reply is held", || {
        pulse.get() >= before + 5
    });
    assert!(
        ui.current().unwrap().service_reachable,
        "held status request timed out before GTK could run"
    );
    reply_gate.add_permits(1);
    let window = ui.window.upgrade().unwrap();
    assert!(displays_text(window.upcast_ref(), "1 of 2 mounted"));
    let refresh = button(window.upcast_ref(), "Refresh connection status").unwrap();
    assert!(refresh.grab_focus());
    let before = pulse.get();
    ui.refresh();
    pump_until("refresh keeps keyboard focus", || {
        pulse.get() >= before + 25
    });
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(refresh.upcast())
    );
    let notes = action_row(window.upcast_ref(), "Notes.txt").expect("Notes.txt activity row");
    assert!(notes.grab_focus());
    let before = pulse.get();
    ui.refresh();
    pump_until("refresh keeps activity row focus", || {
        pulse.get() >= before + 25
    });
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(notes.upcast()),
        "periodic refresh must not reset focus on activity rows"
    );
    let unmount = button(window.upcast_ref(), "Unmount").unwrap();
    assert!(unmount.grab_focus());
    unmount.emit_clicked();
    pump_until("saved preference awaiting service", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].state == ConnectionState::Unmounting)
    });
    assert!(
        !cirrove_service::accounts::Settings::load(&state)
            .unwrap()
            .accounts[0]
            .enabled
    );
    assert!(
        ui.current().unwrap().accounts[0].mounted,
        "saved preference falsely acknowledged unmount"
    );
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(unmount.clone().upcast())
    );
    {
        let mut status = response.lock().unwrap();
        let account = status
            .accounts
            .iter_mut()
            .find(|a| a.account_id == first)
            .unwrap();
        account.enabled = false;
        account.mounted = false;
        account.state = "disabled".into();
        account.feeds.clear();
    }
    ui.refresh();
    pump_until("service unmount acknowledgement", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].state == ConnectionState::Unmounted)
    });
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(unmount.clone().upcast())
    );
    assert_eq!(unmount.label().as_deref(), Some("Mount"));
    assert!(displays_text(window.upcast_ref(), "0 of 2 mounted"));
    // Moving focus while an operation is pending must not be undone on refresh.
    unmount.emit_clicked();
    let update = button(window.upcast_ref(), "Check for updates").expect("update button");
    assert!(update.grab_focus());
    pump_until("new mount preference awaiting service", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].state == ConnectionState::Mounting)
    });
    assert_eq!(gtk::prelude::RootExt::focus(&window), Some(update.upcast()));
    // Actual rendered failures must preserve their causes, and a recovered
    // snapshot must clear both warnings without restarting the window.
    let saved = std::fs::read(state.join("accounts.json")).unwrap();
    response.lock().unwrap().protocol_version = 0;
    ui.refresh();
    let incompatible = ServiceFailure::Incompatible {
        expected: cirrove_service::STATUS_PROTOCOL_VERSION,
        actual: 0,
    };
    pump_until("incompatible service banner", || {
        displays_text(window.upcast_ref(), incompatible.description())
    });
    assert!(
        !button(window.upcast_ref(), "Cancel mount")
            .unwrap()
            .is_sensitive()
    );
    std::fs::write(
        state.join("accounts.json"),
        br#"{"version":"PRIVATE CONTENT"}"#,
    )
    .unwrap();
    ui.refresh();
    pump_until("invalid settings description", || {
        ui.current()
            .and_then(|view| view.settings_error)
            .is_some_and(|error| {
                matches!(error, SettingsFailure::InvalidFormat { .. })
                    && displays_text(window.upcast_ref(), &error.description())
            })
    });
    assert!(displays_text(
        window.upcast_ref(),
        incompatible.description()
    ));
    response.lock().unwrap().protocol_version = cirrove_service::STATUS_PROTOCOL_VERSION;
    ui.refresh();
    pump_until("service recovered while settings remain invalid", || {
        ui.current()
            .is_some_and(|view| view.service_error.is_none() && view.settings_error.is_some())
            && !displays_text(window.upcast_ref(), incompatible.description())
    });
    std::fs::write(state.join("accounts.json"), saved).unwrap();
    // The settings page has its own Retry even without a service-error banner.
    button(window.upcast_ref(), "Retry").unwrap().emit_clicked();
    pump_until("recovered settings and service", || {
        ui.current().is_some_and(|view| {
            view.settings_error.is_none()
                && view.service_error.is_none()
                && view.accounts.len() == 2
        }) && !displays_text(window.upcast_ref(), incompatible.description())
    });
    assert!(!displays_text(
        window.upcast_ref(),
        incompatible.description()
    ));
    window.close();
    // The window owns no daemon lifetime: the same fake service still answers.
    assert!(runtime.block_on(cirrove_service::status(&socket)).is_ok());
    timer.remove();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

/// On X11 the window must announce the identity its desktop entry carries.
///
/// A shell pairs a window with its entry by WM_CLASS, GTK builds WM_CLASS from
/// the program name, and the program name defaults to the binary -- so the
/// window announced itself as "cirrove-desktop" against an entry named
/// io.github.Dandiccf.Cirrove.desktop, and no shell could pair them. Every name
/// in the tree agreed with every other while that was true, which is why the
/// row this serves says in as many words that naming consistency is not a
/// runtime check.
///
/// It was found by hand in a Plasma X11 session on 2026-09-14. CI has Xvfb,
/// which is an X server, so the same question can be asked on every push
/// without a desktop: read the property off the running window with xprop, the
/// way a shell would.
///
/// Asserted only where there is a real X server and no Wayland display. Under
/// Wayland the identity is the app_id, which comes from the application id and
/// was never wrong; checking WM_CLASS through Xwayland would test Xwayland.
fn the_x11_window_class_is_the_application_id_a_shell_looks_for() {
    const APP_ID: &str = "io.github.Dandiccf.Cirrove";
    // Every scenario's id, checked here rather than where it is used. The one
    // scenario that declines to run is the one whose id was invalid, so nothing
    // on a Wayland machine ever built it -- and the collision it caused landed
    // on a different scenario entirely, on CI, where X11 is real.
    for scenario in [
        "Focus",
        "X11Identity",
        "FailureKinds",
        "EmptyFirstLaunch",
        "Actions",
        "KeptOffline",
        "FetchInFlight",
        "BuiltinMicrosoftConnect",
    ] {
        let id = format!("io.github.Dandiccf.Cirrove.Test.{scenario}");
        assert!(
            gio::Application::id_is_valid(&id),
            "{id:?} is not a valid application id; GLib would log a critical, keep the id \
             NULL, register anonymously, and take the next scenario down with it"
        );
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
        println!("  (not a pure X11 display; the app_id is what identifies the window there)");
        return;
    }
    if std::process::Command::new("xprop")
        .arg("-version")
        .output()
        .is_err()
    {
        println!("  (xprop is not installed, so the property cannot be read)");
        return;
    }

    let app = application("X11Identity");
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    window.present();

    // Looked up by the window's title rather than through _NET_CLIENT_LIST,
    // which not every compositor's X server maintains -- Hyprland's does not,
    // and the first version of this found nothing on a machine where the
    // property was perfectly correct.
    let mut class = String::new();
    pump_until("the window's X11 class", || {
        let Ok(out) = std::process::Command::new("xprop")
            .args(["-name", "Cirrove", "WM_CLASS"])
            .output()
        else {
            return false;
        };
        class = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        class.contains("WM_CLASS")
    });
    assert!(
        class.contains(APP_ID),
        "the X11 window class must be the application id a shell looks for, or the \
         window cannot be matched to its desktop entry: {class}"
    );
    window.close();
}

fn keyboard_driver(window: &adw::ApplicationWindow, enabled: bool) -> impl Fn(&str) {
    // In the optional X11 trial the driver sends one key per prompt.
    // Observe GTK's normal dispatch, without assigning focus to any widget.
    let observed = Rc::new(Cell::new((0usize, "")));
    if enabled {
        pump_until("active window for Tab events", || window.is_active());
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let events = observed.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            use gtk::gdk::{Key, ModifierType};
            let name = match key {
                Key::Return | Key::KP_Enter => Some("Return"),
                Key::ISO_Left_Tab => Some("shift+Tab"),
                Key::Tab | Key::KP_Tab if state.contains(ModifierType::SHIFT_MASK) => {
                    Some("shift+Tab")
                }
                Key::Tab | Key::KP_Tab => Some("Tab"),
                _ => None,
            };
            if let Some(name) = name {
                events.set((events.get().0 + 1, name));
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
    }
    let prompt = Cell::new(0);
    move |key: &str| {
        let next = observed.get().0 + 1;
        prompt.set(prompt.get() + 1);
        eprintln!("CIRROVE_ACTIVITY_KEY {} {key}", prompt.get());
        // Dialogs and popovers may consume the key before the window
        // controller. The caller waits for dismissal and restored focus.
        if key == "Escape" || (key == "Return" && window.visible_dialog().is_some()) {
            return;
        }
        pump_until(key, || observed.get().0 >= next);
        assert_eq!(observed.get(), (next, key), "expected a single {key}");
    }
}

fn linked_library_warning_and_recovery_fit_the_account_row() {
    use cirrove_desktop::i18n::{self, gettext};
    if std::env::var_os("CIRROVE_ACTIVITY_GERMAN").is_some() {
        i18n::init();
        assert_eq!(
            gettext("Unmount"),
            "Aushängen",
            "German catalogue is required"
        );
    }
    fn warning_label(widget: &gtk::Widget) -> Option<gtk::Label> {
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.is_mapped()
            && label
                .text()
                .contains(&gettext("Linked library updates unavailable"))
        {
            return Some(label.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(label) = warning_label(&current) {
                return Some(label);
            }
            child = current.next_sibling();
        }
        None
    }
    let app = application("LinkedUpdates");
    let ui = Window::new(&app, Backend::Demo);
    let mut view = demo::linked_warning().unwrap();
    let long_names = std::env::var("CIRROVE_ACCOUNT_LONG_NAMES").as_deref() == Ok("1");
    if !long_names {
        // Account names must still be rendered literally with Pango attributes.
        view.accounts[0].title = "Reports <b>A & B</b>".into();
        view.accounts[0].username = "a&b@example.invalid".into();
    }
    let username = view.accounts[0].username.clone();
    let full_title = view.accounts[0].title.clone();
    ui.render(view);
    let window = ui.window.upgrade().unwrap();
    // The narrow trial defaults to 150% text and high contrast.
    // Ask GTK for a small window. Its minimum size and the WM still apply.
    let account_keys = std::env::var("CIRROVE_ACCOUNT_KEYS").as_deref() == Ok("1");
    let key_events = account_keys || std::env::var("CIRROVE_ACTIVITY_KEYS").as_deref() == Ok("1");
    let narrow = key_events || std::env::var_os("CIRROVE_LINKED_WARNING_NARROW").is_some();
    if narrow {
        window.set_default_size(650, 530);
    }
    window.present();
    pump_until("account warning allocated", || {
        warning_label(window.upcast_ref())
            .is_some_and(|label| label.width() > 0 && label.height() > 0)
    });
    recovery_snapshot(&window, "CIRROVE_LINKED_WARNING_SNAPSHOT");
    let label = warning_label(window.upcast_ref()).unwrap();
    assert!(label.text().contains(&gettext("Changes need attention")));
    assert!(label.text().contains(&username));
    assert!(no_added_hyphens(&label));
    assert!(
        mapped_labels(window.upcast_ref())
            .iter()
            .any(|text| text.text() == full_title)
    );
    if narrow {
        let minimum = window.measure(gtk::Orientation::Horizontal, -1).0;
        let bounds = label.compute_bounds(&window).unwrap();
        eprintln!(
            "requested 650x530, GTK minimum width {minimum}, allocated {}x{}, warning {bounds:?}",
            window.width(),
            window.height(),
        );
        let normal = std::env::var("CIRROVE_ACCOUNT_NORMAL").as_deref() == Ok("1");
        assert_eq!(adw::StyleManager::default().is_high_contrast(), !normal);
        assert!(
            (1..=650).contains(&window.width()),
            "the actual window exceeds the available 650 logical pixels"
        );
        assert!(
            bounds.x() >= 0.0
                && bounds.y() >= 0.0
                && bounds.x() + bounds.width() <= window.width() as f32 + 1.0
                && bounds.y() + bounds.height() <= window.height() as f32 + 1.0,
            "the account warning extends outside the window"
        );
    }
    let layout = label.layout();
    eprintln!(
        "high contrast {}, window {}x{}, warning {}x{}, lines {}",
        adw::StyleManager::default().is_high_contrast(),
        window.width(),
        window.height(),
        label.width(),
        label.height(),
        layout.line_count()
    );
    assert!(
        !layout.is_ellipsized(),
        "the account warning or recovery notice is truncated"
    );
    let (width, height) = layout.pixel_size();
    assert!(width <= label.width() + 1 && height <= label.height() + 1);
    let row = label.ancestor(adw::ExpanderRow::static_type()).unwrap();
    assert!(row.has_css_class("cirrove-attention"));
    if narrow {
        // Start on a real control above Recent activity. Let GTK perform
        // Tab traversal and scrolling without focusing individual rows.
        let rows = [
            "Quarterly report.docx",
            "Presentation.key",
            "Notes.txt",
            "Budget.xlsx",
            "Old draft.md",
        ]
        .map(|name| action_row(window.upcast_ref(), name).unwrap());
        assert!(
            rows[3]
                .subtitle()
                .unwrap()
                .contains(&gettext("saved here · no edit permission"))
        );
        let viewport = rows[0].ancestor(gtk::Viewport::static_type()).unwrap();
        let in_view = |entry: &adw::ActionRow| {
            let bounds = entry.compute_bounds(&viewport).unwrap();
            bounds.height() > 0.0
                && bounds.y() >= -1.0
                && bounds.y() + bounds.height() <= viewport.height() as f32 + 1.0
        };
        let press = keyboard_driver(&window, key_events);
        let traverse = |direction: gtk::DirectionType| {
            if !key_events {
                window.emit_move_focus(direction);
            } else if direction == gtk::DirectionType::TabBackward {
                press("shift+Tab");
            } else {
                press("Tab");
            }
        };
        let unmount = button(window.upcast_ref(), &gettext("Unmount")).unwrap();
        if key_events {
            for _ in 0..24 {
                if unmount.is_focus() {
                    break;
                }
                traverse(gtk::DirectionType::TabForward);
            }
            assert!(unmount.is_focus(), "Tab did not reach Unmount");
        } else {
            pump_until("window active for Tab traversal", || window.is_active());
            assert!(unmount.grab_focus());
        }
        assert!(!in_view(&rows[4]), "the fixture must require scrolling");
        for _ in 0..24 {
            traverse(gtk::DirectionType::TabForward);
            if rows.iter().any(|entry| entry.is_focus()) {
                break;
            }
        }
        let check_entry = |index: usize| {
            let entry = &rows[index];
            assert!(entry.is_focus(), "expected focus on {}", entry.title());
            pump_until(&format!("{} scrolled into view", entry.title()), || {
                entry.is_focus() && in_view(entry)
            });
            let bounds = entry.compute_bounds(&viewport).unwrap();
            eprintln!("activity {} {bounds:?}", entry.title());
            assert!(
                bounds.width() > 0.0
                    && bounds.x() >= -1.0
                    && bounds.x() + bounds.width() <= viewport.width() as f32 + 1.0
            );
            let labels = mapped_labels(entry.upcast_ref());
            // Only Old draft.md has no timestamp in the demo.
            assert_eq!(labels.len(), if index == 4 { 2 } else { 3 });
            assert!(labels.iter().any(|label| label.text() == entry.title()));
            let subtitle = entry.subtitle().unwrap();
            let detail = labels.iter().find(|l| l.text() == subtitle).unwrap();
            assert_eq!(detail.color(), label.color(), "dimmed activity detail");
            for label in labels {
                let bounds = label.compute_bounds(&viewport).unwrap();
                let layout = label.layout();
                let (width, height) = layout.pixel_size();
                eprintln!(
                    "activity text {:?} {width}x{height} in {bounds:?}",
                    label.text()
                );
                assert!(
                    !layout.is_ellipsized()
                        && width <= label.width() + 1
                        && height <= label.height() + 1
                        && bounds.x() >= -1.0
                        && bounds.y() >= -1.0
                        && bounds.x() + bounds.width() <= viewport.width() as f32 + 1.0
                        && bounds.y() + bounds.height() <= viewport.height() as f32 + 1.0,
                    "activity text clipped: {:?}",
                    label.text()
                );
            }
        };
        check_entry(0);
        for index in 1..rows.len() {
            traverse(gtk::DirectionType::TabForward);
            check_entry(index);
            if index == 2 {
                ui.refresh();
                assert!(
                    rows[2].is_focus(),
                    "refresh while reading Notes.txt reset activity focus"
                );
            }
        }
        if key_events {
            for index in (0..rows.len() - 1).rev() {
                traverse(gtk::DirectionType::TabBackward);
                check_entry(index);
            }
            for _ in 0..24 {
                traverse(gtk::DirectionType::TabBackward);
                if unmount.is_focus() {
                    break;
                }
                assert!(!rows.iter().any(|entry| entry.is_focus()));
            }
            assert!(unmount.is_focus(), "Shift+Tab did not return to Unmount");
            if account_keys {
                // Starting on Unmount, the disabled Open in Files must be
                // skipped. Return is only sent to the same account header.
                let account = row.downcast_ref::<adw::ExpanderRow>().unwrap();
                let open = button(&row, &gettext("Open in Files")).unwrap();
                assert!(!open.is_sensitive() && !account.is_expanded());
                press("shift+Tab");
                let header = gtk::prelude::RootExt::focus(&window).unwrap();
                assert!(header == row || header.is_ancestor(&row));
                assert!(!open.is_focus() && !unmount.is_focus());
                press("Return");
                pump_until("account expanded", || {
                    account.is_expanded() && button(&row, &gettext("Remove")).is_some()
                });
                let remove = button(&row, &gettext("Remove")).unwrap();
                assert!(!remove.is_sensitive());
                for name in ["Unmount", "Save a local copy…", "Allow changes"] {
                    let translated = gettext(name);
                    let control = button(&row, &translated).expect(name);
                    assert!(control.is_sensitive(), "{name}");
                    for _ in 0..24 {
                        if control.is_focus() {
                            break;
                        }
                        press("Tab");
                        assert!(!open.is_focus() && !remove.is_focus());
                        let focus = gtk::prelude::RootExt::focus(&window).unwrap();
                        assert!(focus.is_ancestor(&row), "left account before {name}");
                    }
                    assert!(control.is_focus(), "Tab did not reach {name}");
                    let text = mapped_labels(control.upcast_ref())
                        .into_iter()
                        .find(|label| label.text() == translated)
                        .expect(name);
                    pump_until(name, || {
                        let b = text.compute_bounds(&viewport).unwrap();
                        control.is_focus()
                            && b.width() > 0.0
                            && b.height() > 0.0
                            && b.x() >= -1.0
                            && b.y() >= -1.0
                            && b.x() + b.width() <= viewport.width() as f32 + 1.0
                            && b.y() + b.height() <= viewport.height() as f32 + 1.0
                    });
                    let layout = text.layout();
                    let (width, height) = layout.pixel_size();
                    eprintln!(
                        "account action {name} {width}x{height} in {}x{}",
                        text.width(),
                        text.height()
                    );
                    assert!(
                        !layout.is_ellipsized()
                            && width <= text.width() + 1
                            && height <= text.height() + 1,
                        "clipped action: {name}"
                    );
                    if name == "Save a local copy…" {
                        recovery_snapshot(&window, "CIRROVE_ACCOUNT_ACTION_SNAPSHOT");
                        let identity = action_row(&row, &gettext("Microsoft account")).unwrap();
                        let full = format!("{username}\n{full_title}");
                        let identity_label = mapped_labels(identity.upcast_ref())
                            .into_iter()
                            .find(|l| l.text() == full)
                            .expect(
                                "expanded account shows the exact username and full drive title",
                            );
                        assert!(identity.is_subtitle_selectable());
                        assert!(!identity_label.layout().is_ellipsized());
                        assert!(no_added_hyphens(&identity_label));
                        for title in [
                            "Connection status",
                            "Changes the cloud refused",
                            "Recover local changes",
                            "Microsoft account",
                            "Access",
                        ] {
                            let detail = action_row(&row, &gettext(title)).unwrap();
                            let subtitle = mapped_labels(detail.upcast_ref())
                                .into_iter()
                                .find(|l| l.has_css_class("subtitle"))
                                .expect(title);
                            assert_eq!(subtitle.color(), label.color(), "dimmed {title} text");
                        }
                        press("Tab");
                        pump_until("full account identity visible on Tab", || {
                            let b = identity_label.compute_bounds(&viewport).unwrap();
                            (identity.is_focus() || identity_label.is_focus())
                                && b.x() >= -1.0
                                && b.y() >= -1.0
                                && b.x() + b.width() <= viewport.width() as f32 + 1.0
                                && b.y() + b.height() <= viewport.height() as f32 + 1.0
                        });
                        recovery_snapshot(&window, "CIRROVE_ACCOUNT_IDENTITY_SNAPSHOT");
                        eprintln!(
                            "account identity {}x{} lines {}",
                            identity_label.width(),
                            identity_label.height(),
                            identity_label.layout().line_count()
                        );
                    }
                }
                for _ in 0..32 {
                    press("shift+Tab");
                    if header.is_focus() {
                        break;
                    }
                }
                assert!(
                    header.is_focus(),
                    "Shift+Tab did not return to account header"
                );
                press("Return");
                pump_until("account collapsed", || {
                    !account.is_expanded() && !remove.is_mapped()
                });
                // Find the setup menu by keyboard, without assigning focus or
                // opening an external browser. GTK focuses the internal button.
                let mut guides = None;
                for _ in 0..24 {
                    press("shift+Tab");
                    let focus = gtk::prelude::RootExt::focus(&window).unwrap();
                    if let Some(menu) = focus.ancestor(gtk::MenuButton::static_type())
                        && menu.tooltip_text().as_deref() == Some(gettext("Setup guides").as_str())
                    {
                        guides = Some((focus, menu.downcast::<gtk::MenuButton>().unwrap()));
                        break;
                    }
                }
                let (trigger, menu) = guides.expect("Shift+Tab did not reach Setup guides");
                let popup = menu.popover().unwrap();
                press("Return");
                pump_until("setup menu opened", || {
                    popup.is_mapped() && popup.width() > 0
                });
                for name in [
                    "OneDrive",
                    "Google Drive",
                    "iCloud Drive",
                    "Dropbox",
                    "Nextcloud",
                ] {
                    let text = mapped_labels(popup.upcast_ref())
                        .into_iter()
                        .find(|label| label.text() == gettext(name))
                        .expect(name);
                    let layout = text.layout();
                    let (width, height) = layout.pixel_size();
                    let bounds = text.compute_bounds(&popup).unwrap();
                    assert!(
                        !layout.is_ellipsized()
                            && width > 0
                            && height > 0
                            && width <= text.width() + 1
                            && height <= text.height() + 1
                            && bounds.x() >= -1.0
                            && bounds.y() >= -1.0
                            && bounds.x() + bounds.width() <= popup.width() as f32 + 1.0
                            && bounds.y() + bounds.height() <= popup.height() as f32 + 1.0,
                        "clipped guide: {name}"
                    );
                }
                eprintln!("guide menu {}x{}", popup.width(), popup.height());
                // Popovers can dispatch Escape outside the window controller.
                press("Escape");
                pump_until("setup menu dismissed", || {
                    !popup.is_mapped() && trigger.is_focus()
                });
            }
        } else {
            traverse(gtk::DirectionType::TabBackward);
            assert!(
                rows[3].is_focus(),
                "Shift+Tab did not return to Budget.xlsx"
            );
            pump_until("failed save visible after Shift+Tab", || in_view(&rows[3]));
        }
    }
    let mut recovered = cirrove_desktop::model::Overview::from_snapshot(demo::snapshot().unwrap());
    recovered.accounts[0].stuck = 0;
    recovered.accounts[0].failed_uploads = 0;
    ui.render(recovered);
    assert!(!row.has_css_class("cirrove-attention"));
    window.close();
}

fn newer_local_formats_show_recovery_advice_and_clear_on_reconnect() {
    use cirrove_desktop::{
        i18n::{self, gettext},
        model::Overview,
    };
    let german = std::env::var_os("CIRROVE_STORAGE_GERMAN").is_some();
    if german {
        i18n::init();
        assert_eq!(
            gettext("Newer local index"),
            "Neueres Format des lokalen Index"
        );
    }
    let app = application("StorageWarning");
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    window.set_default_size(650, 530);
    window.present();
    for (state, label) in [
        ("newer_metadata_schema", "Newer local index"),
        ("newer_journal_schema", "Newer upload journal"),
    ] {
        let mut sample = demo::snapshot().unwrap();
        let row = &mut sample.status.as_mut().unwrap().accounts[0];
        row.state = state.into();
        row.mounted = false;
        row.feeds.clear();
        let mut view = Overview::from_snapshot(sample);
        view.accounts.truncate(1);
        let description = gettext(view.accounts[0].state.description());
        assert!(description.contains(if german {
            "Behalten Sie Ihre lokalen Daten"
        } else {
            "Keep your local data"
        }));
        ui.render(view);
        expand_all(window.upcast_ref());
        pump_until("storage format warning", || {
            displays_text_containing(window.upcast_ref(), &gettext(label))
                && displays_text(window.upcast_ref(), &description)
        });
        ui.render(demo::overview().unwrap());
        pump_until("storage format recovered", || {
            !displays_text_containing(window.upcast_ref(), &gettext(label))
                && !displays_text(window.upcast_ref(), &description)
        });
    }
    window.close();
}

/// Every failure kind reaches the rendered window with its own words.
///
/// Two of them were driven through the window before -- an incompatible service
/// and an invalid settings file -- and the other seven were asserted only as
/// strings on the model, where a wrong widget, a hidden banner or a truncated
/// label would not have shown. Rendering each one and reading the text back out
/// of the widget tree is the difference between "the sentence exists" and "a
/// person sees it".
///
/// It also holds them apart. A failure that shares another's words sends
/// someone to the wrong remedy, and these differ: a settings file that cannot
/// be read is a permissions problem, one that is invalid is a restore, an
/// unreachable service is a start, and an incompatible one is an update.
fn every_failure_kind_reaches_the_window_with_its_own_words() {
    use cirrove_desktop::model::{Overview, ServiceFailure, SettingsFailure};
    use std::io::ErrorKind;

    let app = application("FailureKinds");
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    window.present();

    let settings = [
        SettingsFailure::Read(ErrorKind::PermissionDenied),
        SettingsFailure::Read(ErrorKind::IsADirectory),
        SettingsFailure::Read(ErrorKind::Other),
        SettingsFailure::InvalidFormat {
            line: 3,
            column: 11,
        },
        SettingsFailure::InvalidConfiguration,
        SettingsFailure::WorkerUnavailable,
    ];
    let service = [
        ServiceFailure::Io(ErrorKind::NotFound),
        ServiceFailure::Io(ErrorKind::PermissionDenied),
        ServiceFailure::Io(ErrorKind::ConnectionRefused),
        ServiceFailure::TimedOut,
        ServiceFailure::InvalidResponse,
        ServiceFailure::Incompatible {
            expected: 1,
            actual: 0,
        },
    ];

    // Variant label -> the sentence the window actually displayed.
    let mut words: Vec<(String, String)> = Vec::new();
    for failure in &settings {
        let mut view = Overview::from_snapshot(demo::snapshot().unwrap());
        view.settings_available = false;
        view.settings_error = Some(failure.clone());
        view.accounts.clear();
        ui.render(view);
        let text = failure.description();
        pump_until(&format!("settings failure rendered: {text}"), || {
            displays_text(window.upcast_ref(), &text)
        });
        words.push((format!("{failure:?}"), text));
    }
    for failure in &service {
        let mut view = Overview::from_snapshot(demo::snapshot().unwrap());
        view.service_error = Some(failure.clone());
        ui.render(view);
        let text = failure.description().to_owned();
        pump_until(&format!("service failure rendered: {text}"), || {
            displays_text(window.upcast_ref(), &text)
        });
        words.push((format!("{failure:?}"), text));
    }

    assert_eq!(words.len(), 12, "every variant must have been rendered");

    // Sharing words is allowed only where two variants are the same problem
    // with the same remedy. There is exactly one such pair: a socket that is
    // not there and one that refuses both mean no daemon is listening, and the
    // answer to both is to start it. Anything else sharing words would send
    // someone to the wrong remedy, so the grouping is stated here rather than
    // left for a count to imply.
    let mut grouped: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for (variant, sentence) in &words {
        grouped.entry(sentence).or_default().push(variant);
    }
    let shared: Vec<Vec<&str>> = grouped
        .values()
        .filter(|variants| variants.len() > 1)
        .cloned()
        .collect();
    assert_eq!(
        shared,
        vec![vec!["Io(NotFound)", "Io(ConnectionRefused)"]],
        "the only failures allowed to share words are the two that mean no daemon is listening"
    );
    window.close();
}

/// A first launch has no account rows to give the page its shape. Keep that
/// state useful and compact, with an icon supplied by GTK itself: a package
/// installed into a running desktop once showed an oversized missing-image
/// placeholder here until the icon cache was reloaded.
fn an_empty_first_launch_has_a_complete_connection_card() {
    use cirrove_desktop::model::Overview;

    use cirrove_desktop::i18n::{self, fill, gettext};
    if std::env::var_os("CIRROVE_EMPTY_GERMAN").is_some() {
        i18n::init();
        assert_eq!(gettext("No drives connected"), "Keine Laufwerke verbunden");
    }
    let app = application("EmptyFirstLaunch");
    let style = adw::StyleManager::default();
    let previous = style.color_scheme();
    if std::env::var_os("CIRROVE_EMPTY_DARK").is_some() {
        style.set_color_scheme(adw::ColorScheme::ForceDark);
    }
    let action = gettext("Connect a drive");
    let description = gettext(
        "Connect a cloud drive and its files appear in Files, downloaded as you open them.",
    );
    let version = fill(&gettext("Version {}"), &[env!("CARGO_PKG_VERSION")]);
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    window.present();

    let mut view = Overview::from_snapshot(demo::snapshot().unwrap());
    view.accounts.clear();
    view.activity.clear();
    ui.render(view);

    pump_until("empty connection card", || {
        displays_text(window.upcast_ref(), &gettext("No drives connected"))
            && displays_text(window.upcast_ref(), &description)
            && button(window.upcast_ref(), &action).is_some()
    });
    assert!(displays_text(window.upcast_ref(), &version));
    let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
    assert!(
        theme.has_icon("folder-remote-symbolic"),
        "the empty state must use a stock icon available before package icon caches reload"
    );
    assert!(
        displays_icon(window.upcast_ref(), "folder-remote-symbolic"),
        "the empty connection card must actually render the stock remote-folder icon"
    );
    // Window::new already presents the window. GTK may reduce its default
    // height on small displays. Check the size cap and the actual card.
    assert!(
        (1..=540).contains(&window.default_height()),
        "the empty settings window must not return to the oversized status-page layout"
    );
    let connect = buttons(window.upcast_ref(), &action)
        .into_iter()
        .find(|button| button.label().as_deref() == Some(action.as_str()))
        .expect("the empty card needs its own button, separate from the header");
    pump_until("empty connection button allocated", || {
        connect.is_mapped() && connect.width() > 0 && connect.height() > 0
    });
    let bounds = connect.compute_bounds(&window).unwrap();
    assert!(
        bounds.x() >= 0.0
            && bounds.y() >= 0.0
            && bounds.x() + bounds.width() <= window.width() as f32
            && bounds.y() + bounds.height() <= window.height() as f32,
        "connection button {bounds:?} must fit inside the {} × {} window",
        window.width(),
        window.height()
    );
    recovery_snapshot(&window, "CIRROVE_EMPTY_SNAPSHOT");
    let labels = mapped_labels(window.upcast_ref());
    let mut dimmed = Vec::new();
    for (name, text) in [("version", version), ("description", description)] {
        let label = labels.iter().find(|l| l.text().as_str() == text).unwrap();
        let bounds = label.compute_bounds(&window).unwrap();
        assert!(!label.layout().is_ellipsized());
        eprintln!(
            "empty {name} {} {} {} {} dark={} contrast={}",
            bounds.x(),
            bounds.y(),
            bounds.width(),
            bounds.height(),
            style.is_dark(),
            style.is_high_contrast()
        );
        if label.has_css_class("dim-label") {
            dimmed.push(name);
        }
    }
    assert!(
        dimmed.is_empty(),
        "{dimmed:?} must use the theme foreground"
    );
    style.set_color_scheme(previous);
    window.close();
}

fn recovery_permissions_are_readable_and_dismissible() {
    use cirrove_desktop::i18n::{self, gettext};
    let german = std::env::var_os("CIRROVE_RECOVERY_GERMAN").is_some();
    if german {
        i18n::init();
        assert_eq!(gettext("Check folder permissions"), "Ordnerrechte prüfen");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].failed_uploads = 1;
    let service = fake_service(&runtime, temp.path(), status);
    service.unknown_add.store(true, Ordering::SeqCst);
    let app = application("RecoveryPermissions");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    let window = ui.window.upgrade().unwrap();
    window.set_default_size(650, 530);
    let keep = || button(window.upcast_ref(), &gettext("Keep both copies"));
    pump_until("recovery action available", || {
        expand_all(window.upcast_ref());
        keep().is_some_and(|b| b.is_sensitive())
    });
    let warning = action_row(
        window.upcast_ref(),
        &gettext("Saves that did not reach the cloud"),
    )
    .unwrap();
    let advice = if german { "Exportiere" } else { "Export" };
    assert!(
        warning.subtitle().unwrap().contains(advice),
        "export before retrying"
    );
    assert!(
        mapped_labels(warning.upcast_ref())
            .iter()
            .all(no_added_hyphens),
        "do not add hyphens to failed save filenames in the account row"
    );
    let action = keep().unwrap();
    let keyboard = std::env::var("CIRROVE_PERMISSION_KEYS").as_deref() == Ok("1");
    let press = keyboard_driver(&window, keyboard);
    let check_button = |control: &gtk::Button| {
        let viewport = control.ancestor(gtk::Viewport::static_type()).unwrap();
        let label = mapped_labels(control.upcast_ref())
            .into_iter()
            .find(|l| Some(l.text()) == control.label())
            .unwrap();
        pump_until("focused recovery action visible", || {
            let b = control.compute_bounds(&viewport).unwrap();
            control.is_focus()
                && b.width() > 0.0
                && b.height() > 0.0
                && b.x() >= -1.0
                && b.y() >= -1.0
                && b.x() + b.width() <= viewport.width() as f32 + 1.0
                && b.y() + b.height() <= viewport.height() as f32 + 1.0
        });
        let (w, h) = label.layout().pixel_size();
        eprintln!(
            "recovery action {w}x{h} in {}x{}",
            label.width(),
            label.height()
        );
        assert!(
            !label.layout().is_ellipsized() && w <= label.width() + 1 && h <= label.height() + 1
        );
    };
    let check_action = |control: &gtk::Button| {
        check_button(control);
        let viewport = control.ancestor(gtk::Viewport::static_type()).unwrap();
        let row = control.ancestor(adw::ActionRow::static_type()).unwrap();
        let bounds = row.compute_bounds(&viewport).unwrap();
        assert!(
            bounds.height() <= viewport.height() as f32,
            "fixture should fit one page"
        );
        pump_until("complete recovery row visible", || {
            let b = row.compute_bounds(&viewport).unwrap();
            control.is_focus()
                && b.y() >= -1.0
                && b.y() + b.height() <= viewport.height() as f32 + 1.0
        });
        let bounds = row.compute_bounds(&viewport).unwrap();
        eprintln!(
            "recovery row {bounds:?} in {}x{}",
            viewport.width(),
            viewport.height()
        );
        for text in mapped_labels(&row) {
            let bounds = text.compute_bounds(&viewport).unwrap();
            assert!(!text.layout().is_ellipsized());
            assert!(
                bounds.x() >= -1.0
                    && bounds.x() + bounds.width() <= viewport.width() as f32 + 1.0
                    && bounds.y() >= -1.0
                    && bounds.y() + bounds.height() <= viewport.height() as f32 + 1.0
            );
        }
    };
    if keyboard {
        for _ in 0..32 {
            if action.is_focus() {
                break;
            }
            press("Tab");
        }
        check_action(&action);
        press("Return");
    } else {
        assert!(action.grab_focus());
        action.emit_clicked();
    }
    let close = || {
        window
            .visible_dialog()
            .and_then(|d| button(d.upcast_ref(), &gettext("Close")))
    };
    pump_until("permission dialog allocated", || {
        close().is_some_and(|b| b.width() > 0)
    });
    recovery_snapshot(&window, "CIRROVE_PERMISSION_SNAPSHOT");
    let dialog = window.visible_dialog().unwrap();
    let dismiss = close().unwrap();
    let body = mapped_labels(dialog.upcast_ref())
        .into_iter()
        .find(|l| l.text().contains(&gettext("Save a local copy…")))
        .expect("export guidance");
    let unknown = if std::env::var_os("CIRROVE_TEST_LOCATION_MISMATCH").is_some() {
        assert!(
            !body
                .text()
                .contains(&gettext("Other or incomplete checks: {}").replace("{}", "1"))
        );
        if german {
            "Name oder Ordner weicht vom Index ab: 1"
        } else {
            "Name or folder differs from the index: 1"
        }
    } else if german {
        "Recht zum Anlegen unklar: 1"
    } else {
        "Permission to add files unknown: 1"
    };
    assert!(body.text().contains(unknown));
    let layout = body.layout();
    let (w, h) = layout.pixel_size();
    let bounds = dismiss.compute_bounds(&window).unwrap();
    let focus = || gtk::prelude::RootExt::focus(&window);
    eprintln!(
        "permissions contrast={} window={}x{} body={}x{} text={w}x{h} close={bounds:?} focus={:?}",
        adw::StyleManager::default().is_high_contrast(),
        window.width(),
        window.height(),
        body.width(),
        body.height(),
        focus().map(|f| f.type_().name())
    );
    assert!(!layout.is_ellipsized() && w <= body.width() + 1 && h <= body.height() + 1);
    assert!(
        bounds.x() >= -1.0
            && bounds.y() >= -1.0
            && bounds.x() + bounds.width() <= window.width() as f32 + 1.0
            && bounds.y() + bounds.height() <= window.height() as f32 + 1.0
    );
    if let Some(scroll) = body.ancestor(gtk::ScrolledWindow::static_type()) {
        let scroll = scroll.downcast::<gtk::ScrolledWindow>().unwrap();
        let adjustment = scroll.vadjustment();
        eprintln!(
            "permission viewport {} of {}",
            adjustment.page_size(),
            adjustment.upper()
        );
        assert!(
            adjustment.upper() <= adjustment.page_size() + 1.0,
            "export guidance needs scrolling"
        );
    }
    assert_eq!(focus(), Some(dismiss.clone().upcast()));
    if keyboard {
        press("Return");
    } else {
        assert!(dismiss.activate());
    }
    pump_until("focus returns to recovery", || {
        window.visible_dialog().is_none() && focus() == Some(action.clone().upcast())
    });
    if keyboard {
        check_action(&action);
        let export = button(window.upcast_ref(), &gettext("Save a local copy…")).unwrap();
        let traverse = |key: &str, target: &gtk::Button| {
            press(key);
            // The export row itself can be a stop in either direction.
            if !target.is_focus() {
                let row = focus().unwrap();
                assert!(row.is::<adw::ActionRow>() && export.is_ancestor(&row));
                press(key);
            }
        };
        traverse("Tab", &export);
        check_action(&export);
        recovery_snapshot(&window, "CIRROVE_PERMISSION_EXPORT_SNAPSHOT");
        press("Return");
        pump_until("recovery version is available", || {
            window
                .visible_dialog()
                .is_some_and(|d| displays_text_containing(d.upcast_ref(), "Notes.txt"))
        });
        recovery_snapshot(&window, "CIRROVE_PERMISSION_PICKER_SNAPSHOT");
        press("Escape");
        pump_until("cancel returns to export", || {
            window.visible_dialog().is_none() && export.is_focus()
        });
        check_action(&export);
        traverse("shift+Tab", &action);
        check_action(&action);
        if std::env::var_os("CIRROVE_PERMISSION_SHORT").is_some() {
            window.set_default_size(650, 340);
            let viewport = action.ancestor(gtk::Viewport::static_type()).unwrap();
            pump_until("warning exceeds one page", || {
                warning.height() > viewport.height() && viewport.height() > 0
            });
            traverse("Tab", &export);
            check_button(&export);
            traverse("shift+Tab", &action);
            check_button(&action);
            recovery_snapshot(&window, "CIRROVE_PERMISSION_SHORT_SNAPSHOT");
            check_button(&action);
            assert!(warning.height() > viewport.height());
            eprintln!(
                "oversized row {} in {}, window {}x{}",
                warning.height(),
                viewport.height(),
                window.width(),
                window.height()
            );
        }
        let requests = service.requests.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|r| r.starts_with("keep-both-check-selected "))
                .count(),
            1
        );
        assert!(!requests.iter().any(|r| r.starts_with("export-")
            || r.starts_with("retry-stuck")
            || r.starts_with("discard-stuck")
            || r.starts_with("keep-both ")
            || r.starts_with("keep-both-selected ")
            || r.starts_with("keep-both-confirm ")));
    }
    assert_eq!(
        service.response.lock().unwrap().accounts[0].failed_uploads,
        1
    );
    if !keyboard {
        // Exercise the short-window horizontal button reflow even outside the manual key mode.
        window.set_default_size(650, 340);
        let until = Instant::now() + Duration::from_millis(120);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        action.emit_clicked();
        pump_until("short positive preview", || {
            window.visible_dialog().is_some_and(|d| {
                button(d.upcast_ref(), &gettext("Recheck and queue")).is_some_and(|b| b.width() > 0)
            })
        });
        let short_ready = window.visible_dialog().unwrap();
        let short_cancel = button(short_ready.upcast_ref(), &gettext("Cancel")).unwrap();
        assert_eq!(
            focus(),
            Some(short_cancel.clone().upcast()),
            "Cancel must retain initial focus in a 340px window"
        );
        short_cancel.emit_clicked();
        pump_until("short preview cancelled", || {
            window.visible_dialog().is_none()
        });
        window.set_default_size(650, 530);
        let restored = Instant::now() + Duration::from_millis(120);
        while Instant::now() < restored {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    action.emit_clicked();
    pump_until("positive preview", || {
        window.visible_dialog().is_some_and(|d| {
            button(d.upcast_ref(), &gettext("Recheck and queue")).is_some_and(|b| b.width() > 0)
        })
    });
    recovery_snapshot(&window, "CIRROVE_COPY_CHECK_SNAPSHOT");
    let ready = window.visible_dialog().unwrap();
    let cancel = button(ready.upcast_ref(), &gettext("Cancel")).unwrap();
    let queue = button(ready.upcast_ref(), &gettext("Recheck and queue")).unwrap();
    assert_eq!(focus(), Some(cancel.clone().upcast()));
    let summary = mapped_labels(ready.upcast_ref())
        .into_iter()
        .find(|l| l.text().contains(&gettext("Save a local copy…")))
        .expect("preview export guidance");
    if let Some(scroll) = summary.ancestor(gtk::ScrolledWindow::static_type()) {
        let scroll = scroll.downcast::<gtk::ScrolledWindow>().unwrap();
        let adjustment = scroll.vadjustment();
        assert!(
            adjustment.upper() <= adjustment.page_size() + 1.0,
            "positive preview requires scrolling"
        );
    }
    for control in [&cancel, &queue] {
        let bounds = control.compute_bounds(&window).unwrap();
        assert!(bounds.y() >= -1.0 && bounds.y() + bounds.height() <= window.height() as f32 + 1.0);
        assert!(
            mapped_labels(control.upcast_ref())
                .iter()
                .all(|l| !l.layout().is_ellipsized())
        );
    }
    if keyboard {
        press("Return");
    } else {
        cancel.emit_clicked();
    }
    pump_until("preview cancelled without queuing", || {
        window.visible_dialog().is_none()
    });
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.starts_with("keep-both-selected ") || r.starts_with("keep-both-confirm "))
    );
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

/// The actions a terminal used to be needed for -- connecting a drive, signing
/// in again, discarding changes the cloud refused, removing a connection -- are
/// in the window, and each is offered exactly where it applies: sign-in on the
/// account that needs it, discard where something was refused, removal only on
/// an unmounted account.
fn every_account_action_is_offered_from_the_window_and_only_where_it_applies() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    // One of each access level, so the consent button can be seen to offer the
    // other direction rather than one fixed word.
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    write_settings(&state, &settings);
    // The mounted account has lost its grant and holds two refused changes; the
    // second account is saved but unmounted.
    let mut status = sample.status.unwrap();
    {
        let work = &mut status.accounts[0];
        work.feeds[0].state = "sign_in_required".into();
        work.stuck_changes = 2;
        work.failed_uploads = 1;
    }
    let service = fake_service(&runtime, temp.path(), status);
    service.retryable_fixture.store(true, Ordering::SeqCst);
    let app = application("Actions");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("initial snapshot", || {
        ui.current().is_some_and(|view| {
            view.accounts[0].state == ConnectionState::SignInRequired
                && view.accounts[1].state == ConnectionState::Unmounted
        })
    });
    let window = ui.window.upgrade().unwrap();
    let update = button(window.upcast_ref(), "Check for updates").expect("update button");
    assert_eq!(update.label().as_deref(), Some("Check for updates"));
    assert!(update.is_sensitive());
    let daily = window
        .lookup_action("daily-updates")
        .expect("daily update setting");
    let daily_enabled = || daily.state().and_then(|state| state.get::<bool>());
    assert_eq!(daily_enabled(), Some(false));
    daily.activate(None);
    assert_eq!(daily_enabled(), Some(true));
    assert!(state.join("daily-update-check").is_file());
    daily.activate(None);
    assert_eq!(daily_enabled(), Some(false));
    assert!(!state.join("daily-update-check").exists());
    assert!(
        displays_icon(window.upcast_ref(), "folder-remote-symbolic"),
        "connected account rows must not depend on a newly installed application icon cache"
    );
    assert!(displays_text_containing(
        window.upcast_ref(),
        "Changes need attention"
    ));
    assert!(button(window.upcast_ref(), "Sign in again").is_some());
    expand_all(window.upcast_ref());
    pump_until("accounts expanded", || {
        buttons(window.upcast_ref(), "Remove").len() == 2
    });

    assert!(button(window.upcast_ref(), "Unmount").is_some());
    // A shell without a tray still needs all four account actions in the
    // tray menu. Discard is exercised below against the fake service.
    for label in ["Mount", "Unmount", "Discard"] {
        let control = button(window.upcast_ref(), label).expect(label);
        assert!(control.is_mapped() && control.is_sensitive(), "{label}");
    }
    assert!(
        icon_only_buttons(window.upcast_ref())
            .iter()
            .any(|(widget, _)| {
                widget.tooltip_text().as_deref() == Some("Open in Files") && widget.is_sensitive()
            }),
        "a mounted folder must be openable without the tray"
    );
    // Sign-in is offered on the account that needs it and nowhere else.
    let sign_in = buttons(window.upcast_ref(), "Sign in again");
    assert_eq!(sign_in.len(), 1, "one account needs a sign-in");
    assert!(sign_in[0].is_sensitive());

    // Removal is offered on both, but a mounted account must be unmounted first.
    let remove = buttons(window.upcast_ref(), "Remove");
    assert!(
        !remove[0].is_sensitive(),
        "a mounted account must not be removable under a running mount"
    );
    assert!(remove[1].is_sensitive());

    // A save that did not reach the cloud is shown as its own warning,
    // distinct from a refused namespace change, and without a discard button:
    // its remedy is re-saving. This is the surfacing a power cut's failed save
    // was missing.
    assert!(displays_text(
        window.upcast_ref(),
        "Saves that did not reach the cloud"
    ));
    assert!(
        ui.current()
            .is_some_and(|v| v.accounts[0].failed_uploads == 1),
        "the failed save reached the window"
    );

    // Consent is changed from the window, in whichever direction the account is
    // not already in. This was the last ordinary flow that needed a terminal.
    // The click is deliberately not exercised: it opens the provider's sign-in
    // in a browser, which is the point -- the consent screen is what grants
    // anything, not this button.
    let allow = buttons(window.upcast_ref(), "Allow changes");
    let restrict = buttons(window.upcast_ref(), "Make read-only");
    assert_eq!(
        allow.len(),
        1,
        "the read-only account offers to allow changes"
    );
    assert_eq!(
        restrict.len(),
        1,
        "the writable account offers to go back to read-only"
    );
    assert!(
        restrict[0]
            .tooltip_text()
            .is_some_and(|t| t.contains("only to read")),
        "the button says what the sign-in will ask for"
    );
    // And does not overstate it. Asking for the narrower scope stops Cirrove
    // writing; it does not take the permission away, which only the person can
    // do in their Microsoft account. A tooltip promising the latter would be a
    // promise this button cannot keep.
    assert!(
        restrict[0]
            .tooltip_text()
            .is_some_and(|t| t.contains("Microsoft account")),
        "the read-only button must say where the permission itself is withdrawn"
    );
    assert!(
        allow[0].has_css_class("suggested-action"),
        "asking for write is the direction that grants something"
    );
    assert!(
        !restrict[0].has_css_class("suggested-action"),
        "asking to read less is ordinary"
    );

    // A replacement drive with the same label must not receive the action
    // shown for the original card. Exercise the actual buttons and wire data.
    let selected = &settings.accounts[0];
    let expected = serde_json::json!({
        "label": selected.label, "account": selected.id,
        "provider": selected.registration.provider_id(), "drive": selected.drive.id,
        "root": selected.root_id, "mount": selected.mount_path,
    });
    let requests = || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| {
                line.starts_with("keep-both")
                    || line.starts_with("retry-stuck")
                    || line.starts_with("discard-stuck")
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    let click = |name: &str, verb: &str| {
        let controls = buttons(window.upcast_ref(), name);
        assert_eq!(controls.len(), 1, "only work offers {name}");
        assert!(controls[0].is_sensitive(), "{name}");
        let before = requests().len();
        controls[0].emit_clicked();
        pump_until("account action reached the daemon", || {
            requests().len() > before
        });
        let sent = requests();
        let (actual, body) = sent[before].split_once(' ').unwrap();
        assert_eq!(actual, verb);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            expected
        );
    };
    for (name, verb) in [
        ("Keep both copies", "keep-both-check-selected"),
        ("Try again", "retry-stuck-selected"),
        ("Discard", "discard-stuck-selected"),
    ] {
        service.response.lock().unwrap().accounts[0].drive_id = "replacement".into();
        click(name, verb);
        pump_until("replacement no longer matches the card", || {
            ui.current().is_some_and(|v| !v.accounts[0].mounted)
        });
        {
            let mut status = service.response.lock().unwrap();
            let work = &mut status.accounts[0];
            assert_eq!((work.stuck_changes, work.failed_uploads), (2, 1));
            work.drive_id.clone_from(&selected.drive.id);
        }
        ui.refresh();
        pump_until("original mount available again", || {
            ui.current()
                .is_some_and(|v| v.accounts[0].mounted && v.accounts[0].retryable == 1)
        });
    }
    assert_eq!(requests().len(), 3, "no legacy fallback after refusal");
    assert!(displays_text(
        window.upcast_ref(),
        "Changes the cloud refused"
    ));
    click("Try again", "retry-stuck-selected");
    pump_until("only the conflict remains", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].stuck == 1 && v.accounts[0].retryable == 0)
    });
    click("Discard", "discard-stuck-selected");
    pump_until("the refused changes are gone from the window", || {
        ui.current().is_some_and(|v| v.accounts[0].stuck == 0)
            && !displays_text(window.upcast_ref(), "Changes the cloud refused")
    });

    // What changed lately is shown: the cloud's change and the local save,
    // the refused one marked.
    pump_until("recent activity rendered", || {
        displays_text(window.upcast_ref(), "Quarterly report.docx")
            && displays_text(
                window.upcast_ref(),
                "work · saved here · the cloud refused it",
            )
    });
    assert!(
        ui.current().is_some_and(|v| v
            .activity
            .iter()
            .any(|e| e.name == "Notes.txt" && e.warning)),
        "a refused save is an entry that warns"
    );

    let activity = window
        .lookup_action("show-activity")
        .expect("activity preference");
    assert_eq!(activity.state().unwrap().get::<bool>(), Some(true));
    activity.activate(None);
    assert!(state.join("hide-recent-activity").is_file());
    assert!(!displays_text(window.upcast_ref(), "Quarterly report.docx"));
    ui.render(ui.current().unwrap());
    assert!(!displays_text(window.upcast_ref(), "Quarterly report.docx"));
    assert!(displays_text(
        window.upcast_ref(),
        "Saves that did not reach the cloud"
    ));
    activity.activate(None);
    assert!(!state.join("hide-recent-activity").exists());
    assert!(displays_text(window.upcast_ref(), "Quarterly report.docx"));

    service.unknown_add.store(true, Ordering::SeqCst);
    click("Keep both copies", "keep-both-check-selected");
    pump_until(
        "unverified rights leave the save available for export",
        || {
            window.visible_dialog().is_some_and(|dialog| {
                displays_text_containing(dialog.upcast_ref(), "Permission to add files unknown: 1")
                    && displays_text_containing(dialog.upcast_ref(), "Export")
            })
        },
    );
    window.visible_dialog().unwrap().close();
    pump_until("recovery explanation closed", || {
        window.visible_dialog().is_none()
    });
    assert_eq!(
        service.response.lock().unwrap().accounts[0].failed_uploads,
        1
    );

    for outcome in ["cancel", "changed", "queue"] {
        click("Keep both copies", "keep-both-check-selected");
        pump_until("preview before queuing", || {
            window
                .visible_dialog()
                .is_some_and(|d| button(d.upcast_ref(), "Recheck and queue").is_some())
        });
        let dialog = window.visible_dialog().unwrap();
        assert!(displays_text_containing(
            dialog.upcast_ref(),
            "Passed preliminary checks: 1"
        ));
        assert!(
            !requests().iter().any(
                |r| r.starts_with("keep-both-selected ") || r.starts_with("keep-both-confirm ")
            )
        );
        if outcome == "changed" {
            let original = ui.current().unwrap();
            let mut other = original.clone();
            other.accounts[0].collection_id = "other".into();
            ui.render(other);
            button(dialog.upcast_ref(), "Recheck and queue")
                .unwrap()
                .emit_clicked();
            pump_until("stale preview closed", || window.visible_dialog().is_none());
            ui.render(original);
        } else if outcome == "queue" {
            button(dialog.upcast_ref(), "Recheck and queue")
                .unwrap()
                .emit_clicked();
        } else {
            button(dialog.upcast_ref(), "Cancel")
                .unwrap()
                .emit_clicked();
            pump_until("preview cancelled", || window.visible_dialog().is_none());
            assert_eq!(
                service.response.lock().unwrap().accounts[0].failed_uploads,
                1
            );
        }
    }
    pump_until("failed saves have left the original card", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].mounted && v.accounts[0].failed_uploads == 0)
    });
    assert_eq!(requests().len(), 10);
    let sent = requests();
    let raw = sent
        .last()
        .unwrap()
        .strip_prefix("keep-both-confirm ")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(raw).unwrap(),
        serde_json::json!({"selection":expected,"revision":vec![42;32]})
    );

    // The tray notice must match what the session bus actually says, not what
    // the machine running the test happens to have. A developer's desktop has a
    // tray host and CI's bare X server does not, and asserting either one made
    // this a test of the environment: written assuming a host, it failed on CI
    // for being right. So the expectation is asked for rather than assumed, the
    // same way the window asks.
    const NOTICE: &str = "No tray icon: this desktop has no tray. On GNOME, install the \
                          AppIndicator extension; most other desktops provide one.";
    let host = runtime.block_on(cirrove_desktop::tray::host_present());
    let expected = cirrove_desktop::tray::notice_when(host);
    pump_until("the tray notice settles", || {
        displays_text(window.upcast_ref(), NOTICE) == expected
    });
    assert_eq!(
        displays_text(window.upcast_ref(), NOTICE),
        expected,
        "the bus says host_present={host:?}, so the notice should be shown={expected}"
    );

    // Every button that is only an icon has a name: the tooltip a pointer
    // shows and, set from the same words, the label a screen reader says.
    let nameless: Vec<String> = icon_only_buttons(window.upcast_ref())
        .into_iter()
        .filter(|(w, _)| w.tooltip_text().is_none_or(|t| t.is_empty()))
        .map(|(_, icon)| icon)
        .collect();
    assert!(
        nameless.is_empty(),
        "icon-only buttons without a name: {nameless:?}"
    );
    assert!(
        !icon_only_buttons(window.upcast_ref()).is_empty(),
        "the check saw the icon buttons at all"
    );

    // A drive can be connected from the window; with nothing filled in there
    // is nothing to sign in with yet.
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
    pump_until("connect dialog", || {
        button(window.upcast_ref(), "Sign in with Microsoft").is_some()
    });
    assert!(
        !button(window.upcast_ref(), "Sign in with Microsoft")
            .unwrap()
            .is_sensitive(),
        "sign-in must wait for a connection name and folder"
    );
    let expected_prefill =
        if cirrove_auth::microsoft::default_client_id() == "00000000-0000-4000-8000-000000000010" {
            ""
        } else {
            "00000000-0000-4000-8000-000000000010"
        };
    assert_eq!(
        entry_row(window.upcast_ref(), "Application (client) ID (optional)")
            .expect("optional Microsoft client ID row")
            .text(),
        expected_prefill,
        "a saved custom Microsoft client ID is prefilled for subsequent connections"
    );
    assert!(!displays_text_containing(
        window.upcast_ref(),
        "account-wide Drive access"
    ));

    let library =
        entry_row(window.upcast_ref(), "Drive ID (optional)").expect("Microsoft drive selection");
    assert!(library.is_visible() && library.text().is_empty());
    library.set_text("https://example.invalid/library");
    assert!(library.has_css_class("error"));
    library.set_text("b!example-library");
    assert!(!library.has_css_class("error"));
    let selector = provider_selector(window.upcast_ref()).expect("provider selector is reachable");
    selector.set_selected(1);
    pump_until("Google sign-in choice", || {
        button(window.upcast_ref(), "Sign in with Google").is_some()
            && displays_text_containing(window.upcast_ref(), "account-wide Drive access")
    });
    assert!(button(window.upcast_ref(), "Sign in with Microsoft").is_none());
    assert!(!library.is_visible());
    assert!(displays_text_containing(
        window.upcast_ref(),
        "account-wide Drive access"
    ));
    assert!(displays_text_containing(window.upcast_ref(), "stay local"));
    let drive_name = entry_row(window.upcast_ref(), "Name").unwrap();
    drive_name.set_text("Not a valid name");
    assert!(displays_text_containing(
        window.upcast_ref(),
        "Use up to 48 characters"
    ));
    assert!(
        !button(window.upcast_ref(), "Sign in with Google")
            .unwrap()
            .is_sensitive()
    );
    drive_name.set_text("GooglePreview");
    assert!(!displays_text_containing(
        window.upcast_ref(),
        "Use up to 48 characters"
    ));
    pump_until("built-in Google app is ready", || {
        button(window.upcast_ref(), "Sign in with Google")
            .is_some_and(|button| button.is_sensitive())
    });
    assert!(
        button(window.upcast_ref(), "Sign in with Google")
            .unwrap()
            .is_sensitive(),
        "a first Google connection needs no client JSON"
    );
    assert!(displays_text(
        window.upcast_ref(),
        "Use another Google OAuth app"
    ));
    assert!(displays_text(
        window.upcast_ref(),
        "Using the Cirrove Google app (approved testers only for now)"
    ));
    assert!(!displays_text(
        window.upcast_ref(),
        "Application (client) ID (optional)"
    ));
    assert!(!displays_text(window.upcast_ref(), "Tenant (optional)"));
    if let Some(path) = std::env::var_os("CIRROVE_GOOGLE_DIALOG_SNAPSHOT") {
        // Let the dialog's slide transition finish before rendering its pixels.
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        let node = snapshot.to_node().expect("dialog render node");
        let renderer = window.renderer().expect("dialog renderer");
        renderer
            .render_texture(&node, None)
            .save_to_png(Path::new(&path))
            .expect("save Google dialog screenshot");
    }
    let changes = action_row(window.upcast_ref(), "Allow changes")
        .unwrap()
        .downcast::<adw::SwitchRow>()
        .unwrap();
    changes.set_active(true);
    let name = entry_row(window.upcast_ref(), "Name").unwrap();
    name.set_text("");
    selector.set_selected(3);
    pump_until("Dropbox sign-in choice", || {
        button(window.upcast_ref(), "Sign in with Dropbox").is_some()
    });
    let sign_in = button(window.upcast_ref(), "Sign in with Dropbox").unwrap();
    assert_eq!(name.text(), "Dropbox");
    let guide = button(window.upcast_ref(), "Setup guide")
        .unwrap()
        .downcast::<gtk::LinkButton>()
        .unwrap();
    assert!(guide.uri().ends_with("/docs/dropbox.md"));
    assert!(
        !changes.is_active(),
        "Dropbox requires its own write opt-in"
    );
    assert!(!displays_text(
        window.upcast_ref(),
        "Application (client) ID (optional)"
    ));
    assert!(!displays_text(window.upcast_ref(), "Tenant (optional)"));
    assert!(!displays_text(window.upcast_ref(), "Dropbox app key"));
    assert!(!displays_text_containing(window.upcast_ref(), "localhost"));
    let configured = (cirrove_auth::AppRegistration::Dropbox {
        client_id: cirrove_auth::dropbox::default_client_id().into(),
    })
    .validate()
    .is_ok();
    assert_eq!(sign_in.is_sensitive(), configured);
    assert_eq!(changes.is_visible(), configured);
    if configured {
        changes.set_active(true);
        assert!(changes.is_active());
        assert!(sign_in.is_sensitive());
    }
    assert!(displays_text_containing(
        window.upcast_ref(),
        if configured {
            "Approve access in your browser."
        } else {
            "Dropbox sign-in is unavailable in this build."
        }
    ));

    selector.set_selected(0);
    pump_until("Microsoft choice preserved", || {
        button(window.upcast_ref(), "Sign in with Microsoft").is_some()
    });
    assert!(name.text().is_empty());
    assert!(library.is_visible());
    assert_eq!(library.text(), "b!example-library");
    assert!(guide.uri().ends_with("/docs/onedrive-setup.md"));
    assert!(!changes.is_active());
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn a_second_google_account_reuses_the_app_and_receives_a_default_folder() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    let account = &mut settings.accounts[0];
    account.registration = cirrove_auth::AppRegistration::Google {
        client_id: "123-fixture.apps.googleusercontent.com".into(),
    };
    account.access = cirrove_auth::AccessMode::ReadWrite;
    account.identity.tenant_id.clear();
    account.drive.drive_type = "my_drive".into();
    account.root_id = account.drive.id.clone();
    settings.validate().unwrap();
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].provider = "googledrive".into();
    let service = fake_service(&runtime, temp.path(), status);
    let app = application("ReuseGoogleApp");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("existing Google account", || {
        ui.current().is_some_and(|view| !view.accounts.is_empty())
    });
    let window = ui.window.upgrade().unwrap();
    expand_all(window.upcast_ref());
    pump_until("Google account row", || {
        action_row(window.upcast_ref(), "Google account").is_some()
            && button(window.upcast_ref(), "Make read-only").is_some()
    });
    assert!(action_row(window.upcast_ref(), "Google account").is_some());
    let restrict = button(window.upcast_ref(), "Make read-only").unwrap();
    assert!(
        restrict
            .tooltip_text()
            .is_some_and(|text| text.contains("Google Account"))
    );
    restrict.emit_clicked();
    pump_until("Google re-sign-in notice", || {
        button(window.upcast_ref(), "Continue to Google").is_some()
    });
    assert!(displays_text_containing(
        window.upcast_ref(),
        "Drive files across your account"
    ));
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    pump_until("Google re-sign-in cancelled", || {
        button(window.upcast_ref(), "Continue to Google").is_none()
    });
    // Only the overview has the Google registration during this synchronous
    // click. Opening the form must not read accounts.json again on GTK.
    write_settings(&state, &cirrove_service::accounts::Settings::default());
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
    write_settings(&state, &settings);
    pump_until("connect dialog", || {
        entry_row(window.upcast_ref(), "Name").is_some()
    });
    entry_row(window.upcast_ref(), "Name")
        .unwrap()
        .set_text("Calista");
    provider_selector(window.upcast_ref())
        .unwrap()
        .set_selected(1);
    pump_until("reused Google app", || {
        button(window.upcast_ref(), "Sign in with Google")
            .is_some_and(|button| button.is_sensitive())
    });
    let folder = action_row(window.upcast_ref(), "Folder in Files").unwrap();
    assert!(
        folder
            .subtitle()
            .is_some_and(|subtitle| subtitle.ends_with("/Cloud/Cirrove-Calista"))
    );
    assert!(displays_text(
        window.upcast_ref(),
        "Using the Google app from an existing connection"
    ));
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn microsoft_connect_uses_builtin_app_by_default_and_validates_custom_overrides() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    for account in &mut settings.accounts {
        account.registration = cirrove_auth::AppRegistration::Microsoft {
            client_id: cirrove_auth::microsoft::default_client_id().into(),
            authority: "common".into(),
        };
    }
    settings.validate().unwrap();
    write_settings(&state, &settings);
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    let app = application("BuiltinMicrosoftConnect");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("existing builtin Microsoft account", || {
        ui.current().is_some_and(|view| !view.accounts.is_empty())
    });
    let window = ui.window.upgrade().unwrap();
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
    pump_until("connect dialog", || {
        button(window.upcast_ref(), "Sign in with Microsoft").is_some()
    });
    let sign_in = button(window.upcast_ref(), "Sign in with Microsoft").unwrap();
    assert!(
        !sign_in.is_sensitive(),
        "sign-in still waits for a valid connection name"
    );
    let expected_marker = if cirrove_auth::microsoft::uses_public_client_id() {
        "cirrove.org"
    } else {
        cirrove_auth::microsoft::default_client_id()
    };
    assert!(displays_text_containing(
        window.upcast_ref(),
        expected_marker
    ));
    let client = entry_row(window.upcast_ref(), "Application (client) ID (optional)")
        .expect("optional Microsoft client ID row");
    let tenant =
        entry_row(window.upcast_ref(), "Tenant (optional)").expect("optional Microsoft tenant row");
    assert!(
        client.text().is_empty(),
        "accounts using the built-in default keep the optional client ID row blank"
    );
    assert_eq!(tenant.text(), "common");

    let name = entry_row(window.upcast_ref(), "Name").unwrap();
    name.set_text("OneDrive");
    assert!(
        sign_in.is_sensitive(),
        "selecting OneDrive and entering a valid Name must enable Sign in with Microsoft immediately"
    );

    client.set_text("not-a-uuid");
    assert!(client.has_css_class("error"));
    assert!(
        !sign_in.is_sensitive(),
        "an invalid non-UUID custom client ID must disable Sign in with Microsoft"
    );

    client.set_text("");
    assert!(!client.has_css_class("error"));
    assert!(
        sign_in.is_sensitive(),
        "clearing the custom client ID must re-enable Sign in with Microsoft"
    );

    client.set_text("00000000-0000-4000-8000-000000000042");
    assert!(!client.has_css_class("error"));
    assert!(
        sign_in.is_sensitive(),
        "entering a valid custom UUID client ID must re-enable Sign in with Microsoft"
    );

    tenant.set_text("https://evil.invalid");
    assert!(tenant.has_css_class("error"));
    assert!(
        !sign_in.is_sensitive(),
        "an invalid custom tenant must disable Sign in with Microsoft"
    );

    tenant.set_text("");
    assert!(!tenant.has_css_class("error"));
    assert!(
        sign_in.is_sensitive(),
        "a blank tenant must fall back to common and re-enable Sign in with Microsoft"
    );

    tenant.set_text("organizations");
    assert!(!tenant.has_css_class("error"));
    assert!(sign_in.is_sensitive());

    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn with_connect_dialog(scenario: &str, check: impl FnOnce(&gtk::Widget)) {
    with_connect_capabilities(scenario, cirrove_service::Capabilities::current(), check);
}

fn with_connect_capabilities(
    scenario: &str,
    capabilities: cirrove_service::Capabilities,
    check: impl FnOnce(&gtk::Widget),
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    write_settings(&state, &sample.settings.unwrap());
    let service =
        fake_service_with_capabilities(&runtime, temp.path(), sample.status.unwrap(), capabilities);
    let app = application(scenario);
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("window", || ui.current().is_some());
    let window = ui.window.upgrade().unwrap();
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
    pump_until("connect dialog", || {
        button(window.upcast_ref(), "Sign in with Microsoft").is_some()
    });
    check(window.upcast_ref());
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn sharepoint_site_url_validates_and_excludes_a_drive_id() {
    with_connect_dialog("SharePointConnect", |window| {
        let selector = provider_selector(window).unwrap();
        let sign_in = button(window, "Sign in with Microsoft").unwrap();
        let drive = entry_row(window, "Drive ID (optional)").unwrap();
        let site =
            entry_row(window, "SharePoint site URL (optional)").expect("SharePoint site row");
        entry_row(window, "Name").unwrap().set_text("Engineering");
        assert!(site.is_visible() && site.text().is_empty());
        assert!(sign_in.is_sensitive());

        for invalid in [
            "http://contoso.sharepoint.com/sites/Engineering",
            "https://contoso.sharepoint.com/sites/a/b",
        ] {
            site.set_text(invalid);
            assert!(site.has_css_class("error"));
            assert!(!sign_in.is_sensitive());
        }
        let url = "https://contoso.sharepoint.com/sites/Engineering";
        site.set_text(url);
        assert!(!site.has_css_class("error"));
        assert!(sign_in.is_sensitive());

        let conflict = "Enter either a drive ID or a SharePoint site URL, not both.";
        drive.set_text("b!example-library");
        assert!(site.has_css_class("error"));
        assert!(displays_text(window, conflict));
        assert!(!sign_in.is_sensitive());
        for provider in [1, 3] {
            selector.set_selected(provider);
            assert!(!site.is_visible() && !drive.is_visible());
            assert!(!displays_text(window, conflict));
            assert!(sign_in.is_sensitive());
        }
        selector.set_selected(0);
        assert!(site.is_visible() && site.has_css_class("error"));
        assert!(!sign_in.is_sensitive());
        drive.set_text("");
        assert!(!site.has_css_class("error"));
        assert!(!displays_text(window, conflict));
        assert!(sign_in.is_sensitive());
        drive.set_text("b!example-library");
        assert!(!sign_in.is_sensitive());
        site.set_text("");
        assert!(!site.has_css_class("error"));
        assert!(sign_in.is_sensitive());
    });
}

fn dropbox_share_card_offers_both_access_changes() {
    use cirrove_auth::AccessMode::{ReadOnly, ReadWrite};
    let app = application("DropboxShareAccess");
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    for (access, label) in [(ReadOnly, "Allow changes"), (ReadWrite, "Make read-only")] {
        let mut sample = demo::snapshot().unwrap();
        let accounts = &mut sample.settings.as_mut().unwrap().accounts;
        accounts.truncate(1);
        accounts[0].registration = cirrove_auth::AppRegistration::Dropbox {
            client_id: cirrove_auth::dropbox::default_client_id().into(),
        };
        accounts[0].drive.drive_type = "dropbox_shared_folder".into();
        accounts[0].access = access;
        sample.status.as_mut().unwrap().accounts[0].provider = "dropbox".into();
        ui.render(cirrove_desktop::model::Overview::from_snapshot(sample));
        pump_until(label, || {
            expand_all(window.upcast_ref());
            button(window.upcast_ref(), label).is_some_and(|b| b.is_sensitive())
        });
        // A legacy writable connection needs a way to request sharing scopes
        // without downgrading or removing the mount first.
        assert_eq!(
            button(window.upcast_ref(), "Sign in again").is_some_and(|b| b.is_sensitive()),
            access == ReadWrite
        );
    }
    window.close();
}

fn dropbox_shared_folders_on_older_services_stay_read_only() {
    let mut capabilities = cirrove_service::Capabilities::current();
    capabilities
        .capabilities
        .remove(cirrove_service::DROPBOX_WRITABLE_MOUNTED_SHARES_CAPABILITY);
    with_connect_capabilities("DropboxReadOnlyShare", capabilities, |window| {
        provider_selector(window).unwrap().set_selected(3);
        let switch = |title| {
            action_row(window, title)
                .unwrap()
                .downcast::<adw::SwitchRow>()
                .unwrap()
        };
        let changes = switch("Allow changes");
        let shared = switch("Connect a Dropbox shared folder");
        assert!(shared.is_visible() && shared.is_sensitive());
        assert!(changes.is_sensitive());
        changes.set_active(true);
        shared.set_active(true);
        assert!(!changes.is_sensitive() && !changes.is_active());
        assert!(
            button(window, "Sign in with Dropbox")
                .unwrap()
                .is_sensitive()
        );
        shared.set_active(false);
        assert!(changes.is_sensitive() && !changes.is_active());
    });
}

fn personal_keep_both_previews_destination_and_confirms_revision() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].drive.drive_type = "personal".into();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].failed_uploads = 1;
    let service = fake_service(&runtime, temp.path(), status);
    let app = application("PersonalKeepBoth");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    let window = ui.window.upgrade().unwrap();
    let keep = || button(window.upcast_ref(), "Keep both copies");
    pump_until("personal recovery action", || {
        expand_all(window.upcast_ref());
        keep().is_some_and(|b| b.is_sensitive())
    });
    keep().unwrap().emit_clicked();
    let requests = || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("keep-both"))
            .cloned()
            .collect::<Vec<_>>()
    };
    pump_until("first recovery request", || !requests().is_empty());
    assert!(requests()[0].starts_with("keep-both-check-selected "));
    pump_until("destination preview", || {
        window
            .visible_dialog()
            .is_some_and(|dialog| button(dialog.upcast_ref(), "Recheck and queue").is_some())
    });
    let dialog = window.visible_dialog().unwrap();
    assert!(displays_text_containing(
        dialog.upcast_ref(),
        "Check destination folders"
    ));
    assert!(!displays_text_containing(
        dialog.upcast_ref(),
        "folder permissions"
    ));
    assert_eq!(requests().len(), 1);
    button(dialog.upcast_ref(), "Recheck and queue")
        .unwrap()
        .emit_clicked();
    pump_until("revision-bound confirmation", || requests().len() == 2);
    let sent = requests();
    let check: serde_json::Value =
        serde_json::from_str(sent[0].strip_prefix("keep-both-check-selected ").unwrap()).unwrap();
    let confirm: serde_json::Value =
        serde_json::from_str(sent[1].strip_prefix("keep-both-confirm ").unwrap()).unwrap();
    assert_eq!(
        confirm,
        serde_json::json!({"selection":check, "revision":vec![42;32]})
    );
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn icloud_keep_both_dispatches_one_click_selected_mount_recovery() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].registration = cirrove_auth::AppRegistration::ICloud;
    settings.accounts[0].identity.tenant_id.clear();
    settings.accounts[0].identity.graph_user_id.clear();
    settings.accounts[0].drive.id = "drive".into();
    settings.accounts[0].drive.name = "iCloud Drive".into();
    settings.accounts[0].drive.drive_type = "icloud_drive".into();
    settings.accounts[0].drive.web_url = "https://www.icloud.com/iclouddrive/".into();
    settings.accounts[0].root_id = "FOLDER::com.apple.CloudDocs::root".into();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    settings.validate().unwrap();
    write_settings(&state, &settings);

    let mut status = sample.status.unwrap();
    status.accounts[0].provider = "icloud".into();
    status.accounts[0].tenant.clear();
    status.accounts[0].drive_id = "drive".into();
    status.accounts[0].drive = "iCloud Drive".into();
    status.accounts[0].root_id = "FOLDER::com.apple.CloudDocs::root".into();
    status.accounts[0].writable_mount = Some(true);
    // 1 ordinary FileBytes conflict + 1 native PACKAGE conflict that remains local.
    status.accounts[0].failed_uploads = 2;

    assert_eq!(
        cirrove_service::Capabilities::current()
            .capabilities
            .get(cirrove_service::ICLOUD_KEEP_BOTH_CHECK_CAPABILITY),
        Some(&1)
    );

    // An older un-restarted daemon omitting `icloud-keep-both-check` must keep
    // iCloud "Keep both copies" disabled while retaining Try again / Discard.
    {
        let legacy_dir = temp.path().join("legacy");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let mut legacy_caps = cirrove_service::Capabilities::current();
        legacy_caps
            .capabilities
            .remove(cirrove_service::ICLOUD_KEEP_BOTH_CHECK_CAPABILITY);
        let mut legacy_status = status.clone();
        legacy_status.accounts[0].stuck_changes = 1;
        let legacy_service =
            fake_service_with_capabilities(&runtime, &legacy_dir, legacy_status, legacy_caps);
        let legacy_app = application("ICloudLegacyKeepBothGated");
        let legacy_ui = Window::new(
            &legacy_app,
            Backend::Live {
                runtime: runtime.handle().clone(),
                state: state.clone(),
                socket: legacy_service.socket.clone(),
            },
        );
        let legacy_window = legacy_ui.window.upgrade().unwrap();
        pump_until("legacy iCloud status loaded", || {
            expand_all(legacy_window.upcast_ref());
            button(legacy_window.upcast_ref(), "Discard").is_some_and(|b| b.is_sensitive())
                && button(legacy_window.upcast_ref(), "Keep both copies").is_some()
        });
        let legacy_keep = button(legacy_window.upcast_ref(), "Keep both copies").unwrap();
        assert!(
            legacy_keep.is_visible() && !legacy_keep.is_sensitive(),
            "Keep both copies must stay insensitive on a legacy daemon lacking icloud-keep-both-check"
        );
        legacy_ui.keep_both_saves(&settings.accounts[0].id);
        assert!(
            !legacy_service
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.starts_with("keep-both")),
            "keep_both_saves must never dispatch to a legacy daemon lacking icloud-keep-both-check"
        );
        legacy_window.close();
        legacy_service.task.abort();
    }

    let service = fake_service(&runtime, temp.path(), status);
    let app = application("ICloudOneClickKeepBoth");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    let window = ui.window.upgrade().unwrap();
    let keep = || button(window.upcast_ref(), "Keep both copies");
    pump_until("iCloud recovery action", || {
        expand_all(window.upcast_ref());
        keep().is_some_and(|b| b.is_sensitive())
    });
    assert!(
        ui.current()
            .is_some_and(|view| view.accounts[0].provider_id == "icloud")
    );

    keep().unwrap().emit_clicked();
    let requests = || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("keep-both"))
            .cloned()
            .collect::<Vec<_>>()
    };
    pump_until("single-click keep-both-selected dispatch", || {
        !requests().is_empty()
    });
    assert_eq!(requests().len(), 1);
    assert!(
        requests()[0].starts_with("keep-both-selected "),
        "unexpected recovery verb: {:?}",
        requests()
    );
    assert!(
        window.visible_dialog().is_none(),
        "iCloud Keep both copies must execute in 1 click without a 2-step preview modal"
    );
    let payload: serde_json::Value =
        serde_json::from_str(requests()[0].strip_prefix("keep-both-selected ").unwrap()).unwrap();
    assert_eq!(payload["provider"], "icloud");
    assert_eq!(payload["drive"], "drive");
    assert_eq!(payload["root"], "FOLDER::com.apple.CloudDocs::root");

    pump_until(
        "partial-skip toast for retained native package save",
        || {
            displays_text_containing(
                window.upcast_ref(),
                "Copies queued for upload: 1. 1 saves remain local.",
            )
        },
    );

    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn dropbox_shared_folders_allow_explicit_write_access() {
    with_connect_dialog("DropboxSharedConnect", |window| {
        let selector = provider_selector(window).unwrap();
        let switch = |title| {
            action_row(window, title)
                .unwrap()
                .downcast::<adw::SwitchRow>()
                .unwrap()
        };
        let changes = switch("Allow changes");
        changes.set_active(true);
        selector.set_selected(3);
        let shared = switch("Connect a Dropbox shared folder");
        assert!(shared.is_visible() && shared.is_sensitive());
        assert!(!shared.is_active() && !changes.is_active());
        shared.set_active(true);
        assert!(
            changes.is_visible() && changes.is_sensitive(),
            "shared folders must offer Allow changes"
        );
        assert!(!changes.is_active(), "shared folders start read-only");
        changes.set_active(true);
        assert!(changes.is_active());
        assert!(
            button(window, "Sign in with Dropbox")
                .unwrap()
                .is_sensitive()
        );
        selector.set_selected(0);
        selector.set_selected(3);
        assert!(!shared.is_active() && !changes.is_active());
    });
}

fn nextcloud_connect_requires_https_and_defaults_to_read_only() {
    with_connect_dialog("NextcloudConnect", |window| {
        entry_row(window, "Name").unwrap().set_text("NextcloudTest");
        let selector = provider_selector(window).unwrap();
        let providers = selector
            .model()
            .unwrap()
            .downcast::<gtk::StringList>()
            .unwrap();
        let nextcloud = (0..providers.n_items())
            .find(|index| providers.string(*index).as_deref() == Some("Nextcloud"))
            .unwrap();
        selector.set_selected(nextcloud);
        pump_until("Nextcloud fields", || {
            button(window, "Sign in to Nextcloud").is_some()
        });
        let sign_in = button(window, "Sign in to Nextcloud").unwrap();
        assert!(!sign_in.is_sensitive());
        let server = entry_row(window, "Nextcloud server URL").unwrap();
        assert!(server.is_visible());
        let changes = action_row(window, "Allow changes")
            .unwrap()
            .downcast::<adw::SwitchRow>()
            .unwrap();
        assert!(changes.is_visible());
        assert!(!changes.is_active(), "Nextcloud starts read-only");
        changes.set_active(true);
        assert!(changes.is_active(), "the user can explicitly allow writes");
        server.set_text("http://cloud.example.invalid/nextcloud");
        assert!(!sign_in.is_sensitive());
        server.set_text("https://cloud.example.invalid/nextcloud");
        pump_until("Nextcloud sign-in ready", || sign_in.is_sensitive());
        selector.set_selected(0);
        changes.set_active(true);
        selector.set_selected(nextcloud);
        assert!(
            !changes.is_active(),
            "the opt-in must be selected for Nextcloud itself"
        );
    });
}

fn icloud_connect_defaults_read_only_and_requires_explicit_write_selection() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    write_settings(&state, &sample.settings.unwrap());
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    let app = application("ICloudConnect");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("window", || ui.current().is_some());
    let window = ui.window.upgrade().unwrap();
    if std::env::var_os("CIRROVE_ICLOUD_CONNECT_ACCESS_SNAPSHOT").is_some() {
        window.set_default_size(800, 1100);
    }
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
    pump_until("connect dialog", || {
        entry_row(window.upcast_ref(), "Name").is_some()
    });
    entry_row(window.upcast_ref(), "Name")
        .unwrap()
        .set_text("iCloudTest");
    provider_selector(window.upcast_ref())
        .unwrap()
        .set_selected(2);
    pump_until("iCloud fields", || {
        button(window.upcast_ref(), "Sign in to iCloud").is_some()
    });
    let sign_in = button(window.upcast_ref(), "Sign in to iCloud").unwrap();
    assert!(!sign_in.is_sensitive());
    assert!(entry_row(window.upcast_ref(), "Apple Account email").is_some());
    assert!(entry_row(window.upcast_ref(), "Apple Account password").is_some());
    let changes = action_row(window.upcast_ref(), "Allow changes")
        .unwrap()
        .downcast::<adw::SwitchRow>()
        .unwrap();
    assert!(changes.is_visible());
    assert!(!changes.is_active(), "iCloud starts read-only");
    changes.set_active(true);
    assert!(
        changes.is_active(),
        "ordinary writes require an explicit choice"
    );
    provider_selector(window.upcast_ref())
        .unwrap()
        .set_selected(1);
    changes.set_active(true);
    provider_selector(window.upcast_ref())
        .unwrap()
        .set_selected(2);
    assert!(
        !changes.is_active(),
        "another provider's enabled switch is not an iCloud opt-in"
    );
    assert!(displays_text_containing(
        window.upcast_ref(),
        "not by a narrower Apple permission"
    ));
    assert!(displays_text_containing(
        window.upcast_ref(),
        "native document packages remain protected"
    ));
    entry_row(window.upcast_ref(), "Apple Account email")
        .unwrap()
        .set_text("person@example.invalid");
    entry_row(window.upcast_ref(), "Apple Account password")
        .unwrap()
        .set_text("synthetic-password");
    pump_until("iCloud sign-in ready", || sign_in.is_sensitive());
    let folder = action_row(window.upcast_ref(), "Folder in Files").unwrap();
    assert!(
        folder
            .subtitle()
            .is_some_and(|subtitle| subtitle.ends_with("/Cloud/Cirrove-iCloudTest"))
    );
    recovery_snapshot(&window, "CIRROVE_ICLOUD_CONNECT_ACCESS_SNAPSHOT");
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn icloud_access_dialog_captures_intent_and_cancel_preserves_account() {
    for explicit_write in [false, true] {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        cirrove_service::private_dir(&state).unwrap();
        let mut sample = demo::snapshot().unwrap();
        let account = &mut sample.settings.as_mut().unwrap().accounts[0];
        account.registration = cirrove_auth::AppRegistration::ICloud;
        account.identity.tenant_id.clear();
        account.identity.graph_user_id.clear();
        account.drive.id = "drive".into();
        account.drive.drive_type = "icloud_drive".into();
        account.drive.name = "iCloud Drive".into();
        account.root_id = cirrove_icloud::ROOT_ID.into();
        account.access = cirrove_auth::AccessMode::ReadOnly;
        let id = account.id.clone();
        sample.status.as_mut().unwrap().accounts[0].provider = "icloud".into();
        write_settings(&state, sample.settings.as_ref().unwrap());
        let before = std::fs::read(state.join("accounts.json")).unwrap();
        let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
        let app = application(if explicit_write {
            "ICloudExplicitAccess"
        } else {
            "ICloudPreserveAccess"
        });
        let ui = Window::new(
            &app,
            Backend::Live {
                runtime: runtime.handle().clone(),
                state: state.clone(),
                socket: service.socket.clone(),
            },
        );
        pump_until("iCloud account", || ui.current().is_some());
        let window = ui.window.upgrade().unwrap();
        if std::env::var_os("CIRROVE_ICLOUD_REAUTH_ACCESS_SNAPSHOT").is_some() {
            window.set_default_size(800, 800);
        }
        window.present();
        if explicit_write {
            ui.change_access(&id);
        } else {
            ui.sign_in(&id);
        }
        pump_until("native access dialog", || {
            entry_row(window.upcast_ref(), "Apple Account password").is_some()
        });
        let expected = if explicit_write {
            "will allow ordinary-file changes"
        } else {
            "will keep this drive read-only"
        };
        pump_until("native access policy rendered", || {
            displays_text_containing(window.upcast_ref(), "This is a local Cirrove policy")
        });
        assert!(displays_text_containing(window.upcast_ref(), expected));
        assert!(displays_text_containing(
            window.upcast_ref(),
            "not a narrower Apple permission"
        ));
        assert_eq!(std::fs::read(state.join("accounts.json")).unwrap(), before);
        if explicit_write {
            recovery_snapshot(&window, "CIRROVE_ICLOUD_REAUTH_ACCESS_SNAPSHOT");
        }
        window.visible_dialog().unwrap().close();
        pump_until("native dialog closed", || window.visible_dialog().is_none());
        assert_eq!(std::fs::read(state.join("accounts.json")).unwrap(), before);
        window.close();
        service.task.abort();
        runtime.shutdown_timeout(Duration::from_secs(1));
    }
}

fn sample_working_recovery() -> cirrove_service::journal::WorkingRecovery {
    serde_json::from_value(
        serde_json::json!({"file":"00000000-0000-4000-8000-000000000009",
        "generation":9,"name":"Working notes.txt","size":3,"recorded_size":3,"unlinked":false}),
    )
    .unwrap()
}
fn assert_picker_tab_cycle(
    window: &adw::ApplicationWindow,
    dropdown: &gtk::DropDown,
    cancel_label: &str,
    save_label: &str,
) {
    let dialog = window.visible_dialog().expect("visible recovery picker");
    let cancel = button(dialog.upcast_ref(), cancel_label).expect("picker cancel button");
    let save = button(dialog.upcast_ref(), save_label).expect("picker save button");
    let root = dialog.root().unwrap().downcast::<gtk::Window>().unwrap();
    let is_dropdown =
        |w: &gtk::Widget| w == dropdown.upcast_ref::<gtk::Widget>() || w.is_ancestor(dropdown);
    let _ = save.grab_focus();
    assert!(save.is_focus());
    for dir in [
        gtk::DirectionType::TabForward,
        gtk::DirectionType::TabBackward,
    ] {
        let (mut saw_drop, mut saw_cancel, mut saw_save) = (false, false, false);
        for step in 0..4 {
            let before = gtk::prelude::RootExt::focus(&root).expect("focus before picker step");
            root.emit_move_focus(dir);
            let after = gtk::prelude::RootExt::focus(&root).expect("focus after picker step");
            assert_ne!(after, before, "picker {dir:?} stuck on step {step}");
            saw_drop |= is_dropdown(&after);
            saw_cancel |= after == cancel.clone().upcast::<gtk::Widget>();
            saw_save |= after == save.clone().upcast::<gtk::Widget>();
        }
        assert!(
            saw_drop && saw_cancel && saw_save,
            "picker {dir:?} missed controls: drop={saw_drop} cancel={saw_cancel} save={saw_save}"
        );
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::path::Path::new("/usr/bin/wtype").is_file()
    {
        pump_until("picker active for real keys", || root.is_active());
        let _ = save.grab_focus();
        assert!(save.is_focus());
        let send_real_tab = |backward: bool| {
            let before = gtk::prelude::RootExt::focus(&root).expect("focus before key");
            let mut child = Some(if backward {
                std::process::Command::new("/usr/bin/wtype")
                    .args(["-M", "shift", "-k", "ISO_Left_Tab", "-m", "shift"])
                    .spawn()
                    .expect("spawn wtype Shift+Tab")
            } else {
                std::process::Command::new("/usr/bin/wtype")
                    .args(["-k", "Tab"])
                    .spawn()
                    .expect("spawn wtype Tab")
            });
            let deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < deadline {
                while glib::MainContext::default().pending() {
                    glib::MainContext::default().iteration(false);
                }
                if let Some(proc_ref) = child.as_mut()
                    && proc_ref.try_wait().unwrap().is_some()
                {
                    child = None;
                }
                if child.is_none() && gtk::prelude::RootExt::focus(&root).as_ref() != Some(&before)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if let Some(mut proc_left) = child {
                let _ = proc_left.wait();
            }
            let tail = Instant::now() + Duration::from_millis(40);
            while Instant::now() < tail {
                while glib::MainContext::default().pending() {
                    glib::MainContext::default().iteration(false);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            let after = gtk::prelude::RootExt::focus(&root).expect("focus after key");
            assert_ne!(
                after,
                before,
                "picker real Wayland {} stuck on {:?}",
                if backward { "Shift+Tab" } else { "Tab" },
                before.type_().name()
            );
            after
        };
        for backward in [false, true] {
            let (mut saw_drop, mut saw_cancel, mut saw_save) = (false, false, false);
            for _ in 0..4 {
                let after = send_real_tab(backward);
                saw_drop |= is_dropdown(&after);
                saw_cancel |= after == cancel.clone().upcast::<gtk::Widget>();
                saw_save |= after == save.clone().upcast::<gtk::Widget>();
            }
            assert!(
                saw_drop && saw_cancel && saw_save,
                "picker real Wayland {} missed controls: drop={saw_drop} cancel={saw_cancel} save={saw_save}",
                if backward { "Shift+Tab" } else { "Tab" }
            );
        }
    }
}

fn find_css_ancestor(widget: &gtk::Widget, css: &str) -> Option<gtk::Widget> {
    let mut current = widget.parent();
    while let Some(w) = current {
        if w.css_name().as_str() == css {
            return Some(w);
        }
        current = w.parent();
    }
    None
}

fn assert_toast_fits_pill(window: &adw::ApplicationWindow, toast_label: &gtk::Label) {
    let (text_w, text_h) = toast_label.layout().pixel_size();
    let win_bounds = toast_label.compute_bounds(window).unwrap();
    assert!(
        !toast_label.layout().is_ellipsized()
            && no_added_hyphens(toast_label)
            && win_bounds.x() >= 0.0
            && win_bounds.x() + win_bounds.width() <= window.width() as f32 + 1.0,
        "toast ellipsized, hyphenated, or outside window: ellipsized={} bounds={win_bounds:?} win={}x{}",
        toast_label.layout().is_ellipsized(),
        window.width(),
        window.height()
    );
    assert!(
        text_w <= toast_label.width() + 2 && text_h <= toast_label.height() + 2,
        "toast text spills out of label allocation (N12): text={text_w}x{text_h} label={}x{} win={}x{}",
        toast_label.width(),
        toast_label.height(),
        window.width(),
        window.height()
    );
    let pill = find_css_ancestor(toast_label.upcast_ref(), "toast").expect("toast pill ancestor");
    let rect = toast_label.compute_bounds(&pill).unwrap();
    assert!(
        rect.x() >= 4.0
            && rect.y() >= 2.0
            && rect.x() + rect.width() <= pill.width() as f32 - 4.0
            && rect.y() + rect.height() <= pill.height() as f32 - 2.0,
        "toast label overflows toast pill box: rect={rect:?} pill={}x{}",
        pill.width(),
        pill.height()
    );
    let pw = pill.width().max(1) as usize;
    let ph = pill.height().max(1) as usize;
    let paintable = gtk::WidgetPaintable::new(Some(&pill));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, pw as f64, ph as f64);
    if let Some(node) = snapshot.to_node() {
        let texture = window.renderer().unwrap().render_texture(node, None);
        let mut dl = gtk::gdk::TextureDownloader::new(&texture);
        dl.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = dl.download_bytes();
        let rgba = bytes.as_ref();
        let x_left = (rect.x().floor().max(0.0) as usize)
            .saturating_sub(2)
            .min(pw - 1);
        let y_mid = (ph / 2).min(ph - 1);
        let y_top = ((rect.y().floor().max(0.0) as usize) + 2).min(ph - 1);
        let y_bot = ((rect.y() + rect.height()).ceil().max(0.0) as usize)
            .saturating_sub(3)
            .min(ph - 1);
        // libadwaita 1.5 renders translucent toast fills at 70% alpha (179),
        // while newer releases and HighContrast use higher alpha; compare top
        // and bottom corners against the pill's own mid-height fill alpha.
        let alpha_mid = rgba[y_mid * stride + x_left * 4 + 3];
        let alpha_top = rgba[y_top * stride + x_left * 4 + 3];
        let alpha_bot = rgba[y_bot * stride + x_left * 4 + 3];
        let min_corner_alpha = ((u16::from(alpha_mid) * 4) / 5) as u8;
        assert!(
            alpha_mid >= 120 && alpha_top >= min_corner_alpha && alpha_bot >= min_corner_alpha,
            "toast pill corner cuts across wrapped text (N11): rect={rect:?} pill={pw}x{ph} sample_x={x_left} mid={alpha_mid} y_top={y_top} (alpha={alpha_top}) y_bot={y_bot} (alpha={alpha_bot})"
        );
    }
}

fn recovery_snapshot(window: &adw::ApplicationWindow, variable: &str) {
    if let Ok(path) = std::env::var(variable) {
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let paintable = gtk::WidgetPaintable::new(Some(window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        window
            .renderer()
            .unwrap()
            .render_texture(snapshot.to_node().unwrap(), None)
            .save_to_png(Path::new(&path))
            .unwrap();
    }
}

fn recovery_progress_requires_the_matching_service_receipt() {
    recovery_progress_requires_the_matching_service_receipt_for_mode(false);
}
fn recovery_progress_requires_the_matching_service_receipt_for_mode(read_only: bool) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = if read_only {
        cirrove_auth::AccessMode::ReadOnly
    } else {
        cirrove_auth::AccessMode::ReadWrite
    };
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].local_recovery = read_only;
    let service = fake_service(&runtime, temp.path(), status);
    let app = application(if read_only {
        "ReadonlyRecoveryProgress"
    } else {
        "RecoveryProgress"
    });
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("recovery account", || {
        ui.current().is_some_and(|v| v.accounts[0].mounted)
    });
    let window = ui.window.upgrade().unwrap();
    window.present();
    let save: cirrove_service::recent::LocalChange = serde_json::from_value(serde_json::json!({
        "operation":"00000000-0000-4000-8000-000000000001", "sequence":1, "name":"Notes.txt", "state":"conflict", "size":3
    })).unwrap();
    let destination = temp.path().join("recovered.txt");
    for outcome in ["confirmed", "missing_receipt", "missing_job", "stopped"] {
        let with_receipt = outcome == "confirmed";
        service.response.lock().unwrap().accounts[0].jobs.clear();
        ui.export_saved_version(&id, save.clone(), destination.clone());
        pump_until("export progress", || {
            displays_text(window.upcast_ref(), "0 of 3 bytes copied")
        });
        {
            let mut status = service.response.lock().unwrap();
            let job = status.accounts[0]
                .jobs
                .iter_mut()
                .find(|j| j.id == "recovery-job")
                .unwrap();
            job.state = cirrove_service::jobs::JobState::Succeeded;
            job.bytes_done = 3;
            if outcome == "stopped" {
                job.state = cirrove_service::jobs::JobState::Stopped;
            }
            if with_receipt {
                job.export = Some(cirrove_service::journal::LocalExportReceipt {
                    operation: save.operation.unwrap(),
                    size: 3,
                    sha256: "a".repeat(64),
                    destination: destination.clone(),
                });
            }
            if outcome == "missing_job" {
                status.accounts[0].jobs.clear();
            }
        }
        pump_until("export result", || {
            displays_text_containing(
                window.upcast_ref(),
                if with_receipt {
                    "Verified copy saved to"
                } else {
                    "Export was not confirmed."
                },
            )
        });
        button(window.upcast_ref(), "Close").unwrap().emit_clicked();
        pump_until("export dialog dismissed", || {
            button(window.upcast_ref(), "Close").is_none()
        });
    }
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn recovery_filename() -> String {
    let count = if std::env::var_os("CIRROVE_RECOVERY_MAX_NAME").is_some() {
        16
    } else {
        6
    };
    format!("{}-final.odt", "QuarterlyReport".repeat(count))
}

fn recovery_picker_uses_bounded_local_history_without_cloud_mutation() {
    use cirrove_desktop::i18n::{self, fill, gettext};
    let german = std::env::var_os("CIRROVE_RECOVERY_GERMAN").is_some();
    if german {
        i18n::init();
        assert_eq!(
            gettext("Cancel"),
            "Abbrechen",
            "German catalogue is required"
        );
    }
    if let Ok(dpi) = std::env::var("CIRROVE_RECOVERY_TEXT_DPI") {
        let settings = gtk::Settings::default().unwrap();
        let dpi = dpi.parse::<i32>().unwrap() * 1024;
        settings.set_gtk_xft_dpi(dpi);
        assert_eq!(settings.gtk_xft_dpi(), dpi);
        eprintln!("recovery text DPI {}", settings.gtk_xft_dpi() / 1024);
    }
    let export = gettext("Save a local copy…");
    let caption = |name: &str, version: u64, size: u64| {
        fill(
            &gettext("{} — saved version {}, {} bytes"),
            &[name, &version.to_string(), &size.to_string()],
        )
    };
    let first = caption("Notes.txt", 1, 3);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    service.long_versions.store(true, Ordering::SeqCst);
    let app = application("RecoveryPicker");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("recovery account", || {
        ui.current().is_some_and(|view| {
            view.accounts
                .iter()
                .any(|c| c.id == id && c.mounted && c.writable)
        })
    });
    let window = ui.window.upgrade().unwrap();
    window.set_default_size(650, 530);
    window.present();
    expand_all(window.upcast_ref());
    pump_until("recovery button", || {
        button(window.upcast_ref(), &export).is_some()
    });
    button(window.upcast_ref(), &export).unwrap().emit_clicked();
    pump_until("saved generation picker", || {
        displays_text_containing(window.upcast_ref(), &first)
    });
    if german {
        assert!(displays_text_containing(
            window.upcast_ref(),
            "Lokale Änderungen wiederherstellen"
        ));
        assert!(displays_text_containing(
            window.upcast_ref(),
            "Arbeitsdateien können unvollständig sein."
        ));
    }
    let dropdown = mapped_labels(window.upcast_ref())
        .into_iter()
        .find(|label| label.text().as_str() == first)
        .unwrap()
        .ancestor(gtk::DropDown::static_type())
        .unwrap()
        .downcast::<gtk::DropDown>()
        .unwrap();
    let reasons = [
        gettext("Permission error"),
        gettext("Permission check failed before upload"),
        gettext("Upload failed"),
    ];
    let mut fits = true;
    for (index, version) in [(1, 3), (2, 2), (3, 4)] {
        dropdown.set_selected(index);
        let expected = caption(&recovery_filename(), version, version * 100);
        if german {
            assert!(expected.contains(&format!("Version {version}, {version}00 Bytes")));
        }
        let selected = || {
            mapped_labels(dropdown.upcast_ref())
                .into_iter()
                .find(|label| label.tooltip_text().as_deref() == Some(expected.as_str()))
        };
        let frames = Rc::new(Cell::new(0));
        let ticks = frames.clone();
        dropdown.add_tick_callback(move |_, _| {
            ticks.set(ticks.get() + 1);
            if ticks.get() >= 3 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        pump_until("selected recovery version visible", || {
            frames.get() >= 3 && selected().is_some_and(|label| label.width() > 0)
        });
        for (i, reason) in reasons.iter().enumerate() {
            assert_eq!(
                displays_text(window.upcast_ref(), reason),
                i + 1 == index as usize,
                "failure reason must follow the selected version {version}"
            );
        }
        if index == 2 {
            recovery_snapshot(&window, "CIRROVE_VERSION_SNAPSHOT");
        }
        let label = selected().unwrap();
        let layout = label.layout();
        let (w, h) = layout.pixel_size();
        let bounds = label.compute_bounds(&window).unwrap();
        eprintln!(
            "recovery version {version} high_contrast={} window={}x{} label={}x{} text={w}x{h} ellipsis={}",
            adw::StyleManager::default().is_high_contrast(),
            window.width(),
            window.height(),
            label.width(),
            label.height(),
            layout.is_ellipsized()
        );
        let within = |parent: &gtk::Widget| {
            let rect = label.compute_bounds(parent).unwrap();
            rect.y() >= -1.0
                && rect.y() + rect.height() <= parent.height() as f32 + 1.0
                && rect.x() >= -1.0
                && rect.x() + rect.width() <= parent.width() as f32 + 1.0
        };
        let detail = mapped_labels(window.upcast_ref())
            .into_iter()
            .find(|l| l.text().as_str() == reasons[index as usize - 1])
            .expect("selected failure detail");
        if let Some(viewport) = detail.ancestor(gtk::Viewport::static_type()) {
            let rect = detail.compute_bounds(&viewport).unwrap();
            assert!(
                rect.y() >= -1.0 && rect.y() + rect.height() <= viewport.height() as f32 + 1.0,
                "failure reason clipped for version {version}"
            );
        }
        let viewport = label.ancestor(gtk::Viewport::static_type());
        if let Some(scroll) = label
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            let _ = dropdown.grab_focus();
            assert!(
                !scroll.has_css_class("cirrove-dialog-scroll-focused"),
                "focusing the version dropdown must not outline the surrounding scroll container"
            );
        }
        eprintln!(
            "button={}x{} inside={} viewport={:?}",
            dropdown.width(),
            dropdown.height(),
            within(dropdown.upcast_ref()),
            viewport.as_ref().map(&within)
        );
        fits &= within(dropdown.upcast_ref()) && viewport.as_ref().is_none_or(within);
        assert!(
            no_added_hyphens(&label),
            "do not add hyphens to recovery filenames"
        );
        if std::env::var_os("CIRROVE_RECOVERY_MAX_NAME").is_some() {
            assert!(label.text().starts_with("QuarterlyReport"));
            assert!(
                label
                    .text()
                    .ends_with(&caption("-final.odt", version, version * 100))
            );
        } else {
            assert_eq!(label.text().as_str(), expected);
        }
        fits &= !layout.is_ellipsized()
            && w <= label.width() + 1
            && h <= label.height() + 1
            && bounds.x() >= -1.0
            && bounds.y() >= -1.0
            && bounds.x() + bounds.width() <= window.width() as f32 + 1.0
            && bounds.y() + bounds.height() <= window.height() as f32 + 1.0;
    }
    if german {
        assert!(window.width() <= 650, "German window exceeds 650 pixels");
    }
    assert!(fits, "the selected recovery version is truncated");
    dropdown.set_selected(0);
    assert!(
        reasons
            .iter()
            .all(|text| !displays_text(window.upcast_ref(), text)),
        "conflict must not inherit a failure from the previous selection"
    );
    assert_picker_tab_cycle(&window, &dropdown, &gettext("Cancel"), &export);
    assert!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("recent ") && line.contains("200"))
    );
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("keep-both")
                || line.starts_with("retry-stuck")
                || line.starts_with("discard-stuck")
                || line.starts_with("export-working ")
                || line.starts_with("export-save "))
    );
    if let Ok(path) = std::env::var("CIRROVE_RECOVERY_SNAPSHOT") {
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        let node = snapshot.to_node().unwrap();
        window
            .renderer()
            .unwrap()
            .render_texture(&node, None)
            .save_to_png(Path::new(&path))
            .unwrap();
    }
    button(window.upcast_ref(), &gettext("Cancel"))
        .unwrap()
        .emit_clicked();
    pump_until("picker dismissed before failed-first checks", || {
        window.visible_dialog().is_none()
    });
    service.failed_first.store(true, Ordering::SeqCst);
    let first_failed = caption(&recovery_filename(), 3, 300);
    let first_reason = gettext("Permission error");
    for (height, unavailable) in [(530, true), (420, false), (380, false), (340, false)] {
        service
            .working_supported
            .store(!unavailable, Ordering::SeqCst);
        window.set_visible(false);
        window.set_default_size(650, height);
        window.present();
        pump_until("window remapped for failed-first check", || {
            window.is_mapped() && window.height() > 0
        });
        button(window.upcast_ref(), &export).unwrap().emit_clicked();
        pump_until("failed-first picker visible", || {
            window.visible_dialog().is_some_and(|dlg| {
                displays_text(dlg.upcast_ref(), &first_reason)
                    && mapped_labels(dlg.upcast_ref())
                        .into_iter()
                        .any(|l| l.tooltip_text().as_deref() == Some(first_failed.as_str()))
            })
        });
        let dlg = window.visible_dialog().unwrap();
        let label = mapped_labels(dlg.upcast_ref())
            .into_iter()
            .find(|l| l.tooltip_text().as_deref() == Some(first_failed.as_str()))
            .unwrap();
        let drop = label
            .ancestor(gtk::DropDown::static_type())
            .unwrap()
            .downcast::<gtk::DropDown>()
            .unwrap();
        let frames = Rc::new(Cell::new(0));
        let ticks = frames.clone();
        drop.add_tick_callback(move |_, _| {
            ticks.set(ticks.get() + 1);
            if ticks.get() >= 5 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        pump_until("failed-first picker settled", || {
            frames.get() >= 5 && label.width() > 0 && drop.height() > 0
        });
        let detail = mapped_labels(dlg.upcast_ref())
            .into_iter()
            .find(|l| l.text().as_str() == first_reason)
            .expect("initial failure detail");
        let rect = label.compute_bounds(&drop).unwrap();
        let (_, text_h) = label.layout().pixel_size();
        let picker = drop.parent().expect("picker box");
        let drop_box = drop.compute_bounds(&picker).unwrap();
        let label_box = label.compute_bounds(&picker).unwrap();
        let detail_box = detail.compute_bounds(&picker).unwrap();
        assert!(
            rect.y() >= -1.0
                && rect.y() + rect.height() <= drop.height() as f32 + 1.0
                && rect.x() >= -1.0
                && rect.x() + rect.width() <= drop.width() as f32 + 1.0
                && text_h <= label.height() + 1,
            "initial picker label overflows dropdown at height={height} unavailable={unavailable}: rect={rect:?} text_h={text_h} label_h={} drop={}x{}",
            label.height(),
            drop.width(),
            drop.height()
        );
        assert!(
            label_box.y() + label_box.height() <= detail_box.y() + 1.0
                && drop_box.y() + drop_box.height() <= detail_box.y() + 1.0,
            "initial picker label overlaps failure reason at height={height} unavailable={unavailable}: label={label_box:?} drop={drop_box:?} detail={detail_box:?}"
        );
        if let Some(scroll) = drop
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            let adj = scroll.vadjustment();
            if adj.upper() > adj.page_size() + 1.0 && adj.page_size() > 0.0 {
                assert!(
                    scroll.is_focusable(),
                    "overflowing recovery picker scroll area must be focusable at height={height} unavailable={unavailable}"
                );
                let mut reached_scroll = false;
                for _ in 0..6 {
                    window.emit_move_focus(gtk::DirectionType::TabForward);
                    if gtk::prelude::RootExt::focus(&window)
                        == Some(scroll.clone().upcast::<gtk::Widget>())
                    {
                        assert!(
                            scroll.has_css_class("cirrove-dialog-scroll-focused"),
                            "focused overflowing picker scroll area must show focus outline"
                        );
                        reached_scroll = true;
                        break;
                    }
                }
                assert!(
                    reached_scroll,
                    "Tab must reach overflowing recovery picker scroll area at height={height} unavailable={unavailable}"
                );
            }
        }
        button(dlg.upcast_ref(), &gettext("Cancel"))
            .unwrap()
            .emit_clicked();
        pump_until("failed-first picker closed", || {
            window.visible_dialog().is_none()
        });
    }
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn uncertain_writes_have_a_separate_non_destructive_status() {
    let app = application("UnconfirmedWrites");
    let ui = Window::new(&app, Backend::Demo);
    let mut snapshot = demo::snapshot().unwrap();
    let account = &mut snapshot.settings.as_mut().unwrap().accounts[0];
    account.registration = cirrove_auth::AppRegistration::ICloud;
    account.drive.name = "iCloud Drive".into();
    let mut status = serde_json::to_value(snapshot.status.as_ref().unwrap()).unwrap();
    status["accounts"][0]["unconfirmed_changes"] = 2.into();
    status["accounts"][0]["provider"] = "icloud".into();
    snapshot.status = Ok(serde_json::from_value(status).unwrap());
    ui.render(cirrove_desktop::model::Overview::from_snapshot(snapshot));
    let window = ui.window.upgrade().unwrap();
    window.present();
    expand_all(window.upcast_ref());
    pump_until("confirmation notice visible", || {
        displays_text(window.upcast_ref(), "Checking cloud confirmation")
    });
    let row = action_row(window.upcast_ref(), "Checking cloud confirmation").unwrap();
    assert!(row.is_visible());
    assert!(row.subtitle().unwrap().contains("2"));
    assert!(buttons(row.upcast_ref(), "Try again").is_empty());
    assert!(buttons(row.upcast_ref(), "Discard").is_empty());
    if let Some(path) = std::env::var_os("CIRROVE_CONFIRMATION_SNAPSHOT") {
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        let node = snapshot.to_node().unwrap();
        window
            .renderer()
            .unwrap()
            .render_texture(&node, None)
            .save_to_png(Path::new(&path))
            .unwrap();
    }
    let clean = demo::snapshot().unwrap();
    ui.render(cirrove_desktop::model::Overview::from_snapshot(clean));
    assert!(!row.is_visible(), "completed checks must clear the notice");
    window.close();
}

fn connected_icloud_account_can_sign_in_again_before_expiry() {
    let app = application("ICloudReauthReady");
    let ui = Window::new(&app, Backend::Demo);
    let mut snapshot = demo::snapshot().unwrap();
    let account = &mut snapshot.settings.as_mut().unwrap().accounts[0];
    account.registration = cirrove_auth::AppRegistration::ICloud;
    account.drive.name = "iCloud Drive".into();
    account.access = cirrove_auth::AccessMode::ReadOnly;
    snapshot.status.as_mut().unwrap().accounts[0].provider = "icloud".into();
    ui.render(cirrove_desktop::model::Overview::from_snapshot(snapshot));
    let window = ui.window.upgrade().unwrap();
    window.present();
    assert!(
        button(window.upcast_ref(), "Sign in again").is_none(),
        "a healthy session must not look expired in the overview"
    );
    expand_all(window.upcast_ref());
    pump_until("Apple account details are mapped", || {
        button(window.upcast_ref(), "Sign in again").is_some()
    });
    assert!(displays_text(window.upcast_ref(), "iCloud Drive"));
    let sign_in = buttons(window.upcast_ref(), "Sign in again");
    assert_eq!(
        sign_in.len(),
        1,
        "a connected iCloud account can renew its session"
    );
    assert!(sign_in[0].is_sensitive());
    assert!(
        !action_row(window.upcast_ref(), "Delete a file permanently")
            .unwrap()
            .is_visible()
    );
    assert!(!displays_text_containing(
        window.upcast_ref(),
        "changes upload in the background"
    ));
    window.close();
}

/// What an account keeps offline, in the window, and taking one back.
///
/// Pinning existed only in the CLI and the Files context menu, so the question
/// "what is my cache actually spent on" had no answer anywhere a person looks.
/// The row has to name the file rather than the provider id it is keyed on --
/// a list of 016WYNLZ... is a list nobody can act on -- and it has to separate
/// what a pin reserved from what is really on disk, because a pin that fetched
/// nothing keeps nothing.
fn the_window_shows_what_is_kept_offline_and_can_release_it() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[1].enabled = true;
    write_settings(&state, &settings);

    let mut status = sample.status.unwrap();
    status.accounts[1].enabled = true;
    status.accounts[1].mounted = true;
    status.accounts[1].state = "ready".into();
    {
        let work = &mut status.accounts[0];
        work.pins = vec![
            cirrove_service::engine::PinStatus {
                collection: work.drive_id.clone(),
                item: "016WYNLZUU5GZ4UDRX2JFJDE3W7US5P7FK".into(),
                path: Some("Dokumente/Report.docx".into()),
                recursive: false,
                reserved: 67_826,
                resident: 67_826,
                blocks: 1,
            },
            // A linked library may reuse both the id and the displayed path.
            cirrove_service::engine::PinStatus {
                collection: "linked-library".into(),
                item: "016WYNLZUU5GZ4UDRX2JFJDE3W7US5P7FK".into(),
                path: Some("Dokumente/Report.docx".into()),
                recursive: false,
                reserved: 1024,
                resident: 1024,
                blocks: 1,
            },
            // Reserved and never fetched: the row must not claim it is here.
            cirrove_service::engine::PinStatus {
                collection: work.drive_id.clone(),
                item: "016WYNLZQGNQJQG5PLTRB2AKFOQ55TUAMV".into(),
                path: Some("Anlagen".into()),
                recursive: true,
                reserved: 5 * 1024 * 1024,
                resident: 0,
                blocks: 0,
            },
            // No path: the index cannot place it, so the id is all there is.
            cirrove_service::engine::PinStatus {
                collection: String::new(), // Older status without a drive.
                item: "016WYNLZORPHANORPHANORPHANORPHAN".into(),
                path: None,
                recursive: false,
                reserved: 1024,
                resident: 1024,
                blocks: 1,
            },
        ];
        work.pin_budget = cirrove_service::engine::PinBudget {
            cache_bytes: 5 * 1024 * 1024 * 1024,
            pinnable_bytes: 4 * 1024 * 1024 * 1024,
            reserved_bytes: 5 * 1024 * 1024 + 69_874,
            free_bytes: 4 * 1024 * 1024 * 1024 - (5 * 1024 * 1024 + 69_874),
        };
    }
    let service = fake_service(&runtime, temp.path(), status);
    let app = application("KeptOffline");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("initial snapshot", || {
        ui.current()
            .is_some_and(|view| view.accounts[0].kept_offline.len() == 4)
    });
    let window = ui.window.upgrade().unwrap();
    expand_all(window.upcast_ref());
    pump_until("the kept-offline section is open", || {
        displays_text(window.upcast_ref(), "Kept offline")
    });

    // Named by path, not by provider id.
    assert!(
        displays_text(window.upcast_ref(), "Dokumente/Report.docx"),
        "a pin is named by where it is"
    );
    // What is really on disk, separately from what was reserved.
    assert!(
        displays_text(window.upcast_ref(), "66 KB on this computer"),
        "a fetched pin says how much is here"
    );
    assert!(
        displays_text(
            window.upcast_ref(),
            "5.0 MB reserved, nothing fetched yet · everything inside it"
        ),
        "a folder pin that fetched nothing must not claim the space is filled"
    );
    // And where there is no path, the id, because half a path would name a
    // different file.
    assert!(
        displays_text(window.upcast_ref(), "016WYNLZORPHANORPHANORPHANORPHAN"),
        "a pin the index cannot place still appears"
    );

    let linked = "Dokumente/Report.docx · Drive linked-library";
    let release = |title: &str| {
        let row = action_row(window.upcast_ref(), title).unwrap();
        button(row.upcast_ref(), "Stop keeping").unwrap()
    };
    assert_eq!(buttons(window.upcast_ref(), "Stop keeping").len(), 4);
    let legacy = release("016WYNLZORPHANORPHANORPHANORPHAN");
    assert!(!legacy.is_sensitive());
    assert!(displays_text_containing(
        window.upcast_ref(),
        "Update the desktop and service together"
    ));
    legacy.emit_clicked();
    assert!(release(linked).is_sensitive());
    release(linked).emit_clicked();
    pump_until("only the linked copy left the window", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].kept_offline.len() == 3)
            && !displays_text(window.upcast_ref(), linked)
            && displays_text(window.upcast_ref(), "Dokumente/Report.docx")
    });
    let selected = ui.current().unwrap().accounts[0].clone();
    release("Dokumente/Report.docx").emit_clicked();
    pump_until("the primary copy left the window", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].kept_offline.len() == 2)
            && !displays_text(window.upcast_ref(), "Dokumente/Report.docx")
    });
    {
        let requests = service.requests.lock().unwrap();
        let mut releases = requests.iter().filter(|line| line.starts_with("unpin"));
        for drive in ["linked-library", selected.collection_id.as_str()] {
            let line = releases.next().unwrap();
            let body = line.strip_prefix("unpin-recorded ").unwrap();
            let request: cirrove_service::RecordedPinRequest = serde_json::from_str(body).unwrap();
            assert_eq!(request.account, selected.id);
            assert_eq!(request.label, selected.label);
            assert_eq!(request.collection, drive);
            assert_eq!(request.item, "016WYNLZUU5GZ4UDRX2JFJDE3W7US5P7FK");
        }
        assert!(releases.next().is_none());
    }

    // Two accounts contain the same relative path. The daemon must be
    // able to reject a reassigned label even after the chooser closes.
    let cards = ui.current().unwrap().accounts.clone();
    for (index, card) in cards.iter().enumerate() {
        let path = "Anlagen/Neu.txt";
        ui.keep_path(&card.id, &card.mount_path.join(path));
        pump_until("the selected account received its pin", || {
            ui.current().is_some_and(|view| {
                view.accounts[index]
                    .kept_offline
                    .iter()
                    .any(|entry| entry.name == path)
            })
        });
        let requests = service.requests.lock().unwrap();
        let pins: Vec<_> = requests
            .iter()
            .filter(|line| line.starts_with("pin ") || line.starts_with("pin-selected "))
            .collect();
        assert_eq!(pins.len(), index + 1);
        let body = pins[index]
            .strip_prefix("pin-selected ")
            .expect("pin must bind the selected mount");
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["label"], card.label);
        assert_eq!(body["account"], card.id);
        assert_eq!(body["provider"], card.provider_id);
        assert_eq!(body["drive"], card.collection_id);
        assert_eq!(body["root"], card.root_id);
        assert_eq!(body["mount"], serde_json::json!(card.mount_path));
        assert_eq!(body["path"], path);
    }

    // A path outside the drive is refused here rather than sent.
    let before = service.requests.lock().unwrap().len();
    ui.keep_path(
        &ui.current().unwrap().accounts[0].id.clone(),
        std::path::Path::new("/etc/hosts"),
    );
    assert_eq!(
        service.requests.lock().unwrap().len(),
        before,
        "a path outside the drive must not be sent to the daemon"
    );

    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

/// A fetch in flight: what it is doing, how far it has got, and stopping it.
///
/// Keeping a folder offline used to run inside the control request, and the
/// client half gives up after three seconds -- so anything real reported
/// "Cirrove pin timed out" to the person who asked while the daemon went on
/// fetching. There was no progress anywhere and no way to stop it. The window is
/// where both belong.
fn a_fetch_in_flight_shows_its_progress_and_can_be_stopped() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let settings = sample.settings.unwrap();
    write_settings(&state, &settings);

    let mut status = sample.status.unwrap();
    {
        let work = &mut status.accounts[0];
        work.pins = Vec::new();
        work.jobs = vec![
            cirrove_service::jobs::Job {
                id: "job-running".into(),
                kind: cirrove_service::jobs::JobKind::KeepOffline,
                name: "Anlagen".into(),
                files_total: 4,
                files_done: 1,
                bytes_total: 4096,
                bytes_done: 1024,
                started_at: 0,
                state: cirrove_service::jobs::JobState::Running,
                issue: None,
                export: None,
                native_import: None,
                native_replace: None,
                native_trash: None,
                native_abandon: None,
                working_export: None,
            },
            // One that gave up. Its row stays until somebody has seen it: a
            // progress bar that simply vanishes tells nobody anything.
            cirrove_service::jobs::Job {
                id: "job-failed".into(),
                kind: cirrove_service::jobs::JobKind::KeepOffline,
                name: "Fotos".into(),
                files_total: 9,
                files_done: 4,
                bytes_total: 900,
                bytes_done: 400,
                started_at: 0,
                state: cirrove_service::jobs::JobState::Failed,
                issue: Some("the cloud was unreachable".into()),
                export: None,
                native_import: None,
                native_replace: None,
                native_trash: None,
                native_abandon: None,
                working_export: None,
            },
        ];
    }
    let service = fake_service(&runtime, temp.path(), status);
    let app = application("FetchInFlight");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("initial snapshot", || {
        ui.current()
            .is_some_and(|view| view.accounts[0].running.len() == 2)
    });
    let window = ui.window.upgrade().unwrap();
    expand_all(window.upcast_ref());
    pump_until("the kept-offline section is open", || {
        displays_text(window.upcast_ref(), "Kept offline")
    });

    // How far it has got, in files and in bytes. Not a spinner: a spinner and a
    // stuck transfer look the same.
    assert!(
        displays_text(window.upcast_ref(), "1 of 4 files · 1.0 KB of 4.0 KB"),
        "a fetch in flight says how far it has got"
    );
    // And visible without opening anything, because that is where a person
    // looks first.
    assert!(
        displays_text(
            window.upcast_ref(),
            "Keeping Anlagen offline · 1 of 4 files · 1.0 KB of 4.0 KB"
        ),
        "the section says what is running while it is closed"
    );
    // A fetch that gave up says why, and how much it managed.
    assert!(
        displays_text(
            window.upcast_ref(),
            "Kept 4 of 9 files, then stopped: the cloud was unreachable"
        ),
        "a failure names its reason"
    );

    // Stopping goes to the daemon by job id.
    let stop = buttons(window.upcast_ref(), "Stop");
    assert_eq!(stop.len(), 1, "only work that is running can be stopped");
    assert_eq!(
        buttons(window.upcast_ref(), "Dismiss").len(),
        1,
        "work that is over offers to clear its record instead"
    );
    stop[0].emit_clicked();
    pump_until("the stop reached the daemon", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("stop-job ") && line.contains("job-running"))
    });
    pump_until("the stopped fetch left the window", || {
        ui.current().is_some_and(|v| {
            v.accounts[0]
                .running
                .iter()
                .all(|job| job.id != "job-running")
        })
    });

    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn check_export_layout(window: &adw::ApplicationWindow, result: &str, close: &str, outcome: &str) {
    let label = mapped_labels(window.upcast_ref())
        .into_iter()
        .find(|label| label.text().contains(result))
        .unwrap();
    let dismiss = button(window.upcast_ref(), close).unwrap();
    pump_until("working export layout", || {
        label.width() > 0 && dismiss.width() > 0 && dismiss.height() > 0
    });
    let scroll = label
        .ancestor(gtk::ScrolledWindow::static_type())
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let bounds = label.compute_bounds(window).unwrap();
    let button_bounds = dismiss.compute_bounds(window).unwrap();
    let layout = label.layout();
    let (w, h) = layout.pixel_size();
    eprintln!(
        "export {outcome} high_contrast={} window={}x{} label={}x{} text={w}x{h} close={}x{} at {},{}",
        adw::StyleManager::default().is_high_contrast(),
        window.width(),
        window.height(),
        label.width(),
        label.height(),
        dismiss.width(),
        dismiss.height(),
        button_bounds.x(),
        button_bounds.y()
    );
    assert!(!layout.is_ellipsized() && w <= label.width() + 1 && h <= label.height() + 1);
    for rect in [bounds, button_bounds] {
        assert!(rect.x() >= -1.0 && rect.x() + rect.width() <= window.width() as f32 + 1.0);
    }
    assert!(
        button_bounds.y() >= -1.0
            && button_bounds.y() + button_bounds.height() <= window.height() as f32 + 1.0
    );
    let adjustment = scroll.vadjustment();
    eprintln!(
        "message viewport {} of {}",
        adjustment.page_size(),
        adjustment.upper()
    );
    assert!(adjustment.page_size() > 0.0);
    if adjustment.upper() > adjustment.page_size() {
        adjustment.set_value(adjustment.upper() - adjustment.page_size());
        pump_until("end of working export message", || {
            let rect = label.compute_bounds(&scroll).unwrap();
            rect.y() + rect.height() <= scroll.height() as f32 + 1.0
        });
        recovery_snapshot(window, "CIRROVE_EXPORT_END_SNAPSHOT");
    }
}

fn disabled_account_offers_local_recovery_without_a_daemon() {
    use cirrove_desktop::i18n::{self, fill, gettext};
    let german = std::env::var_os("CIRROVE_RECOVERY_GERMAN").is_some();
    if german {
        i18n::init();
        assert_eq!(
            gettext("Cancel"),
            "Abbrechen",
            "German catalogue is required"
        );
    }
    if let Ok(dpi) = std::env::var("CIRROVE_RECOVERY_TEXT_DPI") {
        let settings = gtk::Settings::default().unwrap();
        let dpi = dpi.parse::<i32>().unwrap() * 1024;
        settings.set_gtk_xft_dpi(dpi);
        assert_eq!(settings.gtk_xft_dpi(), dpi);
    }
    let save_copy_label = gettext("Save a local copy…");
    let cancel_label = gettext("Cancel");
    let close_label = gettext("Close");
    let remove_label = gettext("Remove");
    let working_prefix = fill(
        &gettext("{} — working version {}, {} bytes"),
        &["Draft notes.txt", "1", "22"],
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let mut settings = demo::snapshot().unwrap().settings.unwrap();
    settings.accounts.truncate(1);
    settings.accounts[0].enabled = false;
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadOnly;
    settings.accounts[0].registration = cirrove_auth::AppRegistration::ICloud;
    settings.accounts[0].drive.name = "iCloud Drive".into();
    settings.accounts[0].drive.id = "drive".into();
    settings.accounts[0].drive.drive_type = "icloud_drive".into();
    settings.accounts[0].root_id = "FOLDER::com.apple.CloudDocs::root".into();
    settings.accounts[0].identity.tenant_id.clear();
    settings.accounts[0].identity.graph_user_id.clear();
    let id = settings.accounts[0].id.clone();
    let root = state.join("accounts").join(&id).join("journal");
    let mut journal = cirrove_service::journal::UploadJournal::open(&root, &id, 1048576).unwrap();
    let node=serde_json::from_value(serde_json::json!({"id":"local", "parent_id":"root", "name":"Draft notes.txt", "kind":"file", "size":0,"etag":null,"target":null})).unwrap();
    let scope = serde_json::from_value(
        serde_json::json!({"account":id,"provider":"icloud","collection":"drive"}),
    )
    .unwrap();
    let working = journal.create_working(scope, node, true, &b""[..]).unwrap();
    journal
        .write_working(working.id, 0, b"retained working bytes")
        .unwrap();
    drop(journal);
    let before = std::fs::read(root.join("uploads.db")).unwrap();
    write_settings(&state, &settings);
    let mut page = cirrove_desktop::recovery::offline::load(
        &state,
        &settings.accounts[0].label,
        &id,
        Default::default(),
    )
    .unwrap();
    let selection = page.selections.remove(0);
    let app = application("OfflineRecovery");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: temp.path().join("absent.sock"),
        },
    );
    pump_until("disabled account", || {
        ui.current().is_some_and(|view| {
            !view.accounts.is_empty() && !view.accounts[0].enabled && !view.accounts[0].mounted
        })
    });
    let window = ui.window.upgrade().unwrap();
    window.present();
    expand_all(window.upcast_ref());
    pump_until("offline recovery action", || {
        expand_all(window.upcast_ref());
        button(window.upcast_ref(), &save_copy_label).is_some()
    });
    let export = button(window.upcast_ref(), &save_copy_label).unwrap();
    assert!(
        export.is_sensitive(),
        "disabled accounts must offer local recovery"
    );
    export.emit_clicked();
    pump_until("offline working picker", || {
        displays_text_containing(window.upcast_ref(), &working_prefix)
    });
    let offline_dropdown = mapped_labels(window.upcast_ref())
        .into_iter()
        .find(|label| label.text().contains(&working_prefix))
        .unwrap()
        .ancestor(gtk::DropDown::static_type())
        .unwrap()
        .downcast::<gtk::DropDown>()
        .unwrap();
    assert_picker_tab_cycle(&window, &offline_dropdown, &cancel_label, &save_copy_label);
    if let Ok(path) = std::env::var("CIRROVE_OFFLINE_RECOVERY_SNAPSHOT") {
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        window
            .renderer()
            .unwrap()
            .render_texture(snapshot.to_node().unwrap(), None)
            .save_to_png(Path::new(&path))
            .unwrap();
    }
    button(window.upcast_ref(), &cancel_label)
        .unwrap()
        .emit_clicked();
    pump_until("picker dismissed", || {
        button(window.upcast_ref(), &cancel_label).is_none()
    });
    let destination = temp.path().join(recovery_filename());
    let expected_saved = fill(
        &gettext(
            "Working-file copy saved to {}. An interrupted write may be incomplete; the original local data is unchanged.",
        ),
        &[&destination.to_string_lossy()],
    );
    ui.export_offline_version(&id, selection.clone(), destination.clone());
    pump_until("offline export confirmed", || {
        displays_text(window.upcast_ref(), &expected_saved)
    });
    recovery_snapshot(&window, "CIRROVE_OFFLINE_RESULT_SNAPSHOT");
    assert_eq!(
        window.visible_dialog().unwrap().title(),
        gettext("Local copy saved")
    );
    check_export_layout(
        &window,
        &destination.to_string_lossy(),
        &close_label,
        "offline",
    );
    assert_eq!(
        std::fs::read(&destination).unwrap(),
        b"retained working bytes"
    );
    assert_eq!(std::fs::read(root.join("uploads.db")).unwrap(), before);
    button(window.upcast_ref(), &close_label)
        .unwrap()
        .emit_clicked();
    pump_until("export dismissed", || {
        button(window.upcast_ref(), &close_label).is_none()
    });
    let mut stale = selection;
    if let cirrove_desktop::recovery::offline::Selection::Working(ref mut working) = stale {
        working.generation += 1;
    }
    let rejected = temp.path().join("stale.txt");
    let expected_refused = gettext(
        "Export was not confirmed. Inspect the destination before trying again. The original saved version was not discarded.",
    );
    ui.export_offline_version(&id, stale, rejected.clone());
    pump_until("stale export refused", || {
        displays_text(window.upcast_ref(), &expected_refused)
    });
    assert!(!rejected.exists());
    button(window.upcast_ref(), &close_label)
        .unwrap()
        .emit_clicked();
    pump_until("stale refusal dismissed", || {
        window.visible_dialog().is_none()
    });

    // Verify Remove connection confirmation localization and safe Cancel focus.
    button(window.upcast_ref(), &remove_label)
        .expect("Remove button on disabled account")
        .emit_clicked();
    pump_until("remove confirmation visible", || {
        window.visible_dialog().is_some_and(|d| {
            button(d.upcast_ref(), &cancel_label).is_some()
                || button(d.upcast_ref(), "Cancel").is_some()
        })
    });
    let remove_dlg = window.visible_dialog().unwrap();
    if german {
        assert!(
            !displays_text_containing(remove_dlg.upcast_ref(), "Remove iCloud Drive?")
                && !displays_text_containing(remove_dlg.upcast_ref(), "Remove and discard")
                && button(remove_dlg.upcast_ref(), "Abbrechen").is_some(),
            "Remove connection confirmation must be localized in German"
        );
    }
    let remove_cancel = button(remove_dlg.upcast_ref(), &cancel_label)
        .expect("localized Cancel button on Remove confirmation");
    pump_until("remove confirmation Cancel focused", || {
        gtk::prelude::RootExt::focus(&window) == Some(remove_cancel.clone().upcast::<gtk::Widget>())
    });
    remove_cancel.emit_clicked();
    pump_until("remove confirmation dismissed", || {
        window.visible_dialog().is_none()
    });
    assert_eq!(
        cirrove_desktop::recovery::offline::load(
            &state,
            &settings.accounts[0].label,
            &id,
            Default::default()
        )
        .unwrap()
        .selections
        .len(),
        1
    );

    // Verify offline picker initial layout with a 100-char failed save in a 340px window,
    // and Remove connection confirmation with unsent changes.
    let long_name = recovery_filename();
    let long_caption = fill(
        &gettext("{} — saved version {}, {} bytes"),
        &[&long_name, "1", "17"],
    );
    let first_reason = gettext("Upload failed");
    {
        let mut journal =
            cirrove_service::journal::UploadJournal::open(&root, &id, 1048576).unwrap();
        let long_scope = serde_json::from_value(
            serde_json::json!({"account":id,"provider":"icloud","collection":"drive"}),
        )
        .unwrap();
        journal
            .enqueue(
                long_scope,
                cirrove_core::upload::UploadIntent::Create {
                    parent: "root".into(),
                    name: long_name.clone(),
                },
                &b"long failed bytes"[..],
            )
            .unwrap();
        let row = journal.claim_next().unwrap().expect("queued");
        journal
            .stop_attempt(
                row.id,
                row.attempt.expect("attempt"),
                cirrove_service::journal::UploadState::Failed,
            )
            .unwrap();
    }
    window.set_visible(false);
    window.set_default_size(650, 340);
    window.present();
    pump_until("window remapped at 340px for offline picker", || {
        window.is_mapped() && window.height() > 0
    });
    pump_until("long offline recovery action", || {
        expand_all(window.upcast_ref());
        button(window.upcast_ref(), &save_copy_label).is_some()
    });
    button(window.upcast_ref(), &save_copy_label)
        .unwrap()
        .emit_clicked();
    pump_until("offline long failed picker visible", || {
        window.visible_dialog().is_some_and(|dlg| {
            displays_text(dlg.upcast_ref(), &first_reason)
                && mapped_labels(dlg.upcast_ref())
                    .into_iter()
                    .any(|l| l.tooltip_text().as_deref() == Some(long_caption.as_str()))
        })
    });
    let long_dlg = window.visible_dialog().unwrap();
    let long_label = mapped_labels(long_dlg.upcast_ref())
        .into_iter()
        .find(|l| l.tooltip_text().as_deref() == Some(long_caption.as_str()))
        .unwrap();
    let long_drop = long_label
        .ancestor(gtk::DropDown::static_type())
        .unwrap()
        .downcast::<gtk::DropDown>()
        .unwrap();
    let frames = Rc::new(Cell::new(0));
    let ticks = frames.clone();
    long_drop.add_tick_callback(move |_, _| {
        ticks.set(ticks.get() + 1);
        if ticks.get() >= 5 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    pump_until("offline long failed picker settled", || {
        frames.get() >= 5 && long_label.width() > 0 && long_drop.height() > 0
    });
    let detail = mapped_labels(long_dlg.upcast_ref())
        .into_iter()
        .find(|l| l.text().as_str() == first_reason)
        .expect("offline initial failure detail");
    let rect = long_label.compute_bounds(&long_drop).unwrap();
    let (_, text_h) = long_label.layout().pixel_size();
    let picker = long_drop.parent().expect("offline picker box");
    let drop_box = long_drop.compute_bounds(&picker).unwrap();
    let label_box = long_label.compute_bounds(&picker).unwrap();
    let detail_box = detail.compute_bounds(&picker).unwrap();
    assert!(
        rect.y() >= -1.0
            && rect.y() + rect.height() <= long_drop.height() as f32 + 1.0
            && rect.x() >= -1.0
            && rect.x() + rect.width() <= long_drop.width() as f32 + 1.0
            && text_h <= long_label.height() + 1,
        "offline picker initial label overflows dropdown at 340px (win={}x{}): rect={rect:?} text_h={text_h} label_h={} drop={}x{}",
        window.width(),
        window.height(),
        long_label.height(),
        long_drop.width(),
        long_drop.height()
    );
    assert!(
        label_box.y() + label_box.height() <= detail_box.y() + 1.0
            && drop_box.y() + drop_box.height() <= detail_box.y() + 1.0,
        "offline picker initial label overlaps failure reason at 340px: label={label_box:?} drop={drop_box:?} detail={detail_box:?}"
    );
    button(long_dlg.upcast_ref(), &cancel_label)
        .unwrap()
        .emit_clicked();
    pump_until("offline long failed picker closed", || {
        window.visible_dialog().is_none()
    });

    // Also check Remove confirmation when unsent > 0 ("Remove and discard").
    {
        let mut journal =
            cirrove_service::journal::UploadJournal::open(&root, &id, 1048576).unwrap();
        let pending_scope = serde_json::from_value(
            serde_json::json!({"account":id,"provider":"icloud","collection":"drive"}),
        )
        .unwrap();
        journal
            .enqueue(
                pending_scope,
                cirrove_core::upload::UploadIntent::Create {
                    parent: "root".into(),
                    name: "pending.txt".into(),
                },
                &b"pending"[..],
            )
            .unwrap();
    }
    button(window.upcast_ref(), &remove_label)
        .expect("Remove button on unsent disabled account")
        .emit_clicked();
    pump_until("unsent remove confirmation visible", || {
        window.visible_dialog().is_some_and(|d| {
            button(d.upcast_ref(), &cancel_label).is_some()
                || button(d.upcast_ref(), "Cancel").is_some()
        })
    });
    let discard_dlg = window.visible_dialog().unwrap();
    if german {
        assert!(
            !displays_text_containing(discard_dlg.upcast_ref(), "Remove iCloud Drive?")
                && !displays_text_containing(discard_dlg.upcast_ref(), "Remove and discard")
                && button(discard_dlg.upcast_ref(), "Entfernen und verwerfen").is_some()
                && button(discard_dlg.upcast_ref(), "Abbrechen").is_some(),
            "Unsent Remove connection confirmation must be localized in German"
        );
    } else {
        assert!(
            button(discard_dlg.upcast_ref(), "Remove and discard").is_some(),
            "Unsent Remove connection confirmation must offer Remove and discard"
        );
    }
    let discard_cancel = button(discard_dlg.upcast_ref(), &cancel_label)
        .expect("localized Cancel button on unsent Remove confirmation");
    pump_until("unsent remove confirmation Cancel focused", || {
        gtk::prelude::RootExt::focus(&window)
            == Some(discard_cancel.clone().upcast::<gtk::Widget>())
    });
    discard_cancel.emit_clicked();
    pump_until("unsent remove confirmation dismissed", || {
        window.visible_dialog().is_none()
    });
    assert_eq!(
        cirrove_service::accounts::unsent_changes(&state, &settings.accounts[0].label).unwrap(),
        3
    );
    if german {
        assert!(
            !displays_text_containing(window.upcast_ref(), "Pinning "),
            "German window must not display untranslated Pinning budget string"
        );
        let mut mounted_sample = demo::snapshot().unwrap();
        mounted_sample.status.as_mut().unwrap().accounts[0].pin_budget =
            cirrove_service::engine::PinBudget {
                cache_bytes: 5 * 1024 * 1024 * 1024,
                pinnable_bytes: 4 * 1024 * 1024 * 1024,
                reserved_bytes: 5 * 1024 * 1024,
                free_bytes: (4 * 1024 - 5) * 1024 * 1024,
            };
        let overview = cirrove_desktop::model::Overview::from_snapshot(mounted_sample);
        assert!(
            overview.accounts[0]
                .pin_budget
                .as_deref()
                .is_some_and(|text| !text.contains("Pinning ")),
            "German pin_budget must be localized: {:?}",
            overview.accounts[0].pin_budget
        );
        assert!(
            overview.accounts[1].pin_budget.is_none(),
            "zero-byte default pin_budget on unmounted account must be None"
        );
    }

    // Rename drive title with `&` and `<`, execute removal, and verify the
    // Rename drive title with `&`, `<` and a long unbroken word at minimum window width,
    // execute removal, and verify the toast renders inside its pill without corner clipping (N11)
    // or vertical line spill (N12).
    window.set_visible(false);
    window.set_default_size(505, 530);
    window.present();
    pump_until("window remapped at minimum width for removal toast", || {
        window.is_mapped() && window.width() > 0
    });
    settings.accounts[0].registration = demo::snapshot().unwrap().settings.unwrap().accounts[0]
        .registration
        .clone();
    settings.accounts[0].drive.name = format!("R&D <{}>", "Vertriebsdokumentation".repeat(4));
    write_settings(&state, &settings);
    ui.refresh();
    pump_until("renamed drive loaded for removal", || {
        ui.current().is_some_and(|v| {
            !v.accounts.is_empty() && v.accounts[0].title.contains("R&D <Vertriebsdokumentation")
        })
    });
    let removed_title = ui.current().unwrap().accounts[0].title.clone();
    pump_until("remove action mapped after rename", || {
        expand_all(window.upcast_ref());
        button(window.upcast_ref(), &remove_label).is_some()
    });
    let discard_action = gettext("Remove and discard");
    let expected_toast = fill(
        &gettext("Removed {}. Local data was set aside."),
        &[&removed_title],
    );
    button(window.upcast_ref(), &remove_label)
        .expect("Remove button for final removal")
        .emit_clicked();
    pump_until("final remove confirmation", || {
        window
            .visible_dialog()
            .is_some_and(|d| button(d.upcast_ref(), &discard_action).is_some())
    });
    let final_dlg = window.visible_dialog().unwrap();
    button(final_dlg.upcast_ref(), &discard_action)
        .unwrap()
        .emit_clicked();
    pump_until("account removed and plain-text toast shown", || {
        ui.current().is_some_and(|v| v.accounts.is_empty())
            && displays_text(window.upcast_ref(), &expected_toast)
    });
    let settle_toast = Instant::now() + Duration::from_millis(120);
    while Instant::now() < settle_toast {
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    recovery_snapshot(&window, "CIRROVE_REMOVAL_TOAST_SNAPSHOT");
    let toast_label = mapped_labels(window.upcast_ref())
        .into_iter()
        .find(|l| l.text().as_str() == expected_toast)
        .expect("removal toast label");
    assert_toast_fits_pill(&window, &toast_label);
    window.close();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn active_working_recovery_handles_empty_pages_and_old_services() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    let app = application("WorkingRecoveryPicker");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("recovery account", || {
        ui.current().is_some_and(|v| v.accounts[0].mounted)
    });
    let window = ui.window.upgrade().unwrap();
    window.present();
    ui.choose_recovery_save(&id);
    pump_until("first saved page", || {
        displays_text_containing(window.upcast_ref(), "Notes.txt — saved version 1")
    });
    button(window.upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("empty working page", || {
        displays_text(window.upcast_ref(), "No recoverable versions on this page.")
    });
    assert!(button(window.upcast_ref(), "Next page").is_some());
    button(window.upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("working version picker", || {
        displays_text_containing(
            window.upcast_ref(),
            "Working notes.txt — working version 9, 3 bytes",
        )
    });
    recovery_snapshot(&window, "CIRROVE_ACTIVE_WORKING_PICKER_SNAPSHOT");
    assert!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("recovery-working "))
            .count()
            == 3
    );
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("export-working ") || line.starts_with("keep-both"))
    );
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    pump_until("picker dismissed", || {
        button(window.upcast_ref(), "Cancel").is_none()
    });
    service.working_supported.store(false, Ordering::SeqCst);
    ui.choose_recovery_save(&id);
    pump_until("old daemon fallback", || {
        displays_text_containing(window.upcast_ref(), "Working files could not be loaded.")
    });
    assert!(displays_text_containing(
        window.upcast_ref(),
        "Notes.txt — saved version 1"
    ));
    assert!(button(window.upcast_ref(), "Next page").is_none());
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn active_working_recovery_requires_exact_receipts_and_reports_stale_selection() {
    active_working_recovery_requires_exact_receipts_and_reports_stale_selection_for_mode(false);
}
fn active_working_recovery_requires_exact_receipts_and_reports_stale_selection_for_mode(
    read_only: bool,
) {
    use cirrove_desktop::i18n::{self, fill, gettext};
    if std::env::var_os("CIRROVE_RECOVERY_GERMAN").is_some() {
        i18n::init();
        assert_eq!(gettext("Close"), "Schließen");
    }
    let close = gettext("Close");
    let progress = fill(&gettext("{} of {} bytes copied"), &["0", "3"]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = if read_only {
        cirrove_auth::AccessMode::ReadOnly
    } else {
        cirrove_auth::AccessMode::ReadWrite
    };
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].local_recovery = read_only;
    let service = fake_service(&runtime, temp.path(), status);
    let app = application(if read_only {
        "ReadonlyWorkingRecoveryProgress"
    } else {
        "WorkingRecoveryProgress"
    });
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("recovery account", || {
        ui.current().is_some_and(|v| v.accounts[0].mounted)
    });
    let window = ui.window.upgrade().unwrap();
    window.set_default_size(650, 530);
    window.present();
    let working = sample_working_recovery();
    let destination = temp.path().join(recovery_filename());
    for outcome in [
        "confirmed",
        "wrong_generation",
        "missing_receipt",
        "missing_job",
        "stopped",
        "stale_selection",
    ] {
        service.response.lock().unwrap().accounts[0].jobs.clear();
        let mut selected = working.clone();
        if outcome == "stale_selection" {
            selected.generation += 1;
        }
        ui.export_active_version(
            &id,
            cirrove_desktop::recovery::Selection::Working(selected),
            destination.clone(),
        );
        if outcome != "stale_selection" {
            pump_until("working export progress", || {
                displays_text(window.upcast_ref(), &progress)
            });
            let mut status = service.response.lock().unwrap();
            let job = status.accounts[0]
                .jobs
                .iter_mut()
                .find(|job| job.id == "working-recovery-job")
                .unwrap();
            job.state = cirrove_service::jobs::JobState::Succeeded;
            job.bytes_done = 3;
            if outcome == "confirmed" || outcome == "wrong_generation" {
                let mut source = working.clone();
                if outcome == "wrong_generation" {
                    source.generation += 1;
                }
                job.working_export = Some(cirrove_service::journal::WorkingExportReceipt {
                    source,
                    sha256: "a".repeat(64),
                    destination: destination.clone(),
                });
            }
            if outcome == "stopped" {
                job.state = cirrove_service::jobs::JobState::Stopped;
            }
            if outcome == "missing_job" {
                status.accounts[0].jobs.clear();
            }
        }
        let result = if outcome == "confirmed" {
            fill(
                &gettext(
                    "Working copy saved to {}. It contains the selected working version, which may include an unfinished edit. This export did not upload or discard changes.",
                ),
                &[&destination.to_string_lossy()],
            )
        } else {
            gettext(
                "Export was not confirmed. Inspect the destination before trying again. Local changes were not discarded. If the working file changed, select its new version and try again.",
            )
        };
        pump_until("working export result", || {
            displays_text(window.upcast_ref(), &result)
        });
        let title = if outcome == "confirmed" {
            gettext("Local copy saved")
        } else {
            gettext("Export not confirmed")
        };
        assert_eq!(
            window.visible_dialog().unwrap().title().as_str(),
            title.as_str()
        );
        if outcome == "confirmed" {
            recovery_snapshot(
                &window,
                if read_only {
                    "CIRROVE_READONLY_RECOVERY_RESULT_SNAPSHOT"
                } else {
                    "CIRROVE_ACTIVE_WORKING_RESULT_SNAPSHOT"
                },
            );
        }
        if outcome == "confirmed" || outcome == "wrong_generation" {
            check_export_layout(&window, &result, &close, outcome);
        }
        button(window.upcast_ref(), &close).unwrap().emit_clicked();
        pump_until("working export dialog dismissed", || {
            button(window.upcast_ref(), &close).is_none()
        });
    }
    assert!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("export-working "))
    );
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("export-save ") || line.starts_with("keep-both"))
    );
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn readonly_recovery_requires_exact_saved_and_working_receipts() {
    recovery_progress_requires_the_matching_service_receipt_for_mode(true);
    active_working_recovery_requires_exact_receipts_and_reports_stale_selection_for_mode(true);
}

fn readonly_recovery_requires_live_capability_and_never_enables_mutations() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    settings.accounts.truncate(1);
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadOnly;
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts.truncate(1);
    status.accounts[0].local_recovery = false;
    status.accounts[0].stuck_changes = 1;
    status.accounts[0].failed_uploads = 1;
    let service = fake_service(&runtime, temp.path(), status);
    service.retryable_fixture.store(true, Ordering::SeqCst);
    let app = application("ReadonlyRecoveryCapability");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("read-only account", || {
        ui.current().is_some_and(|v| v.accounts[0].mounted)
    });
    let window = ui.window.upgrade().unwrap();
    window.present();
    expand_all(window.upcast_ref());
    pump_until("read-only retained data", || {
        displays_text_containing(window.upcast_ref(), "Local saves are retained")
    });
    assert!(button(window.upcast_ref(), "Save a local copy…").is_none());
    let working = cirrove_desktop::recovery::Selection::Working(sample_working_recovery());
    let destination = temp.path().join("copy");
    ui.choose_recovery_save(&id);
    ui.export_active_version(&id, working.clone(), destination.clone());
    assert!(
        !service.requests.lock().unwrap().iter().any(
            |line| line.starts_with("recovery-working ") || line.starts_with("export-working ")
        )
    );

    service.response.lock().unwrap().accounts[0].local_recovery = true;
    ui.refresh();
    pump_until("recovery capability", || {
        ui.current().is_some_and(|v| v.accounts[0].local_recovery)
    });
    pump_until("read-only recovery button", || {
        button(window.upcast_ref(), "Save a local copy…").is_some_and(|b| b.is_sensitive())
    });
    for label in ["Discard", "Try again", "Keep both copies", "Choose a file…"] {
        assert!(
            button(window.upcast_ref(), label).is_none(),
            "unexpected read-only mutation: {label}"
        );
    }
    pump_until("retained retryable count", || {
        ui.current().is_some_and(|v| v.accounts[0].retryable > 0)
    });
    // Call action entry points too: stale widgets/programmatic activation must
    // not turn retained counts into permission to mutate.
    ui.discard(&id);
    ui.retry_refused(&id);
    ui.keep_both_saves(&id);
    ui.choose_file_to_destroy(&id);
    ui.choose_recovery_save(&id);
    pump_until("read-only picker", || {
        displays_text_containing(window.upcast_ref(), "Notes.txt — saved version 1")
    });
    recovery_snapshot(&window, "CIRROVE_READONLY_RECOVERY_PICKER_SNAPSHOT");
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    pump_until("picker dismissed", || {
        button(window.upcast_ref(), "Cancel").is_none()
    });
    assert!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("recovery-working "))
    );

    service.response.lock().unwrap().accounts[0].local_recovery = false;
    ui.refresh();
    pump_until("capability withdrawn", || {
        ui.current().is_some_and(|v| !v.accounts[0].local_recovery)
    });
    ui.export_active_version(&id, working, destination);
    pump_until("export action hidden", || {
        button(window.upcast_ref(), "Save a local copy…").is_none()
    });
    // The saved grant can still be writable while this daemon enforces
    // local recovery only. Retained work must not enable any cloud action.
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    write_settings(&state, &settings);
    {
        let mut status = service.response.lock().unwrap();
        status.accounts[0].recovery_only = true;
        status.accounts[0].local_recovery = true;
    }
    ui.refresh();
    pump_until("recovery-only daemon with writable grant", || {
        ui.current().is_some_and(|v| {
            let work = &v.accounts[0];
            work.local_recovery
                && work.writable
                && work.mounted
                && work.retryable > 0
                && work.failed_uploads > 0
        })
    });
    for label in ["Discard", "Try again", "Keep both copies"] {
        assert!(
            button(window.upcast_ref(), label).is_none(),
            "unexpected recovery-only mutation: {label}"
        );
    }
    ui.discard(&id);
    ui.retry_refused(&id);
    ui.keep_both_saves(&id);
    service.response.lock().unwrap().accounts[0].failed_uploads = 2;
    ui.refresh();
    pump_until("recovery-only action barrier", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].failed_uploads == 2)
    });
    assert!(!service.requests.lock().unwrap().iter().any(
        |line| line.starts_with("export-working ")
            || line.starts_with("export-save ")
            || line.starts_with("retry ")
            || line.starts_with("retry-stuck")
            || line.starts_with("discard-stuck")
            || line.starts_with("keep-both")
            || line.starts_with("destroy ")
    ));
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

#[path = "support/plugin_window.rs"]
mod plugin_window;

const SCENARIOS: &[(&str, fn())] = &[
    (
        "plugin_connect_and_manage",
        plugin_window::connect_and_manage,
    ),
    ("plugin_read_only_form", plugin_window::read_only_form),
    (
        "personal_keep_both_previews_destination_and_confirms_revision",
        personal_keep_both_previews_destination_and_confirms_revision,
    ),
    (
        "icloud_keep_both_dispatches_one_click_selected_mount_recovery",
        icloud_keep_both_dispatches_one_click_selected_mount_recovery,
    ),
    (
        "dropbox_shared_folders_on_older_services_stay_read_only",
        dropbox_shared_folders_on_older_services_stay_read_only,
    ),
    (
        "dropbox_share_card_offers_both_access_changes",
        dropbox_share_card_offers_both_access_changes,
    ),
    (
        "manage_sharing_window_handles_restrictions_and_creates_confirmed_links",
        manage_sharing_window_handles_restrictions_and_creates_confirmed_links,
    ),
    (
        "post_update_restart_runs_automatically_when_idle_and_warns_when_files_are_open",
        post_update_restart_runs_automatically_when_idle_and_warns_when_files_are_open,
    ),
    (
        "recovery_permissions_are_readable_and_dismissible",
        recovery_permissions_are_readable_and_dismissible,
    ),
    (
        "saved_native_imports_are_paged_account_bound_and_observer_only",
        saved_native_imports_are_paged_account_bound_and_observer_only,
    ),
    (
        "readonly_recovery_requires_exact_saved_and_working_receipts",
        readonly_recovery_requires_exact_saved_and_working_receipts,
    ),
    (
        "native_import_dialog_rechecks_identity_and_dispatches_one_explicit_request",
        native_import_dialog_rechecks_identity_and_dispatches_one_explicit_request,
    ),
    (
        "permanent_delete_long_path_remains_identifiable",
        permanent_delete_long_path_remains_identifiable,
    ),
    (
        "permanent_delete_rechecks_capability_before_sending_a_request",
        permanent_delete_rechecks_capability_before_sending_a_request,
    ),
    (
        "readonly_recovery_requires_live_capability_and_never_enables_mutations",
        readonly_recovery_requires_live_capability_and_never_enables_mutations,
    ),
    (
        "active_working_recovery_handles_empty_pages_and_old_services",
        active_working_recovery_handles_empty_pages_and_old_services,
    ),
    (
        "active_working_recovery_requires_exact_receipts_and_reports_stale_selection",
        active_working_recovery_requires_exact_receipts_and_reports_stale_selection,
    ),
    (
        "disabled_account_offers_local_recovery_without_a_daemon",
        disabled_account_offers_local_recovery_without_a_daemon,
    ),
    (
        "recovery_progress_requires_the_matching_service_receipt",
        recovery_progress_requires_the_matching_service_receipt,
    ),
    (
        "recovery_picker_uses_bounded_local_history_without_cloud_mutation",
        recovery_picker_uses_bounded_local_history_without_cloud_mutation,
    ),
    (
        "uncertain_writes_have_a_separate_non_destructive_status",
        uncertain_writes_have_a_separate_non_destructive_status,
    ),
    (
        "the_x11_window_class_is_the_application_id_a_shell_looks_for",
        the_x11_window_class_is_the_application_id_a_shell_looks_for,
    ),
    (
        "linked_library_warning_and_recovery_fit_the_account_row",
        linked_library_warning_and_recovery_fit_the_account_row,
    ),
    (
        "newer_local_formats_show_recovery_advice_and_clear_on_reconnect",
        newer_local_formats_show_recovery_advice_and_clear_on_reconnect,
    ),
    (
        "every_failure_kind_reaches_the_window_with_its_own_words",
        every_failure_kind_reaches_the_window_with_its_own_words,
    ),
    (
        "an_empty_first_launch_has_a_complete_connection_card",
        an_empty_first_launch_has_a_complete_connection_card,
    ),
    (
        "native_window_keeps_focus_and_waits_for_service_mount_acknowledgement",
        native_window_keeps_focus_and_waits_for_service_mount_acknowledgement,
    ),
    (
        "every_account_action_is_offered_from_the_window_and_only_where_it_applies",
        every_account_action_is_offered_from_the_window_and_only_where_it_applies,
    ),
    (
        "a_second_google_account_reuses_the_app_and_receives_a_default_folder",
        a_second_google_account_reuses_the_app_and_receives_a_default_folder,
    ),
    (
        "microsoft_connect_uses_builtin_app_by_default_and_validates_custom_overrides",
        microsoft_connect_uses_builtin_app_by_default_and_validates_custom_overrides,
    ),
    (
        "sharepoint_site_url_validates_and_excludes_a_drive_id",
        sharepoint_site_url_validates_and_excludes_a_drive_id,
    ),
    (
        "dropbox_shared_folders_allow_explicit_write_access",
        dropbox_shared_folders_allow_explicit_write_access,
    ),
    (
        "nextcloud_connect_requires_https_and_defaults_to_read_only",
        nextcloud_connect_requires_https_and_defaults_to_read_only,
    ),
    (
        "icloud_connect_defaults_read_only_and_requires_explicit_write_selection",
        icloud_connect_defaults_read_only_and_requires_explicit_write_selection,
    ),
    (
        "icloud_access_dialog_captures_intent_and_cancel_preserves_account",
        icloud_access_dialog_captures_intent_and_cancel_preserves_account,
    ),
    (
        "connected_icloud_account_can_sign_in_again_before_expiry",
        connected_icloud_account_can_sign_in_again_before_expiry,
    ),
    (
        "a_fetch_in_flight_shows_its_progress_and_can_be_stopped",
        a_fetch_in_flight_shows_its_progress_and_can_be_stopped,
    ),
    (
        "the_window_shows_what_is_kept_offline_and_can_release_it",
        the_window_shows_what_is_kept_offline_and_can_release_it,
    ),
];

fn permanent_delete_long_path_remains_identifiable() {
    use cirrove_desktop::i18n::{self, gettext};
    if std::env::var_os("CIRROVE_DELETE_GERMAN").is_some() {
        i18n::init();
        assert_eq!(gettext("Cancel"), "Abbrechen");
    }
    if let Ok(value) = std::env::var("CIRROVE_DELETE_DPI") {
        let dpi = value.parse::<i32>().unwrap();
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_xft_dpi(dpi * 1024);
        assert_eq!(settings.gtk_xft_dpi(), dpi * 1024);
        assert_eq!(adw::StyleManager::default().is_high_contrast(), dpi == 144);
    }
    let app = application("PermanentDeleteLong");
    let ui = Window::new(&app, Backend::Demo);
    let mut view = cirrove_desktop::model::Overview::from_snapshot(demo::snapshot().unwrap());
    view.accounts[0].writable = true;
    let card = view.accounts[0].clone();
    ui.render(view);
    let window = ui.window.upgrade().unwrap();
    let path = format!(
        "Team & Reports/2026/{}final.pdf",
        "QuarterlyReview".repeat(6)
    );
    for height in [530, 340] {
        window.set_default_size(650, height);
        window.present();
        let settle = Instant::now() + Duration::from_millis(120);
        while Instant::now() < settle {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        ui.ask_to_destroy(card.clone(), path.clone(), None);
        pump_until("delete confirmation", || {
            window.visible_dialog().is_some_and(|d| {
                button(d.upcast_ref(), &gettext("Cancel")).is_some_and(|b| b.width() > 0)
            })
        });
        if height == 530 {
            recovery_snapshot(&window, "CIRROVE_DELETE_SNAPSHOT");
        }
        let dialog = window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap();
        assert_eq!(dialog.default_response().as_deref(), Some("cancel"));
        assert_eq!(dialog.close_response(), "cancel");
        let file = mapped_labels(dialog.upcast_ref())
            .into_iter()
            .find(|l| l.text().contains(&path))
            .unwrap();
        eprintln!(
            "delete view {}x{} contrast={} dpi={} file={}x{} lines={}",
            window.width(),
            window.height(),
            adw::StyleManager::default().is_high_contrast(),
            gtk::Settings::default().unwrap().gtk_xft_dpi() / 1024,
            file.width(),
            file.height(),
            file.layout().line_count()
        );
        let (width, height_px) = file.layout().pixel_size();
        assert!(
            !file.layout().is_ellipsized()
                && width <= file.width() + 1
                && height_px <= file.height() + 1
        );
        let cancel = button(dialog.upcast_ref(), &gettext("Cancel")).unwrap();
        let destroy = button(dialog.upcast_ref(), &gettext("Delete permanently")).unwrap();
        assert!(
            cancel.is_focus(),
            "Cancel must start with keyboard focus at height {height}"
        );
        for name in ["Cancel", "Delete permanently"] {
            let action = button(dialog.upcast_ref(), &gettext(name)).unwrap();
            let bounds = action.compute_bounds(&window).unwrap();
            assert!(
                bounds.x() >= 0.0
                    && bounds.y() >= 0.0
                    && bounds.x() + bounds.width() <= window.width() as f32 + 1.0
                    && bounds.y() + bounds.height() <= window.height() as f32 + 1.0
            );
        }
        assert!(no_added_hyphens(&file), "do not add hyphens to a path");
        // Every Tab step in the confirmation must move focus to a different visibly focused control.
        let dialog_root = dialog.root().unwrap().downcast::<gtk::Window>().unwrap();
        let initial_ring = gtk::prelude::GtkWindowExt::gets_focus_visible(&dialog_root);
        let mut previous = gtk::prelude::RootExt::focus(&dialog_root).expect("initial focus");
        for step in 0..4 {
            dialog_root.emit_move_focus(gtk::DirectionType::TabForward);
            let focused =
                gtk::prelude::RootExt::focus(&dialog_root).expect("focused dialog control");
            assert_ne!(
                focused, previous,
                "TabForward stuck on the same control at step {step}, height {height}"
            );
            if focused != cancel.clone().upcast::<gtk::Widget>()
                && focused != destroy.clone().upcast::<gtk::Widget>()
            {
                let scroll = focused
                    .clone()
                    .downcast::<gtk::ScrolledWindow>()
                    .expect("unexpected focus target in delete confirmation");
                let adj = scroll.vadjustment();
                assert!(
                    adj.upper() > adj.page_size() + 1.0
                        && scroll.has_css_class("cirrove-dialog-scroll")
                        && scroll.has_css_class("cirrove-dialog-scroll-focused"),
                    "non-overflowing or unstyled scroll container took focus on step {step} at height {height}"
                );
            }
            previous = focused;
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            && std::path::Path::new("/usr/bin/wtype").is_file()
        {
            pump_until("delete dialog active for real keys", || {
                dialog_root.is_active()
            });
            let _ = cancel.grab_focus();
            assert!(cancel.is_focus());
            let send_real_tab = |backward: bool| {
                let before = gtk::prelude::RootExt::focus(&dialog_root).expect("focus before key");
                let mut child = Some(if backward {
                    std::process::Command::new("/usr/bin/wtype")
                        .args(["-M", "shift", "-k", "ISO_Left_Tab", "-m", "shift"])
                        .spawn()
                        .expect("spawn wtype Shift+Tab")
                } else {
                    std::process::Command::new("/usr/bin/wtype")
                        .args(["-k", "Tab"])
                        .spawn()
                        .expect("spawn wtype Tab")
                });
                let deadline = Instant::now() + Duration::from_millis(600);
                while Instant::now() < deadline {
                    while glib::MainContext::default().pending() {
                        glib::MainContext::default().iteration(false);
                    }
                    if let Some(proc_ref) = child.as_mut()
                        && proc_ref.try_wait().unwrap().is_some()
                    {
                        child = None;
                    }
                    if child.is_none()
                        && gtk::prelude::RootExt::focus(&dialog_root).as_ref() != Some(&before)
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                if let Some(mut proc_left) = child {
                    let _ = proc_left.wait();
                }
                let tail = Instant::now() + Duration::from_millis(40);
                while Instant::now() < tail {
                    while glib::MainContext::default().pending() {
                        glib::MainContext::default().iteration(false);
                    }
                    std::thread::sleep(Duration::from_millis(4));
                }
                let after = gtk::prelude::RootExt::focus(&dialog_root).expect("focus after key");
                assert_ne!(
                    after,
                    before,
                    "real Wayland {} stuck on the same control at height {height}",
                    if backward { "Shift+Tab" } else { "Tab" }
                );
                after
            };
            let mut seen_destroy = false;
            for _ in 0..3 {
                if send_real_tab(false) == destroy.clone().upcast::<gtk::Widget>() {
                    seen_destroy = true;
                }
            }
            assert!(
                seen_destroy,
                "real Wayland Tab never reached Delete permanently at height {height}"
            );
            let mut seen_destroy_back = false;
            let mut seen_cancel_back = false;
            for _ in 0..4 {
                let landed = send_real_tab(true);
                if landed == destroy.clone().upcast::<gtk::Widget>() {
                    seen_destroy_back = true;
                }
                if landed == cancel.clone().upcast::<gtk::Widget>() {
                    seen_cancel_back = true;
                }
            }
            assert!(
                seen_destroy_back && seen_cancel_back,
                "real Wayland Shift+Tab failed full cycle at height {height}"
            );
        }
        assert!(
            initial_ring,
            "initial Cancel focus ring must be visible at height {height}"
        );
        cancel.emit_clicked();
        pump_until("cancel delete", || window.visible_dialog().is_none());
    }
    window.close();
}

fn permanent_delete_rechecks_capability_before_sending_a_request() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let mut sample = demo::snapshot().unwrap();
    let mount = temp.path().join("synthetic");
    sample.status.as_mut().unwrap().accounts[0].mount_path = mount.clone();
    sample.settings.as_mut().unwrap().accounts[0].mount_path = mount;
    let mut settings = sample.settings.unwrap();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    let id = settings.accounts[0].id.clone();
    write_settings(&state, &settings);
    let service = fake_service(&runtime, temp.path(), sample.status.unwrap());
    let app = application("PermanentDeleteCapability");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("writable account", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].can_delete_permanently())
    });
    let window = ui.window.upgrade().unwrap();
    window.present();
    let original = ui.current().unwrap().accounts[0].clone();
    let card = &original;
    ui.confirm_destruction(card.clone(), &card.mount_path.join("stale.txt"));
    pump_until("refusal after a changed primary drive", || {
        displays_text_containing(window.upcast_ref(), "Could not verify a direct OneDrive")
    });
    assert!(window.visible_dialog().is_none());
    assert!(!displays_text_containing(
        window.upcast_ref(),
        "Checking file access"
    ));
    assert_eq!(
        ui.current().unwrap().accounts[0].mount_path,
        card.mount_path
    );
    ui.confirm_destruction(card.clone(), &card.mount_path.join("linked.txt"));
    pump_until("linked file on the original mount", || {
        window
            .visible_dialog()
            .is_some_and(|dialog| button(dialog.upcast_ref(), "Cancel").is_some())
    });
    let dialog = window.visible_dialog().unwrap();
    button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    pump_until("linked file cancelled", || {
        window.visible_dialog().is_none()
    });
    let queries: Vec<serde_json::Value> = service
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter_map(|line| line.strip_prefix("item-access "))
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(queries.len(), 2);
    for (query, path) in queries.iter().zip(["stale.txt", "linked.txt"]) {
        assert_eq!(
            *query,
            serde_json::json!({
                "label":card.label,"path":path,"selection":{"account":card.id,
                "drive":card.collection_id,"root":card.root_id,"mount":card.mount_path}
            })
        );
    }
    let mut changed = cirrove_desktop::model::Overview::from_snapshot(demo::snapshot().unwrap());
    changed.accounts[0].writable = true;
    changed.accounts[0].supports_writes = true;
    changed.accounts[0].supports_permanent_delete = false;
    changed.accounts[0].provider_id = "icloud";
    changed.accounts[0].title = "iCloud Drive (synthetic)".into();
    ui.render(changed);
    expand_all(window.upcast_ref());
    assert!(
        !action_row(window.upcast_ref(), "Delete a file permanently")
            .unwrap()
            .is_visible()
    );
    recovery_snapshot(&window, "CIRROVE_DELETE_CAPABILITY_SNAPSHOT");
    // Simulate activation retained from a previously writable provider/card.
    ui.destroy_path(&original, "blocked.txt", None);
    ui.choose_file_to_destroy(&id);
    let observe_until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < observe_until {
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        assert!(
            !service
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("blocked.txt")),
            "stale iCloud action dispatched a permanent deletion"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut supported = cirrove_desktop::model::Overview::from_snapshot(demo::snapshot().unwrap());
    supported.accounts[0].writable = true;
    let target = |path: &str| cirrove_service::item_access::CheckedFile {
        require_delete_right: true,
        engine_instance: "10101010-1010-4010-8010-101010101010".parse().unwrap(),
        path: path.into(),
        scope: cirrove_core::Scope {
            account: id.clone(),
            provider: "onedrive".into(),
            // A linked target need not be on the primary drive.
            collection: "linked-library".into(),
        },
        item: "selected".into(),
        version: "v1".into(),
    };
    let confirm = |path: &str, current| {
        ui.render(supported.clone());
        ui.ask_to_destroy(
            supported.accounts[0].clone(),
            path.to_owned(),
            Some((target(path), (path == "expired.txt").then_some(1))),
        );
        pump_until("permanent deletion confirmation", || {
            window
                .visible_dialog()
                .is_some_and(|dialog| button(dialog.upcast_ref(), "Delete permanently").is_some())
        });
        // A status update while the user is reading the confirmation.
        ui.render(current);
        assert!(ui.current().unwrap().accounts[0].can_delete_permanently());
        let dialog = window.visible_dialog().unwrap();
        button(dialog.upcast_ref(), "Delete permanently")
            .unwrap()
            .emit_clicked();
        pump_until("confirmation dismissed", || {
            window.visible_dialog().is_none()
        });
        if path != "allowed.txt" {
            let until = Instant::now() + Duration::from_millis(500);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                assert!(
                    !service
                        .requests
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|line| line.contains(path)),
                    "stale OneDrive confirmation dispatched for {path}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    let mut moved = supported.clone();
    moved.accounts[0].mount_path = temp.path().join("another-mount");
    confirm("moved.txt", moved);
    let mut rerooted = supported.clone();
    rerooted.accounts[0].root_id.push_str("-other");
    confirm("rerooted.txt", rerooted);
    confirm("expired.txt", supported.clone());
    confirm("allowed.txt", supported.clone());
    pump_until("supported provider request", || {
        service.requests.lock().unwrap().iter().any(|line| {
            line.starts_with("delete-checked ")
                && line.contains("10101010-1010-4010-8010-101010101010")
                && line.contains("allowed.txt")
                && line.contains(r#""require_delete_right":true"#)
                && line.contains("selected")
                && line.contains("v1")
        })
    });
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| { line.contains("moved.txt") || line.contains("rerooted.txt") }),
        "a changed OneDrive mount inherited the previous confirmation"
    );
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("blocked.txt"))
    );
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

const NEEDS: &str = "requires a graphical display; synthetic local socket/accounts only";

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--plugin-fixture") {
        return plugin_window::serve().unwrap();
    }
    if std::env::args().nth(1).as_deref() == Some("--plugin-window") {
        adw::init().unwrap();
        return plugin_window::scenario(std::env::args().nth(2).unwrap() == "writable");
    }
    let mut args = std::env::args().skip(1);
    let mut run_ignored = false;
    let mut filters = Vec::new();
    let mut skips = Vec::new();
    let mut exact = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ignored" | "--include-ignored" => run_ignored = true,
            "--exact" => exact = true,
            "--skip" => skips.push(args.next().expect("--skip requires a test name")),
            flag if flag.starts_with("--skip=") => skips.push(flag[7..].to_owned()),
            // Flags that take a value we do not use.
            "--test-threads" | "--color" | "--format" | "--logfile" | "-Z" => {
                args.next();
            }
            flag if flag.starts_with('-') => {}
            _ => filters.push(arg),
        }
    }
    let matches = |name: &str, filter: &str| {
        if exact {
            name == filter
        } else {
            name.contains(filter)
        }
    };
    let selected: Vec<_> = SCENARIOS
        .iter()
        .filter(|(name, _)| {
            (filters.is_empty() || filters.iter().any(|f| matches(name, f)))
                && !skips.iter().any(|skip| matches(name, skip))
        })
        .collect();
    println!("\nrunning {} tests", selected.len());
    if !run_ignored {
        for (name, _) in &selected {
            println!("test {name} ... ignored, {NEEDS}");
        }
        println!(
            "\ntest result: ok. 0 passed; 0 failed; {} ignored; 0 measured; {} filtered out\n",
            selected.len(),
            SCENARIOS.len() - selected.len()
        );
        return;
    }
    if std::env::var_os("CIRROVE_DELETE_GERMAN").is_some()
        || std::env::var_os("CIRROVE_DELETE_DPI").is_some()
    {
        assert!(
            selected.len() == 1
                && selected[0].0 == "permanent_delete_long_path_remains_identifiable",
            "run the delete layout check separately"
        );
    }
    // The catalogue is process-wide. Other scenarios expect the source strings.
    if std::env::var_os("CIRROVE_EMPTY_GERMAN").is_some() {
        assert!(
            selected.len() == 1
                && selected[0].0 == "an_empty_first_launch_has_a_complete_connection_card",
            "run the German first launch scenario in its own process with --exact"
        );
    }
    if std::env::var_os("CIRROVE_RECOVERY_GERMAN").is_some() {
        assert!(
            selected.len() == 1
                && matches!(
                    selected[0].0,
                    "recovery_permissions_are_readable_and_dismissible"
                        | "recovery_picker_uses_bounded_local_history_without_cloud_mutation"
                        | "active_working_recovery_requires_exact_receipts_and_reports_stale_selection"
                        | "disabled_account_offers_local_recovery_without_a_daemon"
                ),
            "run the German recovery scenario in its own process with --exact"
        );
    }
    adw::init().unwrap();
    let mut failed = 0;
    for (name, run) in &selected {
        match std::panic::catch_unwind(run) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                failed += 1;
                println!("test {name} ... FAILED");
            }
        }
    }
    println!(
        "\ntest result: {}. {} passed; {failed} failed; 0 ignored; 0 measured; {} filtered out\n",
        if failed == 0 { "ok" } else { "FAILED" },
        selected.len() - failed,
        SCENARIOS.len() - selected.len()
    );
    if failed > 0 {
        std::process::exit(101);
    }
}

fn native_import_dialog_rechecks_identity_and_dispatches_one_explicit_request() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap().keep();
    let state = temp.as_path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let mut sample = demo::snapshot().unwrap();
    let settings = sample.settings.as_mut().unwrap();
    settings.accounts[0].registration = cirrove_auth::AppRegistration::ICloud;
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadWrite;
    settings.accounts[0].drive.id = "drive".into();
    settings.accounts[0].drive.drive_type = "icloud_drive".into();
    settings.accounts[0].root_id = cirrove_icloud::ROOT_ID.into();
    settings.accounts[0].identity.tenant_id.clear();
    settings.accounts[0].identity.graph_user_id.clear();
    write_settings(&state, settings);
    let status = sample.status.as_mut().unwrap();
    status.accounts[0].provider = "icloud".into();
    status.accounts[0].drive_id = "drive".into();
    status.accounts[0].root_id = cirrove_icloud::ROOT_ID.into();
    status.accounts[0].tenant.clear();
    status.accounts[0].mounted = true;
    status.accounts[0].state = "ready".into();
    let service = fake_service(&runtime, temp.as_path(), sample.status.unwrap());
    let app = application("NativeImport");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    pump_until("eligible native import", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].can_import_native_package())
    });
    let window = ui.window.upgrade().unwrap();
    window.set_default_size(650, 340);
    window.present();
    expand_all(window.upcast_ref());
    let selected = ui.current().unwrap().accounts[0].clone();
    assert!(
        action_row(window.upcast_ref(), "Import an iWork document")
            .unwrap()
            .is_visible()
    );
    let archive = temp.as_path().join("Document.pages");
    // No archive is opened in the desktop; a real daemon owns validation.
    ui.native_import_dialog(selected.clone(), archive.clone());
    pump_until("import fields", || {
        entry_row(window.upcast_ref(), "New document name").is_some()
            && button(window.upcast_ref(), "Cancel").is_some()
    });
    {
        let dlg = window.visible_dialog().expect("native import dialog");
        let cancel_btn = button(dlg.upcast_ref(), "Cancel").expect("Cancel on native import");
        assert!(
            gtk::prelude::GtkWindowExt::gets_focus_visible(&window)
                && gtk::prelude::RootExt::focus(&window)
                    == Some(cancel_btn.upcast::<gtk::Widget>()),
            "native import dialog must start with visible focus on Cancel"
        );
        if let Some(scroll) = entry_row(dlg.upcast_ref(), "New document name")
            .unwrap()
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            assert!(
                scroll.vadjustment().value() <= 1.0,
                "native import dialog opened scrolled past its title: {}",
                scroll.vadjustment().value()
            );
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                && std::path::Path::new("/usr/bin/wtype").is_file()
            {
                pump_until("window active before scroll stop traversal", || {
                    window.is_active()
                });
                let settle = Instant::now() + Duration::from_millis(120);
                while Instant::now() < settle {
                    while glib::MainContext::default().pending() {
                        glib::MainContext::default().iteration(false);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let mut reached_scroll = false;
            for _ in 0..8 {
                window.emit_move_focus(gtk::DirectionType::TabForward);
                if gtk::prelude::RootExt::focus(&window)
                    == Some(scroll.clone().upcast::<gtk::Widget>())
                {
                    reached_scroll = true;
                    break;
                }
            }
            assert!(
                reached_scroll,
                "TabForward must reach overflowing native import scroll stop"
            );
            let adj = scroll.vadjustment();
            assert!(
                adj.upper() > adj.page_size() + 1.0,
                "native import dialog at 340px must overflow vertically"
            );
            let send_scroll_key = |key_name: &str, gdk_key: gtk::gdk::Key| {
                if std::env::var_os("WAYLAND_DISPLAY").is_some()
                    && std::path::Path::new("/usr/bin/wtype").is_file()
                {
                    pump_until("window active for scroll key", || window.is_active());
                    let mut child = std::process::Command::new("/usr/bin/wtype")
                        .args(["-k", key_name])
                        .spawn()
                        .expect("spawn wtype scroll key");
                    let deadline = Instant::now() + Duration::from_millis(600);
                    while Instant::now() < deadline {
                        while glib::MainContext::default().pending() {
                            glib::MainContext::default().iteration(false);
                        }
                        if child.try_wait().unwrap().is_some() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let _ = child.wait();
                    let tail = Instant::now() + Duration::from_millis(40);
                    while Instant::now() < tail {
                        while glib::MainContext::default().pending() {
                            glib::MainContext::default().iteration(false);
                        }
                        std::thread::sleep(Duration::from_millis(4));
                    }
                } else {
                    let controllers = dlg.observe_controllers();
                    let mut handled = false;
                    for i in 0..controllers.n_items() {
                        if let Some(ctrl) = controllers
                            .item(i)
                            .and_downcast::<gtk::EventControllerKey>()
                            && ctrl.emit_by_name::<bool>(
                                "key-pressed",
                                &[&gdk_key, &0u32, &gtk::gdk::ModifierType::empty()],
                            )
                        {
                            handled = true;
                            break;
                        }
                    }
                    assert!(handled, "scroll key {key_name} was not handled");
                }
            };
            let start_val = adj.value();
            send_scroll_key("Down", gtk::gdk::Key::Down);
            let after_down = adj.value();
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(scroll.clone().upcast::<gtk::Widget>()),
                "Down on focused dialog scroll stop must keep focus on the scroll stop"
            );
            assert!(
                after_down > start_val + 1.0,
                "Down on focused dialog scroll stop must advance vadjustment (was {start_val}, now {after_down})"
            );
            send_scroll_key("Up", gtk::gdk::Key::Up);
            let after_up = adj.value();
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(scroll.clone().upcast::<gtk::Widget>()),
                "Up on focused dialog scroll stop must keep focus on the scroll stop"
            );
            assert!(
                after_up < after_down - 1.0,
                "Up on focused dialog scroll stop must step vadjustment back (was {after_down}, now {after_up})"
            );
            send_scroll_key("End", gtk::gdk::Key::End);
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(scroll.clone().upcast::<gtk::Widget>()),
                "End on focused dialog scroll stop must keep focus on the scroll stop"
            );
            assert!(
                (adj.value() - (adj.upper() - adj.page_size())).abs() <= 1.5,
                "End on focused dialog scroll stop must reach bottom (value={}, max={})",
                adj.value(),
                adj.upper() - adj.page_size()
            );
            send_scroll_key("Home", gtk::gdk::Key::Home);
            assert_eq!(
                gtk::prelude::RootExt::focus(&window),
                Some(scroll.clone().upcast::<gtk::Widget>()),
                "Home on focused dialog scroll stop must keep focus on the scroll stop"
            );
            assert!(
                adj.value() <= 1.0,
                "Home on focused dialog scroll stop must return to top (value={})",
                adj.value()
            );
            let _ = button(dlg.upcast_ref(), "Cancel").unwrap().grab_focus();
        }
    }
    let name = entry_row(window.upcast_ref(), "New document name").unwrap();
    assert_eq!(
        name.text(),
        "Document.pages",
        "regular .pages archives keep their full suggested name"
    );
    assert_eq!(
        entry_row(window.upcast_ref(), "Document folder")
            .unwrap()
            .text(),
        "Document.pages"
    );
    assert!(entry_row(window.upcast_ref(), "Destination folder").is_some());
    name.set_text("New 'document'.pages");
    recovery_snapshot(&window, "CIRROVE_NATIVE_IMPORT_SNAPSHOT");
    let mut changed = ui.current().unwrap();
    changed.accounts[0].writable = false;
    ui.render(changed);
    // A previously opened chooser cannot authorize writes after downgrade.
    pump_until("import confirmation mapped", || {
        button(window.upcast_ref(), "Import").is_some()
    });
    button(window.upcast_ref(), "Import")
        .unwrap()
        .emit_clicked();
    assert!(
        !service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("import-native-package "))
    );
    let mut restored = ui.current().unwrap();
    restored.accounts[0] = selected.clone();
    ui.render(restored);
    ui.submit_native_import(
        &selected,
        archive.clone(),
        "Document.pages".into(),
        "Reports".into(),
        "New 'document'.pages".into(),
    );
    pump_until("single explicit import request", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("import-native-package "))
    });
    let lines = service.requests.lock().unwrap();
    let imports: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("import-native-package "))
        .collect();
    assert_eq!(imports.len(), 1);
    let request: cirrove_service::ImportNativePackageRequest =
        serde_json::from_str(imports[0].strip_prefix("import-native-package ").unwrap()).unwrap();
    assert_eq!(request.label, selected.label);
    assert_eq!(
        request.expected_account_id.as_deref(),
        Some(selected.id.as_str())
    );
    assert_eq!(request.archive, archive);
    assert_eq!(request.expected_root.as_deref(), Some("Document.pages"));
    assert_eq!(
        request.source_layout,
        cirrove_service::native_import::PackageSourceLayout::Wrapped
    );
    assert_eq!(request.parent, "Reports");
    assert_eq!(request.name, "New 'document'.pages");
    drop(lines);
    pump_until("explicit refusal visible", || {
        displays_text(window.upcast_ref(), "synthetic import refusal")
    });
    // The fixture refuses the import; it must never cause a retry.
    pump_until("refusal answered", || {
        button(window.upcast_ref(), "Import document…").is_some_and(|b| b.is_sensitive())
    });
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count(),
        1
    );
    // The explicit flat choice drives the real form and still submits only once.
    let flat_archive = temp.as_path().join("actual-flat-export.numbers");
    assert!(!flat_archive.exists());
    ui.native_import_dialog(selected.clone(), flat_archive.clone());
    pump_until("explicit archive layout", || {
        combo_row(window.upcast_ref(), "Archive layout").is_some()
    });
    let layout = combo_row(window.upcast_ref(), "Archive layout").unwrap();
    assert_eq!(
        layout.selected(),
        0,
        "existing wrapped choice is the default"
    );
    let root = entry_row(window.upcast_ref(), "Document folder").unwrap();
    assert!(root.is_sensitive());
    layout.set_selected(1);
    assert!(!root.is_sensitive());
    root.set_text("This must not become a fabricated wrapper.numbers");
    entry_row(window.upcast_ref(), "New document name")
        .unwrap()
        .set_text("Explicit copy.numbers");
    entry_row(window.upcast_ref(), "Destination folder")
        .unwrap()
        .set_text("Reports");
    pump_until("flat import enabled", || {
        button(window.upcast_ref(), "Import").is_some_and(|b| b.is_sensitive())
    });
    button(window.upcast_ref(), "Import")
        .unwrap()
        .emit_clicked();
    pump_until("one additional explicit flat request", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count()
            == 2
    });
    let requests = service.requests.lock().unwrap();
    let line = requests
        .iter()
        .filter(|line| line.starts_with("import-native-package "))
        .nth(1)
        .unwrap();
    let wire: serde_json::Value =
        serde_json::from_str(line.strip_prefix("import-native-package ").unwrap()).unwrap();
    let flat: cirrove_service::ImportNativePackageRequest =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        flat.source_layout,
        cirrove_service::native_import::PackageSourceLayout::FlatNumbers
    );
    assert!(flat.expected_root.is_none());
    assert!(wire["expected_root"].is_null());
    assert_eq!(wire["source_layout"], "flat_numbers");
    assert_eq!(
        flat.expected_account_id.as_deref(),
        Some(selected.id.as_str())
    );
    assert_eq!(flat.archive, flat_archive);
    assert_eq!(flat.name, "Explicit copy.numbers");
    assert_eq!(flat.parent, "Reports");
    assert!(
        !flat.archive.exists(),
        "Desktop must not open or rewrite the archive"
    );
    drop(requests);
    pump_until("flat Numbers refusal answered", || {
        button(window.upcast_ref(), "Import document…").is_some_and(|b| b.is_sensitive())
    });
    let pages_archive = temp.as_path().join("actual-flat-export.pages");
    assert!(!pages_archive.exists());
    ui.native_import_dialog(selected.clone(), pages_archive.clone());
    pump_until("explicit Pages archive layout", || {
        combo_row(window.upcast_ref(), "Archive layout").is_some()
    });
    let layout = combo_row(window.upcast_ref(), "Archive layout").unwrap();
    assert_eq!(
        layout.selected(),
        0,
        "Pages filenames do not select a layout"
    );
    let root = entry_row(window.upcast_ref(), "Document folder").unwrap();
    assert!(root.is_sensitive());
    layout.set_selected(2);
    assert!(!root.is_sensitive());
    root.set_text("This must not become a fabricated wrapper.pages");
    let name = entry_row(window.upcast_ref(), "New document name").unwrap();
    name.set_text("Wrong format.numbers");
    pump_until("flat Pages wrong format refused", || {
        button(window.upcast_ref(), "Import").is_some_and(|b| !b.is_sensitive())
    });
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count(),
        2
    );
    name.set_text("Explicit copy.pages");
    entry_row(window.upcast_ref(), "Destination folder")
        .unwrap()
        .set_text("Reports");
    pump_until("flat Pages import enabled", || {
        button(window.upcast_ref(), "Import").is_some_and(|b| b.is_sensitive())
    });
    button(window.upcast_ref(), "Import")
        .unwrap()
        .emit_clicked();
    pump_until("one additional explicit flat Pages request", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count()
            == 3
    });
    let requests = service.requests.lock().unwrap();
    let line = requests
        .iter()
        .filter(|line| line.starts_with("import-native-package "))
        .nth(2)
        .unwrap();
    let wire: serde_json::Value =
        serde_json::from_str(line.strip_prefix("import-native-package ").unwrap()).unwrap();
    let pages: cirrove_service::ImportNativePackageRequest =
        serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        pages.source_layout,
        cirrove_service::native_import::PackageSourceLayout::FlatPages
    );
    assert!(pages.expected_root.is_none());
    assert!(wire["expected_root"].is_null());
    assert_eq!(wire["source_layout"], "flat_pages");
    assert_eq!(
        pages.expected_account_id.as_deref(),
        Some(selected.id.as_str())
    );
    assert_eq!(pages.archive, pages_archive);
    assert_eq!(pages.name, "Explicit copy.pages");
    assert_eq!(pages.parent, "Reports");
    assert!(
        !pages.archive.exists(),
        "Desktop must not open or rewrite the archive"
    );
    drop(requests);
    pump_until("flat Pages refusal answered", || {
        button(window.upcast_ref(), "Import document…").is_some_and(|b| b.is_sensitive())
    });
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count(),
        3,
        "a refused Pages import must not be retried"
    );
    // Package update dialog at 340px must start on Close, cycle without invisible stops,
    // and restore focus to Check for updates when closed (including after Check for updates
    // disables and re-enables itself during an async update check).
    let check_updates =
        button(window.upcast_ref(), "Check for updates").expect("Check for updates button");
    assert!(check_updates.grab_focus());
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(check_updates.clone().upcast::<gtk::Widget>())
    );
    check_updates.emit_clicked();
    pump_until("update check re-enabled button", || {
        check_updates.is_sensitive()
    });
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(check_updates.clone().upcast::<gtk::Widget>()),
        "async Check for updates completion must preserve keyboard focus on Check for updates"
    );
    ui.offer_update_tag(
        "v0.6.0",
        "https://github.com/Dandiccf/cirrove/releases/tag/v0.6.0",
    );
    pump_until("update dialog visible", || {
        window.visible_dialog().is_some_and(|d| {
            button(d.upcast_ref(), "Close").is_some_and(|b| b.width() > 0)
                && button(d.upcast_ref(), "Open release page").is_some_and(|b| b.width() > 0)
        })
    });
    let upd_dlg = window.visible_dialog().unwrap();
    let upd_close = button(upd_dlg.upcast_ref(), "Close").unwrap();
    let upd_open = button(upd_dlg.upcast_ref(), "Open release page").unwrap();
    pump_until("update dialog Close focused", || {
        gtk::prelude::RootExt::focus(&window) == Some(upd_close.clone().upcast::<gtk::Widget>())
    });
    window.emit_move_focus(gtk::DirectionType::TabForward);
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(upd_open.clone().upcast::<gtk::Widget>()),
        "first Tab in update dialog must reach Open release page without an invisible stop"
    );
    window.emit_move_focus(gtk::DirectionType::TabForward);
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(upd_close.clone().upcast::<gtk::Widget>()),
        "second Tab in update dialog must wrap directly back to Close"
    );
    upd_close.emit_clicked();
    pump_until("update dialog closed", || window.visible_dialog().is_none());
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(check_updates.upcast::<gtk::Widget>()),
        "closing package update dialog must restore focus to Check for updates rather than Help"
    );
    window.close();
    service.task.abort();
}

fn saved_native_imports_are_paged_account_bound_and_observer_only() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    let mut settings = sample.settings.unwrap();
    let account = &mut settings.accounts[0];
    account.registration = cirrove_auth::AppRegistration::ICloud;
    account.access = cirrove_auth::AccessMode::ReadWrite;
    account.drive.id = "drive".into();
    account.drive.drive_type = "icloud_drive".into();
    account.root_id = cirrove_icloud::ROOT_ID.into();
    account.identity.tenant_id.clear();
    account.identity.graph_user_id.clear();
    write_settings(&state, &settings);
    let mut status = sample.status.unwrap();
    status.accounts[0].provider = "icloud".into();
    status.accounts[0].drive_id = "drive".into();
    status.accounts[0].root_id = cirrove_icloud::ROOT_ID.into();
    status.accounts[0].tenant.clear();
    status.accounts[0].mounted = true;
    status.accounts[0].state = "ready".into();
    status.accounts[0].jobs.clear();
    let service = fake_service(&runtime, temp.path(), status);
    service.native_import_enabled.store(true, Ordering::SeqCst);
    *service.native_imports.lock().unwrap() = vec![
        cirrove_service::journal::NativeImportSelection {
            operation: "00000000-0000-4000-8000-000000000041".parse().unwrap(),
            sequence: 2,
            state: cirrove_service::journal::UploadState::Uploaded,
            parent: cirrove_icloud::ROOT_ID.into(),
            name: "Earlier.pages".into(),
            remote_item: Some("FILE::com.apple.CloudDocs::earlier".into()),
            completion_receipt_recorded: true,
        },
        cirrove_service::journal::NativeImportSelection {
            operation: "00000000-0000-4000-8000-000000000042".parse().unwrap(),
            sequence: 3,
            state: cirrove_service::journal::UploadState::Pending,
            parent: cirrove_icloud::ROOT_ID.into(),
            name: "Imported.pages".into(),
            remote_item: None,
            completion_receipt_recorded: false,
        },
    ];
    let app = application("SavedNativeImports");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state: state.clone(),
            socket: service.socket.clone(),
        },
    );
    pump_until("saved import capabilities", || {
        ui.current().is_some_and(|v| {
            v.accounts[0].can_list_native_imports() && v.accounts[0].can_watch_native_import()
        })
    });
    let window = ui.window.upgrade().unwrap();
    expand_all(window.upcast_ref());
    let selected = ui.current().unwrap().accounts[0].clone();
    ui.native_import_dialog(selected.clone(), temp.path().join("Imported.pages"));
    pump_until("explicit import button", || {
        button(window.upcast_ref(), "Import").is_some()
    });
    button(window.upcast_ref(), "Import")
        .unwrap()
        .emit_clicked();
    pump_until("typed running import", || {
        ui.current().is_some_and(|v| {
            v.accounts[0].running.iter().any(|job| {
                job.running
                    && job.import_progress.as_ref().is_some_and(|p| {
                        p.operation.to_string() == "00000000-0000-4000-8000-000000000042"
                    })
            })
        })
    });
    assert!(!displays_text(
        window.upcast_ref(),
        "Document imported and available in Files."
    ));
    let make_visible = |job: &mut cirrove_service::jobs::Job| {
        job.state = cirrove_service::jobs::JobState::Succeeded;
        job.files_done = 1;
        job.bytes_done = 10;
        job.native_import.as_mut().unwrap().remote = Some(cirrove_core::Node {
            id: format!("FILE::com.apple.CloudDocs::{}", job.name),
            parent_id: Some(cirrove_icloud::ROOT_ID.into()),
            name: job.name.clone(),
            kind: cirrove_core::NodeKind::Folder,
            size: 10,
            modified_unix: 1,
            etag: Some("verified-E1".into()),
            content_version: None,
            target: None,
            package: true,
        });
    };
    make_visible(&mut service.response.lock().unwrap().accounts[0].jobs[0]);
    ui.refresh();
    pump_until("published import receipt shown", || {
        displays_text(
            window.upcast_ref(),
            "Document imported and available in Files.",
        )
    });
    // A service restart loses transient jobs. A socket hiccup cannot resubmit them.
    service.response.lock().unwrap().accounts[0].jobs.clear();
    service.native_drop_status.store(true, Ordering::SeqCst);
    ui.refresh();
    pump_until("socket outage visible", || {
        ui.current().is_some_and(|v| !v.service_reachable)
    });
    ui.refresh();
    pump_until("reconnected without jobs", || {
        ui.current()
            .is_some_and(|v| v.service_reachable && v.accounts[0].running.is_empty())
    });
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count(),
        1
    );
    button(window.upcast_ref(), "Saved imports…")
        .unwrap()
        .emit_clicked();
    pump_until("empty historical page", || {
        displays_text(window.upcast_ref(), "No saved imports on this page.")
    });
    button(window.upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("historical completion wording", || {
        displays_text(
            window.upcast_ref(),
            "#2 · Upload completion recorded. Check to confirm current availability.",
        ) && displays_text(
            window.upcast_ref(),
            "#3 · This import remains saved. Checking observes its progress without submitting another copy.",
        )
    });
    {
        let dlg = window.visible_dialog().expect("saved imports dialog");
        let close_btn = button(dlg.upcast_ref(), "Close").expect("Close on saved imports");
        assert!(
            gtk::prelude::RootExt::focus(&window) == Some(close_btn.upcast::<gtk::Widget>()),
            "saved imports dialog must start focused on Close"
        );
        let earlier_row = action_row(dlg.upcast_ref(), "Earlier.pages").unwrap();
        if let Some(scroll) = earlier_row
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            assert!(
                scroll.vadjustment().value() <= 1.0,
                "saved imports dialog opened scrolled past its title: {}",
                scroll.vadjustment().value()
            );
        }
        let title_label = mapped_labels(earlier_row.upcast_ref())
            .into_iter()
            .find(|l| l.text() == "Earlier.pages")
            .expect("Earlier.pages title label");
        assert!(
            no_added_hyphens(&title_label)
                && title_label.width() >= 200
                && title_label.layout().line_count() <= 2,
            "saved import filename collapsed or hyphenated: width={} lines={}",
            title_label.width(),
            title_label.layout().line_count()
        );
    }
    assert!(!displays_text(
        window.upcast_ref(),
        "Document imported and available in Files."
    ));
    // The initial import toast must not queue the observer-acceptance toast
    // beyond the held status exchange's existing deadline.
    pump_until("earlier import toast cleared", || {
        !displays_text(
            window.upcast_ref(),
            "Import started. Progress appears with this connection's transfers.",
        )
    });
    // Hold the status request started after the watch reply. Only the accepted
    // reply can expose a live operation before fresh status becomes available.
    service.hold_next.store(true, Ordering::SeqCst);
    let earlier = action_row(window.upcast_ref(), "Earlier.pages").unwrap();
    button(earlier.upcast_ref(), "Check saved import")
        .unwrap()
        .emit_clicked();
    pump_until("exact operation observer", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("watch-native-import "))
    });
    pump_until("watch reply accepted", || {
        displays_text(
            window.upcast_ref(),
            "Checking the saved import. Progress appears with this connection's transfers.",
        )
    });
    {
        let settle_toast = Instant::now() + Duration::from_millis(120);
        while Instant::now() < settle_toast {
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let watch_toast = mapped_labels(window.upcast_ref())
            .into_iter()
            .find(|l| {
                l.text()
                    == "Checking the saved import. Progress appears with this connection's transfers."
            })
            .expect("saved import toast label");
        assert_toast_fits_pill(&window, &watch_toast);
    }
    let observed = ui.current();
    assert!(
        observed
            .as_ref()
            .is_some_and(|v| v.accounts[0].running.iter().any(|job| job.running
                && job.import_progress.as_ref().is_some_and(
                    |p| p.operation.to_string() == "00000000-0000-4000-8000-000000000041"
                ))),
        "accepted observer reply must publish its exact operation before held status refresh; observed reachable/jobs: {:?}",
        observed
            .as_ref()
            .map(|v| (v.service_reachable, &v.accounts[0].running))
    );
    let watch_line = service
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|line| line.starts_with("watch-native-import "))
        .cloned()
        .unwrap();
    let watched: cirrove_service::WatchNativeImportRequest =
        serde_json::from_str(watch_line.split_once(' ').unwrap().1).unwrap();
    assert_eq!(watched.expected_account_id, selected.id);
    assert_eq!(watched.label, selected.label);
    assert_eq!(
        watched.operation.to_string(),
        "00000000-0000-4000-8000-000000000041"
    );
    // The response was accepted, but its status request is still held. A
    // second explicit request must be stopped by the newly published job.
    ui.watch_saved_native_import(&selected, watched.clone());
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("watch-native-import "))
            .count(),
        1
    );
    make_visible(&mut service.response.lock().unwrap().accounts[0].jobs[0]);
    service.reply_gate.add_permits(1);
    ui.refresh();
    pump_until("watched publication shown", || {
        displays_text(
            window.upcast_ref(),
            "Document imported and available in Files.",
        )
    });
    // Fresh read-only policy may discover history but cannot attach watchers.
    service.response.lock().unwrap().accounts[0].jobs.clear();
    settings.accounts[0].access = cirrove_auth::AccessMode::ReadOnly;
    write_settings(&state, &settings);
    ui.refresh();
    pump_until("read-only history capability", || {
        ui.current().is_some_and(|v| {
            v.accounts[0].can_list_native_imports() && !v.accounts[0].can_watch_native_import()
        })
    });
    let before_watch = service
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.starts_with("watch-native-import "))
        .count();
    ui.watch_saved_native_import(&selected, watched.clone());
    let saved_imports_btn = button(window.upcast_ref(), "Saved imports…").unwrap();
    assert!(saved_imports_btn.grab_focus());
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(saved_imports_btn.clone().upcast::<gtk::Widget>())
    );
    saved_imports_btn.emit_clicked();
    pump_until("read-only first page", || {
        window
            .visible_dialog()
            .is_some_and(|d| button(d.upcast_ref(), "Next page").is_some())
    });
    button(window.visible_dialog().unwrap().upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("read-only historical rows", || {
        window.visible_dialog().is_some_and(|d| {
            displays_text(
                d.upcast_ref(),
                "#2 · Upload completion recorded. Check to confirm current availability.",
            ) && button(d.upcast_ref(), "Check saved import").is_some()
                && button(d.upcast_ref(), "Close").is_some()
        })
    });
    button(window.visible_dialog().unwrap().upcast_ref(), "Close")
        .unwrap()
        .emit_clicked();
    pump_until("read-only saved imports dialog closed", || {
        window.visible_dialog().is_none()
    });
    let after_saved_focus = gtk::prelude::RootExt::focus(&window);
    assert_eq!(
        after_saved_focus,
        Some(saved_imports_btn.clone().upcast::<gtk::Widget>()),
        "closing Saved iWork imports dialog must restore focus to Saved imports… rather than {:?}",
        after_saved_focus.as_ref().and_then(|w| w
            .tooltip_text()
            .or_else(|| w.parent().and_then(|p| p.tooltip_text())))
    );
    saved_imports_btn.emit_clicked();
    pump_until("read-only first page repeat", || {
        window
            .visible_dialog()
            .is_some_and(|d| button(d.upcast_ref(), "Next page").is_some())
    });
    button(window.visible_dialog().unwrap().upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("read-only historical rows repeat", || {
        window.visible_dialog().is_some_and(|d| {
            displays_text(
                d.upcast_ref(),
                "#2 · Upload completion recorded. Check to confirm current availability.",
            ) && button(d.upcast_ref(), "Check saved import").is_some()
        })
    });
    let earlier = action_row(window.upcast_ref(), "Earlier.pages").unwrap();
    let check = button(earlier.upcast_ref(), "Check saved import").unwrap();
    assert!(!check.is_sensitive());
    check.emit_clicked();
    assert_eq!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("watch-native-import "))
            .count(),
        before_watch
    );
    pump_until("read-only saved imports repeat closed", || {
        window.visible_dialog().is_none()
    });
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(saved_imports_btn.upcast::<gtk::Widget>()),
        "closing Saved iWork imports dialog via action must also restore focus to Saved imports…"
    );
    let lines = service.requests.lock().unwrap();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("import-native-package "))
            .count(),
        1
    );
    for line in lines
        .iter()
        .filter(|line| line.starts_with("list-native-imports "))
    {
        let request: cirrove_service::ListNativeImportsRequest =
            serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
        assert_eq!(request.expected_account_id, selected.id);
        assert_eq!(request.label, selected.label);
        assert_eq!(request.limit, 25);
    }
    assert!(!lines.iter().any(|line| line.starts_with("retry ")
        || line.starts_with("retry-stuck")
        || line.starts_with("discard-stuck")
        || line.starts_with("keep-both")
        || line.starts_with("replace-native-package ")));
    drop(lines);
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn post_update_restart_runs_automatically_when_idle_and_warns_when_files_are_open() {
    use cirrove_service::post_update::RestartBlockers;
    use std::sync::atomic::AtomicUsize;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    cirrove_service::private_dir(&state).unwrap();
    let sample = demo::snapshot().unwrap();
    write_settings(&state, &sample.settings.unwrap());
    let mut status = sample.status.unwrap();
    status.restart_required = true;
    let service = fake_service(&runtime, temp.path(), status);

    let current_blockers = Arc::new(Mutex::new(RestartBlockers {
        mount_users: vec!["nvim".into()],
        active_uploads: 0,
        active_jobs: 0,
        ..Default::default()
    }));
    let restart_calls = Arc::new(AtomicUsize::new(0));

    let app = application("PostUpdateRestart");
    let ui = Window::new(
        &app,
        Backend::Live {
            runtime: runtime.handle().clone(),
            state,
            socket: service.socket.clone(),
        },
    );
    {
        let blockers_ref = current_blockers.clone();
        let calls_ref = restart_calls.clone();
        let replies_ref = service.response.clone();
        ui.set_post_update_hooks(
            true,
            Arc::new(move |_| {
                let b = blockers_ref.lock().unwrap().clone();
                Box::pin(async move { b })
            }),
            Arc::new(move |_| {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                replies_ref.lock().unwrap().restart_required = false;
                Box::pin(async move { Ok(true) })
            }),
        );
    }
    ui.refresh();
    let window = ui.window.upgrade().unwrap();
    window.present();

    // 1. Busy mount (`nvim` holds an open file): automatic restart is withheld,
    //    and the banner reveals its "Restart now" action button.
    pump_until("restart banner revealed when file is open", || {
        ui.current().is_some_and(|v| v.restart_required)
            && button(window.upcast_ref(), "Restart now").is_some()
    });
    assert_eq!(
        restart_calls.load(Ordering::SeqCst),
        0,
        "must not auto-restart service while an application has open files on a mount"
    );

    // 2. Clicking "Restart now" while `nvim` still holds an open file shows a confirmation
    //    dialog naming `nvim` with initial focus on "Cancel".
    button(window.upcast_ref(), "Restart now")
        .unwrap()
        .emit_clicked();
    pump_until("busy restart warning dialog", || {
        window.visible_dialog().is_some_and(|dlg| {
            button(dlg.upcast_ref(), "Cancel").is_some()
                && button(dlg.upcast_ref(), "Restart anyway").is_some()
        })
    });
    let dlg = window.visible_dialog().unwrap();
    let cancel_btn = button(dlg.upcast_ref(), "Cancel").unwrap();
    assert_eq!(
        gtk::prelude::RootExt::focus(&window),
        Some(cancel_btn.clone().upcast::<gtk::Widget>()),
        "busy restart warning dialog must focus Cancel first"
    );
    assert!(
        mapped_labels(dlg.upcast_ref())
            .iter()
            .any(|lbl| lbl.text().contains("nvim")),
        "busy restart warning dialog must name the blocking application"
    );
    cancel_btn.emit_clicked();
    pump_until("busy restart dialog cancelled", || {
        window.visible_dialog().is_none()
    });
    assert_eq!(restart_calls.load(Ordering::SeqCst), 0);

    // 3. Once the open file is closed, clicking "Restart now" restarts immediately
    //    without a warning dialog and hides the banner.
    current_blockers.lock().unwrap().mount_users.clear();
    button(window.upcast_ref(), "Restart now")
        .unwrap()
        .emit_clicked();
    pump_until("manual restart completed once idle", || {
        restart_calls.load(Ordering::SeqCst) == 1
            && ui.current().is_some_and(|v| !v.restart_required)
            && button(window.upcast_ref(), "Restart now").is_none()
    });

    // 4. A subsequent update arriving while no files or transfers are open
    //    restarts automatically without requiring any click or showing the banner.
    service.response.lock().unwrap().restart_required = true;
    ui.refresh();
    pump_until("idle update auto-restarted seamlessly", || {
        restart_calls.load(Ordering::SeqCst) == 2
            && ui.current().is_some_and(|v| !v.restart_required)
    });
    assert!(
        button(window.upcast_ref(), "Restart now").is_none(),
        "banner must stay hidden after automatic idle restart completes"
    );

    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

fn manage_sharing_window_handles_restrictions_and_creates_confirmed_links() {
    use cirrove_desktop::ui::share::ShareWindow;
    use cirrove_service::{manager::AccountStatus, sharing::utc_date_after_days};
    use serde_json::{Value, json};
    use std::time::SystemTime;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let file_path = mount.join("Proposal.docx");
    std::fs::write(&file_path, b"doc").unwrap();
    let socket = temp.path().join("control.sock");
    let listener = {
        let _enter = runtime.enter();
        tokio::net::UnixListener::bind(&socket).unwrap()
    };

    let status_account = Arc::new(Mutex::new(AccountStatus {
        account_id: "acc-1".into(),
        label: "Work".into(),
        provider: "onedrive".into(),
        drive_id: "drive-1".into(),
        root_id: "root".into(),
        mount_path: mount.clone(),
        mounted: true,
        ..Default::default()
    }));
    let sharing_reply = Arc::new(Mutex::new(json!({
        "item_name": "Proposal.docx",
        "url": "https://contoso.sharepoint.com/sites/team/Proposal.docx",
        "restriction_code": "read_only_mount",
        "restriction": "RAW_ENGLISH_DAEMON_RESTRICTION"
    })));
    let create_reply = Arc::new(Mutex::new(json!({
        "url": "https://1drv.ms/w/s!CreatedFromDialog1"
    })));
    let create_requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let hold_create: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>> = Arc::new(Mutex::new(None));
    let create_entered = Arc::new(tokio::sync::Notify::new());

    let server_task = {
        let status_account = status_account.clone();
        let sharing_reply = sharing_reply.clone();
        let create_reply = create_reply.clone();
        let create_requests = create_requests.clone();
        let hold_create = hold_create.clone();
        let create_entered = create_entered.clone();
        runtime.spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut line = String::new();
                BufReader::new(&mut stream)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let (verb, body) = line.trim().split_once(' ').unwrap_or((line.trim(), "null"));
                let reply = match verb {
                    "status" => json!({
                        "protocol_version": 1,
                        "version": "test",
                        "milestone": "",
                        "indexed_feeds": 1,
                        "indexed_items": 1,
                        "active_mounts": 1,
                        "accounts": [*status_account.lock().unwrap()]
                    }),
                    "capabilities" => json!({
                        "capabilities": {
                            "item-sharing": 1,
                            "create-share-link": 1
                        }
                    }),
                    "item-sharing" => sharing_reply.lock().unwrap().clone(),
                    "create-share-link" => {
                        create_requests
                            .lock()
                            .unwrap()
                            .push(serde_json::from_str(body).unwrap());
                        create_entered.notify_one();
                        let gate = hold_create.lock().unwrap().clone();
                        if let Some(gate) = gate {
                            gate.notified().await;
                        }
                        let planned = create_reply.lock().unwrap().clone();
                        if planned.get("__drop_without_reply") == Some(&json!(true)) {
                            continue;
                        }
                        planned
                    }
                    _ => panic!("unexpected verb {verb}"),
                };
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        })
    };

    let opened_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let opener = {
        let opened_urls = opened_urls.clone();
        Rc::new(move |url: &str| {
            opened_urls.lock().unwrap().push(url.to_owned());
            true
        })
    };

    let app = application("ManageSharingDialog");

    // 1. Restricted mode (native == None): shows restriction & opens verified browser page.
    let restricted_ui = ShareWindow::open_with_launcher(
        &app,
        runtime.handle().clone(),
        socket.clone(),
        file_path.clone(),
        opener.clone(),
    );
    let restricted_win = restricted_ui.window.upgrade().unwrap();
    pump_until("restricted share dialog loaded", || {
        displays_text_containing(restricted_win.upcast_ref(), "Proposal.docx")
            && displays_text_containing(restricted_win.upcast_ref(), "Allow changes is off")
            && button(restricted_win.upcast_ref(), "Open Sharing in Browser").is_some()
    });
    assert!(!displays_text_containing(
        restricted_win.upcast_ref(),
        "RAW_ENGLISH_DAEMON_RESTRICTION"
    ));
    button(restricted_win.upcast_ref(), "Open Sharing in Browser")
        .unwrap()
        .emit_clicked();
    assert_eq!(
        opened_urls.lock().unwrap().as_slice(),
        ["https://contoso.sharepoint.com/sites/team/Proposal.docx"]
    );
    restricted_win.close();
    pump_until("restricted share dialog closed", || {
        !restricted_win.is_visible()
    });

    // 2. Native sharing mode: Audience, Access, Expiration, summary, Create Sharing Link, Copy & Open Link.
    *sharing_reply.lock().unwrap() = json!({
        "item_name": "Proposal.docx",
        "url": "https://contoso.sharepoint.com/sites/team/Proposal.docx",
        "native": {
            "confirmation": {
                "collection": "drive-1",
                "item_id": "item-99",
                "revision": "\"etag-99\"",
                "kind": "file"
            },
            "audiences": ["organization", "anyone"],
            "access_levels": ["view", "edit"],
            "supports_expiration": true,
            "expiration_required": false
        }
    });
    let share_ui = ShareWindow::open_with_launcher(
        &app,
        runtime.handle().clone(),
        socket.clone(),
        file_path.clone(),
        opener.clone(),
    );
    let win = share_ui.window.upgrade().unwrap();
    pump_until("native share dialog controls loaded", || {
        combo_row(win.upcast_ref(), "Audience").is_some()
            && combo_row(win.upcast_ref(), "Access").is_some()
            && entry_row(win.upcast_ref(), "Expiration date (YYYY-MM-DD)").is_some()
            && button(win.upcast_ref(), "Create Sharing Link").is_some()
    });
    combo_row(win.upcast_ref(), "Audience")
        .unwrap()
        .set_selected(1);
    combo_row(win.upcast_ref(), "Access")
        .unwrap()
        .set_selected(1);
    let expires = utc_date_after_days(SystemTime::now(), 10).unwrap();
    entry_row(win.upcast_ref(), "Expiration date (YYYY-MM-DD)")
        .unwrap()
        .set_text(&expires);

    let gate = Arc::new(tokio::sync::Notify::new());
    *hold_create.lock().unwrap() = Some(gate.clone());
    button(win.upcast_ref(), "Create Sharing Link")
        .unwrap()
        .emit_clicked();
    pump_until(
        "option controls frozen while create-share-link in flight",
        || {
            !combo_row(win.upcast_ref(), "Audience")
                .unwrap()
                .is_sensitive()
                && !combo_row(win.upcast_ref(), "Access")
                    .unwrap()
                    .is_sensitive()
                && !entry_row(win.upcast_ref(), "Expiration date (YYYY-MM-DD)")
                    .unwrap()
                    .is_sensitive()
        },
    );
    gate.notify_one();
    *hold_create.lock().unwrap() = None;

    pump_until("created sharing link revealed", || {
        displays_text_containing(win.upcast_ref(), "https://1drv.ms/w/s!CreatedFromDialog1")
            && button(win.upcast_ref(), "Copy Link").is_some()
            && button(win.upcast_ref(), "Open Link").is_some()
    });

    let sent = create_requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["audience"], "anyone");
    assert_eq!(sent[0]["access"], "edit");
    assert_eq!(sent[0]["expires_on"], expires);
    assert_eq!(sent[0]["confirmation"]["item_id"], "item-99");

    button(win.upcast_ref(), "Copy Link")
        .unwrap()
        .emit_clicked();
    button(win.upcast_ref(), "Open Link")
        .unwrap()
        .emit_clicked();
    assert_eq!(
        opened_urls.lock().unwrap().last().map(String::as_str),
        Some("https://1drv.ms/w/s!CreatedFromDialog1")
    );

    // Changing any option immediately hides the stale link, and a failed retry keeps it hidden.
    combo_row(win.upcast_ref(), "Access")
        .unwrap()
        .set_selected(0);
    assert!(
        !displays_text_containing(win.upcast_ref(), "https://1drv.ms/w/s!CreatedFromDialog1"),
        "changing grant options must hide any previously created sharing link"
    );
    *create_reply.lock().unwrap() = json!({
        "__drop_without_reply": true
    });
    button(win.upcast_ref(), "Create Sharing Link")
        .unwrap()
        .emit_clicked();
    pump_until(
        "dropped reply surfaces uncertainty without stale link",
        || {
            displays_text_containing(
                win.upcast_ref(),
                "check the item's sharing settings in the browser",
            )
        },
    );
    assert!(!displays_text_containing(
        win.upcast_ref(),
        "https://1drv.ms/w/s!CreatedFromDialog1"
    ));

    *create_reply.lock().unwrap() = json!({
        "code": "item_changed",
        "refusal": "RAW_ENGLISH_DAEMON_REFUSAL"
    });
    button(win.upcast_ref(), "Create Sharing Link")
        .unwrap()
        .emit_clicked();
    pump_until(
        "item_changed refusal code localized without raw daemon text",
        || {
            displays_text_containing(
                win.upcast_ref(),
                "changed since sharing options were loaded",
            )
        },
    );
    assert!(!displays_text_containing(
        win.upcast_ref(),
        "RAW_ENGLISH_DAEMON_REFUSAL"
    ));

    win.close();
    pump_until("native share dialog closed", || !win.is_visible());

    // Dropbox advertises a different audience order and only grants view access.
    status_account.lock().unwrap().provider = "dropbox".into();
    {
        let mut reply = sharing_reply.lock().unwrap();
        reply["url"] = json!("https://www.dropbox.com/home/Proposal.docx");
        reply["native"]["audiences"] = json!(["anyone", "organization"]);
        reply["native"]["access_levels"] = json!(["view"]);
    }
    *create_reply.lock().unwrap() = json!({"url": "https://www.dropbox.com/s/test/Proposal.docx"});
    let dropbox =
        ShareWindow::open_with_launcher(&app, runtime.handle().clone(), socket, file_path, opener);
    let win = dropbox.window.upgrade().unwrap();
    let widget = win.upcast_ref();
    pump_until("Dropbox sharing controls", || {
        displays_text(widget, "Work · Dropbox") && button(widget, "Create Sharing Link").is_some()
    });
    let audience = combo_row(widget, "Audience").unwrap();
    let access = combo_row(widget, "Access").unwrap();
    let expiration = entry_row(widget, "Expiration date (YYYY-MM-DD)").unwrap();
    assert!(audience.is_sensitive() && access.is_sensitive() && expiration.is_sensitive());
    assert!(expiration.is_mapped());
    assert_eq!(access.model().unwrap().n_items(), 1);
    audience.set_selected(1);
    expiration.set_text(&expires);
    button(widget, "Create Sharing Link")
        .unwrap()
        .emit_clicked();
    pump_until("Dropbox sharing link created", || {
        button(widget, "Copy Link").is_some()
    });
    {
        let requests = create_requests.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request["selection"]["provider"], "dropbox");
        assert_eq!(request["audience"], "organization");
        assert_eq!(request["access"], "view");
        assert_eq!(request["expires_on"], expires);
    }
    win.close();
    server_task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}
