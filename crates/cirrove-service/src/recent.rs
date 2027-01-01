//! What changed lately, for a window and a tray to show.
//!
//! "Recent" means changes to content: files and folders that arrived, changed
//! or went away on the cloud side, and saves made locally that are on their
//! way or have arrived. Not files the user merely opened -- a mount stages
//! cache on every read, and a list of everything read would be a list of
//! everything.
//!
//! Remote changes are recorded as the delta feed delivers them, from the
//! second delta on: the first one lists the whole drive, which is a baseline
//! and not activity, and a re-baseline after a reset is the same. A bounded
//! ring, in memory, per account -- a restart forgets it, which is right for a
//! list whose only purpose is "what happened while I was looking away".
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

/// How many remote changes an account remembers.
pub const CAPACITY: usize = 200;

/// One thing that changed on the cloud side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteChange {
    pub at_unix: u64,
    pub id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub name: String,
    /// "file" or "folder".
    pub kind: String,
    #[serde(default)]
    pub size: u64,
    /// Gone from the cloud, rather than added or changed. The feed does not
    /// say which of those two an upsert is, and neither does this.
    #[serde(default)]
    pub removed: bool,
}

/// One save made locally, from the upload journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalChange {
    /// Exact saved generation for non-mutating recovery export.
    #[serde(default)]
    pub operation: Option<uuid::Uuid>,
    /// The journal's own order; larger is later.
    pub sequence: u64,
    /// The file's name, when the journal or the index knows it; the item id
    /// when neither does.
    pub name: String,
    /// For a replace, the item the save replaces; the daemon resolves it to
    /// the name above when the index knows it.
    #[serde(default)]
    pub item: Option<String>,
    /// The journal's state word: pending, uploading, uploaded, conflict, failed.
    pub state: String,
    #[serde(default)]
    pub size: u64,
    /// When it was saved, in unix seconds; `None` when the journal predates
    /// the field and genuinely does not know.
    #[serde(default)]
    pub saved_at: Option<u64>,
    /// Bytes the cloud has acknowledged of this save, of `size`.
    ///
    /// The journal has always recorded it -- an upload session resumes from it
    /// after a restart -- and nothing ever showed it, so a person saving a large
    /// file saw the word "uploading" for ten minutes with no way to tell a
    /// transfer that was moving from one that was stuck. Zero for a save that
    /// has not started and for one that went up in a single request, which is
    /// every small file.
    #[serde(default)]
    pub transferred: u64,
    /// Only available for classified failed replacements on new services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_failure: Option<crate::journal::ReplacementFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_failure: Option<crate::journal::CreationFailure>,
}

/// One change the daemon has given up on, named.
///
/// `stuck_changes` in status is a count, and a count is the smallest honest
/// thing a status can carry always -- it names no paths, so it costs no
/// privacy. But a person told that two changes were refused, and not which,
/// can do nothing about either. This is what stands behind the number, asked
/// for rather than pushed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StuckChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement_failure: Option<crate::journal::ReplacementFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_failure: Option<crate::journal::CreationFailure>,
    /// Sealed save identity, also available when newer saves have pushed
    /// this failure out of the recent list. Absent for namespace changes
    /// and on older services. A zero-byte save still has an explicit size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// What it was trying to do: "create folder", "move", "delete file",
    /// "delete folder".
    pub what: String,
    /// The name the change concerns.
    pub name: String,
    /// Where it is in the drive, when the index still knows; the name alone
    /// otherwise. A removal that succeeded locally may have taken its own
    /// path with it.
    #[serde(default)]
    pub path: Option<String>,
    /// The journal's word: conflict, failed, needs_review.
    pub state: String,
    /// What the cloud has instead, for a save it refused: the size and date of
    /// the version that is there now.
    ///
    /// A conflict is the cloud saying "somebody else got here first", and until
    /// this field existed it said only that. Deciding between your version and
    /// theirs without being told anything about theirs is not a decision, it is
    /// a guess. Empty for a change that is not about a file the index knows.
    #[serde(default)]
    pub instead: Option<String>,
}

#[derive(Default)]
pub struct RecentChanges(Mutex<VecDeque<RemoteChange>>);
impl RecentChanges {
    pub fn record(&self, change: RemoteChange) {
        if let Ok(mut ring) = self.0.lock() {
            if ring.len() == CAPACITY {
                ring.pop_front();
            }
            ring.push_back(change);
        }
    }
    /// The latest first, at most `limit`.
    pub fn list(&self, limit: usize) -> Vec<RemoteChange> {
        self.0
            .lock()
            .map(|ring| ring.iter().rev().take(limit).cloned().collect())
            .unwrap_or_default()
    }
    pub fn len(&self) -> usize {
        self.0.lock().map(|ring| ring.len()).unwrap_or(0)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn change(n: u64) -> RemoteChange {
        RemoteChange {
            at_unix: n,
            id: format!("item-{n}"),
            parent_id: None,
            name: format!("file-{n}"),
            kind: "file".into(),
            size: n,
            removed: false,
        }
    }

    #[test]
    fn the_ring_keeps_the_latest_and_lists_them_latest_first() {
        let recent = RecentChanges::default();
        for n in 0..(CAPACITY as u64 + 5) {
            recent.record(change(n));
        }
        assert_eq!(recent.len(), CAPACITY, "bounded");
        let listed = recent.list(3);
        assert_eq!(
            listed.iter().map(|c| c.at_unix).collect::<Vec<_>>(),
            vec![
                CAPACITY as u64 + 4,
                CAPACITY as u64 + 3,
                CAPACITY as u64 + 2
            ],
            "latest first, limited"
        );
        assert_eq!(recent.list(1000).len(), CAPACITY);
        assert_eq!(
            recent.list(1000).last().unwrap().at_unix,
            5,
            "the oldest five fell off the front"
        );
    }
}

pub(crate) type SavePlans = (Vec<(cirrove_core::Scope, SavePlan)>, [u8; 32]);

fn default_file_bytes() -> bool {
    true
}

/// One save that could be kept beside the remote version.
///
/// A create carries its own parent and name; a replace carries only the item it
/// was acting on, because that is all its intent holds. The caller resolves the
/// rest against the index, which is the only place that has one.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SavePlan {
    pub id: uuid::Uuid,
    pub item: Option<String>,
    pub parent: Option<String>,
    pub name: Option<String>,
    #[serde(default = "default_file_bytes")]
    pub file_bytes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_source: Option<(String, String)>,
}
