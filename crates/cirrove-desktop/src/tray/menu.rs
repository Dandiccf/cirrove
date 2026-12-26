//! The tray's menu, as `com.canonical.dbusmenu` over D-Bus.
//!
//! StatusNotifierItem carries no menu of its own: it names an object path and a
//! shell reads the menu from there over a second interface. So a tray without
//! this has exactly one gesture, and everything milestone 5 asks a tray to offer
//! -- "tray status and actions using the daemon as the source of truth" -- has
//! nowhere to live.
//!
//! What may go in it is constrained, and the constraint is in the milestones
//! rather than in taste: *"Tray and file-manager extensions are optional
//! surfaces: no control or state may be reachable only through a tray or only
//! through one file manager."* A tray host is absent on stock GNOME and on any
//! bare window manager, so anything that lived only here would be gone for those
//! users. Every entry is therefore a shortcut to something the window also does,
//! and the menu holds no state of its own -- it is rendered from `TrayState`,
//! which holds only what the daemon said.
//!
//! Mounting and unmounting live here too, and the reason they took so long is
//! worth recording because it was wrong. The claim was that a second process
//! changing the account settings would race the window over one file, and that
//! they needed a daemon verb first. `accounts::update_enabled` takes both the
//! configuration lock and the per-account operation lock, and the window and the
//! CLI already go through it -- so there was never a race, and a third caller is
//! serialised by the same two locks. Nothing was blocking this but the belief
//! that something was.
//!
//! Acknowledgement comes free: the tray is already subscribed, so the daemon's
//! mount event redraws the row. Nothing here waits or guesses.

use super::TrayState;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use zbus::{OwnedVariant, Str, Structure, Variant};

/// One entry as dbusmenu sends it: id, properties, children. Named because the
/// tuple is the wire shape and it appears in a signature and two conversions.
pub type Layout = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

/// Object path the item points a shell at.
pub const MENU_PATH: &str = "/MenuBar";

/// The root is 0 by specification. Discard IDs stay bound across layouts.
const ROOT: i32 = 0;
const SETTINGS: i32 = 1;
const QUIT: i32 = 2;
const SEPARATOR: i32 = 3;
/// Account rows start here so that adding a fixed entry above never renumbers
/// them mid-session, which would make a click land on the wrong row.
const FIRST_ACCOUNT: i32 = 100;
/// Ids per account row, so that adding an entry inside one never renumbers the
/// next account. `base` is the submenu, `base + OPEN` and `base + TOGGLE` its
/// entries.
const PER_ACCOUNT: i32 = 10;
const OPEN: i32 = 1;
const TOGGLE: i32 = 2;
const DISCARD: i32 = 3;
// Reserve this offset in every block for a unique selection, regardless
// of the current position of its parent submenu.
fn discard_id(slot: i32) -> Option<i32> {
    slot.checked_mul(PER_ACCOUNT)?
        .checked_add(FIRST_ACCOUNT + DISCARD)
}
/// The "Recent activity" submenu under an account, and its first line; the
/// lines take the rest of the account's ten ids.
const RECENT: i32 = 4;
const RECENT_FIRST: i32 = 5;

pub struct DbusMenu {
    state: Arc<Mutex<TrayState>>,
    /// Where the account settings live. The menu changes a mount preference the
    /// same way the window and the CLI do -- `accounts::set_enabled_by_id`,
    /// which holds the configuration and per-account operation locks -- rather
    /// than through a control verb that does not exist.
    state_dir: std::path::PathBuf,
    /// The daemon's control socket, for the actions that go through it rather
    /// than through the settings file.
    socket: std::path::PathBuf,
    /// Woken when something the tray itself did needs the icon and tooltip
    /// redrawn. The menu cannot publish a property change on its own -- the
    /// connection it would use is the one serving it -- so it asks, and `run`
    /// does it.
    redraw: Arc<tokio::sync::Notify>,
    /// Bumped whenever the layout changes. A shell caches a layout and refetches
    /// only when this moves, so a menu that never bumps it is a menu that shows
    /// yesterday's accounts.
    ///
    /// Shared rather than owned, because the thing that knows the layout changed
    /// is the subscription loop and it reaches the menu only through this.
    revision: Arc<AtomicU32>,
}

