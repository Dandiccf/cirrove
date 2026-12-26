//! What the daemon tells local desktop clients when something changes.
//!
//! See [ADR 0007](../../../docs/adr/0007-desktop-event-channel.md). A tray icon,
//! a file-manager badge and a notification all need an edge -- the moment a
//! thing changed -- and the control socket could only answer levels, one
//! request per connection. Reconstructing edges by polling means a missed
//! sample is a missed notification, so this carries the change itself.
//!
//! Events are coalesced levels, not a log. A client that stalls and resumes is
//! told it lagged and is re-primed with current state, rather than being handed
//! a backlog it would only discard. That is the same reasoning ADR 0003 applies
//! to the provider feed, where a generation counter coalesces wakes without
//! losing the last one.

use crate::manager::AccountStatus;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bumped when the shape of an [`Event`] changes in a way an existing client
/// would misread. Reported through the `capabilities` verb, never through
/// `STATUS_PROTOCOL_VERSION`: the desktop compares that one for equality, so
/// moving it makes every mismatched pair refuse each other over a feature the
/// older side never asked for.
pub const EVENT_PROTOCOL_VERSION: u32 = 1;

/// How many events a subscriber may fall behind before it is told it lagged.
///
/// Small on purpose. The queue exists to absorb a client that is briefly busy
/// painting, not to buffer history: everything here is a level, so the cure for
/// falling behind is current state and not the states that were missed. A
/// larger queue would only delay that cure.
pub const EVENT_QUEUE_DEPTH: usize = 64;

/// One change worth telling a desktop client about.
///
/// `account_id` rather than a path or a label is the identity, because that is
/// what the desktop already uses for actions and it is stable across a rename.
/// `label` rides along so a tray can render without a second lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Connection state changed. `sign_in_required` is the one a tray must
    /// surface: it is the only state a user can act on and the only one that
    /// stays until they do.
    Account {
        account_id: String,
        label: String,
        state: String,
        enabled: bool,
        mounted: bool,
        /// Namespace changes the daemon has given up on. A level, like every
        /// other field here, and the reason it belongs on this channel rather
        /// than in a query: it is a number that must reach a person, because
        /// each one is a change the mount made locally that the cloud never
        /// took, and until now it existed only in `cirrove status`.
        ///
        /// `#[serde(default)]` so an older daemon's event reads back as zero --
        /// which is the count that daemon can report -- and a newer one's extra
        /// field is ignored by an older client rather than breaking its stream.
        #[serde(default)]
        stuck_changes: u64,
        /// Saves that did not reach the cloud -- uploads the provider refused
        /// or that failed. On this channel for the same reason as
        /// `stuck_changes`: a save that silently does not reach the cloud is
        /// the one thing a person must be told. `#[serde(default)]` for the
        /// same forward-compatibility reason.
        #[serde(default)]
        failed_uploads: u64,
        #[serde(default)]
        unconfirmed_changes: u64,
        /// Changes when what the account keeps offline changes -- a pin made or
        /// released, or one of its files arriving.
        ///
        /// A number and nothing else, because the thing that changed is a path
        /// and this channel carries none: a file manager that sees it move asks
        /// the daemon again about the entries it is showing. Without it, a pin
        /// made in the window left a stale badge in an open Files window until
        /// something unrelated made it re-list. `#[serde(default)]` so an older
        /// daemon reads back as zero, which never moves and asks nothing.
        #[serde(default)]
        kept_generation: u64,
    },
    /// A mount appeared or went away. Separate from `Account` because a file
    /// manager cares about exactly this and nothing else about the account, and
    /// because the mount path is what it needs to decide whether a directory it
    /// is showing belongs to Cirrove at all.
    Mount {
        account_id: String,
        label: String,
        mount_path: PathBuf,
        mounted: bool,
    },
    /// An account disappeared from settings. A tray that keeps a row per
    /// account would otherwise keep a stale one forever.
    AccountRemoved { account_id: String, label: String },
    /// Priming is complete and current state has been delivered in full.
    ///
    /// Always sent, including when there was nothing to prime with. That is the
    /// point of it: a daemon with no accounts sends no priming events, and
    /// without a marker a client cannot tell an established subscription from a
    /// service that is not answering. Running the tray against an account-less
    /// daemon is exactly how that was found -- it reported "the service did not
    /// answer in time" against a daemon that was answering perfectly.
    ///
    /// A consumer that would rather render once than once per account can wait
    /// for this instead of drawing each priming event.
    Ready,
    /// The subscriber fell behind and intermediate states were dropped. The
    /// events that follow re-prime it with current state.
    ///
    /// Sent rather than hidden because a client drawing progress needs to know
    /// it saw a jump: silently coalescing a sequence into its endpoint is
    /// correct for a level and wrong for anything that was animating.
    Lagged { dropped: u64 },
    /// An event this build does not know.
    ///
    /// Without this, one new variant breaks every older subscriber: serde
    /// refuses an unknown tag, `Subscription::next` returns the parse error, and
    /// a tray reports the service unreachable because the daemon said something
    /// newer than it. Measured before the arm existed -- a `transfer` event read
    /// back as `unknown variant \`transfer\``.
    ///
    /// So the channel is forward compatible by construction and adding an event
    /// costs no protocol break. `Subscription::next` drops these rather than
    /// handing them out: every event here is a coalesced level, and a client that
    /// cannot render one has nothing to do with it but ignore it.
    #[serde(other)]
    Unknown,
}

