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
    native_import_enabled: Arc<AtomicBool>,
    native_imports: Arc<Mutex<Vec<cirrove_service::journal::NativeImportSelection>>>,
    native_drop_status: Arc<AtomicBool>,
    reply_gate: Arc<tokio::sync::Semaphore>,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
fn fake_service(runtime: &tokio::runtime::Runtime, dir: &Path, status: Status) -> FakeService {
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
                    let replies = replies.clone();
                    let hold = hold.clone();
                    let gate = gate.clone();
                    let seen = seen.clone();
                    let working_support = working_support.clone();
                    let retryable = retryable.clone();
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
                            serde_json::to_vec(&cirrove_service::Capabilities::current()).unwrap()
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
                                    local: vec![cirrove_service::recent::LocalChange {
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
                                        transferred: 0,
                                    }],
                                    // Named, so the window scenario exercises
                                    // the path a person actually reads rather
                                    // than only the count.
                                    stuck: vec![cirrove_service::recent::StuckChange {
                                        what: "delete folder".into(),
                                        name: "Old invoices".into(),
                                        path: Some("Accounts/Old invoices".into()),
                                        state: if retryable.load(Ordering::SeqCst) { "failed" } else { "conflict" }.into(),
                                        instead: None,
                                    }],
                                    failed: Vec::new(),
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
                        } else if line.starts_with("unpin ") || line.starts_with("pin ") {
                            seen.lock().unwrap().push(line.trim_end().to_owned());
                            let body: cirrove_service::PinRequest =
                                serde_json::from_str(line.split_once(' ').unwrap().1).unwrap();
                            let mut status = replies.lock().unwrap();
                            let mut accepted = false;
                            for account in &mut status.accounts {
                                if !body.label.is_empty() && account.label != body.label {
                                    continue;
                                }
                                if line.starts_with("unpin ") {
                                    let before = account.pins.len();
                                    account
                                        .pins
                                        .retain(|p| Some(&p.item) != body.item.as_ref());
                                    accepted = account.pins.len() < before;
                                } else {
                                    let path = body.path.clone().unwrap_or_default();
                                    account.pins.push(cirrove_service::engine::PinStatus {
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
                            }
                            serde_json::to_vec(&cirrove_service::PinReply {
                                accepted,
                                item: body.item.unwrap_or_default(),
                                reserved: 4096,
                                files: 0,
                                complete: true,
                                job: accepted.then(|| "job-1".to_owned()),
                                refusal: None,
                            })
                            .unwrap()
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

    let app = application("EmptyFirstLaunch");
    let ui = Window::new(&app, Backend::Demo);
    let window = ui.window.upgrade().unwrap();
    window.present();

    let mut view = Overview::from_snapshot(demo::snapshot().unwrap());
    view.accounts.clear();
    view.activity.clear();
    ui.render(view);

    pump_until("empty connection card", || {
        displays_text(window.upcast_ref(), "No drives connected")
            && displays_text_containing(
                window.upcast_ref(),
                "Connect a cloud drive and its files appear in Files",
            )
            && button(window.upcast_ref(), "Connect a drive").is_some()
    });
    assert!(displays_text(
        window.upcast_ref(),
        &format!("Version {}", env!("CARGO_PKG_VERSION"))
    ));
    let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&window));
    assert!(
        theme.has_icon("folder-remote-symbolic"),
        "the empty state must use a stock icon available before package icon caches reload"
    );
    assert!(
        displays_icon(window.upcast_ref(), "folder-remote-symbolic"),
        "the empty connection card must actually render the stock remote-folder icon"
    );
    assert_eq!(
        window.default_height(),
        540,
        "the empty settings window must not return to the oversized status-page layout"
    );
    window.close();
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

    // Refused changes are shown, and discarding them goes to the daemon.
    assert!(displays_text(
        window.upcast_ref(),
        "Changes the cloud refused"
    ));
    let discard = buttons(window.upcast_ref(), "Discard");
    assert_eq!(
        discard.len(),
        1,
        "only the account with refused changes offers a discard"
    );
    discard[0].emit_clicked();
    pump_until("discard reached the daemon", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("discard-stuck ") && line.contains("\"work\""))
    });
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
        "sign-in must wait for a name, a folder and an application id"
    );
    assert!(!displays_text_containing(
        window.upcast_ref(),
        "account-wide Drive access"
    ));

    let selector = provider_selector(window.upcast_ref()).expect("provider selector is reachable");
    selector.set_selected(1);
    pump_until("Google sign-in choice", || {
        button(window.upcast_ref(), "Sign in with Google").is_some()
            && displays_text_containing(window.upcast_ref(), "account-wide Drive access")
    });
    assert!(button(window.upcast_ref(), "Sign in with Microsoft").is_none());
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
    assert!(!displays_text(window.upcast_ref(), "Tenant"));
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
    assert!(!displays_text(window.upcast_ref(), "Tenant"));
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
            state,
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
    button(window.upcast_ref(), "Connect a drive")
        .unwrap()
        .emit_clicked();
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

