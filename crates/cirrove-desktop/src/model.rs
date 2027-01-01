use crate::i18n::{fill, gettext, n};
use cirrove_service::{
    Status,
    accounts::{Settings, plugin},
    manager::AccountStatus,
};
use std::path::PathBuf;
mod failures;
pub use failures::{ServiceFailure, SettingsFailure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Updating,
    LinkedUpdatesUnavailable,
    Limited,
    SignInRequired,
    Mounting,
    Unmounting,
    Unmounted,
    Unavailable,
    ServiceUnavailable,
    IncompatibleService,
    NewerIndex,
    NewerJournal,
    WaitingForService,
}
impl ConnectionState {
    pub(crate) fn storage_warning(code: &str) -> Option<Self> {
        match code {
            "newer_metadata_schema" => Some(Self::NewerIndex),
            "newer_journal_schema" => Some(Self::NewerJournal),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::NewerIndex => n("Newer local index"),
            Self::NewerJournal => n("Newer upload journal"),
            Self::Connected => n("Connected"),
            Self::Updating => n("Updating or offline"),
            Self::LinkedUpdatesUnavailable => n("Linked library updates unavailable"),
            Self::Limited => n("Provider is limiting requests"),
            Self::SignInRequired => n("Sign in again"),
            Self::Mounting => n("Mounting…"),
            Self::Unmounting => n("Unmounting…"),
            Self::Unmounted => n("Unmounted"),
            Self::Unavailable => n("Connection needs attention"),
            Self::ServiceUnavailable => n("Service unavailable"),
            Self::IncompatibleService => n("Service update required"),
            Self::WaitingForService => n("Waiting for service"),
        }
    }
    pub fn description(&self) -> &'static str {
        match self {
            Self::NewerIndex | Self::NewerJournal => n(
                "This service cannot read the newer format. Keep your local data and install a compatible version of Cirrove before restarting the service.",
            ),
            Self::Connected => n(
                "File contents download when opened. Cirrove checks for folder changes in the background.",
            ),
            Self::LinkedUpdatesUnavailable => n(
                "Your main drive is connected. Cirrove cannot check some linked libraries for changes. Shared folders may still open, but listings can be out of date.",
            ),
            Self::Updating => {
                n("Cirrove is checking for changes. Previously listed files may be out of date.")
            }
            Self::Limited => {
                n("The cloud provider has asked Cirrove to wait. It will retry automatically.")
            }
            Self::SignInRequired => {
                n("This account needs a new sign-in before cloud access can resume.")
            }
            Self::Mounting => n("Waiting for the service to confirm the mount."),
            Self::Unmounting => n("Waiting for the service to release this mount."),
            Self::Unmounted => n("This connection is saved and can be mounted again."),
            Self::Unavailable => n(
                "The mount or a cloud library is unavailable. Check the connection and mount location.",
            ),
            Self::ServiceUnavailable => n(
                "The Cirrove service could not be reached. This is saved configuration, not a current mount status.",
            ),
            Self::IncompatibleService => n(
                "The running service cannot confirm this account's identity. Update the service before using mount controls.",
            ),
            Self::WaitingForService => {
                n("Waiting for the service to observe the saved account settings.")
            }
        }
    }
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Mounting | Self::Unmounting | Self::WaitingForService
        )
    }
    pub fn warning(&self) -> bool {
        !matches!(
            self,
            Self::Connected
                | Self::Unmounted
                | Self::Mounting
                | Self::Unmounting
                | Self::WaitingForService
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyFolderCheck {
    Destination,
    SharePointPermissions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountCard {
    pub id: String,
    /// The name the CLI and the daemon know the account by; every verb takes it.
    pub label: String,
    pub collection_id: String,
    pub root_id: String,
    pub title: String,
    pub username: String,
    pub tenant: String,
    pub mount_path: PathBuf,
    pub enabled: bool,
    pub mounted: bool,
    pub controls_available: bool,
    pub state: ConnectionState,
    pub cache_bytes: u64,
    pub library_count: usize,
    /// Changes the daemon has stopped retrying because the cloud refused them.
    pub stuck: u64,
    /// Which ones, where the daemon can name them. A count tells a person
    /// something is wrong and not what; these are the paths behind it, so the
    /// row can say "Old invoices" instead of "1 change".
    pub refused_paths: Vec<String>,
    /// The saves that never reached the cloud, by path. The count beside them
    /// existed from the first day and the names did not, so a warning sign said
    /// that something was wrong and never which file.
    pub failed_paths: Vec<String>,
    /// A wastebasket a file manager left in the drive root before the mount
    /// learned to refuse one. Shown, never removed: it is the person's folder.
    pub wastebasket: Option<String>,
    /// How many of those are worth trying again.
    ///
    /// A change that failed -- a quota, a permission, a connection that went
    /// away -- is one the cloud never decided about. A change in conflict is
    /// one it did decide about, and re-sending would act on whatever is there
    /// now. Only the first kind is offered a second try, so the button is
    /// insensitive when every refusal is a conflict rather than lying about
    /// what pressing it would do.
    pub retryable: u64,
    /// Saves that did not reach the cloud -- uploads the provider refused or
    /// that failed. The file is here; the cloud has an older version or none.
    pub failed_uploads: u64,
    /// Outcomes still under inspection, separate from failures and conflicts.
    pub unconfirmed_changes: u64,
    /// Whether the grant allows changes; a read-only drive shows as such.
    pub writable: bool,
    pub writable_mount: Option<bool>,
    /// The daemon may enforce read-only recovery despite a writable grant.
    pub recovery_only: bool,
    /// Active daemon can list and export retained local bytes without admitting writes.
    pub local_recovery: bool,
    /// Whether the desktop can request a change to the saved access mode.
    pub supports_writes: bool,
    pub supports_reauthentication: bool,
    pub supports_keep_both: bool,
    pub provider_id: &'static str,
    pub(crate) check_copy_folders: Option<CopyFolderCheck>,
    /// Ordinary writes do not imply an irreversible provider deletion API.
    pub supports_permanent_delete: bool,
    pub supports_native_import: bool,
    pub supports_native_import_listing: bool,
    pub supports_native_import_watch: bool,
    /// The app registration this account signed in through, so connecting a
    /// second drive can start from it rather than from an empty field.
    pub client_id: String,
    pub authority: String,
    /// What this account keeps offline, ready to show.
    pub kept_offline: Vec<KeptOffline>,
    /// Long work in flight -- fetching what a pin covers -- and the last few
    /// that ended badly. Empty on an older daemon, which ran the fetch inside
    /// the request and had nothing to report.
    pub running: Vec<RunningJob>,
    /// One sentence about how much of the cache pinning has claimed, or `None`
    /// when the daemon did not say (an older one, or an account not running).
    pub pin_budget: Option<String>,
}

/// One piece of long work, in the words the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningJob {
    pub native_import: bool,
    /// Exact durable operation/receipt from the service, separate from the transient job ID.
    pub import_progress: Option<cirrove_service::jobs::NativeImportProgress>,
    pub native_replace: bool,
    /// What `stop` takes. Not shown.
    pub id: String,
    /// What is being kept, as a path in the drive.
    pub name: String,
    /// One line: how far it has got, or why it stopped.
    pub detail: String,
    /// Where the bar stands, as a percentage. `None` when the total is not
    /// known, which a bar must show as moving rather than as empty.
    ///
    /// Whole percent rather than a fraction so a card can be compared for
    /// equality: a diff keyed on a float is a diff that is never equal.
    pub percent: Option<u8>,
    /// Still moving. False for one that was stopped or gave up, whose row stays
    /// a while so a person sees what happened to it.
    pub running: bool,
    /// It ended badly, so the row warns rather than just reporting.
    pub failed: bool,
}
impl RunningJob {
    pub fn from_job(job: &cirrove_service::jobs::Job) -> Self {
        use cirrove_service::human_bytes;
        use cirrove_service::jobs::JobState;
        let counted = fill(
            &gettext("{} of {} files · {} of {}"),
            &[
                &job.files_done.to_string(),
                &job.files_total.to_string(),
                &human_bytes(job.bytes_done),
                &human_bytes(job.bytes_total),
            ],
        );
        let detail = if job.kind == cirrove_service::jobs::JobKind::ReplaceNativePackage {
            match (job.state, &job.issue) {
                (_, Some(issue)) => issue.clone(),
                (JobState::Succeeded, _) => gettext(
                    "Document replaced and available in Files. Original Trash receipt recorded.",
                ),
                (JobState::Stopped, _) => gettext(
                    "Stopped watching the replacement; its saved operation remains retained.",
                ),
                _ => gettext("Replacing native document…"),
            }
        } else if job.kind == cirrove_service::jobs::JobKind::ImportNativePackage {
            match (job.state, &job.issue) {
                (_, Some(issue)) => issue.clone(),
                (JobState::Succeeded, _) => gettext("Document imported and available in Files."),
                (JobState::Stopping, _) => gettext("Stopping…"),
                (JobState::Stopped, _) => gettext(
                    "Stopped watching the import. An already queued document may still finish uploading.",
                ),
                _ => fill(&gettext("Importing document · {}"), &[&counted]),
            }
        } else {
            match (job.state, &job.issue) {
                (JobState::Running, _) => counted,
                (JobState::Stopping, _) => gettext("Stopping…"),
                (JobState::Stopped, _) => fill(
                    &gettext("Stopped after {} of {} files. Nothing is kept offline for it."),
                    &[&job.files_done.to_string(), &job.files_total.to_string()],
                ),
                (_, Some(issue)) => fill(
                    &gettext("Kept {} of {} files, then stopped: {}"),
                    &[
                        &job.files_done.to_string(),
                        &job.files_total.to_string(),
                        issue,
                    ],
                ),
                (_, None) => counted,
            }
        };
        Self {
            native_replace: job.kind == cirrove_service::jobs::JobKind::ReplaceNativePackage,
            native_import: job.kind == cirrove_service::jobs::JobKind::ImportNativePackage,
            import_progress: (job.kind == cirrove_service::jobs::JobKind::ImportNativePackage)
                .then(|| job.native_import.clone())
                .flatten(),
            id: job.id.clone(),
            name: job.name.clone(),
            detail,
            // Files, not bytes: a folder of many small files moves in file
            // counts, and the byte total is a walk's estimate of stored size
            // that a bar would overshoot.
            percent: (job.files_total > 0).then(|| {
                let done = job.files_done.min(job.files_total);
                ((done * 100) / job.files_total.max(1)) as u8
            }),
            running: job.running(),
            failed: matches!(job.state, JobState::Failed),
        }
    }
}

/// One pinned item, in the words the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptOffline {
    /// The recorded target drive, possibly reached through a shortcut.
    /// Older services omit it, so their pins can only be displayed.
    pub collection: String,
    /// This id is unique only within the recorded account and collection.
    pub item: String,
    /// What to show: the item's path in the drive, or the id when the daemon
    /// could not resolve one. An id is unreadable, but it is honest, and it is
    /// still the thing the button acts on.
    pub name: String,
    /// How much of it is actually on this computer, in words.
    pub detail: String,
    /// A folder pinned with everything under it.
    pub recursive: bool,
}
impl KeptOffline {
    pub fn from_status(pin: &cirrove_service::engine::PinStatus) -> Self {
        // Reserved and resident are different questions and the row answers the
        // one a person is asking: is it here? A pin that reserved space and
        // fetched nothing keeps nothing, and saying "66 KB" of it would promise
        // an offline read that cannot be served.
        let detail = if pin.blocks == 0 || pin.resident == 0 {
            format!(
                "{} reserved, nothing fetched yet",
                cirrove_service::human_bytes(pin.reserved)
            )
        } else if pin.resident >= pin.reserved {
            format!(
                "{} on this computer",
                cirrove_service::human_bytes(pin.resident)
            )
        } else {
            format!(
                "{} of {} on this computer",
                cirrove_service::human_bytes(pin.resident),
                cirrove_service::human_bytes(pin.reserved)
            )
        };
        Self {
            collection: pin.collection.clone(),
            item: pin.item.clone(),
            name: pin.path.clone().unwrap_or_else(|| pin.item.clone()),
            detail,
            recursive: pin.recursive,
        }
    }
}
impl AccountCard {
    pub fn identity_title(&self) -> String {
        match self.provider_id {
            "googledrive" => gettext("Google account"),
            "icloud" => gettext("Apple Account"),
            "dropbox" => gettext("Dropbox account"),
            "nextcloud" => gettext("Nextcloud account"),
            "onedrive" => gettext("Microsoft account"),
            // Plugin cards already carry the registered display name as their title.
            _ => self.title.clone(),
        }
    }

    pub fn show_sign_in(&self) -> bool {
        self.supports_reauthentication && self.state == ConnectionState::SignInRequired
    }

    /// The access level to request if the user activates the consent button.
    pub fn access_change(&self) -> Option<cirrove_auth::AccessMode> {
        (self.controls_available && self.supports_writes).then_some(if self.writable {
            cirrove_auth::AccessMode::ReadOnly
        } else {
            cirrove_auth::AccessMode::ReadWrite
        })
    }

    pub(crate) fn selected_mount(&self) -> cirrove_service::SelectedMountRequest {
        cirrove_service::SelectedMountRequest {
            label: self.label.clone(),
            account: self.id.clone(),
            provider: self.provider_id.into(),
            drive: self.collection_id.clone(),
            root: self.root_id.clone(),
            mount: self.mount_path.clone(),
        }
    }

    pub(crate) fn can_resolve_changes(&self) -> bool {
        self.controls_available
            && self.enabled
            && self.mounted
            && self.writable
            && !self.recovery_only
    }

    pub fn can_keep_both_changes(&self) -> bool {
        self.can_resolve_changes() && self.supports_keep_both
    }

    pub fn can_import_native_package(&self) -> bool {
        self.supports_native_import
            && self.provider_id == "icloud"
            && self.enabled
            && self.mounted
            && self.writable
            && self.controls_available
            && matches!(
                self.state,
                ConnectionState::Connected | ConnectionState::Updating
            )
    }

    pub fn can_list_native_imports(&self) -> bool {
        self.supports_native_import_listing
            && self.provider_id == "icloud"
            && self.enabled
            && self.controls_available
            && !matches!(
                self.state,
                ConnectionState::WaitingForService
                    | ConnectionState::ServiceUnavailable
                    | ConnectionState::IncompatibleService
            )
    }
    pub fn can_watch_native_import(&self) -> bool {
        self.supports_native_import_watch
            && self.provider_id == "icloud"
            && self.enabled
            && self.controls_available
            && self.mounted
            && self.writable
            && matches!(
                self.state,
                ConnectionState::Connected | ConnectionState::Updating
            )
    }
    /// Discovery/watch selection must remain on the chosen account and location.
    pub fn same_native_import_connection(&self, selected: &Self) -> bool {
        self.same_mount(selected)
    }

    pub(crate) fn same_mount(&self, selected: &Self) -> bool {
        self.id == selected.id
            && self.label == selected.label
            && self.collection_id == selected.collection_id
            && self.root_id == selected.root_id
            && self.username == selected.username
            && self.tenant == selected.tenant
            && self.mount_path == selected.mount_path
            && self.provider_id == selected.provider_id
            && self.writable == selected.writable
    }

    /// A dialog cannot transfer consent to another connection or mount.
    pub fn same_native_import_target(&self, selected: &Self) -> bool {
        self.can_import_native_package()
            && selected.can_import_native_package()
            && self.same_mount(selected)
    }

    /// Compare the mount separately from the file's resolved target drive.
    pub(crate) fn same_delete_mount(&self, selected: &Self) -> bool {
        self.can_delete_permanently()
            && selected.can_delete_permanently()
            && self.same_mount(selected)
    }

    /// Recheck at each chooser/confirmation boundary, not only when rendering.
    pub fn can_delete_permanently(&self) -> bool {
        self.supports_permanent_delete
            && self.writable_mount != Some(false)
            && !self.recovery_only
            && matches!(self.provider_id, "onedrive" | "googledrive")
            && self.enabled
            && self.mounted
            && self.writable
            && self.controls_available
    }

    pub fn action_label(&self) -> &'static str {
        if !self.enabled {
            n("Mount")
        } else if self.mounted {
            n("Unmount")
        } else {
            n("Cancel mount")
        }
    }
}