impl Event {
    /// The account this concerns, for a client that keys its own state by it.
    pub fn account_id(&self) -> Option<&str> {
        match self {
            Self::Account { account_id, .. }
            | Self::Mount { account_id, .. }
            | Self::AccountRemoved { account_id, .. } => Some(account_id),
            Self::Lagged { .. } | Self::Ready | Self::Unknown => None,
        }
    }
}

/// Identity for diffing. `account_id` is empty on responses from a daemon that
/// predates it, and the label is what the rest of the control surface falls back
/// to, so this falls back the same way rather than inventing a third rule.
fn identity(status: &AccountStatus) -> &str {
    if status.account_id.is_empty() {
        &status.label
    } else {
        &status.account_id
    }
}

/// Current state as the events that would have produced it.
///
/// A subscription opens with these, so a client never needs a `status` call to
/// prime itself and there is no window between subscribing and knowing the
/// state. It is also what re-primes a subscriber that lagged.
pub fn prime(current: &[AccountStatus]) -> Vec<Event> {
    let mut events = Vec::with_capacity(current.len() * 2);
    for status in current {
        events.push(account_event(status));
        events.push(mount_event(status));
    }
    events
}

/// The events that describe going from `previous` to `current`.
///
/// Returns nothing when nothing a client can see has changed, which is the
/// common case: the manager rewrites its status vector every five seconds
/// whether or not anything moved, and waking every tray on a timer is the
/// behaviour this channel exists to replace.
pub fn diff(previous: &[AccountStatus], current: &[AccountStatus]) -> Vec<Event> {
    let mut events = Vec::new();
    for status in current {
        let before = previous.iter().find(|p| identity(p) == identity(status));
        match before {
            None => {
                events.push(account_event(status));
                events.push(mount_event(status));
            }
            Some(before) => {
                if before.state != status.state
                    || before.enabled != status.enabled
                    || before.mounted != status.mounted
                    || before.stuck_changes != status.stuck_changes
                    || before.failed_uploads != status.failed_uploads
                    || before.unconfirmed_changes != status.unconfirmed_changes
                    || before.kept_generation != status.kept_generation
                {
                    events.push(account_event(status));
                }
                if before.mounted != status.mounted
                    || before.mount_path != status.mount_path
                    || before.label != status.label
                    || before.drive_id != status.drive_id
                    || before.provider != status.provider
                    || before.root_id != status.root_id
                    || before.recovery_only != status.recovery_only
                {
                    events.push(mount_event(status));
                }
            }
        }
    }
    for before in previous {
        if !current.iter().any(|c| identity(c) == identity(before)) {
            events.push(Event::AccountRemoved {
                account_id: before.account_id.clone(),
                label: before.label.clone(),
            });
        }
    }
    events
}