impl DbusMenu {
    pub fn new(
        state: Arc<Mutex<TrayState>>,
        revision: Arc<AtomicU32>,
        state_dir: std::path::PathBuf,
        socket: std::path::PathBuf,
        redraw: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self {
            state,
            revision,
            state_dir,
            socket,
            redraw,
        }
    }

    /// A poisoned lock must not take the menu down; the state behind it is a
    /// render cache the daemon refills on its next event.
    fn read(&self) -> TrayState {
        match self.state.lock() {
            Ok(state) => state.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// What each row does when it is clicked, derived from the same state that
    /// drew it rather than remembered separately -- a menu that stored its own
    /// actions could act on an account the daemon has since dropped.
    fn action(&self, id: i32) -> Action {
        match id {
            SETTINGS => Action::OpenSettings,
            QUIT => Action::Quit,
            _ => {
                if id < FIRST_ACCOUNT {
                    return Action::Nothing;
                }
                let offset = id - FIRST_ACCOUNT;
                let index = usize::try_from(offset / PER_ACCOUNT).unwrap_or(usize::MAX);
                let state = self.read();
                match offset % PER_ACCOUNT {
                    OPEN => match state.mount_of(index) {
                        Some(path) => Action::OpenFolder(path),
                        None => Action::Nothing,
                    },
                    DISCARD => state
                        .accounts
                        .values()
                        .find_map(|row| {
                            let (slot, request) = row.discard.as_ref()?;
                            (discard_id(*slot) == Some(id)).then(|| Action::DiscardStuck {
                                request: request.clone(),
                                count: row.stuck,
                            })
                        })
                        .unwrap_or(Action::Nothing),
                    TOGGLE => match (state.id_of(index), state.mounted_at(index)) {
                        (Some(account), Some(mounted)) => Action::SetMounted {
                            account,
                            mounted: !mounted,
                        },
                        _ => Action::Nothing,
                    },
                    _ => Action::Nothing,
                }
            }
        }
    }
}

enum Action {
    OpenFolder(std::path::PathBuf),
    /// Abandon the changes the daemon gave up on for one account.
    ///
    /// It is a shortcut to `cirrove discard-stuck`, which is what makes it
    /// allowed here: milestone 5 forbids a control reachable ONLY through a
    /// tray. Leaving a user informed and helpless -- an icon saying something
    /// is wrong and no way to act on it anywhere they can see -- is the worse
    /// failure, and this is no more consequential than the unmount beside it.
    DiscardStuck {
        request: cirrove_service::SelectedMountRequest,
        count: u64,
    },
    /// Change the account's desired mount state. The daemon observes the
    /// settings and answers on the event stream, which is what redraws the row;
    /// nothing here waits for it.
    SetMounted {
        account: String,
        mounted: bool,
    },
    OpenSettings,
    Quit,
    Nothing,
}

fn text(value: &str) -> OwnedVariant {
    OwnedVariant::from(Str::from(value.to_owned()))
}

fn flag(value: bool) -> OwnedVariant {
    OwnedVariant::from(value)
}

/// One menu entry as `(ia{sv}av)`, the recursive type dbusmenu uses for layout.
fn entry(
    id: i32,
    properties: HashMap<String, OwnedVariant>,
    children: Vec<Variant<'static>>,
) -> Variant<'static> {
    Variant::from(Structure::from((id, properties, children)))
}

fn leaf(id: i32, properties: HashMap<String, OwnedVariant>) -> Variant<'static> {
    entry(id, properties, Vec::new())
}

fn labelled(id: i32, label: &str, enabled: bool) -> Variant<'static> {
    let mut properties = HashMap::new();
    properties.insert("label".to_string(), text(label));
    properties.insert("enabled".to_string(), flag(enabled));
    leaf(id, properties)
}

