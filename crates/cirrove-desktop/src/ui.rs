//! GTK widgets and asynchronous desktop controller.
use crate::i18n::{fill, gettext, n};
use crate::model::{AccountCard, ConnectionState, CopyFolderCheck, Overview};
use adw::prelude::*;
use cirrove_service::accounts;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

mod connect;
mod native_import;
mod offline_recovery;
mod package_updates;
mod recovery;
mod saved_native_imports;
pub mod share;

#[derive(Clone)]
pub enum Backend {
    Live {
        runtime: tokio::runtime::Handle,
        state: PathBuf,
        socket: PathBuf,
    },
    Demo,
}
/// An account operation in flight. One at a time: each ends in a settings
/// write or a daemon request, and the row it belongs to says which.
struct Operation {
    id: String,
    text: &'static str,
}

#[test]
fn literal_text_handles_interior_nul_before_escaping_markup() {
    assert_eq!(
        literal_text("a\0b<&"),
        r#"<span insert_hyphens="false">a�b&lt;&amp;</span>"#
    );
}

// A generated hyphen at a line break looks like part of an address or path.
// Escape the entire string including all provider and account text.
fn literal_text(text: &str) -> String {
    let clean: std::borrow::Cow<'_, str> = if text.contains('\0') {
        text.replace('\0', "\u{fffd}").into()
    } else {
        text.into()
    };
    format!(
        r#"<span insert_hyphens="false">{}</span>"#,
        glib::markup_escape_text(&clean)
    )
}

#[derive(Clone)]
pub(super) struct BusySpinner {
    slot: gtk::Box,
    active: Rc<Cell<bool>>,
}

impl BusySpinner {
    pub(super) fn new() -> Self {
        Self {
            slot: gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .valign(gtk::Align::Center)
                .visible(false)
                .build(),
            active: Rc::new(Cell::new(false)),
        }
    }

    pub(super) fn widget(&self) -> &gtk::Widget {
        self.slot.upcast_ref()
    }

    /// Mounts a fresh `gtk::Spinner` on every idle-to-busy transition and drops
    /// it when returning to idle. Reusing an unmapped `gtk::Spinner` across a
    /// second busy phase in GTK 4.24 / libadwaita 1.10 leaves its CSS rotation
    /// stuck on a single static frame.
    pub(super) fn set_spinning(&self, busy: bool) {
        if self.active.replace(busy) == busy {
            return;
        }
        while let Some(child) = self.slot.first_child() {
            if let Some(spinner) = child.downcast_ref::<gtk::Spinner>() {
                spinner.set_spinning(false);
            }
            self.slot.remove(&child);
        }
        if busy {
            let spinner = gtk::Spinner::builder()
                .spinning(true)
                .visible(true)
                .valign(gtk::Align::Center)
                .build();
            self.slot.append(&spinner);
        }
        self.slot.set_visible(busy);
    }
}

struct AccountRow {
    row: adw::ExpanderRow,
    icon: gtk::Image,
    indicator: gtk::Image,
    mount: gtk::Button,
    open: gtk::Button,
    sign_in: gtk::Button,
    renew_session: gtk::Button,
    spinner: BusySpinner,
    status: adw::ActionRow,
    location: adw::ActionRow,
    storage: adw::ActionRow,
    identity: adw::ActionRow,
    access: adw::ActionRow,
    consent: gtk::Button,
    unconfirmed: adw::ActionRow,
    refused: adw::ActionRow,
    discard: gtk::Button,
    /// Offered beside Discard, and insensitive when every refusal is a conflict:
    /// those are the ones the cloud already decided about, and re-sending one
    /// would act on whatever is there now.
    retry: gtk::Button,
    keep_both: gtk::Button,
    export: gtk::Button,
    recovery: adw::ActionRow,
    import: adw::ActionRow,
    import_choose: gtk::Button,
    saved_imports: adw::ActionRow,
    saved_imports_choose: gtk::Button,
    destruction: adw::ActionRow,
    destroy: gtk::Button,
    wastebasket: adw::ActionRow,
    unsent: adw::ActionRow,
    remove: gtk::Button,
    /// What this account keeps offline. An expander rather than a flat list
    /// because it grows without bound and is not what most people open the
    /// window for; its subtitle carries the budget, so the size of the answer
    /// is readable without opening it.
    kept: adw::ExpanderRow,
    kept_rows: RefCell<Vec<adw::ActionRow>>,
    keep_add: gtk::MenuButton,
}
struct ActivityRow {
    row: adw::ActionRow,
    symbol: gtk::Image,
    timestamp: gtk::Label,
}

type PluginFolderChooser = dyn Fn(&adw::ApplicationWindow, Box<dyn FnOnce(gio::File)>);

pub struct Window {
    pub window: glib::WeakRef<adw::ApplicationWindow>,
    backend: Backend,
    plugin_vault: std::sync::Arc<dyn cirrove_auth::CredentialVault>,
    choose_plugin_folder: Box<PluginFolderChooser>,
    heading: gtk::Box,
    summary: gtk::Label,
    group: adw::PreferencesGroup,
    /// What changed lately, across accounts; hidden while there is nothing.
    activity: adw::PreferencesGroup,
    activity_rows: RefCell<Vec<ActivityRow>>,
    empty: gtk::Box,
    empty_icon: gtk::Image,
    empty_title: gtk::Label,
    empty_description: gtk::Label,
    settings_retry: gtk::Button,
    empty_connect: gtk::Button,
    banner: adw::Banner,
    /// Shown only when the session bus says no tray host is running. The
    /// tray already reports this on its own stderr, which is where an
    /// operator looks and not where the person whose icon never appeared
    /// does; they read this window.
    tray_notice: adw::Banner,
    restart_notice: adw::Banner,
    refresh_button: gtk::Button,
    connect_button: gtk::Button,
    toast: adw::ToastOverlay,
    rows: RefCell<HashMap<String, AccountRow>>,
    overview: RefCell<Option<Overview>>,
    refreshing: Cell<bool>,
    operation: RefCell<Option<Operation>>,
    operation_focus: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    generation: Cell<u64>,
    waiting: RefCell<HashMap<String, Instant>>,
    closed: Cell<bool>,
    post_update: RefCell<package_updates::PostUpdateConfig>,
    auto_restart_attempted: Cell<bool>,
    restart_in_flight: Cell<bool>,
}

/// Never substitute replacement characters in a file operation.
fn selected_file_path(mount: &std::path::Path, path: &std::path::Path) -> Option<String> {
    path.strip_prefix(mount).ok()?.to_str().map(str::to_owned)
}

#[cfg(unix)]
#[test]
fn deletion_selection_never_substitutes_a_different_filename() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};
    let mount = Path::new("/mount");
    let valid = mount.join("report�");
    assert_eq!(
        selected_file_path(mount, &valid).as_deref(),
        Some("report�")
    );
    let invalid = mount.join(OsStr::from_bytes(b"report\xff"));
    assert_eq!(selected_file_path(mount, &invalid), None);
}

/// Now, in unix seconds, for the relative times in the activity list.
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn collect_scrolled_windows(widget: &gtk::Widget, out: &mut Vec<gtk::ScrolledWindow>) {
    if let Some(scroll) = widget.downcast_ref::<gtk::ScrolledWindow>() {
        out.push(scroll.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_scrolled_windows(&current, out);
        child = current.next_sibling();
    }
}

fn find_dialog_buttons_any(widget: &gtk::Widget, label: &str, out: &mut Vec<gtk::Button>) {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.label().as_deref() == Some(label)
    {
        out.push(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        find_dialog_buttons_any(&current, label, out);
        child = current.next_sibling();
    }
}

fn find_dialog_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.is_mapped()
        && button.label().as_deref() == Some(label)
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_dialog_button(&current, label) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn sync_dialog_scroll_focus(dialog: &adw::AlertDialog) {
    let mut scrolls = Vec::new();
    collect_scrolled_windows(dialog.upcast_ref(), &mut scrolls);
    for scroll in scrolls {
        let adj = scroll.vadjustment();
        let update = |s: &gtk::ScrolledWindow, a: &gtk::Adjustment| {
            let overflows = a.upper() > a.page_size() + 1.0 && a.page_size() > 0.0;
            if s.is_focusable() != overflows {
                s.set_focusable(overflows);
            }
        };
        if !scroll.has_css_class("cirrove-dialog-scroll") {
            scroll.add_css_class("cirrove-dialog-scroll");
            let weak_scroll = scroll.downgrade();
            adj.connect_changed(move |a| {
                if let Some(s) = weak_scroll.upgrade() {
                    let overflows = a.upper() > a.page_size() + 1.0 && a.page_size() > 0.0;
                    if s.is_focusable() != overflows {
                        s.set_focusable(overflows);
                    }
                }
            });
            let weak_scroll = scroll.downgrade();
            adj.connect_page_size_notify(move |a| {
                if let Some(s) = weak_scroll.upgrade() {
                    let overflows = a.upper() > a.page_size() + 1.0 && a.page_size() > 0.0;
                    if s.is_focusable() != overflows {
                        s.set_focusable(overflows);
                    }
                }
            });
        }
        update(&scroll, &adj);
    }
}

fn disable_label_hyphens(widget: &gtk::Widget) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        let attrs = label.attributes().unwrap_or_default();
        attrs.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        label.set_attributes(Some(&attrs));
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        disable_label_hyphens(&current);
        child = current.next_sibling();
    }
}

fn reset_dialog_scroll_top(dialog: &adw::AlertDialog) {
    let mut scrolls = Vec::new();
    collect_scrolled_windows(dialog.upcast_ref(), &mut scrolls);
    for scroll in scrolls {
        let adj = scroll.vadjustment();
        if adj.value() > 0.0 {
            adj.set_value(0.0);
        }
    }
}

fn mark_dialog_scroll_focus(win: &adw::ApplicationWindow, dialog: &adw::AlertDialog) {
    let focused = gtk::prelude::RootExt::focus(win);
    let mut scrolls = Vec::new();
    collect_scrolled_windows(dialog.upcast_ref(), &mut scrolls);
    for scroll in scrolls {
        let is_focused =
            scroll.is_focusable() && focused.as_ref() == Some(scroll.upcast_ref::<gtk::Widget>());
        if is_focused {
            if !scroll.has_css_class("cirrove-dialog-scroll-focused") {
                scroll.add_css_class("cirrove-dialog-scroll-focused");
            }
        } else if scroll.has_css_class("cirrove-dialog-scroll-focused") {
            scroll.remove_css_class("cirrove-dialog-scroll-focused");
        }
    }
}

fn collect_focusable_targets(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
    if !widget.is_visible() || !widget.is_sensitive() {
        return;
    }
    if widget.downcast_ref::<gtk::Button>().is_some()
        || widget.downcast_ref::<adw::ComboRow>().is_some()
    {
        if widget.is_mapped() && widget.is_focusable() && widget.can_focus() {
            out.push(widget.clone());
        }
        return;
    }
    if widget.downcast_ref::<gtk::ScrolledWindow>().is_some()
        && widget.is_mapped()
        && widget.is_focusable()
        && widget.can_focus()
    {
        out.push(widget.clone());
    }
    let before = out.len();
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_focusable_targets(&current, out);
        child = current.next_sibling();
    }
    if out.len() == before
        && widget.downcast_ref::<gtk::ScrolledWindow>().is_none()
        && widget.is_mapped()
        && widget.is_focusable()
        && widget.can_focus()
    {
        out.push(widget.clone());
    }
}