fn nextcloud_connect_requires_https_and_defaults_to_read_only() {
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
    let app = application("NextcloudConnect");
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
        entry_row(window.upcast_ref(), "Name").is_some()
    });
    entry_row(window.upcast_ref(), "Name")
        .unwrap()
        .set_text("NextcloudTest");
    let selector = provider_selector(window.upcast_ref()).unwrap();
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
        button(window.upcast_ref(), "Sign in to Nextcloud").is_some()
    });
    let sign_in = button(window.upcast_ref(), "Sign in to Nextcloud").unwrap();
    assert!(!sign_in.is_sensitive());
    let server = entry_row(window.upcast_ref(), "Nextcloud server URL").unwrap();
    assert!(server.is_visible());
    let changes = action_row(window.upcast_ref(), "Allow changes")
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
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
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

fn recovery_picker_uses_bounded_local_history_without_cloud_mutation() {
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
    window.present();
    expand_all(window.upcast_ref());
    pump_until("recovery button", || {
        button(window.upcast_ref(), "Save a local copy…").is_some()
    });
    button(window.upcast_ref(), "Save a local copy…")
        .unwrap()
        .emit_clicked();
    pump_until("saved generation picker", || {
        displays_text_containing(window.upcast_ref(), "Notes.txt — saved version 1, 3 bytes")
    });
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
            .any(|line| line.starts_with("keep-both ")
                || line.starts_with("retry ")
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
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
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
    let settings = sample.settings.unwrap();
    write_settings(&state, &settings);

    let mut status = sample.status.unwrap();
    {
        let work = &mut status.accounts[0];
        work.pins = vec![
            cirrove_service::engine::PinStatus {
                item: "016WYNLZUU5GZ4UDRX2JFJDE3W7US5P7FK".into(),
                path: Some("Dokumente/Report.docx".into()),
                recursive: false,
                reserved: 67_826,
                resident: 67_826,
                blocks: 1,
            },
            // Reserved and never fetched: the row must not claim it is here.
            cirrove_service::engine::PinStatus {
                item: "016WYNLZQGNQJQG5PLTRB2AKFOQ55TUAMV".into(),
                path: Some("Anlagen".into()),
                recursive: true,
                reserved: 5 * 1024 * 1024,
                resident: 0,
                blocks: 0,
            },
            // No path: the index cannot place it, so the id is all there is.
            cirrove_service::engine::PinStatus {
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
            reserved_bytes: 5 * 1024 * 1024 + 68_850,
            free_bytes: 4 * 1024 * 1024 * 1024 - (5 * 1024 * 1024 + 68_850),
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
            .is_some_and(|view| view.accounts[0].kept_offline.len() == 3)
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

    // Releasing one goes to the daemon by item id, and the row goes away.
    let release = buttons(window.upcast_ref(), "Stop keeping");
    assert_eq!(release.len(), 3, "every kept item can be released");
    release[0].emit_clicked();
    pump_until("the release reached the daemon", || {
        service.requests.lock().unwrap().iter().any(|line| {
            line.starts_with("unpin ") && line.contains("016WYNLZUU5GZ4UDRX2JFJDE3W7US5P7FK")
        })
    });
    pump_until("the released item left the window", || {
        ui.current()
            .is_some_and(|v| v.accounts[0].kept_offline.len() == 2)
            && !displays_text(window.upcast_ref(), "Dokumente/Report.docx")
    });

    // Keeping something new: a path inside the mount is sent mount-relative.
    let mount = ui.current().unwrap().accounts[0].mount_path.clone();
    ui.keep_path(
        &ui.current().unwrap().accounts[0].id.clone(),
        &mount.join("Anlagen/Neu.txt"),
    );
    pump_until("the pin reached the daemon, mount-relative", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("pin ") && line.contains("\"Anlagen/Neu.txt\""))
    });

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

fn disabled_account_offers_local_recovery_without_a_daemon() {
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
        button(window.upcast_ref(), "Save a local copy…").is_some()
    });
    let export = button(window.upcast_ref(), "Save a local copy…").unwrap();
    assert!(
        export.is_sensitive(),
        "disabled accounts must offer local recovery"
    );
    export.emit_clicked();
    pump_until("offline working picker", || {
        displays_text_containing(window.upcast_ref(), "Draft notes.txt — working file")
    });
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
    button(window.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    pump_until("picker dismissed", || {
        button(window.upcast_ref(), "Cancel").is_none()
    });
    let destination = temp.path().join("rescued.txt");
    ui.export_offline_version(&id, selection.clone(), destination.clone());
    pump_until("offline export confirmed", || {
        displays_text_containing(window.upcast_ref(), "Working-file copy saved to")
    });
    assert_eq!(
        std::fs::read(&destination).unwrap(),
        b"retained working bytes"
    );
    assert_eq!(std::fs::read(root.join("uploads.db")).unwrap(), before);
    button(window.upcast_ref(), "Close").unwrap().emit_clicked();
    pump_until("export dismissed", || {
        button(window.upcast_ref(), "Close").is_none()
    });
    let mut stale = selection;
    if let cirrove_desktop::recovery::offline::Selection::Working(ref mut working) = stale {
        working.generation += 1;
    }
    let rejected = temp.path().join("stale.txt");
    ui.export_offline_version(&id, stale, rejected.clone());
    pump_until("stale export refused", || {
        displays_text_containing(window.upcast_ref(), "Export was not confirmed.")
    });
    assert!(!rejected.exists());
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
            .any(|line| line.starts_with("export-working ") || line.starts_with("keep-both "))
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
    window.present();
    let working = sample_working_recovery();
    let destination = temp.path().join("working-copy.txt");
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
                displays_text(window.upcast_ref(), "0 of 3 bytes copied")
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
        pump_until("working export result", || {
            displays_text_containing(
                window.upcast_ref(),
                if outcome == "confirmed" {
                    "Working copy saved to"
                } else {
                    "Export was not confirmed."
                },
            )
        });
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
        button(window.upcast_ref(), "Close").unwrap().emit_clicked();
        pump_until("working export dialog dismissed", || {
            button(window.upcast_ref(), "Close").is_none()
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
            .any(|line| line.starts_with("export-save ") || line.starts_with("keep-both "))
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
            state,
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
    // Refresh acts as an event-loop barrier for any queued request.
    ui.refresh();
    pump_until("export action hidden", || {
        button(window.upcast_ref(), "Save a local copy…").is_none()
    });
    assert!(!service.requests.lock().unwrap().iter().any(
        |line| line.starts_with("export-working ")
            || line.starts_with("export-save ")
            || line.starts_with("retry ")
            || line.starts_with("discard-stuck ")
            || line.starts_with("keep-both ")
            || line.starts_with("destroy ")
    ));
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}

const SCENARIOS: &[(&str, fn())] = &[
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

fn permanent_delete_rechecks_capability_before_sending_a_request() {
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
    ui.destroy_path(&id, "blocked.txt");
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
    ui.render(supported);
    ui.destroy_path(&id, "allowed.txt");
    pump_until("supported provider request", || {
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("allowed.txt"))
    });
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
    });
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
            "Upload completion recorded. Check to confirm current availability.",
        )
    });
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
    button(window.upcast_ref(), "Saved imports…")
        .unwrap()
        .emit_clicked();
    pump_until("read-only first page", || {
        button(window.upcast_ref(), "Next page").is_some()
    });
    button(window.upcast_ref(), "Next page")
        .unwrap()
        .emit_clicked();
    pump_until("read-only historical rows", || {
        displays_text(
            window.upcast_ref(),
            "Upload completion recorded. Check to confirm current availability.",
        ) && button(window.upcast_ref(), "Check saved import").is_some()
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
        || line.starts_with("retry-stuck ")
        || line.starts_with("discard-stuck ")
        || line.starts_with("keep-both ")
        || line.starts_with("replace-native-package ")));
    drop(lines);
    window.close();
    service.task.abort();
    runtime.shutdown_timeout(Duration::from_secs(1));
}