fn account_event(status: &AccountStatus) -> Event {
    Event::Account {
        account_id: status.account_id.clone(),
        label: status.label.clone(),
        state: status.state.clone(),
        enabled: status.enabled,
        mounted: status.mounted,
        stuck_changes: status.stuck_changes,
        failed_uploads: status.failed_uploads,
        unconfirmed_changes: status.unconfirmed_changes,
        kept_generation: status.kept_generation,
    }
}

fn mount_event(status: &AccountStatus) -> Event {
    Event::Mount {
        account_id: status.account_id.clone(),
        label: status.label.clone(),
        mount_path: status.mount_path.clone(),
        mounted: status.mounted,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn status(label: &str, state: &str, mounted: bool) -> AccountStatus {
        AccountStatus {
            account_id: format!("id-{label}"),
            label: label.into(),
            state: state.into(),
            mounted,
            enabled: true,
            mount_path: PathBuf::from(format!("/mnt/{label}")),
            ..Default::default()
        }
    }

    #[test]
    fn uncertainty_changes_emit_an_account_event_without_claiming_failure() {
        let before = AccountStatus {
            account_id: "fixture".into(),
            ..Default::default()
        };
        let mut after = before.clone();
        after.unconfirmed_changes = 2;
        let events = diff(&[before], &[after.clone()]);
        assert!(matches!(
            events.as_slice(),
            [Event::Account {
                unconfirmed_changes: 2,
                failed_uploads: 0,
                stuck_changes: 0,
                ..
            }]
        ));
        let mut resolved = after.clone();
        resolved.unconfirmed_changes = 0;
        assert!(matches!(
            diff(&[after], &[resolved]).as_slice(),
            [Event::Account {
                unconfirmed_changes: 0,
                ..
            }]
        ));
    }
    #[test]
    fn an_unchanged_status_produces_no_events() {
        let before = vec![status("work", "ready", true)];
        let after = before.clone();
        assert!(diff(&before, &after).is_empty());
    }

    #[test]
    fn losing_consent_is_reported_as_an_account_change() {
        let before = vec![status("work", "ready", true)];
        let after = vec![status("work", "sign_in_required", true)];
        let events = diff(&before, &after);
        assert_eq!(
            events,
            vec![Event::Account {
                account_id: "id-work".into(),
                label: "work".into(),
                state: "sign_in_required".into(),
                enabled: true,
                mounted: true,
                stuck_changes: 0,
                failed_uploads: 0,
                unconfirmed_changes: 0,
                kept_generation: 0,
            }]
        );
    }

    #[test]
    fn what_is_kept_offline_changing_is_reported_so_a_file_manager_can_ask_again() {
        // Files keeps the answer it got when it listed a directory. Without
        // this, a pin made in the window left a stale badge in an open window
        // until something unrelated made Files re-list -- which is the shape of
        // the defect, not a delay.
        let before = vec![status("work", "ready", true)];
        let mut after = before.clone();
        after[0].kept_generation = 1;
        let events = diff(&before, &after);
        assert_eq!(
            events,
            vec![Event::Account {
                account_id: "id-work".into(),
                label: "work".into(),
                state: "ready".into(),
                enabled: true,
                mounted: true,
                stuck_changes: 0,
                failed_uploads: 0,
                unconfirmed_changes: 0,
                kept_generation: 1,
            }]
        );
    }

    /// A change the cloud refused has to travel, or the tray cannot show it.
    ///
    /// Everything else on this channel moves when a connection does. This one
    /// moves while the account stays exactly as healthy as it was, which is why
    /// the diff has to name it explicitly: without that clause the count reaches
    /// `cirrove status` and nothing else, which is where it sat while fourteen
    /// folder removals were stranded on a live drive.
    #[test]
    fn a_change_the_cloud_refused_travels_even_when_nothing_else_moved() {
        let before = vec![status("work", "ready", true)];
        let mut later = status("work", "ready", true);
        later.stuck_changes = 3;
        let events = diff(&before, &[later.clone()]);
        assert_eq!(
            events,
            vec![Event::Account {
                account_id: "id-work".into(),
                label: "work".into(),
                state: "ready".into(),
                enabled: true,
                mounted: true,
                stuck_changes: 3,
                failed_uploads: 0,
                unconfirmed_changes: 0,
                kept_generation: 0,
            }],
            "the account is unchanged in every other field and this still has to be news"
        );
        // And clearing them is news too, or an icon stays lit after the cause is
        // gone -- which teaches a user to ignore the next one.
        assert_eq!(diff(&[later], &before).len(), 1);
    }

    /// A save that did not reach the cloud travels the same way, and for the
    /// same reason: it is the one thing a person must be told, and until it
    /// reaches the tray it sits only in `cirrove status`. Found on a real
    /// desktop when a power cut left a save `failed` and nothing lit up.
    #[test]
    fn a_save_that_did_not_reach_the_cloud_travels_even_when_nothing_else_moved() {
        let before = vec![status("work", "ready", true)];
        let mut later = status("work", "ready", true);
        later.failed_uploads = 2;
        let events = diff(&before, &[later.clone()]);
        assert_eq!(events.len(), 1, "a failed save is news on its own");
        assert!(
            matches!(
                &events[0],
                Event::Account {
                    failed_uploads: 2,
                    unconfirmed_changes: 0,
                    kept_generation: 0,
                    stuck_changes: 0,
                    ..
                }
            ),
            "it carries the count and disturbs nothing else: {:?}",
            events[0]
        );
        assert_eq!(diff(&[later], &before).len(), 1, "clearing it is news too");
    }

    #[test]
    fn changing_the_drive_under_a_stable_label_invalidates_badges() {
        let before = status("work", "ready", true);
        for field in ["drive", "root", "provider", "label", "recovery"] {
            let mut after = before.clone();
            match field {
                "drive" => after.drive_id = "new".into(),
                "root" => after.root_id = "another".into(),
                "provider" => after.provider = "different".into(),
                "label" => after.label = "personal".into(),
                _ => after.recovery_only = true,
            }
            let events = diff(std::slice::from_ref(&before), &[after]);
            assert!(
                events.iter().any(|e| matches!(e, Event::Mount { .. })),
                "{field}"
            );
        }
    }

    #[test]
    fn an_unmount_reports_both_the_account_and_the_mount() {
        let before = vec![status("work", "ready", true)];
        let after = vec![status("work", "ready", false)];
        let events = diff(&before, &after);
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(matches!(events[0], Event::Account { mounted: false, .. }));
        assert!(matches!(events[1], Event::Mount { mounted: false, .. }));
    }

    #[test]
    fn a_removed_account_is_reported_so_a_tray_can_drop_its_row() {
        let before = vec![status("work", "ready", true), status("home", "ready", true)];
        let after = vec![status("work", "ready", true)];
        assert_eq!(
            diff(&before, &after),
            vec![Event::AccountRemoved {
                account_id: "id-home".into(),
                label: "home".into(),
            }]
        );
    }

    #[test]
    fn a_new_account_primes_the_client_with_both_of_its_events() {
        let events = diff(&[], &[status("work", "starting", false)]);
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(matches!(events[0], Event::Account { .. }));
        assert!(matches!(events[1], Event::Mount { .. }));
    }

    #[test]
    fn priming_describes_every_account_twice_and_nothing_else() {
        let events = prime(&[
            status("work", "ready", true),
            status("home", "ready", false),
        ]);
        assert_eq!(events.len(), 4, "{events:?}");
        assert_eq!(events[0].account_id(), Some("id-work"));
        assert_eq!(events[2].account_id(), Some("id-home"));
    }

    #[test]
    fn an_account_without_an_id_still_diffs_by_label() {
        // An older settings file has no account_id. Diffing by an empty string
        // would make every such account look like the same one, so two accounts
        // would collapse into one row and a change to either would be reported
        // against whichever came first.
        let mut before = status("work", "ready", true);
        let mut after = status("work", "sign_in_required", true);
        before.account_id = String::new();
        after.account_id = String::new();
        let other = {
            let mut other = status("home", "ready", true);
            other.account_id = String::new();
            other
        };
        let events = diff(&[before, other.clone()], &[after, other]);
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(matches!(&events[0], Event::Account { label, .. } if label == "work"));
    }
}