pub struct Snapshot {
    pub plugins: Vec<cirrove_plugin_host::TrustedPlugin>,
    pub capabilities: cirrove_service::Capabilities,
    pub settings: Result<Settings, SettingsFailure>,
    pub status: Result<Status, ServiceFailure>,
    /// What changed lately, per account label, latest first. Empty when the
    /// daemon does not answer `recent` (an older one) or has nothing.
    pub activity: Vec<(String, cirrove_service::RecentReply)>,
}
/// One line of recent activity, ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    /// The account's label.
    pub account: String,
    /// The file or folder's name.
    pub name: String,
    /// What happened, in words: "changed in the cloud", "removed in the
    /// cloud", "saved here · uploading", ...
    pub what: String,
    /// Symbol derived from the event, independent of the localized caption.
    pub icon_name: &'static str,
    /// True for a local save the cloud refused, so a row can warn.
    pub warning: bool,
    /// When it happened, unix seconds. `None` for a save from a journal
    /// written before saves carried a time.
    pub at_unix: Option<u64>,
}

/// How long ago, in words, or `None` when the time is unknown or in the future.
///
/// A list of what happened is much less useful without when: after a restart
/// the remote side of the activity list is empty by design, so the window
/// showed a column of saves against nothing, with no way to tell this
/// morning's from last week's.
///
/// Deliberately coarse. A save is not a stopwatch, and "3 minutes ago" that
/// updates every second would be a reason to redraw the window forever.
pub fn how_long_ago(now: u64, then: u64) -> Option<String> {
    use crate::i18n::{fill, gettext};
    let seconds = now.checked_sub(then)?;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    Some(match (minutes, hours, days) {
        (0, _, _) => gettext("just now"),
        (1, _, _) => gettext("1 minute ago"),
        (m, 0, _) => fill(&gettext("{} minutes ago"), &[&m.to_string()]),
        (_, 1, _) => gettext("1 hour ago"),
        (_, h, 0) => fill(&gettext("{} hours ago"), &[&h.to_string()]),
        (_, _, 1) => gettext("yesterday"),
        (_, _, d) if d < 7 => fill(&gettext("{} days ago"), &[&d.to_string()]),
        _ => gettext("more than a week ago"),
    })
}
pub(crate) struct FailureLabels {
    pub activity: &'static str,
    pub recovery: &'static str,
}