fn separator(id: i32) -> Variant<'static> {
    let mut properties = HashMap::new();
    properties.insert("type".to_string(), text("separator"));
    leaf(id, properties)
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    /// The whole menu. `parent_id` and `depth` are honoured loosely on purpose:
    /// this layout is two levels deep, so a shell asking for a subtree of a leaf
    /// gets an empty one and a shell asking for everything gets everything.
    fn get_layout(
        &self,
        parent_id: i32,
        _depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, Layout) {
        let revision = self.revision.load(Ordering::Relaxed);
        if parent_id != ROOT {
            return (revision, (parent_id, HashMap::new(), Vec::new()));
        }

        let state = self.read().for_display(&self.state_dir);
        let mut children: Vec<Variant<'static>> = Vec::new();

        if state.is_disconnected() {
            // Shown and not hidden, and not clickable: a menu that silently drops
            // its rows when the daemon goes away looks like a broken tray rather
            // than a reachable service that is down.
            children.push(labelled(FIRST_ACCOUNT, "Service is not reachable", false));
        } else if state.account_count() == 0 {
            children.push(labelled(FIRST_ACCOUNT, "No accounts configured", false));
        } else {
            for (index, (label, summary, mounted)) in state.rows().into_iter().enumerate() {
                let base = FIRST_ACCOUNT + i32::try_from(index).unwrap_or(0) * PER_ACCOUNT;
                let mut properties = HashMap::new();
                properties.insert("label".to_string(), text(&format!("{label} — {summary}")));
                properties.insert("children-display".to_string(), text("submenu"));
                let mut entries = vec![
                    // Only a mounted account has a folder to open. The entry
                    // stays visible when it is not, because its absence would
                    // read as the account having fewer capabilities rather than
                    // as it being unmounted right now.
                    labelled(base + OPEN, "Open folder", mounted),
                    labelled(
                        base + TOGGLE,
                        if mounted { "Unmount" } else { "Mount" },
                        true,
                    ),
                ];
                // Shown only when there is something to discard, unlike the two
                // above. Those describe what an account can always do; this one
                // describes a situation, and an entry offering to clear nothing
                // would teach a user to ignore it for the time it means
                // something.
                let stuck = state.stuck_at(index);
                if let Some(id) = state
                    .accounts
                    .values()
                    .nth(index)
                    .and_then(|row| row.discard.as_ref())
                    .and_then(|(slot, _)| discard_id(*slot))
                {
                    entries.push(labelled(
                        id,
                        &if stuck == 1 {
                            "Discard 1 change the cloud refused".to_string()
                        } else {
                            format!("Discard {stuck} changes the cloud refused")
                        },
                        true,
                    ));
                }
                // The short form of what changed lately: a few lines, none of
                // them clickable, under their own entry so the account's
                // actions stay where a hand expects them. Absent when there is
                // nothing, for the same reason as the discard entry.
                let recent = state.recent_at(index);
                if !recent.is_empty() {
                    let mut properties = HashMap::new();
                    properties.insert("label".to_string(), text("Recent activity"));
                    properties.insert("children-display".to_string(), text("submenu"));
                    let lines = recent
                        .iter()
                        .take(usize::try_from(PER_ACCOUNT - RECENT_FIRST).unwrap_or(0))
                        .enumerate()
                        .map(|(i, line)| {
                            labelled(
                                base + RECENT_FIRST + i32::try_from(i).unwrap_or(0),
                                line,
                                false,
                            )
                        })
                        .collect();
                    entries.push(entry(base + RECENT, properties, lines));
                }
                children.push(entry(base, properties, entries));
            }
        }

        children.push(separator(SEPARATOR));

        children.push(labelled(SETTINGS, "Cirrove settings…", true));
        children.push(labelled(QUIT, "Quit tray", true));

        let mut root = HashMap::new();
        root.insert("children-display".to_string(), text("submenu"));
        let children: Vec<OwnedVariant> = children
            .into_iter()
            .filter_map(|child| OwnedVariant::try_from(child).ok())
            .collect();
        (revision, (ROOT, root, children))
    }

    /// Properties for a set of ids. Rendered from the same layout rather than a
    /// second description of it, so the two cannot disagree.
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedVariant>)> {
        let (_, (_, _, children)) = self.get_layout(ROOT, -1, Vec::new());
        children
            .into_iter()
            .filter_map(|child| {
                let structure = Structure::try_from(child).ok()?;
                let fields = structure.fields();
                let id = i32::try_from(fields.first()?.try_clone().ok()?).ok()?;
                if !ids.is_empty() && !ids.contains(&id) {
                    return None;
                }
                let properties =
                    HashMap::<String, OwnedVariant>::try_from(fields.get(1)?.try_clone().ok()?)
                        .ok()?;
                Some((id, properties))
            })
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> OwnedVariant {
        self.get_group_properties(vec![id], Vec::new())
            .into_iter()
            .next()
            .and_then(|(_, mut properties)| properties.remove(&name))
            .unwrap_or_else(|| text(""))
    }

    /// A click. Anything other than `clicked` is ignored rather than guessed at.
    fn event(&self, id: i32, event_id: String, _data: Variant<'_>, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        match self.action(id) {
            Action::OpenFolder(path) => super::open_path(&path),
            Action::OpenSettings => super::open_settings(),
            // The tray is the only thing this process does, so quitting it is
            // exiting. The daemon and the mount are untouched, which is the
            // distinction a user has to be able to rely on.
            Action::Quit => std::process::exit(0),
            Action::SetMounted { account, mounted } => {
                // Blocking filesystem work under two locks; it must not run on
                // the bus task, which a shell is waiting on for this reply.
                let state_dir = self.state_dir.clone();
                let state = self.state.clone();
                let redraw = self.redraw.clone();
                let wanted = if mounted { "mount" } else { "unmount" };
                tokio::task::spawn_blocking(move || {
                    let Err(error) =
                        cirrove_service::accounts::set_enabled_by_id(&state_dir, &account, mounted)
                    else {
                        // Nothing to report: the daemon's mount event is what
                        // says it worked, and it redraws the row on its own.
                        return;
                    };
                    // The message is about what to do rather than what went
                    // wrong -- the usual cause is another account operation
                    // holding the lock, and retrying is the remedy.
                    eprintln!("cirrove-tray: could not {wanted}: {error:#}");
                    if let Ok(mut state) = state.lock() {
                        state.set_notice(format!(
                            "Could not {wanted}. Another account operation may be running; try again."
                        ));
                    }
                    redraw.notify_waiters();
                });
            }
            Action::DiscardStuck { request, count } => {
                let socket = self.socket.clone();
                let state = self.state.clone();
                let redraw = self.redraw.clone();
                tokio::spawn(async move {
                    match cirrove_service::discard_stuck_selected(&socket, &request).await {
                        Ok(reply) if reply.refusal.is_none() => {
                            // The daemon's next status pass publishes the new
                            // count, so nothing is set here: a tray that wrote
                            // its own number would be reporting an outcome it
                            // only asked for.
                            eprintln!(
                                "cirrove-tray: abandoned {} of {count} change(s); {} still stuck",
                                reply.discarded, reply.remaining
                            );
                        }
                        other => {
                            let why = match other {
                                Ok(reply) => reply.refusal.unwrap_or_default(),
                                Err(error) => format!("{error:#}"),
                            };
                            eprintln!("cirrove-tray: could not discard: {why}");
                            if let Ok(mut state) = state.lock() {
                                state.set_notice(
                                    "Could not clear the refused changes. Try again, or run \
                                     cirrove discard-stuck.",
                                );
                            }
                            redraw.notify_waiters();
                        }
                    }
                });
            }
            Action::Nothing => {}
        }
    }

    fn event_group(&self, events: Vec<(i32, String, Variant<'_>, u32)>) -> Vec<i32> {
        for (id, event_id, data, timestamp) in events {
            self.event(id, event_id, data, timestamp);
        }
        Vec::new()
    }

    /// No lazily built submenus, so nothing needs updating before a menu opens.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}

/// Tell a shell the layout changed, so it refetches instead of keeping the one it
/// first read. Without this an account that appeared, went away or lost consent
/// stays invisible in the menu until the tray is restarted.
pub async fn announce_change(connection: &zbus::Connection, revision: &AtomicU32) {
    let next = revision.fetch_add(1, Ordering::Relaxed) + 1;
    let _ = connection
        .emit_signal(
            None::<&str>,
            MENU_PATH,
            "com.canonical.dbusmenu",
            "LayoutUpdated",
            &(next, ROOT),
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use cirrove_service::events::Event;

    fn menu(rows: &[(&str, bool)]) -> DbusMenu {
        stuck_menu(rows, 0)
    }

    fn stuck_menu(rows: &[(&str, bool)], stuck_changes: u64) -> DbusMenu {
        let state = Arc::new(Mutex::new(TrayState::default()));
        for (id, mounted) in rows {
            assert!(
                super::super::apply(
                    &state,
                    Event::Account {
                        account_id: (*id).into(),
                        label: format!("label-{id}"),
                        state: "ready".into(),
                        enabled: true,
                        mounted: *mounted,
                        stuck_changes,
                        failed_uploads: 0,
                        unconfirmed_changes: 0,
                        kept_generation: 0,
                    }
                )
                .is_none()
            );
            let status = cirrove_service::manager::AccountStatus {
                account_id: (*id).into(),
                label: format!("label-{id}"),
                mount_path: format!("/mount/{id}").into(),
                provider: "onedrive".into(),
                drive_id: "drive".into(),
                root_id: "root".into(),
                enabled: true,
                mounted: *mounted,
                stuck_changes,
                ..Default::default()
            };
            let pending = super::super::apply(
                &state,
                Event::Mount {
                    account_id: status.account_id.clone(),
                    label: status.label.clone(),
                    mount_path: status.mount_path.clone(),
                    mounted: *mounted,
                },
            );
            assert_eq!(
                pending.as_deref(),
                (*mounted && stuck_changes > 0).then_some(*id)
            );
            if pending.is_some() {
                state.lock().expect("tray state").bind_discard(&status);
            }
        }
        DbusMenu::new(
            state,
            Arc::new(AtomicU32::new(1)),
            std::path::PathBuf::from("/nonexistent"),
            std::path::PathBuf::from("/nonexistent.sock"),
            Arc::new(tokio::sync::Notify::new()),
        )
    }

    /// The entry appears only when there is something to clear, and it acts on
    /// the account it names.
    ///
    /// An entry offering to discard nothing would teach a user to ignore it in
    /// the time it means something, which is the failure mode of every warning
    /// that is always present.
    #[test]
    fn the_discard_entry_exists_only_when_there_is_something_to_discard() {
        assert!(matches!(
            menu(&[("only", true)]).action(FIRST_ACCOUNT + DISCARD),
            Action::Nothing
        ));
        assert!(matches!(
            stuck_menu(&[("only", true)], 4).action(FIRST_ACCOUNT + DISCARD),
            Action::DiscardStuck { ref request, count: 4 }
                if request.label == "label-only" && request.account == "only"
                    && request.provider == "onedrive" && request.drive == "drive"
                    && request.root == "root" && request.mount == std::path::Path::new("/mount/only")
        ));
    }

    #[test]
    fn stale_discard_cannot_follow_another_account_into_the_same_row() {
        let menu = stuck_menu(&[("a", true), ("b", true)], 1);
        let _ = menu.get_layout(ROOT, -1, Vec::new());
        let original = FIRST_ACCOUNT + DISCARD;
        assert!(matches!(menu.action(original), Action::DiscardStuck { .. }));
        menu.state
            .lock()
            .expect("tray state")
            .apply(Event::AccountRemoved {
                account_id: "a".into(),
                label: "label-a".into(),
            });
        assert!(matches!(menu.action(original), Action::Nothing));
        let _ = menu.get_layout(ROOT, -1, Vec::new());
        assert!(matches!(menu.action(original), Action::Nothing));
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + PER_ACCOUNT + DISCARD),
            Action::DiscardStuck { request, .. } if request.account == "b"
        ));
    }

    #[test]
    fn stale_discard_expires_on_mount_change_and_disconnect() {
        let menu = stuck_menu(&[("a", true)], 1);
        let original = FIRST_ACCOUNT + DISCARD;
        menu.state.lock().expect("tray state").apply(Event::Mount {
            account_id: "a".into(),
            label: "label-a".into(),
            mount_path: "/replacement".into(),
            mounted: true,
        });
        assert!(matches!(menu.action(original), Action::Nothing));
        let replacement = cirrove_service::manager::AccountStatus {
            account_id: "a".into(),
            label: "label-a".into(),
            mount_path: "/replacement".into(),
            provider: "onedrive".into(),
            drive_id: "replacement".into(),
            root_id: "other".into(),
            mounted: true,
            enabled: true,
            stuck_changes: 1,
            ..Default::default()
        };
        menu.state
            .lock()
            .expect("tray state")
            .bind_discard(&replacement);
        let next = original + PER_ACCOUNT;
        assert!(matches!(menu.action(original), Action::Nothing));
        assert!(matches!(
            menu.action(next),
            Action::DiscardStuck { request, .. } if request.drive == "replacement"
        ));
        menu.state
            .lock()
            .expect("tray state")
            .set_disconnected(true);
        assert!(matches!(menu.action(next), Action::Nothing));
    }

    #[test]
    fn activity_preference_hides_names_without_hiding_recovery() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut menu = stuck_menu(&[("only", true)], 1);
        menu.state_dir = dir.path().to_owned();
        menu.state
            .lock()
            .expect("tray state")
            .set_recent("only", vec!["private-name".into()]);
        let layout = || format!("{:?}", menu.get_layout(ROOT, -1, Vec::new()));
        assert!(layout().contains("private-name"));
        std::fs::write(dir.path().join("hide-recent-activity"), [])?;
        let hidden = layout();
        assert!(!hidden.contains("private-name") && !hidden.contains("Recent activity"));
        assert!(hidden.contains("Discard 1 change"));
        Ok(())
    }

    /// The recent lines are under their own entry, only when there are any,
    /// and clicking one does nothing: they are information, and a line that
    /// acted would be an action nobody named.
    #[test]
    fn recent_lines_appear_under_their_own_entry_only_when_there_are_any_and_do_nothing() {
        let menu = menu(&[("only", true)]);
        let drawn = format!("{:?}", menu.get_layout(ROOT, -1, Vec::new()));
        assert!(!drawn.contains("Recent activity"), "nothing to show yet");
        if let Ok(mut state) = menu.state.lock() {
            state.set_recent("only", vec!["Report.docx · changed in the cloud".into()]);
        }
        let drawn = format!("{:?}", menu.get_layout(ROOT, -1, Vec::new()));
        assert!(drawn.contains("Recent activity"));
        assert!(drawn.contains("Report.docx · changed in the cloud"));
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + RECENT),
            Action::Nothing
        ));
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + RECENT_FIRST),
            Action::Nothing
        ));
    }

    /// A click has to reach the account it was drawn for. Ids are the only thing
    /// carrying that, so the arithmetic is the thing worth pinning down: with a
    /// flat `FIRST_ACCOUNT + index`, the second account's row and the first
    /// account's second entry are the same number.
    #[test]
    fn a_click_reaches_the_account_it_was_drawn_for() {
        let menu = menu(&[("first", true), ("second", false)]);
        let second = FIRST_ACCOUNT + PER_ACCOUNT;
        assert!(matches!(
            menu.action(second + TOGGLE),
            Action::SetMounted { ref account, mounted: true } if account == "second"
        ));
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + TOGGLE),
            Action::SetMounted { ref account, mounted: false } if account == "first"
        ));
    }

    /// The toggle sends the opposite of what the daemon currently says, read at
    /// click time. A menu that remembered what it drew would send the stale half
    /// of a toggle after the daemon changed its mind -- unmounting something the
    /// user had already unmounted elsewhere, which reads as the tray undoing it.
    #[test]
    fn the_toggle_is_decided_from_current_state_and_not_from_what_was_drawn() {
        let menu = menu(&[("only", true)]);
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + TOGGLE),
            Action::SetMounted { mounted: false, .. }
        ));
        menu.state
            .lock()
            .expect("tray state lock")
            .apply(Event::Mount {
                account_id: "only".into(),
                label: "label-only".into(),
                mount_path: std::path::PathBuf::from("/tmp/x"),
                mounted: false,
            });
        assert!(matches!(
            menu.action(FIRST_ACCOUNT + TOGGLE),
            Action::SetMounted { mounted: true, .. }
        ));
    }

    /// An id no account answers to must do nothing, not act on whatever is
    /// nearest. A menu a shell cached across an account being removed sends
    /// exactly these.
    #[test]
    fn an_id_no_account_answers_to_does_nothing() {
        let menu = menu(&[("only", true)]);
        for id in [
            FIRST_ACCOUNT - 1,
            FIRST_ACCOUNT + PER_ACCOUNT + TOGGLE,
            FIRST_ACCOUNT + PER_ACCOUNT * 9,
            FIRST_ACCOUNT + 7,
        ] {
            assert!(
                matches!(menu.action(id), Action::Nothing),
                "id {id} acted on something"
            );
        }
    }
}