fn cycle_dialog_focus(
    win: &adw::ApplicationWindow,
    dlg: &adw::AlertDialog,
    dir: gtk::DirectionType,
) -> bool {
    let cur = gtk::prelude::RootExt::focus(win);
    if cur
        .as_ref()
        .is_some_and(|w| w.ancestor(gtk::Popover::static_type()).is_some())
    {
        return false;
    }
    sync_dialog_scroll_focus(dlg);
    let mut targets = Vec::new();
    collect_focusable_targets(dlg.upcast_ref(), &mut targets);
    if targets.is_empty() {
        return false;
    }
    let idx = cur.as_ref().and_then(|c| {
        targets.iter().position(|t| t == c).or_else(|| {
            targets.iter().rposition(|t| {
                t.downcast_ref::<gtk::ScrolledWindow>().is_none()
                    && (c.is_ancestor(t) || t.is_ancestor(c))
            })
        })
    });
    let n = targets.len();
    gtk::prelude::GtkWindowExt::set_focus_visible(win, true);
    for step in 1..=n {
        let cand = match dir {
            gtk::DirectionType::TabBackward => idx.map_or(n - step, |i| (i + n - (step % n)) % n),
            _ => idx.map_or(step - 1, |i| (i + step) % n),
        };
        if targets[cand]
            .downcast_ref::<gtk::ScrolledWindow>()
            .is_some()
        {
            gtk::prelude::GtkWindowExt::set_focus(win, Some(&targets[cand]));
        } else {
            let _ = targets[cand].grab_focus();
        }
        let after = gtk::prelude::RootExt::focus(win);
        if n == 1 || (after.is_some() && after != cur) {
            mark_dialog_scroll_focus(win, dlg);
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
enum DialogScrollStep {
    Up,
    Down,
    Home,
    End,
}

fn step_focused_dialog_scroll(
    win: &adw::ApplicationWindow,
    dlg: &adw::AlertDialog,
    action: DialogScrollStep,
) -> bool {
    let Some(scroll) = gtk::prelude::RootExt::focus(win).and_downcast::<gtk::ScrolledWindow>()
    else {
        return false;
    };
    if !scroll.is_ancestor(dlg) || !scroll.is_focusable() {
        return false;
    }
    let adj = scroll.vadjustment();
    let lower = adj.lower();
    let page = adj.page_size();
    if !(adj.upper() > page + 1.0 && page > 0.0) {
        return false;
    }
    let max_val = (adj.upper() - page).max(lower);
    let step = adj.step_increment().max((page * 0.2).max(24.0));
    let target = match action {
        DialogScrollStep::Down => (adj.value() + step).clamp(lower, max_val),
        DialogScrollStep::Up => (adj.value() - step).clamp(lower, max_val),
        DialogScrollStep::Home => lower,
        DialogScrollStep::End => max_val,
    };
    if (target - adj.value()).abs() > f64::EPSILON {
        adj.set_value(target);
    }
    true
}

thread_local! {
    static DIALOG_RETURN_FOCUS: RefCell<
        Vec<(glib::WeakRef<adw::ApplicationWindow>, glib::WeakRef<gtk::Widget>)>,
    > = const { RefCell::new(Vec::new()) };
}

fn active_dialog_return_focus(win: &adw::ApplicationWindow) -> Option<glib::WeakRef<gtk::Widget>> {
    DIALOG_RETURN_FOCUS.with(|entries| {
        let mut list = entries.borrow_mut();
        list.retain(|(w, f)| w.upgrade().is_some() && f.upgrade().is_some());
        list.iter()
            .find(|(w, _)| w.upgrade().as_ref() == Some(win))
            .map(|(_, f)| f.clone())
    })
}

fn set_active_dialog_return_focus(
    win: &adw::ApplicationWindow,
    focus: Option<glib::WeakRef<gtk::Widget>>,
) {
    DIALOG_RETURN_FOCUS.with(|entries| {
        let mut list = entries.borrow_mut();
        list.retain(|(w, f)| w.upgrade().is_some_and(|live| &live != win) && f.upgrade().is_some());
        if let Some(focus) = focus {
            list.push((win.downgrade(), focus));
        }
    });
}

/// Keep non-overflowing alert scroll containers out of Tab order, cycle Tab
/// and Shift+Tab across all dialog controls without dead or stuck stops, and
/// keep initial focus on the safe response even when libadwaita reflows its
/// vertical button stack into a horizontal bar in short windows.
pub(super) fn guard_alert_dialog(
    dialog: &adw::AlertDialog,
    window: &adw::ApplicationWindow,
    safe_label: Option<String>,
) {
    let prior_focus: Option<glib::WeakRef<gtk::Widget>> = gtk::prelude::RootExt::focus(window)
        .filter(|w| {
            w.is_mapped() && w.is_focusable() && w.ancestor(adw::Dialog::static_type()).is_none()
        })
        .map(|w| w.downgrade())
        .or_else(|| {
            window
                .visible_dialog()
                .is_some()
                .then(|| active_dialog_return_focus(window))
                .flatten()
        });
    set_active_dialog_return_focus(window, prior_focus.clone());

    let is_active_dialog = |win: &adw::ApplicationWindow, dlg: &adw::AlertDialog| {
        win.visible_dialog().as_ref() == Some(dlg.upcast_ref::<adw::Dialog>())
    };
    let interacted = Rc::new(Cell::new(false));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let interacted = interacted.clone();
        let weak_win = window.downgrade();
        let weak_dlg = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(win) = weak_win.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let Some(dlg) = weak_dlg.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !is_active_dialog(&win, &dlg) {
                return glib::Propagation::Proceed;
            }
            interacted.set(true);
            let mods = state.intersects(
                gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK,
            );
            if !mods && !state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                let scroll_step = match key {
                    gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => Some(DialogScrollStep::Down),
                    gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => Some(DialogScrollStep::Up),
                    gtk::gdk::Key::Home | gtk::gdk::Key::KP_Home => Some(DialogScrollStep::Home),
                    gtk::gdk::Key::End | gtk::gdk::Key::KP_End => Some(DialogScrollStep::End),
                    _ => None,
                };
                if let Some(action) = scroll_step
                    && step_focused_dialog_scroll(&win, &dlg, action)
                {
                    return glib::Propagation::Stop;
                }
            }
            let dir = if !mods
                && (key == gtk::gdk::Key::ISO_Left_Tab
                    || ((key == gtk::gdk::Key::Tab || key == gtk::gdk::Key::KP_Tab)
                        && state.contains(gtk::gdk::ModifierType::SHIFT_MASK)))
            {
                Some(gtk::DirectionType::TabBackward)
            } else if !mods && (key == gtk::gdk::Key::Tab || key == gtk::gdk::Key::KP_Tab) {
                Some(gtk::DirectionType::TabForward)
            } else {
                None
            };
            if let Some(dir) = dir
                && cycle_dialog_focus(&win, &dlg, dir)
            {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    dialog.add_controller(keys.clone());

    let clicks = gtk::GestureClick::new();
    clicks.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let interacted = interacted.clone();
        let weak_win = window.downgrade();
        let weak_dlg = dialog.downgrade();
        clicks.connect_pressed(move |_, _, _, _| {
            if let (Some(win), Some(dlg)) = (weak_win.upgrade(), weak_dlg.upgrade())
                && is_active_dialog(&win, &dlg)
            {
                interacted.set(true);
            }
        });
    }
    window.add_controller(clicks.clone());

    let h0 = {
        let weak_dlg = dialog.downgrade();
        let interacted_move = interacted.clone();
        window.connect_closure(
            "move-focus",
            false,
            glib::closure_local!(
                move |win: adw::ApplicationWindow, dir: gtk::DirectionType| {
                    let Some(dlg) = weak_dlg.upgrade() else {
                        return;
                    };
                    if !is_active_dialog(&win, &dlg) {
                        return;
                    }
                    interacted_move.set(true);
                    let scroll_step = match dir {
                        gtk::DirectionType::Down => Some(DialogScrollStep::Down),
                        gtk::DirectionType::Up => Some(DialogScrollStep::Up),
                        _ => None,
                    };
                    if let Some(action) = scroll_step
                        && step_focused_dialog_scroll(&win, &dlg, action)
                    {
                        win.stop_signal_emission_by_name("move-focus");
                        return;
                    }
                    if matches!(
                        dir,
                        gtk::DirectionType::TabForward | gtk::DirectionType::TabBackward
                    ) && cycle_dialog_focus(&win, &dlg, dir)
                    {
                        win.stop_signal_emission_by_name("move-focus");
                    }
                }
            ),
        )
    };
    let hook_safe_buttons = {
        let interacted = interacted.clone();
        let safe_label = safe_label.clone();
        let weak_win = window.downgrade();
        move |dlg: &adw::AlertDialog| {
            let Some(label) = safe_label.as_deref() else {
                return;
            };
            let mut buttons = Vec::new();
            find_dialog_buttons_any(dlg.upcast_ref(), label, &mut buttons);
            for btn in buttons {
                if !btn.has_css_class("cirrove-safe-hooked") {
                    btn.add_css_class("cirrove-safe-hooked");
                    let interacted_map = interacted.clone();
                    let weak_dlg = dlg.downgrade();
                    let weak_win_map = weak_win.clone();
                    btn.connect_map(move |b| {
                        if !interacted_map.get() {
                            if let Some(d) = weak_dlg.upgrade() {
                                sync_dialog_scroll_focus(&d);
                                reset_dialog_scroll_top(&d);
                            }
                            if let Some(w) = weak_win_map.upgrade() {
                                gtk::prelude::GtkWindowExt::set_focus_visible(&w, true);
                            }
                            if !b.is_focus() {
                                let _ = b.grab_focus();
                            }
                            if let Some(d) = weak_dlg.upgrade() {
                                reset_dialog_scroll_top(&d);
                            }
                        }
                    });
                }
                if !interacted.get() && btn.is_mapped() {
                    if let Some(w) = weak_win.upgrade() {
                        gtk::prelude::GtkWindowExt::set_focus_visible(&w, true);
                    }
                    if !btn.is_focus() {
                        let _ = btn.grab_focus();
                    }
                }
            }
        }
    };
    hook_safe_buttons(dialog);

    let h2 = {
        let weak_dlg = dialog.downgrade();
        let interacted_notify = interacted.clone();
        let hook_notify = hook_safe_buttons.clone();
        let restoring = Cell::new(false);
        gtk::prelude::GtkWindowExt::connect_focus_widget_notify(window, move |win| {
            if restoring.get() {
                return;
            }
            let Some(dlg) = weak_dlg.upgrade() else {
                return;
            };
            if !is_active_dialog(win, &dlg) {
                return;
            }
            restoring.set(true);
            sync_dialog_scroll_focus(&dlg);
            if !interacted_notify.get() {
                hook_notify(&dlg);
            }
            mark_dialog_scroll_focus(win, &dlg);
            restoring.set(false);
        })
    };

    let closed = Rc::new(Cell::new(false));
    {
        let weak_win = window.downgrade();
        let closed = closed.clone();
        let handlers = RefCell::new(Some((h0, h2)));
        dialog.connect_closed(move |dlg| {
            closed.set(true);
            dlg.remove_controller(&keys);
            if let Some(win) = weak_win.upgrade() {
                win.remove_controller(&clicks);
                if let Some((id0, id2)) = handlers.borrow_mut().take() {
                    win.disconnect(id0);
                    win.disconnect(id2);
                }
                let has_replacement_dialog = win
                    .visible_dialog()
                    .is_some_and(|d| d != *dlg.upcast_ref::<adw::Dialog>());
                if !has_replacement_dialog {
                    set_active_dialog_return_focus(&win, None);
                    if let Some(target) = prior_focus.as_ref().and_then(glib::WeakRef::upgrade)
                        && target.is_mapped()
                        && target.is_focusable()
                        && target.root().as_ref() == Some(win.upcast_ref::<gtk::Root>())
                    {
                        if target.is_sensitive() {
                            let _ = target.grab_focus();
                        } else {
                            gtk::prelude::GtkWindowExt::set_focus(&win, None::<&gtk::Widget>);
                        }
                    }
                }
            }
        });
    }

    let last_layout = Rc::new(Cell::new(None));
    let frames = Cell::new(0u8);
    let weak_dlg = dialog.downgrade();
    window.add_tick_callback(move |win, _| {
        if closed.get() {
            return glib::ControlFlow::Break;
        }
        let Some(dlg) = weak_dlg.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !is_active_dialog(win, &dlg) {
            return glib::ControlFlow::Continue;
        }
        sync_dialog_scroll_focus(&dlg);
        hook_safe_buttons(&dlg);
        mark_dialog_scroll_focus(win, &dlg);
        if !interacted.get() {
            gtk::prelude::GtkWindowExt::set_focus_visible(win, true);
            if frames.get() < 4 {
                reset_dialog_scroll_top(&dlg);
            }
            if let Some(label) = safe_label.as_deref()
                && let Some(cancel) = find_dialog_button(dlg.upcast_ref(), label)
                && cancel.width() > 0
            {
                let rect = cancel
                    .compute_bounds(&dlg)
                    .map(|b| (b.x().round() as i32, b.y().round() as i32))
                    .unwrap_or((0, 0));
                let layout = (win.width(), win.height(), rect.0, rect.1);
                if last_layout.get() != Some(layout) || !cancel.is_focus() {
                    last_layout.set(Some(layout));
                    let _ = cancel.grab_focus();
                    if frames.get() < 4 {
                        reset_dialog_scroll_top(&dlg);
                    }
                }
            }
        }
        let next = frames.get().saturating_add(1);
        frames.set(next);
        if interacted.get() || next >= 24 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// A button that is only an icon, with the name a screen reader says and the
/// tooltip a pointer shows: the same words, set once, so neither can lag the
/// other. GTK does not derive the accessible name from the tooltip.
fn icon_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(name)
        .valign(gtk::Align::Center)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}
impl Window {
    /// The identity a shell pairs the window with, set here rather than at any
    /// one entry point.
    ///
    /// On X11 a shell matches a window to its desktop entry by WM_CLASS, GTK
    /// builds WM_CLASS from the program name, and the program name defaults to
    /// the binary -- so the window announced itself as "cirrove-desktop"
    /// against an entry named io.github.Dandiccf.Cirrove.desktop, and nothing
    /// could pair them. Found by hand in a Plasma X11 session.
    ///
    /// It sat in main.rs first, which was wrong in a way the test caught
    /// immediately: anything that builds the window another way -- a test, a
    /// future entry point -- got the binary's name, and under the harness the
    /// class came out empty. An identity that depends on which function started
    /// the process is not the application's identity.
    pub const APP_ID: &'static str = "io.github.Dandiccf.Cirrove";

    pub fn new(app: &adw::Application, backend: Backend) -> Rc<Self> {
        Self::new_with_plugin_services(
            app,
            backend,
            std::sync::Arc::new(cirrove_auth::DesktopVault),
            Box::new(connect::choose_plugin_folder),
        )
    }

    /// Keep both desktop boundaries replaceable for synthetic GTK scenarios.
    pub fn new_with_plugin_services(
        app: &adw::Application,
        backend: Backend,
        plugin_vault: std::sync::Arc<dyn cirrove_auth::CredentialVault>,
        choose_plugin_folder: Box<PluginFolderChooser>,
    ) -> Rc<Self> {
        // Before any surface is realized: GTK reads the program name when it
        // creates the first one, and setting it afterwards would silently do
        // nothing.
        glib::set_prgname(Some(Self::APP_ID));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(gettext("Cirrove"))
            .default_width(660)
            .default_height(540)
            .build();
        thread_local! {
            static DRIVE_STYLES: () = {
                if let Some(display) = gtk::gdk::Display::default() {
                    let css = gtk::CssProvider::new();
                    css.load_from_string(include_str!("ui/drives.css"));
                    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                }
            };
        }
        DRIVE_STYLES.with(|_| {});
        let toolbar = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        // Embed the mark so the first launch also works before the shell's
        // icon cache has picked up a newly installed application.
        let brand = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let logo = gio::BytesIcon::new(&glib::Bytes::from_static(include_bytes!(
            "../../../packaging/icons/scalable/apps/io.github.Dandiccf.Cirrove.svg"
        )));
        let mark = gtk::Image::from_gicon(&logo);
        mark.set_pixel_size(28);
        brand.append(&mark);
        let wordmark = gtk::Box::new(gtk::Orientation::Vertical, 0);
        wordmark.set_valign(gtk::Align::Center);
        let app_title = gtk::Label::builder()
            .label(gettext("Cirrove"))
            .xalign(0.0)
            .build();
        app_title.add_css_class("title-2");
        let version = gtk::Label::builder()
            .label(fill(&gettext("Version {}"), &[env!("CARGO_PKG_VERSION")]))
            .xalign(0.0)
            .build();
        version.add_css_class("caption");
        wordmark.append(&app_title);
        wordmark.append(&version);
        brand.append(&wordmark);
        header.set_title_widget(Some(&brand));
        let refresh_button = icon_button(
            "view-refresh-symbolic",
            &gettext("Refresh connection status"),
        );
        header.pack_end(&refresh_button);
        toolbar.add_top_bar(&header);
        if matches!(backend, Backend::Demo) {
            let preview = adw::Banner::builder()
                .title(gettext("Interface preview · sample accounts"))
                .revealed(true)
                .build();
            toolbar.add_top_bar(&preview);
        }
        let banner = adw::Banner::builder()
            .title(gettext("Cirrove service is unavailable"))
            .button_label(gettext("Retry"))
            .revealed(false)
            .build();
        toolbar.add_top_bar(&banner);
        let tray_notice = adw::Banner::builder()
            // One line, no `\` continuation: Rust strips the newline and the
            // indentation, C does not, so xgettext would extract a message id
            // with eighteen spaces in it that the running program never looks
            // up. scripts/test-translations.py refuses that now.
            .title(gettext("No tray icon: this desktop has no tray. On GNOME, install the AppIndicator extension; most other desktops provide one."))
            .revealed(false)
            .build();
        toolbar.add_top_bar(&tray_notice);
        // An upgrade replaces the files and leaves the running processes on the
        // old ones, so a person can sit on a version they have already replaced
        // with nothing anywhere saying so. Measured on Fedora: after dnf
        // upgrade the daemon's pid was unchanged and its /proc/<pid>/exe read
        // "(deleted)". No button, because restarting the service from inside
        // the thing that would be restarted is a trick, and logging out is the
        // instruction that always works.
        let restart_notice = adw::Banner::builder()
            .title(gettext("A newer version of Cirrove is installed. Restart Cirrove when no files on your drives are open."))
            .button_label(gettext("Restart now"))
            .revealed(false)
            .build();
        toolbar.add_top_bar(&restart_notice);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
        body.set_margin_top(16);
        body.set_margin_bottom(24);
        body.set_margin_start(24);
        body.set_margin_end(24);
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let overview = gtk::Box::new(gtk::Orientation::Vertical, 4);
        overview.set_hexpand(true);
        let title = gtk::Label::builder()
            .label(gettext("Cloud drives"))
            .xalign(0.0)
            .wrap(true)
            .build();
        title.add_css_class("title-4");
        let summary = gtk::Label::builder().xalign(0.0).wrap(true).build();
        summary.add_css_class("dim-label");
        overview.append(&title);
        overview.append(&summary);
        heading.append(&overview);
        let connect_button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("list-add-symbolic")
                    .label(gettext("Connect a drive"))
                    .build(),
            )
            .tooltip_text(gettext("Connect a drive"))
            .valign(gtk::Align::Center)
            .build();
        connect_button.add_css_class("suggested-action");
        heading.append(&connect_button);
        heading.set_visible(false);
        body.append(&heading);
        let group = adw::PreferencesGroup::new();
        body.append(&group);
        // Changes to content, not files merely opened: what arrived, changed
        // or went away in the cloud, and what was saved here and where it is
        // on its way. Present only when there is something to say.
        let activity = adw::PreferencesGroup::builder()
            .title(gettext("Recent activity"))
            .visible(false)
            .build();
        body.append(&activity);
        // A compact card belongs inside this settings page. AdwStatusPage is a
        // whole-page widget: here it expanded between the heading and footer,
        // and a newly installed icon theme could leave its oversized icon as a
        // blurry missing-image placeholder until the desktop reloaded caches.
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.add_css_class("card");
        let empty_content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        empty_content.set_margin_top(24);
        empty_content.set_margin_bottom(24);
        empty_content.set_margin_start(28);
        empty_content.set_margin_end(28);
        let empty_icon = gtk::Image::builder()
            .icon_name("folder-remote-symbolic")
            .pixel_size(48)
            .halign(gtk::Align::Center)
            .build();
        empty_icon.add_css_class("dim-label");
        let empty_title = gtk::Label::builder()
            .label(gettext("Loading connections…"))
            .xalign(0.5)
            .wrap(true)
            .build();
        empty_title.add_css_class("title-2");
        let empty_description = gtk::Label::builder()
            .label(gettext("Reading your saved accounts and service status."))
            .xalign(0.5)
            .justify(gtk::Justification::Center)
            .max_width_chars(54)
            .wrap(true)
            .build();
        empty_content.append(&empty_icon);
        empty_content.append(&empty_title);
        empty_content.append(&empty_description);
        let empty_actions = gtk::Box::new(gtk::Orientation::Vertical, 12);
        empty_actions.set_halign(gtk::Align::Center);
        let empty_connect = gtk::Button::with_label(&gettext("Connect a drive"));
        empty_connect.add_css_class("pill");
        empty_connect.add_css_class("suggested-action");
        empty_connect.set_visible(false);
        empty_actions.append(&empty_connect);
        let settings_retry = gtk::Button::with_label(&gettext("Retry"));
        settings_retry.add_css_class("pill");
        settings_retry.set_visible(false);
        empty_actions.append(&settings_retry);
        empty_content.append(&empty_actions);
        empty.append(&empty_content);
        body.append(&empty);
        let clamp = adw::Clamp::builder()
            .maximum_size(700)
            .tightening_threshold(560)
            .child(&body)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        toolbar.set_content(Some(&scroll));
        let toast = adw::ToastOverlay::new();
        toast.set_child(Some(&toolbar));
        window.set_content(Some(&toast));
        let ui = Rc::new(Self {
            window: window.downgrade(),
            backend,
            plugin_vault,
            choose_plugin_folder,
            heading,
            summary,
            group,
            activity,
            activity_rows: RefCell::new(Vec::new()),
            empty,
            empty_icon,
            empty_title,
            empty_description,
            settings_retry,
            empty_connect,
            banner,
            tray_notice,
            restart_notice,
            refresh_button,
            connect_button,
            toast,
            rows: RefCell::new(HashMap::new()),
            overview: RefCell::new(None),
            refreshing: Cell::new(false),
            operation: RefCell::new(None),
            operation_focus: RefCell::new(None),
            generation: Cell::new(0),
            waiting: RefCell::new(HashMap::new()),
            closed: Cell::new(false),
            post_update: RefCell::new(package_updates::PostUpdateConfig::production()),
            auto_restart_attempted: Cell::new(false),
            restart_in_flight: Cell::new(false),
        });
        ui.add_update_action(&header);
        ui.connect_restart_banner();
        ui.add_guides_menu(&window, &header);
        let weak = Rc::downgrade(&ui);
        ui.refresh_button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.refresh();
            }
        });
        for button in [&ui.connect_button, &ui.empty_connect] {
            let weak = Rc::downgrade(&ui);
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    connect::present(&ui);
                }
            });
        }
        let weak = Rc::downgrade(&ui);
        ui.banner.connect_button_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.refresh();
            }
        });
        let weak = Rc::downgrade(&ui);
        ui.settings_retry.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.refresh();
            }
        });
        let weak = Rc::downgrade(&ui);
        window.connect_close_request(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.closed.set(true);
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_local(Duration::from_secs(2), move || {
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return glib::ControlFlow::Break;
            };
            ui.refresh();
            glib::ControlFlow::Continue
        });
        ui.refresh();
        window.present();
        ui
    }

    fn add_guides_menu(self: &Rc<Self>, window: &adw::ApplicationWindow, header: &adw::HeaderBar) {
        let guides = connect::provider_guides();
        let menu = gio::Menu::new();
        for (index, (provider, _)) in guides.iter().enumerate() {
            let item = gio::MenuItem::new(Some(provider), None);
            item.set_action_and_target_value(
                Some("win.open-guide"),
                Some(&(index as u32).to_variant()),
            );
            menu.append_item(&item);
        }
        // Keep the header usable at large text sizes, including when the
        // translated update action needs most of the available width.
        let guides_label = gettext("Setup guides");
        let button = gtk::MenuButton::builder()
            .icon_name("help-browser-symbolic")
            .tooltip_text(&guides_label)
            .menu_model(&menu)
            .valign(gtk::Align::Center)
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&guides_label)]);
        header.pack_start(&button);

        let action = gio::SimpleAction::new("open-guide", Some(glib::VariantTy::UINT32));
        let demo = matches!(self.backend, Backend::Demo);
        let ui = Rc::downgrade(self);
        action.connect_activate(move |_, target| {
            if demo {
                return;
            }
            let Some(index) = target.and_then(|target| target.get::<u32>()) else {
                return;
            };
            if let Some((_, url)) = guides.get(index as usize)
                && gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE).is_err()
                && let Some(ui) = ui.upgrade()
            {
                ui.notify(&gettext("Could not open the setup guide."));
            }
        });
        window.add_action(&action);
    }

    /// Ask the session bus whether a tray host is running, and show or hide the
    /// notice. A bus that cannot be asked says nothing: not knowing is not the
    /// same as knowing there is none.
    fn check_tray_host(self: &Rc<Self>) {
        let Backend::Live { runtime, .. } = &self.backend else {
            return;
        };
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let _ = send.send(crate::tray::host_present().await);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(answer) = receive.await else { return };
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.tray_notice
                .set_revealed(crate::tray::notice_when(answer));
        });
    }
    pub fn refresh(self: &Rc<Self>) {
        if self.closed.get() || self.operation.borrow().is_some() || self.refreshing.replace(true) {
            return;
        }
        self.check_tray_host();
        match &self.backend {
            Backend::Demo => {
                let overview = self
                    .overview
                    .borrow()
                    .clone()
                    .or_else(|| crate::demo::overview().ok());
                if let Some(overview) = overview {
                    self.render(overview);
                }
                self.refreshing.set(false);
            }
            Backend::Live {
                runtime,
                state,
                socket,
            } => {
                let state = state.clone();
                let socket = socket.clone();
                let (send, receive) = tokio::sync::oneshot::channel();
                runtime.spawn(async move {
                    let result = crate::model::snapshot(state, socket).await;
                    let _ = send.send(Overview::from_snapshot(result));
                });
                let weak = Rc::downgrade(self);
                let generation = self.generation.get();
                glib::spawn_future_local(async move {
                    let result = receive.await;
                    let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                        return;
                    };
                    ui.refreshing.set(false);
                    if ui.generation.get() != generation {
                        ui.refresh();
                        return;
                    }
                    if let Ok(overview) = result {
                        ui.render(overview);
                    } else {
                        ui.notify(&gettext("Could not read connection status. Try again."));
                    }
                });
            }
        }
    }
    pub fn render(self: &Rc<Self>, overview: Overview) {
        self.banner.set_revealed(overview.service_error.is_some());
        if let Some(error) = &overview.service_error {
            self.banner.set_title(&gettext(error.description()));
        }
        self.empty
            .set_visible(!overview.settings_available || overview.accounts.is_empty());
        let has_drives = overview.settings_available && !overview.accounts.is_empty();
        self.heading.set_visible(has_drives);
        self.group.set_visible(has_drives);
        // Saved accounts are still listed when the service is unreachable.
        // Never translate an unknown mount status into a count of zero.
        self.summary.set_visible(overview.service_error.is_none());
        let mounted = overview.accounts.iter().filter(|card| card.mounted).count();
        self.summary.set_label(&fill(
            &gettext("{} of {} mounted"),
            &[&mounted.to_string(), &overview.accounts.len().to_string()],
        ));
        self.empty_title
            .set_label(&gettext(if overview.settings_available {
                n("No drives connected")
            } else {
                n("Account settings unavailable")
            }));
        self.empty_icon
            .set_icon_name(Some(if overview.settings_available {
                "folder-remote-symbolic"
            } else {
                "dialog-warning-symbolic"
            }));
        let description = overview.settings_error.as_ref().map_or_else(
            || gettext("Connect a cloud drive and its files appear in Files, downloaded as you open them."),
            |error| gettext(error.description()),
        );
        self.empty_description.set_label(&description);
        self.settings_retry
            .set_visible(overview.settings_error.is_some());
        self.empty_connect
            .set_visible(overview.settings_error.is_none());
        let mut rows = self.rows.borrow_mut();
        rows.retain(|id, row| {
            let keep = overview.accounts.iter().any(|a| &a.id == id);
            if !keep {
                self.group.remove(&row.row);
            }
            keep
        });
        let mut waiting = self.waiting.borrow_mut();
        waiting.retain(|id, _| {
            overview
                .accounts
                .iter()
                .any(|a| &a.id == id && a.state.busy())
        });
        for card in &overview.accounts {
            if !rows.contains_key(&card.id) {
                let row = self.account_row(&card.id);
                self.group.add(&row.row);
                rows.insert(card.id.clone(), row);
            }
            if let Some(row) = rows.get(&card.id) {
                let late = card.state.busy()
                    && waiting
                        .entry(card.id.clone())
                        .or_insert_with(Instant::now)
                        .elapsed()
                        >= Duration::from_secs(30);
                self.update_row(row, card, late);
            }
        }
        self.render_activity(&overview.activity);
        let restart_snapshot = overview.clone();
        *self.overview.borrow_mut() = Some(overview);
        if !restart_snapshot.restart_required {
            self.auto_restart_attempted.set(false);
            self.restart_notice.set_revealed(false);
        } else if !self.maybe_auto_restart_after_update(&restart_snapshot) {
            self.restart_notice.set_revealed(true);
        }
        // Disabling the active button can clear GTK's keyboard focus. Restore
        // it after saving, but preserve any focus the user moved meanwhile.
        if self.operation.borrow().is_none()
            && let Some(focus) = self.operation_focus.borrow_mut().take()
            && let Some(window) = self.window.upgrade()
            && gtk::prelude::RootExt::focus(&window).is_none()
            && let Some(widget) = focus.upgrade()
            && widget.is_sensitive()
            && widget.root().as_ref() == Some(window.upcast_ref())
        {
            widget.grab_focus();
        }
    }
    /// Updated in place on every render so periodic refreshes never tear down
    /// a row the user is currently reading or navigating by keyboard.
    fn render_activity(&self, entries: &[crate::model::ActivityEntry]) {
        // The same reply supplies failed saves and recovery controls. Hide only
        // the optional listing, including when an older refresh finishes late.
        let entries = match &self.backend {
            Backend::Live { state, .. } if !crate::preferences::show_activity(state) => &[],
            _ => entries,
        };
        let shown = &entries[..entries.len().min(12)];
        let mut rows = self.activity_rows.borrow_mut();
        while rows.len() > shown.len() {
            if let Some(removed) = rows.pop() {
                self.activity.remove(&removed.row);
            }
        }
        while rows.len() < shown.len() {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title_lines(1)
                .subtitle_lines(2)
                .build();
            row.add_css_class("cirrove-activity");
            let symbol = gtk::Image::new();
            row.add_prefix(&symbol);
            let timestamp = gtk::Label::new(None);
            timestamp.add_css_class("caption");
            timestamp.add_css_class("dim-label");
            row.add_suffix(&timestamp);
            self.activity.add(&row);
            rows.push(ActivityRow {
                row,
                symbol,
                timestamp,
            });
        }
        let now = now_unix();
        for (slot, entry) in rows.iter().zip(shown.iter()) {
            if slot.row.title().as_str() != entry.name {
                slot.row.set_title(&entry.name);
            }
            let subtitle = fill(
                &gettext("{} · {}"),
                &[&entry.account, &gettext(&entry.what)],
            );
            if slot.row.subtitle().as_deref() != Some(subtitle.as_str()) {
                slot.row.set_subtitle(&subtitle);
            }
            disable_label_hyphens(slot.row.upcast_ref());
            if slot.symbol.icon_name().as_deref() != Some(entry.icon_name) {
                slot.symbol.set_icon_name(Some(entry.icon_name));
            }
            for class in ["success", "accent", "dim-label"] {
                slot.symbol.remove_css_class(class);
            }
            if entry.warning {
                if !slot.row.has_css_class("warning") {
                    slot.row.add_css_class("warning");
                }
            } else {
                if slot.row.has_css_class("warning") {
                    slot.row.remove_css_class("warning");
                }
                slot.symbol.add_css_class(match entry.icon_name {
                    "object-select-symbolic" => "success",
                    "go-up-symbolic" => "accent",
                    _ => "dim-label",
                });
            }
            let when = entry
                .at_unix
                .and_then(|at| crate::model::how_long_ago(now, at));
            match when {
                Some(text) => {
                    if slot.timestamp.text().as_str() != text {
                        slot.timestamp.set_label(&text);
                    }
                    if !slot.timestamp.is_visible() {
                        slot.timestamp.set_visible(true);
                    }
                }
                None => {
                    if !slot.timestamp.text().is_empty() {
                        slot.timestamp.set_label("");
                    }
                    if slot.timestamp.is_visible() {
                        slot.timestamp.set_visible(false);
                    }
                }
            }
        }
        self.activity.set_visible(!shown.is_empty());
    }
    fn account_row(self: &Rc<Self>, id: &str) -> AccountRow {
        let row = adw::ExpanderRow::builder()
            .use_markup(true)
            .title_lines(1)
            .subtitle_lines(2)
            .build();
        row.add_css_class("cirrove-account");
        // Use a stock icon here for the same reason as the first-launch card:
        // a desktop that was already running while the package was installed
        // can retain an icon-theme cache without Cirrove's newly installed
        // symbolic icon and draw a blurry missing-image placeholder.
        let icon = gtk::Image::from_icon_name("folder-remote-symbolic");
        icon.set_pixel_size(22);
        let tile = gtk::Overlay::new();
        tile.set_valign(gtk::Align::Center);
        tile.set_child(Some(&icon));
        let indicator = gtk::Image::builder()
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .pixel_size(12)
            .build();
        indicator.add_css_class("cirrove-state");
        tile.add_overlay(&indicator);
        row.add_prefix(&tile);
        let spinner = BusySpinner::new();
        row.add_suffix(spinner.widget());
        let open = icon_button("folder-open-symbolic", &gettext("Open in Files"));
        open.add_css_class("flat");
        row.add_suffix(&open);
        // Where the state says sign in, the button to do it is right there.
        let sign_in = gtk::Button::builder()
            .label(gettext("Sign in again"))
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        sign_in.add_css_class("suggested-action");
        row.add_suffix(&sign_in);
        let mount = gtk::Button::builder()
            .label(gettext("Mount"))
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&mount);
        let status = adw::ActionRow::builder()
            .title(gettext("Connection status"))
            .use_markup(false)
            .subtitle_lines(0)
            .build();
        let location = adw::ActionRow::builder()
            .title(gettext("Location in Files"))
            .use_markup(false)
            .subtitle_selectable(true)
            .subtitle_lines(2)
            .build();
        let identity = adw::ActionRow::builder()
            .title(gettext("Cloud account"))
            .use_markup(true)
            .subtitle_selectable(true)
            .subtitle_lines(0)
            .build();
        // Optional session renewal and Dropbox sharing consent belong with the account.
        // Only a required sign-in belongs next to the mount button.
        let renew_session = gtk::Button::builder()
            .label(gettext("Sign in again"))
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        identity.add_suffix(&renew_session);
        let access = adw::ActionRow::builder()
            .title(gettext("Access"))
            .use_markup(false)
            .subtitle_lines(0)
            .build();
        // Changing an account's consent was the last ordinary flow that needed a
        // terminal (`cirrove reauth --write-access`). It is a re-sign-in either
        // way. OAuth providers receive a consent request; iCloud changes only
        // Cirrove's local access policy after the same account signs in.
        let consent = gtk::Button::builder()
            .label(gettext("Allow changes"))
            .valign(gtk::Align::Center)
            .build();
        access.add_suffix(&consent);
        let storage = adw::ActionRow::builder()
            .title(gettext("Local cache"))
            .use_markup(false)
            .build();
        // Shown only while there is something to discard. The daemon has
        // stopped retrying these; the user decides what happens to the copies.
        let unconfirmed = adw::ActionRow::builder()
            .title(gettext("Checking cloud confirmation"))
            .use_markup(false)
            .subtitle_lines(0)
            .visible(false)
            .build();
        let refused = adw::ActionRow::builder()
            .title(gettext("Changes the cloud refused"))
            .use_markup(false)
            .subtitle_lines(0)
            .visible(false)
            .build();
        refused.add_css_class("warning");
        // Two answers to a refused change, and they are not the same answer.
        // Trying again is what a failure deserves; discarding is what a
        // conflict leaves. The order puts the recoverable one first.
        let retry = gtk::Button::builder()
            .label(gettext("Try again"))
            .valign(gtk::Align::Center)
            .build();
        let discard = gtk::Button::builder()
            .label(gettext("Discard"))
            .valign(gtk::Align::Center)
            .build();
        discard.add_css_class("destructive-action");
        refused.add_suffix(&retry);
        refused.add_suffix(&discard);
        let kept = adw::ExpanderRow::builder()
            .title(gettext("Kept offline"))
            .use_markup(false)
            .subtitle_lines(0)
            .build();
        // Adding a pin needs a file to point at, and the file chooser is the
        // only honest way to pick one: the daemon takes a mount-relative path,
        // and a text field would invite paths that are not in the drive.
        // Two entries behind one control: a file chooser picks a file or a
        // folder and never both, and two icon buttons in a row this narrow read
        // as clutter.
        let keep_file = gtk::Button::builder()
            .label(gettext("File…"))
            .halign(gtk::Align::Fill)
            .build();
        keep_file.add_css_class("flat");
        let keep_folder = gtk::Button::builder()
            .label(gettext("Folder…"))
            .halign(gtk::Align::Fill)
            .build();
        keep_folder.add_css_class("flat");
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 0);
        choices.append(&keep_file);
        choices.append(&keep_folder);
        let popover = gtk::Popover::builder().child(&choices).build();
        let keep_add = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            // A name from the start. render_kept_offline replaces it with one
            // that says why it is insensitive when the account is unmounted,
            // but a control that is only an icon must never exist unnamed.
            .tooltip_text(gettext("Keep a file or folder offline"))
            .valign(gtk::Align::Center)
            .popover(&popover)
            .build();
        keep_add.add_css_class("flat");
        keep_add.update_property(&[gtk::accessible::Property::Label(&gettext(
            "Keep a file or folder offline",
        ))]);
        kept.add_suffix(&keep_add);

        // Not a warning and not an offer to fix it. A folder in somebody's drive
        // is theirs; the mount stopped anything being put in this one and will
        // not take it away. Saying it is there is what was missing.
        let wastebasket = adw::ActionRow::builder()
            .title(gettext("A wastebasket folder is in this drive"))
            .use_markup(false)
            .subtitle_lines(0)
            .visible(false)
            .build();
        // Deliberately not beside "Keep offline": a surface that puts keeping
        // and destroying next to each other invites the wrong click. It sits
        // with the other destructive thing instead, and asks twice.
        let import = adw::ActionRow::builder()
            .title(gettext("Import an iWork document"))
            .subtitle(gettext("Create a new iCloud document from a local Pages, Numbers or Keynote ZIP archive. Existing documents are never replaced."))
            .use_markup(false).subtitle_lines(0).build();
        let import_choose = gtk::Button::builder()
            .label(gettext("Import document…"))
            .valign(gtk::Align::Center)
            .build();
        import.add_suffix(&import_choose);
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        import_choose.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.choose_native_import(&key);
            }
        });
        let saved_imports = adw::ActionRow::builder()
            .title(gettext("Saved iWork imports"))
            .subtitle(gettext("Find retained imports and check an existing operation without submitting another copy."))
            .use_markup(false).subtitle_lines(0).build();
        let saved_imports_choose = gtk::Button::builder()
            .label(gettext("Saved imports…"))
            .valign(gtk::Align::Center)
            .build();
        saved_imports.add_suffix(&saved_imports_choose);
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        saved_imports_choose.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.load_saved_native_imports(&key, None);
            }
        });
        let destruction = adw::ActionRow::builder()
            .title(gettext("Delete a file permanently"))
            .subtitle(gettext(
                "Skips the drive's recycle bin, so there is no way back. An ordinary delete in any file manager is recoverable and stays that way.",
            ))
            .use_markup(false)
            .subtitle_lines(0)
            .build();
        let destroy = gtk::Button::builder()
            .label(gettext("Choose a file…"))
            .valign(gtk::Align::Center)
            .build();
        destroy.add_css_class("destructive-action");
        destruction.add_suffix(&destroy);
        let removal = adw::ActionRow::builder()
            .title(gettext("Remove this connection"))
            .subtitle(gettext(
                "Its sign-in and local index are set aside; nothing in the cloud is touched.",
            ))
            .use_markup(false)
            .subtitle_lines(0)
            .build();
        let remove = gtk::Button::builder()
            .label(gettext("Remove"))
            .valign(gtk::Align::Center)
            .build();
        remove.add_css_class("destructive-action");
        removal.add_suffix(&remove);
        row.add_row(&status);
        // Distinct from the refused row above: those are changes to the
        // namespace the cloud would not take; this is a file's content that
        // did not reach the cloud. Its remedy is different too, and so is its
        // one button: discarding a refused folder removal loses nothing, and
        // discarding a failed save loses what the person wrote, so this row
        // offers to keep both copies rather than to throw one away.
        let unsent = adw::ActionRow::builder()
            .title(gettext("Saves that did not reach the cloud"))
            .use_markup(false)
            .subtitle_lines(0)
            .visible(false)
            .build();
        unsent.add_css_class("warning");
        let keep_both = gtk::Button::builder()
            .label(gettext("Keep both copies"))
            .valign(gtk::Align::Center)
            .build();
        unsent.add_suffix(&keep_both);
        let export = gtk::Button::builder()
            .label(gettext("Save a local copy…"))
            .valign(gtk::Align::Center)
            .build();
        let recovery = adw::ActionRow::builder()
            .title(gettext("Recover local changes"))
            .subtitle(gettext(
                "Save a copy outside the cloud without retrying the upload.",
            ))
            .use_markup(false)
            .build();
        recovery.add_suffix(&export);
        // GTK scrolls to the focused button, which can leave the recovery
        // instructions outside the viewport. Include the row when it fits.
        for button in [&keep_both, &export] {
            button.connect_has_focus_notify(|button| {
                if !button.has_focus() {
                    return;
                }
                let weak = button.downgrade();
                glib::idle_add_local_once(move || {
                    let Some(button) = weak.upgrade().filter(|b| b.has_visible_focus()) else {
                        return;
                    };
                    if let Some(row) = button.ancestor(adw::ActionRow::static_type())
                        && let Some(viewport) = row
                            .ancestor(gtk::Viewport::static_type())
                            .and_downcast::<gtk::Viewport>()
                        && row.height() <= viewport.height()
                    {
                        viewport.scroll_to(&row, None);
                    }
                });
            });
        }
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        export.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.choose_recovery_save(&key);
            }
        });
        row.add_row(&unconfirmed);
        row.add_row(&refused);
        row.add_row(&unsent);
        row.add_row(&recovery);
        row.add_row(&identity);
        row.add_row(&access);
        row.add_row(&location);
        row.add_row(&storage);
        row.add_row(&kept);
        row.add_row(&import);
        row.add_row(&saved_imports);
        row.add_row(&wastebasket);
        row.add_row(&destruction);
        row.add_row(&removal);
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        mount.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.toggle(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        open.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.open(&key);
            }
        });
        for button in [&sign_in, &renew_session] {
            let weak = Rc::downgrade(self);
            let key = id.to_owned();
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.sign_in(&key);
                }
            });
        }
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        discard.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.discard(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        retry.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.retry_refused(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        keep_both.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.keep_both_saves(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        destroy.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.choose_file_to_destroy(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        remove.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.remove(&key);
            }
        });
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        consent.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.change_access(&key);
            }
        });
        for (button, folder) in [(&keep_file, false), (&keep_folder, true)] {
            let weak = Rc::downgrade(self);
            let key = id.to_owned();
            let popover = popover.clone();
            button.connect_clicked(move |_| {
                popover.popdown();
                if let Some(ui) = weak.upgrade() {
                    ui.keep_offline(&key, folder);
                }
            });
        }
        AccountRow {
            row,
            icon,
            indicator,
            mount,
            open,
            sign_in,
            renew_session,
            spinner,
            status,
            location,
            identity,
            access,
            consent,
            storage,
            unconfirmed,
            refused,
            discard,
            retry,
            unsent,
            keep_both,
            export,
            recovery,
            import,
            import_choose,
            saved_imports,
            saved_imports_choose,
            destruction,
            destroy,
            wastebasket,
            remove,
            kept,
            kept_rows: RefCell::new(Vec::new()),
            keep_add,
        }
    }
    fn update_row(self: &Rc<Self>, row: &AccountRow, card: &AccountCard, late: bool) {
        row.row.set_title(&glib::markup_escape_text(&card.title));
        row.icon.set_tooltip_text(Some(&card.title));
        let live = matches!(self.backend, Backend::Live { .. });
        let operation = self.operation.borrow();
        let idle = operation.is_none();
        let writing = operation.as_ref().filter(|op| op.id == card.id);
        let state = gettext(if let Some(operation) = writing {
            operation.text
        } else if late {
            n("Still waiting for service")
        } else {
            card.state.label()
        });
        let needs_recovery = card.stuck > 0 || card.failed_uploads > 0;
        let summary = if needs_recovery {
            fill(
                &gettext("{} · {}"),
                &[&state, &gettext("Changes need attention")],
            )
        } else if card.unconfirmed_changes > 0 {
            fill(
                &gettext("{} · {}"),
                &[&state, &gettext("Checking cloud confirmation")],
            )
        } else {
            state
        };
        let subtitle = if needs_recovery || card.unconfirmed_changes > 0 {
            format!("{summary}\n{}", card.username)
        } else {
            fill(&gettext("{} · {}"), &[&summary, &card.username])
        };
        row.row.set_subtitle(&literal_text(&subtitle));
        row.icon
            .set_css_classes(&["cirrove-drive", card.provider_id]);
        let warning = needs_recovery || card.state.warning() || late;
        // Never ellipsize a warning or a pending confirmation to fit the
        // default two-line account summary at large text sizes.
        row.row
            .set_subtitle_lines(if warning || card.unconfirmed_changes > 0 {
                0
            } else {
                2
            });
        if warning {
            row.row.add_css_class("cirrove-attention");
        } else {
            row.row.remove_css_class("cirrove-attention");
        }
        let (symbol, tone) = if warning {
            ("dialog-warning-symbolic", "warning")
        } else if card.unconfirmed_changes > 0 || card.state.busy() || writing.is_some() {
            ("view-refresh-symbolic", "accent")
        } else if card.state == ConnectionState::Connected {
            ("object-select-symbolic", "success")
        } else {
            ("media-playback-pause-symbolic", "cirrove-idle")
        };
        row.indicator.set_icon_name(Some(symbol));
        row.indicator.set_css_classes(&["cirrove-state", tone]);
        row.indicator.set_tooltip_text(Some(&summary));
        row.status.set_subtitle(&if late {
            gettext(
                "The request is saved, but the service has not confirmed it. You can change the mount preference or check the service.",
            )
        } else {
            gettext(card.state.description())
        });
        if card.state.warning() || late {
            row.status.add_css_class("warning");
        } else {
            row.status.remove_css_class("warning");
        }
        row.mount.set_label(&gettext(card.action_label()));
        row.mount.set_sensitive(card.controls_available && idle);
        row.open.set_sensitive(card.mounted && live);
        row.import.set_visible(card.can_import_native_package());
        row.import_choose
            .set_sensitive(idle && live && card.can_import_native_package());
        row.saved_imports
            .set_visible(card.can_list_native_imports());
        row.saved_imports_choose
            .set_sensitive(idle && live && card.can_list_native_imports());
        // Offered wherever the state says so, in the preview too: the preview
        // shows what the window does, and the actions themselves are what
        // check for a live service.
        let sign_in_required = card.show_sign_in();
        // Avoid squeezing the account name between two wide action labels.
        // Keep the same mount control available in the expanded status row.
        if sign_in_required != row.mount.is_ancestor(&row.status) {
            if sign_in_required {
                row.row.remove(&row.mount);
                row.status.add_suffix(&row.mount);
            } else {
                row.status.remove(&row.mount);
                row.row.add_suffix(&row.mount);
            }
        }
        row.sign_in.set_visible(sign_in_required);
        row.sign_in.set_sensitive(idle);
        let renew_dropbox = card.provider_id == "dropbox" && card.writable && card.supports_writes;
        let plugin = cirrove_plugin_protocol::is_valid_plugin_id(card.provider_id);
        let renew_plugin = plugin && card.supports_reauthentication && card.controls_available;
        row.renew_session.set_label(&if plugin {
            gettext("Update credentials…")
        } else {
            gettext("Sign in again")
        });
        row.renew_session.set_visible(
            (card.provider_id == "icloud" || renew_dropbox || renew_plugin) && !sign_in_required,
        );
        row.renew_session
            .set_sensitive(idle && (!renew_dropbox || card.controls_available));
        row.spinner
            .set_spinning(writing.is_some() || card.state.busy());
        row.location
            .set_subtitle(&card.mount_path.to_string_lossy());
        row.identity
            .set_title(&glib::markup_escape_text(&card.identity_title()));
        // Keep the full drive name available to keyboard users even when
        // the single-line header only shows its beginning.
        row.identity
            .set_subtitle(&literal_text(&format!("{}\n{}", card.username, card.title)));
        row.access.set_subtitle(&if card.writable {
            gettext("Changes made in this drive are uploaded to the cloud.")
        } else {
            gettext("Read-only: files can be opened but not changed.")
        });
        row.consent.set_label(&if card.writable {
            gettext("Make read-only")
        } else {
            gettext("Allow changes")
        });
        row.consent.set_tooltip_text(Some(&if plugin {
            gettext("Change whether Cirrove can save files using this plugin. Your provider permissions stay unchanged.")
        } else if card.provider_id == "icloud" {
            gettext("Sign in again to change Cirrove's local access policy. Apple session permissions stay unchanged; native document packages remain protected.")
        } else if card.provider_id == "nextcloud" {
            gettext("Sign in again to change whether Cirrove saves files to this drive. Your Nextcloud permissions stay unchanged.")
        } else if card.writable && card.provider_id == "googledrive" {
            gettext("Sign in again asking only to read. Cirrove stops making changes; withdraw the earlier permission separately in your Google Account")
        } else if card.writable && card.provider_id == "dropbox" {
            gettext("Sign in again to make this drive read-only. You can manage earlier permissions in your Dropbox account.")
        } else if card.writable {
            // Deliberately about what Cirrove will do, not about what the token
            // can do. Asking for the narrower scope does not take the wider one
            // away: where the account has already consented to it, the provider
            // may return it again, and only the person can withdraw it in their
            // provider account. Saying the permission is gone would be a
            // stronger promise than this button keeps.
            gettext("Sign in again asking only to read. Cirrove stops making changes; withdraw the earlier permission separately in your Microsoft account")
        } else {
            gettext("Sign in again asking to make changes, so files in this drive can be saved")
        }));
        // Asking to write is the direction that grants something, so it is the
        // one marked; asking to read less is ordinary.
        if card.writable {
            row.consent.remove_css_class("suggested-action");
        } else {
            row.consent.add_css_class("suggested-action");
        }
        row.consent.set_visible(card.supports_writes);
        row.consent
            .set_sensitive(idle && card.access_change().is_some());
        row.storage.set_subtitle(&fill(
            &gettext("Up to {} GiB · downloaded as needed"),
            &[&format!(
                "{:.1}",
                card.cache_bytes as f64 / 1024_f64.powi(3)
            )],
        ));
        let can_resolve = card.can_resolve_changes();
        row.unconfirmed.set_visible(card.unconfirmed_changes > 0);
        row.unconfirmed.set_subtitle(&if card.writable && !card.recovery_only {
            fill(
                &gettext("{} changes have no confirmed cloud result yet. Cirrove is checking their outcome before continuing. Local recovery data is retained."),
                &[&card.unconfirmed_changes.to_string()],
            )
        } else {
            fill(&gettext("{} changes have no confirmed cloud result. Recovery data is retained; read-only mode does not retry these changes."), &[&card.unconfirmed_changes.to_string()])
        });
        row.refused.set_visible(card.stuck > 0);
        // The count, then which ones. A person told that two changes were
        // refused and not which cannot do anything about either -- the fourteen
        // folder removals that went missing on a live drive were a number on a
        // screen and nothing else.
        let counted = if card.stuck == 1 {
            gettext("1 change")
        } else {
            fill(&gettext("{} changes"), &[&card.stuck.to_string()])
        };
        // "They will not be retried" was true of all of them and is now true of
        // only some: a change that failed is one the cloud never decided about.
        let mut refused = if !card.writable || card.recovery_only {
            gettext(
                "Local changes are retained while this connection is read-only. Recover a copy before deciding how to continue.",
            )
        } else if card.retryable == 0 {
            fill(
                &gettext(
                    "{} in conflict. Discard cancels eligible removal requests and leaves failed saves intact.",
                ),
                &[&counted],
            )
        } else if card.retryable == card.stuck {
            fill(
                &gettext(
                    "{} failed. Try again retries eligible changes. Discard only cancels removal requests.",
                ),
                &[&counted],
            )
        } else {
            fill(
                &gettext(
                    "{} refused. Try again retries {} eligible changes. Discard only cancels removal requests.",
                ),
                &[&counted, &card.retryable.to_string()],
            )
        };
        if !card.refused_paths.is_empty() {
            let shown: Vec<&str> = card
                .refused_paths
                .iter()
                .take(3)
                .map(String::as_str)
                .collect();
            refused.push('\n');
            refused.push_str(&shown.join(", "));
            // An older daemon names none of them, and a very long list would
            // push the row off the window; either way the count above still
            // says how many there are.
            if card.refused_paths.len() > shown.len() {
                refused.push_str(&fill(
                    &gettext(", and {} more"),
                    &[&(card.refused_paths.len() - shown.len()).to_string()],
                ));
            }
        }
        row.refused.set_subtitle(&refused);
        disable_label_hyphens(row.refused.upcast_ref());
        row.discard.set_visible(can_resolve);
        row.discard.set_sensitive(idle && can_resolve);
        row.retry.set_visible(can_resolve);
        row.retry
            .set_sensitive(idle && can_resolve && card.retryable > 0);
        row.retry.set_tooltip_text(Some(&if card.retryable > 0 {
            gettext("Send these to the cloud again")
        } else {
            gettext("Conflicting changes require review before you can try again")
        }));
        row.unsent.set_visible(card.failed_uploads > 0);
        let mut unsent = if !card.writable || card.recovery_only {
            gettext(
                "Local saves are retained while this connection is read-only. Saving a recovery copy does not upload or discard them.",
            )
        } else if card.mounted && card.local_recovery {
            if card.failed_uploads == 1 {
                gettext("One save remains local. Export a copy before trying again.")
            } else {
                fill(
                    &gettext("{} saves remain local. Export copies before trying again."),
                    &[&card.failed_uploads.to_string()],
                )
            }
        } else {
            fill(
                &gettext(
                    "{} did not reach the cloud. The file is on this computer; the cloud has an older version or none. Open the file and save it again to try once more.",
                ),
                &[&if card.failed_uploads == 1 {
                    gettext("1 save")
                } else {
                    fill(&gettext("{} saves"), &[&card.failed_uploads.to_string()])
                }],
            )
        };
        // Which file, not just how many. Without this the row is a warning sign
        // a person cannot act on: the owner met exactly that on 2026-09-16 and
        // asked what the triangle meant, and answering it needed the journal
        // copied off the machine and an item id resolved by hand.
        if !card.failed_paths.is_empty() {
            let shown: Vec<&str> = card
                .failed_paths
                .iter()
                .take(3)
                .map(String::as_str)
                .collect();
            unsent.push('\n');
            unsent.push_str(&shown.join(", "));
            if card.failed_paths.len() > shown.len() {
                unsent.push_str(&fill(
                    &gettext(", and {} more"),
                    &[&(card.failed_paths.len() - shown.len()).to_string()],
                ));
            }
        }
        row.unsent.set_subtitle(&unsent);
        disable_label_hyphens(row.unsent.upcast_ref());
        row.wastebasket.set_visible(card.wastebasket.is_some());
        if let Some(name) = &card.wastebasket {
            row.wastebasket.set_subtitle(&fill(
                &gettext(
                    "{} was made by a file manager before Cirrove refused to hold one, and whatever is in it is still in your cloud drive. Nothing can be added to it now. Removing it is yours to decide; Cirrove will not.",
                ),
                &[name],
            ));
            disable_label_hyphens(row.wastebasket.upcast_ref());
        }
        disable_label_hyphens(row.location.upcast_ref());
        row.destruction
            .set_visible(card.supports_permanent_delete && card.writable);
        row.destroy
            .set_sensitive(idle && card.can_delete_permanently());
        let offline_recovery = !card.enabled && !card.mounted;
        row.recovery
            .set_visible(card.local_recovery || offline_recovery);
        row.export.set_sensitive(
            idle && (offline_recovery || (card.enabled && card.mounted && card.local_recovery)),
        );
        let can_keep_both = card.can_keep_both_changes();
        row.recovery.set_title(&gettext("Recover local changes"));
        row.keep_both.set_visible(can_resolve);
        row.keep_both
            .set_sensitive(idle && can_keep_both && card.failed_uploads > 0);
        row.keep_both.set_tooltip_text(Some(&gettext(
            "Put your version beside the cloud's, under a new name, instead of losing one of them",
        )));
        self.render_kept_offline(row, card, idle);
        // Removal under a running mount would race it; the daemon refuses, and
        // the button says so before the user gets that far.
        let removable = !card.enabled && !card.mounted;
        row.remove.set_sensitive(removable && idle);
        row.remove.set_tooltip_text(Some(&if removable {
            gettext("Remove this connection")
        } else {
            gettext("Unmount before removing")
        }));
    }
    /// Rebuild one account's list of kept-offline items.
    ///
    /// Keep a row for each recording, even when two drives reuse the same
    /// item id and path. The rows are tracked so they can be
    /// removed again; an ExpanderRow has no way to ask what is in it.
    fn render_kept_offline(self: &Rc<Self>, row: &AccountRow, card: &AccountCard, idle: bool) {
        let mut rows = row.kept_rows.borrow_mut();
        for old in rows.drain(..) {
            row.kept.remove(&old);
        }
        // What is arriving comes before what has arrived: it is the part that
        // is still happening, and the part with a button that means something.
        for job in &card.running {
            let entry = adw::ActionRow::builder()
                .title(&job.name)
                .subtitle(&job.detail)
                .use_markup(false)
                .subtitle_lines(0)
                .build();
            if job.failed {
                entry.add_css_class("warning");
            }
            if job.running {
                let bar = gtk::ProgressBar::builder()
                    .valign(gtk::Align::Center)
                    .width_request(120)
                    .show_text(false)
                    .build();
                match job.percent {
                    Some(percent) => bar.set_fraction(f64::from(percent) / 100.0),
                    // A total nobody knows is a bar that must move rather than
                    // sit at zero, which reads as "nothing is happening".
                    None => bar.pulse(),
                }
                bar.update_property(&[gtk::accessible::Property::Label(&job.detail)]);
                entry.add_suffix(&bar);
            }
            if job.native_import
                && !job.running
                && let Some(progress) = &job.import_progress
            {
                let check = gtk::Button::builder()
                    .label(gettext("Check saved import"))
                    .valign(gtk::Align::Center)
                    .sensitive(idle && card.can_watch_native_import())
                    .build();
                let weak = Rc::downgrade(self);
                let selected = card.clone();
                let operation = progress.operation;
                check.connect_clicked(move |_| {
                    if let Some(ui) = weak.upgrade() {
                        ui.watch_saved_native_import(
                            &selected,
                            cirrove_service::WatchNativeImportRequest {
                                label: selected.label.clone(),
                                expected_account_id: selected.id.clone(),
                                operation,
                            },
                        );
                    }
                });
                entry.add_suffix(&check);
            }
            let stop = gtk::Button::builder()
                // The same button whether the work is running or over: one asks
                // it to stop, the other clears a record nobody needs any more.
                .label(if job.running {
                    gettext("Stop")
                } else {
                    gettext("Dismiss")
                })
                .valign(gtk::Align::Center)
                .sensitive(idle)
                .build();
            stop.add_css_class("flat");
            let weak = Rc::downgrade(self);
            let key = card.id.clone();
            let id = job.id.clone();
            let name = job.name.clone();
            let running = job.running;
            stop.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.stop_job(&key, &id, &name, running);
                }
            });
            entry.add_suffix(&stop);
            row.kept.add_row(&entry);
            rows.push(entry);
        }
        for pin in &card.kept_offline {
            let linked = !pin.collection.is_empty() && pin.collection != card.collection_id;
            let name = if linked {
                format!("{} · {} {}", pin.name, gettext("Drive"), pin.collection)
            } else {
                pin.name.clone()
            };
            let mut detail = if pin.recursive {
                fill(&gettext("{} · everything inside it"), &[&pin.detail])
            } else {
                pin.detail.clone()
            };
            if pin.collection.is_empty() {
                detail.push('\n');
                detail.push_str(&gettext("This Cirrove service version is incompatible. Update the desktop and service together, then retry."));
            }
            let entry = adw::ActionRow::builder()
                .title(&name)
                .subtitle(detail)
                .use_markup(false)
                .subtitle_lines(0)
                .build();
            if linked {
                entry.add_prefix(&gtk::Image::from_icon_name("emblem-symbolic-link-symbolic"));
            }
            let stop = gtk::Button::builder()
                .label(gettext("Stop keeping"))
                .valign(gtk::Align::Center)
                .sensitive(idle && card.controls_available && !pin.collection.is_empty())
                .build();
            stop.add_css_class("flat");
            let weak = Rc::downgrade(self);
            let key = card.id.clone();
            let pin = pin.clone();
            stop.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.stop_keeping(&key, &pin, &name);
                }
            });
            entry.add_suffix(&stop);
            row.kept.add_row(&entry);
            rows.push(entry);
        }
        // The summary of what is running belongs where it can be read without
        // opening anything: a progress bar inside a collapsed expander is a
        // progress bar nobody sees.
        row.kept.set_title(&gettext(
            if card
                .running
                .iter()
                .any(|job| job.native_import || job.native_replace)
            {
                n("Transfers and kept offline")
            } else {
                "Kept offline"
            },
        ));
        let summary = match card.running.iter().find(|job| job.running) {
            Some(job) if job.native_replace => job.detail.clone(),
            Some(job) if job.native_import => {
                fill(&gettext("Importing {} · {}"), &[&job.name, &job.detail])
            }
            Some(job) => fill(
                &gettext("Keeping {} offline · {}"),
                &[&job.name, &job.detail],
            ),
            None => match (&card.pin_budget, card.kept_offline.len()) {
                // The budget sentence is the useful one, because the question a
                // person opens this for is how much room is left.
                (Some(budget), _) => budget.clone(),
                (None, 0) => gettext("Nothing is kept offline yet."),
                (None, 1) => gettext("1 item kept offline."),
                (None, n) => fill(&gettext("{} items kept offline."), &[&n.to_string()]),
            },
        };
        row.kept.set_subtitle(&summary);
        row.keep_add
            .set_sensitive(idle && card.controls_available && card.mounted);
        row.keep_add.set_tooltip_text(Some(&if card.mounted {
            gettext("Keep a file or folder offline")
        } else {
            gettext("Mount this connection to choose a file")
        }));
    }
    fn card(&self, id: &str) -> Option<AccountCard> {
        self.overview
            .borrow()
            .as_ref()?
            .accounts
            .iter()
            .find(|a| a.id == id)
            .cloned()
    }
    pub fn current(&self) -> Option<Overview> {
        self.overview.borrow().clone()
    }
    /// Claim the one operation slot and redraw with it. False if another is
    /// running or the window is closing.
    fn begin_operation(self: &Rc<Self>, id: &str, text: &'static str) -> bool {
        if self.operation.borrow().is_some() || self.closed.get() {
            return false;
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        *self.operation_focus.borrow_mut() = self.window.upgrade().and_then(|window| {
            gtk::prelude::RootExt::focus(&window)
                .filter(|widget| widget.ancestor(adw::Dialog::static_type()).is_none())
                .map(|widget| widget.downgrade())
                .or_else(|| active_dialog_return_focus(&window))
        });
        *self.operation.borrow_mut() = Some(Operation {
            id: id.to_owned(),
            text,
        });
        let view = self.overview.borrow().clone();
        if let Some(view) = view {
            self.render(view);
        }
        true
    }
    fn end_operation(&self) {
        *self.operation.borrow_mut() = None;
    }
    pub fn toggle(self: &Rc<Self>, id: &str) {
        let Some(card) = self.card(id).filter(|a| a.controls_available) else {
            return;
        };
        if !self.begin_operation(id, n("Saving mount preference…")) {
            return;
        }
        let enabled = !card.enabled;
        match &self.backend {
            Backend::Demo => {
                let weak = Rc::downgrade(self);
                let id = id.to_owned();
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                        return;
                    };
                    ui.end_operation();
                    let mut view = ui.overview.borrow().clone();
                    if let Some(view) = view.as_mut() {
                        if let Some(card) = view.accounts.iter_mut().find(|a| a.id == id) {
                            card.enabled = enabled;
                            card.mounted = enabled;
                            card.state = if enabled {
                                ConnectionState::Connected
                            } else {
                                ConnectionState::Unmounted
                            };
                        }
                        ui.render(view.clone());
                    }
                });
            }
            Backend::Live { runtime, state, .. } => {
                let state = state.clone();
                let id = id.to_owned();
                let (send, receive) = tokio::sync::oneshot::channel();
                runtime.spawn_blocking(move || {
                    let _ = send.send(accounts::set_enabled_by_id(&state, &id, enabled));
                });
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let result = receive.await;
                    let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                        return;
                    };
                    ui.end_operation();
                    // Four causes with four remedies, where there used to be
                    // one sentence guessing at the least likely of them.
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(refusal)) => ui.notify(&gettext(match refusal {
                            accounts::PreferenceRefusal::Busy => n(
                                "Cirrove is busy with this drive. Wait a moment and try again.",
                            ),
                            accounts::PreferenceRefusal::NotConfigured => n(
                                "This connection is no longer configured. It may have been removed in another window.",
                            ),
                            accounts::PreferenceRefusal::Unreadable => n(
                                "Your saved connections could not be read, so the change was not made. Check the settings location, then try again.",
                            ),
                            accounts::PreferenceRefusal::Unwritable => n(
                                "The change could not be saved. Check that the settings location is writable and has space, then try again.",
                            ),
                        })),
                        // The worker died before answering: not a refusal, and
                        // saying it was would send someone looking in the wrong
                        // place.
                        Err(_) => ui.notify(&gettext(
                            "The task saving this change stopped unexpectedly. Retry or reopen Cirrove.",
                        )),
                    }
                    ui.refresh();
                });
            }
        }
    }
    /// Ask the provider for the other access level: write where the account is
    /// read-only, read-only where it can write.
    ///
    /// The same re-sign-in as `sign_in`, with a level asked for rather than the
    /// current one kept. Google's in-app data notice immediately precedes its
    /// browser consent; Microsoft still goes straight to its consent screen.
    pub fn change_access(self: &Rc<Self>, id: &str) {
        let Some(wanted) = self.card(id).and_then(|card| card.access_change()) else {
            return;
        };
        self.reauthenticate(id, Some(wanted));
    }
    /// A new grant for an account whose old one stopped working. The browser
    /// does the asking; the daemon releases the account meanwhile and takes it
    /// back after, which the row shows as it happens.
    pub fn sign_in(self: &Rc<Self>, id: &str) {
        self.reauthenticate(id, None);
    }
    /// The sign-in both of the above are: `access` of `None` keeps whatever the
    /// account has.
    fn reauthenticate(self: &Rc<Self>, id: &str, access: Option<cirrove_auth::AccessMode>) {
        let Some(card) = self.card(id) else {
            return;
        };
        if cirrove_plugin_protocol::is_valid_plugin_id(card.provider_id) {
            if let Some(wanted) = access {
                connect::change_plugin_access(self, id, wanted);
            } else if card.supports_reauthentication && card.controls_available {
                connect::present_plugin_reauth(self, card);
            }
            return;
        }
        if card.provider_id == "icloud" {
            connect::present_icloud_reauth(self, id, access);
            return;
        }
        if card.provider_id == "googledrive" {
            let Some(window) = self.window.upgrade() else {
                return;
            };
            let mode = access.unwrap_or(if card.writable {
                cirrove_auth::AccessMode::ReadWrite
            } else {
                cirrove_auth::AccessMode::ReadOnly
            });
            let grant = if mode == cirrove_auth::AccessMode::ReadWrite {
                gettext("read and write")
            } else {
                gettext("read-only")
            };
            let dialog = adw::AlertDialog::new(
                Some(&gettext("Continue to Google sign-in?")),
                Some(&fill(
                    &gettext(
                        "Google grants {} access to Drive files across your account. Cirrove mounts only the drive you chose. Your name, email, file names, metadata and opened content are stored locally; credentials stay in your desktop keyring. With write access, ordinary-file edits go directly to Google, not to a Cirrove server. Removing this connection retains recoverable local data until you discard it.",
                    ),
                    &[&grant],
                )),
            );
            dialog.add_response("cancel", &gettext("Cancel"));
            dialog.add_response("continue", &gettext("Continue to Google"));
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            guard_alert_dialog(&dialog, &window, Some(gettext("Cancel")));
            let weak = Rc::downgrade(self);
            let id = id.to_owned();
            dialog.choose(Some(&window), gtk::gio::Cancellable::NONE, move |answer| {
                if answer == "continue"
                    && let Some(ui) = weak.upgrade()
                {
                    ui.start_reauthentication(&id, access);
                }
            });
            return;
        }
        self.start_reauthentication(id, access);
    }
    fn start_reauthentication(self: &Rc<Self>, id: &str, access: Option<cirrove_auth::AccessMode>) {
        let Some(card) = self.card(id).filter(|card| card.supports_reauthentication) else {
            return;
        };
        let Backend::Live {
            runtime,
            state,
            socket,
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Signing in in your browser…")) {
            return;
        }
        let state = state.clone();
        let socket = socket.clone();
        let label = card.label.clone();
        let google = card.provider_id == "googledrive";
        let dropbox = card.provider_id == "dropbox";
        let nextcloud = card.provider_id == "nextcloud";
        let (send, receive) = tokio::sync::oneshot::channel();
        // block_on off the runtime's worker threads: the sign-in holds a
        // browser callback and the keyring open across awaits, and nothing
        // about that needs to be Send.
        runtime.spawn_blocking(move || {
            let result = tokio::runtime::Handle::current()
                .block_on(accounts::reauthenticate_with_socket(
                    state,
                    label,
                    access,
                    Some(&socket),
                ))
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(())) => ui.notify(&match access {
                    Some(cirrove_auth::AccessMode::ReadWrite) => {
                        gettext("Signed in. Changes in this drive are uploaded to the cloud.")
                    }
                    Some(cirrove_auth::AccessMode::ReadOnly) => {
                        if google {
                            gettext("Signed in. Cirrove will not change anything in this drive. To withdraw the earlier permission, remove Cirrove's access in your Google Account.")
                        } else if dropbox {
                            gettext("Signed in. This Dropbox drive is now read-only.")
                        } else if nextcloud {
                            gettext("Signed in. This Nextcloud drive is now read-only.")
                        } else {
                            gettext("Signed in. Cirrove will not change anything in this drive. To withdraw the earlier permission, remove Cirrove's access in your Microsoft account.")
                        }
                    }
                    None => gettext("Signed in again."),
                }),
                Ok(Err(error)) => ui.notify(&fill(&gettext("The sign-in did not finish: {}"), &[&error.to_string()])),
                Err(_) => ui.notify(&gettext("The sign-in did not finish.")),
            }
            ui.refresh();
        });
    }
    /// Release the selected recording, even if its path has since changed.
    fn stop_keeping(self: &Rc<Self>, id: &str, selected: &crate::model::KeptOffline, name: &str) {
        let Some(card) = self.card(id) else {
            return;
        };
        if !card.controls_available
            || selected.collection.is_empty()
            || !card
                .kept_offline
                .iter()
                .any(|pin| pin.collection == selected.collection && pin.item == selected.item)
        {
            return;
        }
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Releasing…")) {
            return;
        }
        let socket = socket.clone();
        let request = cirrove_service::RecordedPinRequest {
            label: card.label,
            account: card.id,
            collection: selected.collection.clone(),
            item: selected.item.clone(),
        };
        let shown = name.to_owned();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::unpin_recorded(&socket, &request)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match reply.refusal {
                    Some(refusal) => ui.notify(&fill(
                        &gettext("{} is still kept offline: {}"),
                        &[&shown, &refusal],
                    )),
                    None if reply.accepted => {
                        ui.notify(&fill(&gettext("{} is no longer kept offline."), &[&shown]));
                    }
                    None => ui.notify(&fill(&gettext("{} was not kept offline."), &[&shown])),
                },
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not release {}: {}"),
                    &[&shown, &error.to_string()],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            ui.refresh();
        });
    }
    /// Choose a file or folder in this account's mount and keep it offline.
    ///
    /// The chooser starts at the mount and the chosen path is made relative to
    /// it, because the daemon takes a mount-relative path. Anything outside the
    /// mount is refused here with a sentence rather than sent and refused with
    /// an error, since the user cannot tell from the dialog which is which.
    /// Pick a file to remove without the recycle bin, then ask again (ADR 0008).
    ///
    /// Files only. The daemon refuses a folder, and offering a folder chooser
    /// here would be an invitation to be told no.
    pub fn choose_file_to_destroy(self: &Rc<Self>, id: &str) {
        let Some(card) = self.card(id).filter(AccountCard::can_delete_permanently) else {
            return;
        };
        let Backend::Live { .. } = &self.backend else {
            return;
        };
        let chooser = gtk::FileDialog::builder()
            .title(gettext("Delete a file permanently"))
            .accept_label(gettext("Choose"))
            .initial_folder(&gtk::gio::File::for_path(&card.mount_path))
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        let window = self.window.upgrade();
        chooser.open(
            window.as_ref(),
            gtk::gio::Cancellable::NONE,
            move |result| {
                let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                    return;
                };
                // A cancelled dialog is not a failure and says nothing.
                let Ok(file) = result else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                ui.confirm_destruction(card, &path);
            },
        );
    }

    /// The second question. Choosing a file in a chooser is not consent to
    /// destroy it, and the daemon will not act until a client says it asked.
    #[doc(hidden)]
    pub fn confirm_destruction(self: &Rc<Self>, card: AccountCard, path: &std::path::Path) {
        if !self.delete_mount_is_current(&card) {
            return;
        }
        if path.is_dir() {
            self.notify(&gettext(
                "A folder cannot be deleted permanently: the cloud's delete is recursive and nothing can tell whether a file arrived in it a moment ago.",
            ));
            return;
        }
        let Some(relative) = selected_file_path(&card.mount_path, path) else {
            self.notify(&gettext("Choose a file inside this drive's folder."));
            return;
        };
        if card.provider_id != "onedrive" {
            self.ask_to_destroy(card, relative, None);
            return;
        }
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(&card.id, n("Checking file access…")) {
            return;
        }
        let socket = socket.clone();
        let request = cirrove_service::item_access::ItemAccessRequest {
            expected_item: None,
            expected_engine: None,
            selection: Some(cirrove_service::item_access::AccessMount {
                account: card.id.clone(),
                drive: card.collection_id.clone(),
                root: card.root_id.clone(),
                mount: card.mount_path.clone(),
            }),
            groups: false,
            label: card.label.clone(),
            path: relative.clone(),
        };
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::item_access::item_access(&socket, &request).await;
            let _ = send.send(result.ok());
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let reply = receive.await.ok().flatten();
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            // The inquiry may finish with only a toast. Restore controls now
            // even if the next service refresh is still several seconds away.
            if let Some(view) = ui.current() {
                ui.render(view);
            }
            if let Some(check) = &reply {
                if check.pending_content_update {
                    ui.notify(&gettext("OneDrive reports a pending content update. Wait for it to finish before deleting this file permanently."));
                    return;
                }
                if check.pending_local_changes {
                    ui.notify(&gettext(
                        "Resolve local changes to this file before deleting it permanently.",
                    ));
                    return;
                }
                if check.checked_out == Some(true) {
                    ui.notify(&gettext(
                        "Cirrove does not permanently delete checked-out OneDrive files. Nothing was deleted.",
                    ));
                    return;
                }
                if check.retention.delete_allowed == Some(false) {
                    ui.notify(&gettext(
                        "The OneDrive retention policy prevents deletion. Nothing was deleted.",
                    ));
                    return;
                }
                if check.retention_check_failed {
                    ui.notify(&gettext(
                        "Could not check the OneDrive retention policy. Nothing was deleted.",
                    ));
                    return;
                }
                if check.item_rights.is_some_and(|rights| !rights.delete) {
                    ui.notify(&gettext(
                        "SharePoint reports no delete right for this file. Nothing was deleted.",
                    ));
                    return;
                }
                if check.refusal.is_none()
                    && check.target.is_some()
                    && check.engine_instance.is_none()
                {
                    ui.notify(&gettext(
                        "Update the service before permanently deleting OneDrive files. Nothing was deleted.",
                    ));
                    return;
                }
            }
            let target = reply
                .filter(|check| check.can_ask_to_destroy())
                .and_then(|check| {
                    check
                        .target
                        .map(|file| (file, check.direct_role_expires_ms))
                });
            if let Some((target, expiry)) = target
                && target.scope.account == card.id
                && target.path == relative
            {
                ui.ask_to_destroy(card, relative, Some((target, expiry)));
            } else {
                ui.notify(&gettext("Could not verify a direct OneDrive write role and a writable file. Nothing was deleted."));
            }
        });
    }

    fn delete_mount_is_current(&self, selected: &AccountCard) -> bool {
        if self
            .card(&selected.id)
            .is_some_and(|now| now.same_delete_mount(selected))
        {
            return true;
        }
        self.notify(&gettext("Nothing was removed."));
        false
    }

    /// Also used by the native window test to exercise the confirmation callback.
    #[doc(hidden)]
    pub fn ask_to_destroy(
        self: &Rc<Self>,
        card: AccountCard,
        relative: String,
        target: Option<(cirrove_service::item_access::CheckedFile, Option<i64>)>,
    ) {
        if !self.delete_mount_is_current(&card) {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&literal_text(&fill(
                &gettext("Delete {} permanently?"),
                &[&relative],
            ))),
            Some(&gettext(
                "It does not go to the drive's recycle bin, and it cannot be recovered from this computer or from the cloud. Deleting it the ordinary way would be recoverable.",
            )),
        );
        dialog.set_heading_use_markup(true);
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("delete", &gettext("Delete permanently"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        guard_alert_dialog(&dialog, &window, Some(gettext("Cancel")));
        let weak = Rc::downgrade(self);
        dialog.choose(Some(&window), gtk::gio::Cancellable::NONE, move |answer| {
            if answer != "delete" {
                return;
            }
            if let Some(ui) = weak.upgrade() {
                if target.as_ref().is_some_and(|(_, expiry)| cirrove_service::item_access::role_expired(*expiry)) {
                    ui.notify(&gettext("The OneDrive role check is no longer valid. Select the files again. Nothing was deleted."));
                    return;
                }
                ui.destroy_path(&card, &relative, target.map(|(file, _)| file));
            }
        });
    }

    /// The half that needs no dialogue, so a test can reach it.
    pub fn destroy_path(
        self: &Rc<Self>,
        card: &AccountCard,
        relative: &str,
        target: Option<cirrove_service::item_access::CheckedFile>,
    ) {
        if !self.delete_mount_is_current(card) {
            return;
        }
        if (card.provider_id == "onedrive") != target.is_some()
            || target
                .as_ref()
                .is_some_and(|t| t.scope.account != card.id || t.path != relative)
        {
            return;
        }
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(&card.id, n("Deleting permanently…")) {
            return;
        }
        let socket = socket.clone();
        let label = card.label.clone();
        let paths = vec![relative.to_owned()];
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = match target {
                Some(file) => {
                    cirrove_service::item_access::delete_checked(&socket, &label, file).await
                }
                None => cirrove_service::delete_permanently(&socket, &label, paths).await,
            }
            .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        let shown = relative.to_owned();
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match (&reply.refusal, reply.deletions.first()) {
                    (Some(refusal), _) => ui.notify(refusal),
                    (None, Some(one)) => match &one.refusal {
                        Some(why) => ui.notify(why),
                        None => ui.notify(&fill(
                            &gettext("{} is gone. It was not put in the recycle bin."),
                            &[&shown],
                        )),
                    },
                    (None, None) => ui.notify(&gettext("Nothing was removed.")),
                },
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not delete permanently: {}"),
                    &[&error.to_string()],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            ui.refresh();
        });
    }
    pub fn keep_offline(self: &Rc<Self>, id: &str, folder: bool) {
        let Some(card) = self.card(id).filter(|c| c.mounted) else {
            return;
        };
        let Backend::Live { .. } = &self.backend else {
            return;
        };
        let chooser = gtk::FileDialog::builder()
            .title(if folder {
                gettext("Keep a folder offline")
            } else {
                gettext("Keep a file offline")
            })
            .accept_label(gettext("Keep offline"))
            .initial_folder(&gtk::gio::File::for_path(&card.mount_path))
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        let key = id.to_owned();
        let window = self.window.upgrade();
        // Two calls, not one dialog: GTK's file chooser picks a file or a
        // folder, never either. A single "file or folder" button over `open`
        // would offer folders in its title and refuse to return one.
        let chosen = move |result: Result<gtk::gio::File, glib::Error>| {
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            // A cancelled dialog is not a failure and says nothing.
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                return;
            };
            if !ui
                .card(&key)
                .is_some_and(|now| now.mounted && now.same_mount(&card))
            {
                ui.notify(&gettext("Choose a file inside this drive's folder."));
                return;
            }
            ui.keep_path(&key, &path);
        };
        if folder {
            chooser.select_folder(window.as_ref(), gtk::gio::Cancellable::NONE, chosen);
        } else {
            chooser.open(window.as_ref(), gtk::gio::Cancellable::NONE, chosen);
        }
    }
    /// The half of `keep_offline` that does not need a dialog, so a test can
    /// reach it: turn a filesystem path into a mount-relative one and pin it.
    pub fn keep_path(self: &Rc<Self>, id: &str, path: &std::path::Path) {
        let Some(card) = self.card(id).filter(|c| c.mounted && c.controls_available) else {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        let Some(relative) = selected_file_path(&card.mount_path, path) else {
            self.notify(&gettext("Choose a file inside this drive's folder."));
            return;
        };
        if relative.is_empty() {
            self.notify(&gettext(
                "Keeping the whole drive offline is not offered; choose a folder inside it.",
            ));
            return;
        }
        let recursive = path.is_dir();
        if !self.begin_operation(id, n("Keeping offline…")) {
            return;
        }
        let key = id.to_owned();
        let socket = socket.clone();
        let request = cirrove_service::SelectedPinRequest {
            label: card.label,
            account: card.id,
            provider: card.provider_id.into(),
            drive: card.collection_id,
            root: card.root_id,
            mount: card.mount_path,
            path: relative.clone(),
            recursive,
        };
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::pin_selected(&socket, &request)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match reply.refusal {
                    Some(refusal) if refusal.starts_with("unknown control request") => ui.notify(&gettext("This Cirrove service version is incompatible. Update the desktop and service together, then retry.")),
                    Some(refusal) => ui.notify(&refusal),
                    None if !reply.accepted => ui.notify(&fill(&gettext("{} was not kept offline."), &[&relative])),
                    // An incomplete walk is not an error: the pin is recorded
                    // and honoured for what is indexed, and fills in as the
                    // index does. Saying so beats silence when the number of
                    // files looks too small.
                    None if recursive && !reply.complete => ui.notify(&fill(
                        &gettext("Keeping {} offline. {} file(s) so far; the rest follow as Cirrove finishes listing the folder."),
                        &[&relative, &reply.files.to_string()],
                    )),
                    None => ui.notify(&fill(
                        &gettext("Keeping {} offline, {}."),
                        &[&relative, &cirrove_service::human_bytes(reply.reserved)],
                    )),
                },
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not keep {} offline: {}"),
                    &[&relative, &error],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            // Open the section the fetch will report into. Expanding a section
            // on a timer would fight whoever collapsed it; this is the one
            // moment it is the person's own doing.
            if let Some(row) = ui.rows.borrow().get(&key) {
                row.kept.set_expanded(true);
            }
            ui.refresh();
        });
    }
    /// Stop work that is running, or clear the record of work that ended.
    ///
    /// Stopping a fetch releases the pin it was filling: someone who stopped it
    /// did not ask to keep part of a folder, and a pin reserving the whole of
    /// one while holding part misreports both. The daemon does that; this says
    /// so, because a button whose effect is larger than its label is a trap.
    pub fn stop_job(self: &Rc<Self>, id: &str, job: &str, name: &str, running: bool) {
        let Some(card) = self.card(id) else {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Stopping…")) {
            return;
        }
        let socket = socket.clone();
        let request = cirrove_service::StopJobRequest {
            label: card.label.clone(),
            id: job.to_owned(),
        };
        let native_replace = card
            .running
            .iter()
            .any(|entry| entry.id == job && entry.native_replace);
        let native_import = card
            .running
            .iter()
            .any(|entry| entry.id == job && entry.native_import);
        let shown = name.to_owned();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::stop_job(&socket, &request)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match (&reply.refusal, reply.stopped, running) {
                    (Some(refusal), _, _) => ui.notify(refusal),
                    (None, true, true) if native_replace => ui.notify(&gettext("Stopped watching the replacement; its saved operation remains retained.")),
                    (None, true, true) if native_import => ui.notify(&gettext("Stopped watching the import. An already queued document may still finish uploading.")),
                    (None, true, true) => ui.notify(&fill(
                        &gettext("Stopping. {} will not be kept offline."),
                        &[&shown],
                    )),
                    // Not finding it is the outcome the person wanted: it is not
                    // running. Saying "nothing by that name" would read as a
                    // failure of the button rather than as work that finished.
                    (None, _, _) => ui.refresh(),
                },
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not stop {}: {}"),
                    &[&shown, &error.to_string()],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            ui.refresh();
        });
    }
    /// Abandon the changes the cloud refused. The daemon does the unwinding
    /// and says how many it could; the row disappears with the last one.
    pub fn discard(self: &Rc<Self>, id: &str) {
        let Some(card) = self
            .card(id)
            .filter(|c| c.can_resolve_changes() && c.stuck > 0)
        else {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Discarding refused changes…")) {
            return;
        }
        let socket = socket.clone();
        let request = card.selected_mount();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::discard_stuck_selected(&socket, &request)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match reply.refusal {
                    Some(refusal) => {
                        ui.notify(&fill(&gettext("Nothing discarded: {}"), &[&refusal]))
                    }
                    None if reply.remaining == 0 => {
                        ui.notify(&fill(
                            &gettext("Discarded {} change(s)."),
                            &[&reply.discarded.to_string()],
                        ));
                    }
                    None => ui.notify(&fill(
                        &gettext("Discarded {} change(s); {} could not be unwound and remain."),
                        &[&reply.discarded.to_string(), &reply.remaining.to_string()],
                    )),
                },
                Ok(Err(error)) => ui.notify(&fill(&gettext("Could not discard: {}"), &[&error])),
                Err(_) => ui.notify(&gettext("Could not discard the refused changes.")),
            }
            ui.refresh();
        });
    }
    /// Check folder access before offering an account-wide recovery.
    pub fn keep_both_saves(self: &Rc<Self>, id: &str) {
        let Some(card) = self
            .card(id)
            .filter(|c| c.can_keep_both_changes() && c.failed_uploads > 0)
        else {
            return;
        };
        let progress = match card.check_copy_folders {
            None => return self.queue_both(&card, None),
            Some(CopyFolderCheck::Destination) => n("Checking destination folders…"),
            Some(CopyFolderCheck::SharePointPermissions) => n("Checking folder permissions…"),
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, progress) {
            return;
        }
        let socket = socket.clone();
        let request = card.selected_mount();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let _ = send.send(cirrove_service::check_keep_both_selected(&socket, &request).await);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            if let Some(view) = ui.current() {
                ui.render(view);
            }
            match result {
                Ok(Ok(report))
                    if ui.copy_selection_matches(&card)
                        && report.considered == card.failed_uploads.min(1000) =>
                {
                    ui.present_copy_check(card, report)
                }
                _ => ui.notify(&gettext(
                    "Could not verify the destination folders. Check the connection and service version.",
                )),
            }
            ui.refresh();
        });
    }

    fn copy_selection_matches(&self, selected: &AccountCard) -> bool {
        self.card(&selected.id).is_some_and(|c| {
            c.same_mount(selected)
                && c.can_keep_both_changes()
                && c.failed_uploads == selected.failed_uploads
                && c.check_copy_folders == selected.check_copy_folders
        })
    }

    fn present_copy_check(
        self: &Rc<Self>,
        card: AccountCard,
        report: cirrove_service::KeepBothCheck,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut lines = vec![fill(
            &gettext("Passed preliminary checks: {} of {}"),
            &[&report.passed.to_string(), &report.considered.to_string()],
        )];
        for (count, message) in [
            (
                report.owner_fallback,
                n("Included as owner without reported Add rights: {}"),
            ),
            (report.add_denied, n("New files disallowed: {}")),
            (report.add_unknown, n("Permission to add files unknown: {}")),
            (
                report.location_mismatch,
                n("Name or folder differs from the index: {}"),
            ),
            (
                report.other_checks().expect("validated recovery counts"),
                n("Other or incomplete checks: {}"),
            ),
        ] {
            if count > 0 {
                lines.push(fill(&gettext(message), &[&count.to_string()]));
            }
        }
        if report.location_mismatch > 0 {
            lines.push(gettext(
                "Wait for the file list to update, then check again.",
            ));
        }
        lines.push(gettext("Export edits first with “Save a local copy…”."));
        if report.passed > 0 {
            lines.push(gettext(
                "Cirrove rechecks up to 1,000 refused saves before queuing copies.",
            ));
        }
        let heading = if card.check_copy_folders == Some(CopyFolderCheck::Destination) {
            gettext("Check destination folders")
        } else {
            gettext("Check folder permissions")
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&lines.join("\n")));
        if report.passed == 0 {
            dialog.add_response("close", &gettext("Close"));
            dialog.set_close_response("close");
            guard_alert_dialog(&dialog, &window, Some(gettext("Close")));
        } else {
            dialog.add_response("cancel", &gettext("Cancel"));
            dialog.add_css_class("cirrove-copy-check");
            dialog.add_response("queue", &gettext("Recheck and queue"));
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            guard_alert_dialog(&dialog, &window, Some(gettext("Cancel")));
            let weak = Rc::downgrade(self);
            dialog.connect_response(Some("queue"), move |_, _| {
                if let Some(ui) = weak.upgrade() {
                    ui.queue_both(&card, report.revision);
                }
            });
        }
        dialog.present(Some(&window));
    }

    fn queue_both(self: &Rc<Self>, card: &AccountCard, revision: Option<[u8; 32]>) {
        if card.check_copy_folders.is_some() != revision.is_some()
            || !self.copy_selection_matches(card)
        {
            self.notify(&gettext(
                "Could not verify the destination folders. Check the connection and service version.",
            ));
            return;
        }
        let id = &card.id;
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Keeping both copies…")) {
            return;
        }
        let socket = socket.clone();
        let request = card.selected_mount();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = match revision {
                Some(checked) => {
                    cirrove_service::confirm_keep_both(&socket, request, checked).await
                }
                None => cirrove_service::keep_both_selected(&socket, &request).await,
            }
            .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => {
                    let missed = reply.considered.saturating_sub(reply.kept);
                    match (&reply.refusal, reply.kept, missed) {
                        (Some(refusal), _, _) => ui.notify(refusal),
                        (None, kept, 0) => ui.notify(&fill(
                            &gettext("Copies queued for upload: {}. Check progress to confirm completion."),
                            &[&kept.to_string()],
                        )),
                        (None, kept, missed) if reply.add_denied > 0 || reply.add_unknown > 0 => {
                            let body = fill(
                                &gettext("Queued for upload: {}\nStill local: {}\nNew files disallowed: {}\nPermission to add files unknown: {}\n\nExport your edits with “Save a local copy…” before retrying."),
                                &[
                                    &kept.to_string(),
                                    &missed.to_string(),
                                    &reply.add_denied.to_string(),
                                    &reply.add_unknown.to_string(),
                                ],
                            );
                            if let Some(window) = ui.window.upgrade() {
                                // Restore the initiating control before the modal takes
                                // focus so GTK can return to it after dismissal.
                                if let Some(view) = ui.current() {
                                    ui.render(view);
                                }
                                let dialog = adw::AlertDialog::new(
                                    Some(&gettext("Check folder permissions")),
                                    Some(&body),
                                );
                                dialog.add_response("close", &gettext("Close"));
                                dialog.set_close_response("close");
                                guard_alert_dialog(&dialog, &window, Some(gettext("Close")));
                                dialog.present(Some(&window));
                            }
                        }
                        // The exceptions are named rather than swallowed: the
                        // person is being told their work is safe.
                        (None, kept, missed) => ui.notify(&fill(
                            &gettext("Copies queued for upload: {}. {} saves remain local. Check the original folder and your access."),
                            &[&kept.to_string(), &missed.to_string()],
                        )),
                    }
                }
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not keep both copies: {}"),
                    &[&error.to_string()],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            ui.refresh();
        });
    }
    pub fn retry_refused(self: &Rc<Self>, id: &str) {
        let Some(card) = self
            .card(id)
            .filter(|c| c.can_resolve_changes() && c.retryable > 0)
        else {
            return;
        };
        let Backend::Live {
            runtime, socket, ..
        } = &self.backend
        else {
            return;
        };
        if !self.begin_operation(id, n("Trying the refused changes again…")) {
            return;
        }
        let socket = socket.clone();
        let request = card.selected_mount();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            let result = cirrove_service::retry_stuck_selected(&socket, &request)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(reply)) => match (&reply.refusal, reply.queued, reply.conflicts) {
                    (Some(refusal), _, _) => ui.notify(refusal),
                    (None, queued, 0) => ui.notify(&fill(
                        &gettext("Retrying {} changes."),
                        &[&queued.to_string()],
                    )),
                    // One line, no `\` continuation: xgettext reads these as C,
                    // where a spliced line keeps the indentation that follows it,
                    // and the message id would carry eighteen spaces no
                    // translation could ever match.
                    (None, queued, conflicts) => ui.notify(&fill(
                        &gettext("Retrying {} changes. {} conflicts remain on hold. Discard only cancels removal requests."),
                        &[&queued.to_string(), &conflicts.to_string()],
                    )),
                },
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not try again: {}"),
                    &[&error.to_string()],
                )),
                Err(_) => ui.notify(&gettext("The service did not answer.")),
            }
            ui.refresh();
        });
    }
    /// Ask before removing, and ask differently when the account still holds
    /// changes the cloud has not received: those are the user's, and removing
    /// the connection is the one way to lose them.
    pub fn remove(self: &Rc<Self>, id: &str) {
        let Some(_) = self.card(id).filter(|c| !c.enabled && !c.mounted) else {
            return;
        };
        let Backend::Live { runtime, state, .. } = &self.backend else {
            return;
        };
        if self.operation.borrow().is_some() || self.closed.get() {
            return;
        }
        let state = state.clone();
        let selected = id.to_owned();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn_blocking(move || {
            let result = accounts::unsent_changes_by_id(&state, &selected)
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        let id = id.to_owned();
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            match result {
                Ok(Ok(unsent)) => ui.confirm_removal(&id, unsent),
                Ok(Err(error)) => ui.notify(&fill(
                    &gettext("Could not check this connection: {}"),
                    &[&error],
                )),
                Err(_) => ui.notify(&gettext("Could not check this connection.")),
            }
        });
    }
    fn confirm_removal(self: &Rc<Self>, id: &str, unsent: usize) {
        let Some(card) = self.card(id) else {
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::new(
            Some(&literal_text(&fill(&gettext("Remove {}?"), &[&card.title]))),
            None,
        );
        dialog.set_heading_use_markup(true);
        let cancel = gettext("Cancel");
        dialog.add_response("cancel", &cancel);
        if unsent > 0 {
            dialog.set_body(&fill(
                &gettext("{} change(s) made in this drive have not reached the cloud. Removing the connection discards them. To keep them, mount the drive again and let them upload first. Nothing already in the cloud is touched."),
                &[&unsent.to_string()],
            ));
            dialog.add_response("remove", &gettext("Remove and discard"));
        } else {
            dialog.set_body(&gettext(
                "Its sign-in and local index are set aside rather than deleted, and nothing in the cloud is touched.",
            ));
            dialog.add_response("remove", &gettext("Remove"));
        }
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        guard_alert_dialog(&dialog, &window, Some(cancel));
        let weak = Rc::downgrade(self);
        let id = id.to_owned();
        let discard = unsent > 0;
        dialog.connect_response(None, move |_, response| {
            if response == "remove"
                && let Some(ui) = weak.upgrade()
            {
                ui.forget(&id, discard);
            }
        });
        dialog.present(Some(&window));
    }
    fn forget(self: &Rc<Self>, id: &str, discard_unsent: bool) {
        let Some(card) = self.card(id) else {
            return;
        };
        let Backend::Live { runtime, state, .. } = &self.backend else {
            return;
        };
        if !self.begin_operation(id, n("Removing…")) {
            return;
        }
        let state = state.clone();
        let selected = id.to_owned();
        let title = card.title.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        runtime.spawn_blocking(move || {
            let result = accounts::forget_by_id(&state, &selected, discard_unsent)
                .map_err(|error| format!("{error:#}"));
            let _ = send.send(result);
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = receive.await;
            let Some(ui) = weak.upgrade().filter(|ui| !ui.closed.get()) else {
                return;
            };
            ui.end_operation();
            match result {
                Ok(Ok(_)) => ui.notify(&fill(
                    &gettext("Removed {}. Local data was set aside."),
                    &[&title],
                )),
                Ok(Err(error)) => ui.notify(&fill(&gettext("Could not remove: {}"), &[&error])),
                Err(_) => ui.notify(&gettext("Could not remove the connection.")),
            }
            ui.refresh();
        });
    }
    fn open(self: &Rc<Self>, id: &str) {
        if !matches!(self.backend, Backend::Live { .. }) {
            return;
        }
        let Some(card) = self.card(id).filter(|a| a.mounted) else {
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let file = gio::File::for_path(card.mount_path);
        let launcher = gtk::FileLauncher::new(Some(&file));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Err(error) = launcher.launch_future(Some(&window)).await else {
                return;
            };
            let Some(ui) = weak.upgrade() else { return };
            // A person dismissing the application chooser is not a failure and
            // must not be reported as one; it was, until now. The other two
            // cases have different remedies, and "check the connection" was
            // the wrong advice for both -- the mount is local.
            if error.matches(gtk::gio::IOErrorEnum::Cancelled) {
                return;
            }
            ui.notify(&gettext(if error.matches(gtk::gio::IOErrorEnum::NotFound) {
                n("This drive's folder is not there. It may have been unmounted; refresh and try again.")
            } else {
                n("No application is set up to open a folder on this desktop. Install a file manager, or open the folder path yourself.")
            }));
        });
    }
    fn notify(&self, message: &str) {
        let attributes = gtk::pango::AttrList::new();
        attributes.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        let title = gtk::Label::builder()
            .label(message)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(28)
            .xalign(0.0)
            .margin_start(10)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .attributes(&attributes)
            .build();
        title.add_css_class("heading");
        title.update_property(&[gtk::accessible::Property::Label(message)]);
        title.connect_map(|label| {
            let remaining = Cell::new(5u8);
            label.add_tick_callback(move |lbl, _| {
                if !lbl.is_mapped() {
                    return glib::ControlFlow::Break;
                }
                let (_, text_h) = lbl.layout().pixel_size();
                if lbl.width() > 0 && text_h > lbl.height() && lbl.height_request() < text_h {
                    lbl.set_height_request(text_h);
                    lbl.queue_resize();
                }
                let left = remaining.get().saturating_sub(1);
                remaining.set(left);
                if left == 0 && lbl.width() > 0 {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        });
        let toast = adw::Toast::builder().custom_title(&title).build();
        self.toast.add_toast(toast);
        gtk::prelude::AccessibleExt::announce(
            self.toast.upcast_ref::<gtk::Widget>(),
            message,
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }
}