pub(crate) fn failure_labels(
    failure: Option<cirrove_service::journal::ReplacementFailure>,
    creation: Option<cirrove_service::journal::CreationFailure>,
) -> FailureLabels {
    use cirrove_service::journal::{CreationFailure, ReplacementReason};
    match (failure, creation) {
        (None, Some(CreationFailure::MissingAddRight)) => FailureLabels {
            activity: n("saved here · no permission to add files"),
            recovery: n("No permission to add files"),
        },
        (None, Some(CreationFailure::PermissionBeforeDispatch)) => FailureLabels {
            activity: n("saved here · permission check failed before upload"),
            recovery: n("Permission check failed before upload"),
        },
        (None, Some(CreationFailure::Permission)) => FailureLabels {
            activity: n("saved here · permission error"),
            recovery: n("Permission error"),
        },
        (Some(f), None) if f.reason == ReplacementReason::Permission && f.missing_edit_right => {
            FailureLabels {
                activity: n("saved here · no edit permission"),
                recovery: n("No edit permission"),
            }
        }
        (Some(f), None) if f.reason == ReplacementReason::Checkout => FailureLabels {
            activity: n("saved here · blocked by checkout"),
            recovery: n("Blocked by checkout"),
        },
        (Some(f), None) if f.reason == ReplacementReason::ContentRestricted => FailureLabels {
            activity: n("saved here · blocked by retention policy"),
            recovery: n("Blocked by retention policy"),
        },
        (Some(f), None) if f.reason == ReplacementReason::RetentionUnavailable => FailureLabels {
            activity: n("saved here · retention check unavailable"),
            recovery: n("Retention check unavailable"),
        },
        _ => FailureLabels {
            activity: n("saved here · upload failed"),
            recovery: n("Upload failed"),
        },
    }
}

impl ActivityEntry {
    /// The lines for one account's answer, cloud changes first, latest first.
    pub fn from_reply(account: &str, reply: &cirrove_service::RecentReply) -> Vec<Self> {
        let remote = reply.remote.iter().map(|change| Self {
            account: account.to_owned(),
            name: if change.kind == "folder" {
                format!("{}/", change.name)
            } else {
                change.name.clone()
            },
            what: if change.removed {
                n("removed in the cloud").to_owned()
            } else {
                n("changed in the cloud").to_owned()
            },
            icon_name: if change.removed {
                "user-trash-symbolic"
            } else if change.kind == "folder" {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            },
            warning: false,
            at_unix: Some(change.at_unix),
        });
        let local = reply.local.iter().map(|change| {
            let (what, icon_name, warning) = match change.state.as_str() {
                "uploaded" => (
                    n("saved here · in the cloud"),
                    "object-select-symbolic",
                    false,
                ),
                "pending" | "preparing" => (
                    n("saved here · waiting to upload"),
                    "document-open-recent-symbolic",
                    false,
                ),
                "uploading" => (n("saved here · uploading"), "go-up-symbolic", false),
                "verifying" | "verifyrequired" | "verify_required" => (
                    n("saved here · checking cloud confirmation"),
                    "view-refresh-symbolic",
                    false,
                ),
                // A word with no number cannot tell a save that is moving from
                // one that is stuck; the journal has always known how much of it
                // the cloud has taken.
                "conflict" => (
                    n("saved here · the cloud refused it"),
                    "dialog-warning-symbolic",
                    true,
                ),
                "failed" => (
                    failure_labels(change.replacement_failure, change.creation_failure).activity,
                    "dialog-warning-symbolic",
                    true,
                ),
                other => (other, "document-save-symbolic", false),
            };
            let moving = change.state == "uploading";
            let what = if moving && change.transferred > 0 && change.size > 0 {
                fill(
                    &gettext("{} · {} of {}"),
                    &[
                        &gettext(what),
                        &cirrove_service::human_bytes(change.transferred),
                        &cirrove_service::human_bytes(change.size),
                    ],
                )
            } else {
                gettext(what)
            };
            Self {
                account: account.to_owned(),
                name: change.name.clone(),
                what,
                icon_name,
                warning,
                at_unix: change.saved_at,
            }
        });
        remote.chain(local).collect()
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub accounts: Vec<AccountCard>,
    /// Recent activity across accounts, latest first within each account.
    pub activity: Vec<ActivityEntry>,
    pub service_reachable: bool,
    pub settings_available: bool,
    pub settings_error: Option<SettingsFailure>,
    pub service_error: Option<ServiceFailure>,
    pub external_plugins_supported: bool,
    pub nextcloud_writes: bool,
    pub dropbox_mounted_shares: bool,
    pub dropbox_writable_mounted_shares: bool,
    /// The daemon is running a version that is no longer the one on disk,
    /// because a package upgrade replaced its binary underneath it.
    pub service_restart_required: bool,
    /// This `cirrove-desktop` window process itself is running an older
    /// executable that was replaced on disk by a package upgrade.
    pub desktop_restart_required: bool,
    /// Either the running daemon or this desktop window is running a binary
    /// that was replaced on disk.
    pub restart_required: bool,
}
impl Overview {
    pub fn from_snapshot(snapshot: Snapshot) -> Self {
        Self::from_snapshot_with_desktop_replaced(
            snapshot,
            cirrove_service::binary_replaced_on_disk(),
        )
    }

    pub fn from_snapshot_with_desktop_replaced(
        snapshot: Snapshot,
        desktop_restart_required: bool,
    ) -> Self {
        let reachable = snapshot.status.is_ok();
        let compatible = snapshot
            .status
            .as_ref()
            .is_ok_and(|s| s.protocol_version == cirrove_service::STATUS_PROTOCOL_VERSION);
        let supports = |capability| {
            !reachable
                || (compatible && snapshot.capabilities.capabilities.get(capability) == Some(&1))
        };
        let external_plugins_supported =
            supports(cirrove_service::EXTERNAL_PROVIDER_PLUGINS_CAPABILITY);
        let nextcloud_writes = supports(cirrove_service::NEXTCLOUD_WRITES_CAPABILITY);
        let dropbox_mounted_shares = supports(cirrove_service::DROPBOX_MOUNTED_SHARES_CAPABILITY);
        let dropbox_writable_mounted_shares =
            supports(cirrove_service::DROPBOX_WRITABLE_MOUNTED_SHARES_CAPABILITY);
        let onedrive_personal_keep_both_check =
            supports(cirrove_service::ONEDRIVE_PERSONAL_KEEP_BOTH_CHECK_CAPABILITY);
        let icloud_keep_both_check_supported = compatible
            && snapshot
                .capabilities
                .capabilities
                .get(cirrove_service::ICLOUD_KEEP_BOTH_CHECK_CAPABILITY)
                == Some(&1);
        // Only from a compatible daemon: an older one always answers false,
        // which would be indistinguishable from "no upgrade is pending".
        let service_restart_required = snapshot
            .status
            .as_ref()
            .is_ok_and(|s| compatible && s.restart_required);
        let restart_required = service_restart_required || (compatible && desktop_restart_required);
        let service_error = match &snapshot.status {
            Err(error) => Some(error.clone()),
            Ok(status) if !compatible => Some(ServiceFailure::Incompatible {
                expected: cirrove_service::STATUS_PROTOCOL_VERSION,
                actual: status.protocol_version,
            }),
            Ok(_) => None,
        };
        let settings = match snapshot.settings {
            Ok(settings) => settings,
            Err(error) => {
                return Self {
                    accounts: vec![],
                    activity: vec![],
                    service_reachable: reachable,
                    settings_available: false,
                    settings_error: Some(error),
                    service_error,
                    external_plugins_supported,
                    nextcloud_writes,
                    dropbox_mounted_shares,
                    dropbox_writable_mounted_shares,
                    service_restart_required,
                    desktop_restart_required: compatible && desktop_restart_required,
                    restart_required,
                };
            }
        };
        let accounts = settings
            .accounts
            .iter()
            .map(|account| {
                // UUID is necessary, and the remaining identity/location fields must
                // agree too. A stale service snapshot cannot describe a new location.
                let status = snapshot
                    .status
                    .as_ref()
                    .ok()
                    .filter(|_| compatible)
                    .and_then(|s| {
                        s.accounts.iter().find(|s| {
                            s.account_id == account.id
                                && (s.provider == account.registration.provider_id()
                                    || s.provider.is_empty()
                                        && matches!(
                                            account.registration,
                                            cirrove_auth::AppRegistration::Microsoft { .. }
                                        ))
                                && s.drive_id == account.drive.id
                                && s.root_id == account.root_id
                                && s.mount_path == account.mount_path
                                && s.account == account.identity.username
                                && s.tenant == account.identity.tenant_id
                        })
                    });
                let state = match status {
                    Some(s)
                        if s.enabled != account.enabled
                            || s.mounted != account.enabled
                                && matches!(
                                    s.state.as_str(),
                                    "ready" | "disabled" | "starting"
                                ) =>
                    {
                        if account.enabled {
                            ConnectionState::Mounting
                        } else {
                            ConnectionState::Unmounting
                        }
                    }
                    Some(s) => connection_state(s),
                    None if !reachable => ConnectionState::ServiceUnavailable,
                    None if compatible => ConnectionState::WaitingForService,
                    None => ConnectionState::IncompatibleService,
                };
                let manifest = match &account.registration {
                    cirrove_auth::AppRegistration::Plugin { provider_id, .. }
                        if external_plugins_supported =>
                    {
                        snapshot
                            .plugins
                            .iter()
                            .find(|p| p.entry().provider_id == *provider_id)
                            .map(|p| p.manifest())
                    }
                    _ => None,
                };
                AccountCard {
                    id: account.id.clone(),
                    label: account.label.clone(),
                    collection_id: account.drive.id.clone(),
                    root_id: account.root_id.clone(),
                    title: match account.registration {
                        cirrove_auth::AppRegistration::Google { .. } => {
                            format!("Google Drive · {}", account.drive.name)
                        }
                        cirrove_auth::AppRegistration::Microsoft { .. } => {
                            format!("OneDrive · {}", account.drive.name)
                        }
                        cirrove_auth::AppRegistration::ICloud => "iCloud Drive".into(),
                        cirrove_auth::AppRegistration::Dropbox { .. } => "Dropbox".into(),
                        cirrove_auth::AppRegistration::Nextcloud { .. } => "Nextcloud".into(),
                        cirrove_auth::AppRegistration::Plugin {
                            ref display_name, ..
                        } => display_name.clone(),
                    },
                    username: account.identity.username.clone(),
                    tenant: account.identity.tenant_id.clone(),
                    mount_path: account.mount_path.clone(),
                    enabled: account.enabled,
                    mounted: status.is_some_and(|s| s.mounted),
                    controls_available: compatible,
                    state,
                    cache_bytes: account.cache_bytes,
                    library_count: status.map_or(0, |s| s.feeds.len()),
                    stuck: status.map_or(0, |s| s.stuck_changes),
                    refused_paths: snapshot
                        .activity
                        .iter()
                        .find(|(label, _)| label == &account.label)
                        .map(|(_, reply)| {
                            reply
                                .stuck
                                .iter()
                                .map(|change| {
                                    change.path.clone().unwrap_or_else(|| change.name.clone())
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    failed_paths: snapshot
                        .activity
                        .iter()
                        .find(|(label, _)| label == &account.label)
                        .map(|(_, reply)| {
                            reply
                                .failed
                                .iter()
                                .map(|change| {
                                    let where_ =
                                        change.path.clone().unwrap_or_else(|| change.name.clone());
                                    // And what the cloud has instead, so the
                                    // row is a comparison and not an accusation.
                                    match &change.instead {
                                        Some(instead) => format!("{where_} — {instead}"),
                                        None => where_,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    retryable: snapshot
                        .activity
                        .iter()
                        .find(|(label, _)| label == &account.label)
                        .map(|(_, reply)| {
                            // Saves count too: Try again reaches them now, and a
                            // button that says how many are worth trying must not
                            // leave half of them out.
                            reply
                                .stuck
                                .iter()
                                .chain(reply.failed.iter())
                                .filter(|change| change.state != "conflict")
                                .count() as u64
                        })
                        .unwrap_or_default(),
                    wastebasket: status.and_then(|s| s.wastebasket.clone()),
                    failed_uploads: status.map_or(0, |s| s.failed_uploads),
                    unconfirmed_changes: status.map_or(0, |s| s.unconfirmed_changes),
                    writable_mount: status.and_then(|s| s.writable_mount),
                    writable: account.access == cirrove_auth::AccessMode::ReadWrite,
                    recovery_only: status.is_some_and(|s| s.recovery_only),
                    local_recovery: status.is_some_and(|s| {
                        s.local_recovery
                            || (s.mounted && account.access == cirrove_auth::AccessMode::ReadWrite)
                    }),
                    supports_reauthentication: match account.registration {
                        cirrove_auth::AppRegistration::Plugin { .. } => {
                            manifest.is_some_and(plugin::supports_fields_auth)
                        }
                        _ => true,
                    },
                    supports_writes: match account.registration {
                        cirrove_auth::AppRegistration::Plugin { .. } => {
                            manifest.is_some_and(|manifest| {
                                account.access == cirrove_auth::AccessMode::ReadWrite
                                    || (plugin::supports_fields_auth(manifest)
                                        && plugin::supports_writes(manifest))
                            })
                        }
                        cirrove_auth::AppRegistration::Nextcloud { .. } => nextcloud_writes,
                        _ if account.is_dropbox_mounted_share() => dropbox_writable_mounted_shares,
                        _ => true,
                    },
                    supports_native_import: snapshot
                        .capabilities
                        .capabilities
                        .get("import-native-package")
                        == Some(&1)
                        && snapshot
                            .capabilities
                            .capabilities
                            .get("import-native-package-account-binding")
                            == Some(&1),
                    supports_native_import_listing: snapshot
                        .capabilities
                        .capabilities
                        .get("list-native-imports")
                        == Some(&1),
                    supports_native_import_watch: snapshot
                        .capabilities
                        .capabilities
                        .get("watch-native-import")
                        == Some(&1),
                    supports_keep_both: account.registration.provider_id() != "icloud"
                        || icloud_keep_both_check_supported,
                    provider_id: account.registration.provider_id(),
                    check_copy_folders: match (
                        account.registration.provider_id(),
                        account.drive.drive_type.as_str(),
                    ) {
                        ("onedrive", "business" | "documentLibrary") => {
                            Some(CopyFolderCheck::SharePointPermissions)
                        }
                        ("onedrive", "personal") if onedrive_personal_keep_both_check => {
                            Some(CopyFolderCheck::Destination)
                        }
                        _ => None,
                    },
                    supports_permanent_delete: matches!(
                        account.registration,
                        cirrove_auth::AppRegistration::Microsoft { .. }
                            | cirrove_auth::AppRegistration::Google { .. }
                    ),
                    client_id: account.registration.client_id().to_owned(),
                    authority: account.registration.authority().to_owned(),
                    kept_offline: status
                        .map(|s| s.pins.iter().map(KeptOffline::from_status).collect())
                        .unwrap_or_default(),
                    running: status
                        .map(|s| {
                            s.jobs
                                .iter()
                                .filter(|job| {
                                    job.kind != cirrove_service::jobs::JobKind::ExportLocal
                                })
                                .map(RunningJob::from_job)
                                .collect()
                        })
                        .unwrap_or_default(),
                    pin_budget: status.and_then(|s| explain_pin_budget(&s.pin_budget)),
                }
            })
            .collect();
        let activity = snapshot
            .activity
            .iter()
            .flat_map(|(label, reply)| ActivityEntry::from_reply(label, reply))
            .collect();
        Self {
            accounts,
            activity,
            service_reachable: reachable,
            settings_available: true,
            settings_error: None,
            service_error,
            external_plugins_supported,
            nextcloud_writes,
            dropbox_mounted_shares,
            dropbox_writable_mounted_shares,
            service_restart_required,
            desktop_restart_required: compatible && desktop_restart_required,
            restart_required,
        }
    }
}
fn connection_state(s: &AccountStatus) -> ConnectionState {
    if let Some(warning) = ConnectionState::storage_warning(&s.state) {
        return warning;
    }
    if s.feeds.iter().any(|f| f.state == "sign_in_required") || s.state == "sign_in_required" {
        return ConnectionState::SignInRequired;
    }
    if s.feeds.iter().any(|f| f.state == "throttled") {
        return ConnectionState::Limited;
    }
    match s.state.as_str() {
        "disabled" if !s.mounted => ConnectionState::Unmounted,
        "starting" => ConnectionState::Mounting,
        "linked_updates_unavailable" if s.mounted => ConnectionState::LinkedUpdatesUnavailable,
        "ready"
            if s.mounted && !s.feeds.is_empty() && s.feeds.iter().all(|f| f.state == "ready") =>
        {
            ConnectionState::Connected
        }
        "ready" | "indexing" | "updating_or_offline" if s.mounted => ConnectionState::Updating,
        _ => ConnectionState::Unavailable,
    }
}

/// Only local settings and the bounded local status socket are read. The desktop
/// does not create a provider, refresh tokens or list cloud files to poll status.
pub async fn snapshot(state: PathBuf, socket: PathBuf) -> Snapshot {
    let settings = tokio::task::spawn_blocking(move || {
        let settings = Settings::load(&state).map_err(SettingsFailure::from_error);
        // Discovery hashes executables. Keep it off GTK and skip it entirely
        // for the common case of a window with only built-in accounts.
        let plugins = if settings.as_ref().is_ok_and(|settings| {
            settings
                .accounts
                .iter()
                .any(|a| matches!(a.registration, cirrove_auth::AppRegistration::Plugin { .. }))
        }) {
            plugin::discover_healthy(&state)
        } else {
            Vec::new()
        };
        (settings, plugins)
    });
    let status = cirrove_service::status(&socket);
    let (settings, status, capabilities) =
        tokio::join!(settings, status, cirrove_service::capabilities(&socket));
    // One `recent` per mounted account. An older daemon answers with a
    // refusal, which is an empty list here, not an error: activity is an
    // extra, and a window must not go blank for want of it.
    let mut activity = Vec::new();
    if let Ok(status) = &status {
        for account in status.accounts.iter().filter(|a| a.mounted) {
            let request = cirrove_service::RecentRequest {
                label: account.label.clone(),
                limit: 8,
            };
            if let Ok(reply) = cirrove_service::recent(&socket, &request).await
                && reply.refusal.is_none()
            {
                activity.push((account.label.clone(), reply));
            }
        }
    }
    let (settings, plugins) =
        settings.unwrap_or_else(|_| (Err(SettingsFailure::WorkerUnavailable), Vec::new()));
    Snapshot {
        capabilities: capabilities.unwrap_or_default(),
        settings,
        plugins,
        status: status.map_err(ServiceFailure::from_error),
        activity,
    }
}

/// Lightweight form validation only. The daemon checks archive contents and routes.
pub fn native_import_fields_valid(
    archive: &std::path::Path,
    root: &str,
    parent: &str,
    name: &str,
) -> bool {
    native_import_source_fields_valid(
        archive,
        cirrove_service::native_import::PackageSourceLayout::Wrapped,
        Some(root),
        parent,
        name,
    )
}

/// Explicit source format choice; content validation still belongs to the daemon.
pub fn native_import_source_fields_valid(
    archive: &std::path::Path,
    layout: cirrove_service::native_import::PackageSourceLayout,
    root: Option<&str>,
    parent: &str,
    name: &str,
) -> bool {
    let component = |s: &str| {
        !s.is_empty()
            && s.len() <= 255
            && s != "."
            && s != ".."
            && !s
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    };
    archive.is_absolute()
        && !archive
            .components()
            .any(|p| matches!(p, std::path::Component::ParentDir))
        && component(name)
        && match (layout, root) {
            (cirrove_service::native_import::PackageSourceLayout::Wrapped, Some(root)) => {
                component(root)
                    && cirrove_core::upload::native_package_suffix(&root.to_ascii_lowercase())
                        .is_some()
                    && cirrove_core::upload::native_package_suffix(&root.to_ascii_lowercase())
                        == cirrove_core::upload::native_package_suffix(&name.to_ascii_lowercase())
            }
            (cirrove_service::native_import::PackageSourceLayout::FlatNumbers, None) => {
                name.to_ascii_lowercase().ends_with(".numbers")
            }
            (cirrove_service::native_import::PackageSourceLayout::FlatPages, None) => {
                name.to_ascii_lowercase().ends_with(".pages")
            }
            _ => false,
        }
        && parent.len() <= 4096
        && (parent.is_empty() || parent.split('/').all(component))
}

fn explain_pin_budget(budget: &cirrove_service::engine::PinBudget) -> Option<String> {
    if budget.cache_bytes == 0 {
        return None;
    }
    let mib = |b: u64| format!("{:.0}", b as f64 / (1024.0 * 1024.0));
    if budget.free_bytes == 0 {
        return Some(fill(
            &gettext(
                "Pinning has claimed all {} MiB it may use of a {} MiB cache. Unpin something, or raise cache_bytes for this account, before pinning more.",
            ),
            &[&mib(budget.pinnable_bytes), &mib(budget.cache_bytes)],
        ));
    }
    let tenths = budget.used_per_mille();
    Some(fill(
        &gettext(
            "Pinning holds {} of {} MiB it may use ({}.{}%), leaving {} MiB. The rest of the {} MiB cache stays available for ordinary reads.",
        ),
        &[
            &mib(budget.reserved_bytes),
            &mib(budget.pinnable_bytes),
            &(tenths / 10).to_string(),
            &(tenths % 10).to_string(),
            &mib(budget.free_bytes),
            &mib(budget.cache_bytes),
        ],
    ))
}

#[test]
fn older_services_still_check_sharepoint_permissions_but_skip_personal_previews() {
    let mut sample = crate::demo::snapshot().expect("synthetic accounts");
    sample
        .capabilities
        .capabilities
        .remove(cirrove_service::ONEDRIVE_PERSONAL_KEEP_BOTH_CHECK_CAPABILITY);
    let view = Overview::from_snapshot(sample);
    assert_eq!(
        view.accounts[0].check_copy_folders,
        Some(CopyFolderCheck::SharePointPermissions)
    );
    assert_eq!(view.accounts[1].check_copy_folders, None);
}

#[test]
fn icloud_keep_both_requires_service_capability_without_gating_other_providers_or_resolution_actions()
 {
    let build_snapshot = |with_capability: bool| {
        let mut sample = crate::demo::snapshot().expect("synthetic accounts");
        let onedrive_acc = &mut sample.settings.as_mut().expect("settings").accounts[0];
        onedrive_acc.access = cirrove_auth::AccessMode::ReadWrite;
        onedrive_acc.enabled = true;
        let onedrive_status = &mut sample.status.as_mut().expect("status").accounts[0];
        onedrive_status.enabled = true;
        onedrive_status.mounted = true;
        onedrive_status.writable_mount = Some(true);

        let icloud_acc = &mut sample.settings.as_mut().expect("settings").accounts[1];
        icloud_acc.registration = cirrove_auth::AppRegistration::ICloud;
        icloud_acc.identity.tenant_id.clear();
        icloud_acc.identity.graph_user_id.clear();
        icloud_acc.drive.id = "drive".into();
        icloud_acc.drive.name = "iCloud Drive".into();
        icloud_acc.drive.drive_type = "icloud_drive".into();
        icloud_acc.drive.web_url = "https://www.icloud.com/iclouddrive/".into();
        icloud_acc.root_id = "FOLDER::com.apple.CloudDocs::root".into();
        icloud_acc.access = cirrove_auth::AccessMode::ReadWrite;
        icloud_acc.enabled = true;
        let icloud_status = &mut sample.status.as_mut().expect("status").accounts[1];
        icloud_status.provider = "icloud".into();
        icloud_status.tenant.clear();
        icloud_status.drive_id = "drive".into();
        icloud_status.drive = "iCloud Drive".into();
        icloud_status.root_id = "FOLDER::com.apple.CloudDocs::root".into();
        icloud_status.enabled = true;
        icloud_status.mounted = true;
        icloud_status.writable_mount = Some(true);

        if !with_capability {
            sample
                .capabilities
                .capabilities
                .remove(cirrove_service::ICLOUD_KEEP_BOTH_CHECK_CAPABILITY);
        }
        Overview::from_snapshot(sample)
    };

    let legacy = build_snapshot(false);
    assert_eq!(legacy.accounts[0].provider_id, "onedrive");
    assert!(legacy.accounts[0].can_resolve_changes());
    assert!(legacy.accounts[0].can_keep_both_changes());

    assert_eq!(legacy.accounts[1].provider_id, "icloud");
    assert!(
        legacy.accounts[1].can_resolve_changes(),
        "Try again and Discard remain available via can_resolve_changes()"
    );
    assert!(
        !legacy.accounts[1].can_keep_both_changes(),
        "iCloud Keep both copies must be disabled when ICLOUD_KEEP_BOTH_CHECK_CAPABILITY is absent"
    );

    let current = build_snapshot(true);
    assert!(current.accounts[0].can_keep_both_changes());
    assert!(current.accounts[1].can_resolve_changes());
    assert!(
        current.accounts[1].can_keep_both_changes(),
        "iCloud Keep both copies must be enabled when ICLOUD_KEEP_BOTH_CHECK_CAPABILITY is advertised"
    );
}
