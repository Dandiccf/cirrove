//! Where a folder is, according to the metadata index and our own receipts.
//!
//! The index trails this journal: a folder created, renamed or moved here stays
//! unindexed, or indexed at its former place, until its next observation. An
//! exact completed receipt may fill that gap, for the folder itself and for any
//! ancestor. It never overrides an indexed absence or a place this journal did
//! not itself supersede. Every result is a local hint: adapters still check the
//! folder's identity, name and parent live before sending a mutation.
use super::*;
use crate::journal::{MutationRecord, MutationState};
use cirrove_core::mutation::MutationIntent;

const MAX_DEPTH: usize = 128;

type Place = (Option<String>, String);
fn place(node: &Node) -> Place {
    (node.parent_id.clone(), node.name.clone())
}
/// Whether the provider may already have received some of this operation. A
/// combined relocation can also be queued again between two of its steps.
fn dispatched(record: &MutationRecord) -> bool {
    match record.state {
        MutationState::Applying | MutationState::Verifying | MutationState::VerifyRequired => true,
        MutationState::Pending => record.prepared_item.is_some(),
        _ => false,
    }
}

/// The newest completed receipt for a folder this journal still presents.
struct Confirmed {
    node: Node,
    /// Places the completed operations moved it away from.
    superseded: Vec<Place>,
    /// A later relocation may already have reached the provider.
    moving: bool,
}
fn confirmed(
    journal: &UploadJournal,
    scope: &Scope,
    id: &str,
    own: Option<Uuid>,
) -> Result<(Option<Confirmed>, bool)> {
    let Some(object) = journal
        .namespace_by_remote(scope, id)
        .map_err(|_| UploadError::Uncertain)?
        .filter(|object| !object.unlinked && object.remote_owned && !object.follows_remote)
    else {
        return Ok((None, false));
    };
    let (Some(node), Some(mut operation)) = (object.remote, object.latest) else {
        return Ok((None, false));
    };
    let mut found = Confirmed {
        node,
        superseded: Vec::new(),
        moving: false,
    };
    let mut acknowledged = false;
    // Chains are short: a folder leaves the journal once it is idle.
    for _ in 0..MAX_DEPTH {
        let Ok(record) = journal.mutation(operation) else {
            break;
        };
        if record.request.scope != *scope {
            return Ok((None, false));
        }
        if !acknowledged && record.sequence > object.remote_sequence {
            found.moving |= Some(record.id) != own && dispatched(&record);
        } else {
            let exact = record.state == MutationState::Applied
                && record.receipt.as_ref().is_some_and(|receipt| {
                    record.request.accepts(receipt)
                        && (acknowledged
                            || matches!(receipt, MutationReceipt::Upsert(node) if *node == found.node))
                });
            if !exact || (!acknowledged && record.sequence != object.remote_sequence) {
                break;
            }
            acknowledged = true;
            if let MutationIntent::Relocate { before, parent, .. } = &record.request.intent {
                // A listing can also have caught a combined relocation midway.
                let temporary = folders::temporary_name(record.id);
                found.superseded.extend([
                    place(before),
                    (before.parent_id.clone(), temporary.clone()),
                    (Some(parent.clone()), temporary),
                ]);
            }
        }
        let Some(base) = record.base else { break };
        operation = base.predecessor;
    }
    let valid = found.node.id == id && found.node.kind == NodeKind::Folder;
    let moving = valid && found.moving;
    Ok(((acknowledged && valid).then_some(found), moving))
}

/// Nearest first, without the drive root.
pub(super) struct Chain {
    pub nodes: Vec<Node>,
    /// The folder itself is being relocated by another own operation.
    pub moving: bool,
}

#[cfg(test)]
std::thread_local! {
    static AFTER_FIRST_HOP: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Resolve one folder and every ancestor below the drive root, nearest first.
/// `own` is the operation being prepared; its own attempt is not a competitor.
pub(super) fn folder_chain(
    metadata: &std::path::Path,
    journal: &Mutex<UploadJournal>,
    scope: &Scope,
    id: &str,
    own: Option<Uuid>,
) -> Result<Chain> {
    // Lock the journal before pinning the metadata WAL read snapshot so any
    // handoff between the two can only make the metadata snapshot newer, while
    // every hop reads from one consistent SQLite snapshot.
    let journal = journal.lock().map_err(|_| UploadError::Uncertain)?;
    let store = Store::open(metadata).map_err(|_| UploadError::Uncertain)?;
    store
        .with_node_snapshot(|snapshot| folder_chain_on(snapshot, &journal, scope, id, own))
        .map_err(|_| UploadError::Uncertain)?
}

pub(super) fn folder_chain_on(
    snapshot: &cirrove_store::NodeSnapshot<'_>,
    journal: &UploadJournal,
    scope: &Scope,
    id: &str,
    own: Option<Uuid>,
) -> Result<Chain> {
    let mut chain: Vec<Node> = Vec::new();
    let mut moving = false;
    let mut id = id.to_owned();
    while id != ROOT_ID {
        if chain.len() == MAX_DEPTH || chain.iter().any(|node| node.id == id) {
            return Err(UploadError::Conflict);
        }
        let (receipt, folder_moving) = confirmed(journal, scope, &id, own)?;
        moving |= chain.is_empty() && folder_moving;
        let indexed = snapshot
            .node(scope, &id)
            .map_err(|_| UploadError::Uncertain)?;
        let node = match (indexed, receipt) {
            (Some(node), Some(receipt))
                if receipt.superseded.contains(&place(&node))
                    && node.kind == NodeKind::Folder
                    && !node.package
                    && node.target.is_none() =>
            {
                receipt.node
            }
            (Some(node), _) => node,
            (None, Some(receipt)) if never_indexed_on(snapshot, scope, &receipt.node)? => {
                receipt.node
            }
            (None, _) => return Err(UploadError::Conflict),
        };
        if node.id != id || node.kind != NodeKind::Folder || node.package || node.target.is_some() {
            return Err(UploadError::Invalid);
        }
        id = node.parent_id.clone().ok_or(UploadError::Conflict)?;
        chain.push(node);
        #[cfg(test)]
        if chain.len() == 1
            && let Some(hook) = AFTER_FIRST_HOP.with(|slot| slot.take())
        {
            hook();
        }
    }
    Ok(Chain {
        nodes: chain,
        moving,
    })
}

/// Distinguish "not observed yet" from a published absence within the same
/// pinned metadata snapshot.
pub(super) fn never_indexed_on(
    snapshot: &cirrove_store::NodeSnapshot<'_>,
    scope: &Scope,
    node: &Node,
) -> Result<bool> {
    snapshot
        .never_observed(scope, &node.id, ROOT_ID)
        .map_err(|_| UploadError::Uncertain)
}

impl ICloudWriteProvider {
    /// A durable plan captures its parent once, but can wait while this journal
    /// relocates that parent. Bring the captured folder forward through our own
    /// completed receipts, starting exactly at the captured place. A name or
    /// location changed by anyone else still ends as a conflict.
    pub(super) fn follow(&self, sequence: u64, captured: &Node) -> Result<Node> {
        let mut current = captured.clone();
        if captured.id == ROOT_ID {
            return Ok(current);
        }
        self.visit_mutations(sequence, |record| {
            if let MutationIntent::Relocate { before, .. } = &record.request.intent
                && before.id == current.id
                && place(before) == place(&current)
                && record.state == MutationState::Applied
                && let Some(receipt @ MutationReceipt::Upsert(node)) = &record.receipt
                && record.request.accepts(receipt)
            {
                current = node.clone();
            }
            false
        })?;
        Ok(current)
    }

    /// Several adapters bind the name of the folder they write into, and a
    /// staged replacement binds it across a whole handoff. Never relocate that
    /// folder underneath them. New uploads wait for a relocation in turn, see
    /// [`ICloudWriteProvider::parent`]; both sides publish their journal state
    /// before looking at the other, so at least one of them always waits.
    pub(super) fn folder_in_use(&self, folder: &str, own: Uuid) -> Result<bool> {
        let unsent = self
            .journal
            .lock()
            .map_err(|_| UploadError::Uncertain)?
            .unsent_work()
            .map_err(|_| UploadError::Uncertain)?;
        if unsent <= 1 {
            // Only the relocation itself.
            return Ok(false);
        }
        let receiving = self.visit_mutations(0, |record| {
            record.id != own
                && dispatched(record)
                && match &record.request.intent {
                    MutationIntent::CreateFolder { parent, .. } => parent == folder,
                    MutationIntent::Relocate { before, parent, .. } => {
                        parent == folder && before.parent_id.as_ref() != Some(parent)
                    }
                    _ => false,
                }
        })?;
        if receiving {
            return Ok(true);
        }
        let mut after = 0;
        loop {
            let journal = self.journal.lock().map_err(|_| UploadError::Uncertain)?;
            let page = journal
                .list(after, 256)
                .map_err(|_| UploadError::Uncertain)?;
            let Some(last) = page.last() else {
                return Ok(false);
            };
            after = last.sequence;
            for row in page {
                let started = match row.state {
                    UploadState::Uploading
                    | UploadState::VerifyRequired
                    | UploadState::Verifying => true,
                    UploadState::Pending => row.session_key.is_some(),
                    _ => false,
                };
                if !started || row.scope != self.scope {
                    continue;
                }
                let parent = match &row.intent {
                    UploadIntent::Create { parent, .. } => Some(parent.clone()),
                    // A replacement names only its item. An item without a known
                    // parent might be in this folder, so it counts as if it were.
                    UploadIntent::Replace { item, .. } => journal
                        .namespace_by_remote(&self.scope, item)
                        .map_err(|_| UploadError::Uncertain)?
                        .and_then(|object| object.remote)
                        .and_then(|node| node.parent_id),
                };
                if parent.is_none_or(|parent| parent == folder) {
                    return Ok(true);
                }
            }
        }
    }

    /// Read bounded pages, so no caller holds the journal for a whole history.
    /// Stops early when `visit` returns true.
    fn visit_mutations(
        &self,
        mut after: u64,
        mut visit: impl FnMut(&MutationRecord) -> bool,
    ) -> Result<bool> {
        loop {
            let page = self
                .journal
                .lock()
                .map_err(|_| UploadError::Uncertain)?
                .list_mutations(after, 256)
                .map_err(|_| UploadError::Uncertain)?;
            let Some(last) = page.last() else {
                return Ok(false);
            };
            after = last.sequence;
            if page
                .iter()
                .any(|record| record.request.scope == self.scope && visit(record))
            {
                return Ok(true);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::tests::{confirmed_unindexed_directory, enqueue, fixture, folder};
    use super::*;

    fn rename(p: &ICloudWriteProvider, object: Uuid, name: &str) -> Uuid {
        let mut journal = p.journal.lock().unwrap();
        let revision = journal.namespace_object(object).unwrap().revision;
        journal
            .relocate_namespace_item(object, revision, ROOT_ID.into(), name.into())
            .unwrap()
            .id
    }
    fn claim(p: &ICloudWriteProvider, operation: Uuid) -> MutationRecord {
        let claimed = p.journal.lock().unwrap().claim_mutation().unwrap().unwrap();
        assert_eq!(claimed.id, operation);
        claimed
    }
    /// Acknowledge a claimed relocation the way an adapter does.
    fn acknowledge(p: &ICloudWriteProvider, claimed: &MutationRecord, etag: &str) -> Node {
        let MutationIntent::Relocate {
            before,
            parent,
            name,
        } = &claimed.request.intent
        else {
            panic!("expected a relocation")
        };
        let node = Node {
            parent_id: Some(parent.clone()),
            name: name.clone(),
            etag: Some(etag.into()),
            ..before.clone()
        };
        p.journal
            .lock()
            .unwrap()
            .acknowledge_mutation(
                claimed.id,
                claimed.attempt.unwrap(),
                MutationReceipt::Upsert(node.clone()),
            )
            .unwrap();
        node
    }

    /// A queued rename has sent nothing, so the confirmed place still holds. Once
    /// it may have reached the provider, neither name can be relied upon.
    #[tokio::test]
    async fn queued_rename_keeps_the_confirmed_place_until_it_is_dispatched() {
        let (_temp, p) = fixture();
        let (owner, parent) = confirmed_unindexed_directory(&p);
        let operation = rename(&p, owner, "Renamed parent");
        assert_eq!(p.parent(&parent.id).await.unwrap(), parent);

        let claimed = claim(&p, operation);
        let (_, moving) = p.resolve_folder(&parent.id, None, None).await.unwrap();
        assert!(moving);
        assert!(matches!(
            p.parent_excluding(&parent.id, None, None).await,
            Err(UploadError::Uncertain)
        ));
        // The operation itself still prepares from the confirmed place.
        let own = p.parent_excluding(&parent.id, None, Some(operation)).await;
        assert_eq!(own.unwrap(), parent);

        let renamed = acknowledge(&p, &claimed, "renamed-version");
        assert_eq!(p.parent(&parent.id).await.unwrap(), renamed);
    }

    #[tokio::test]
    async fn initially_indexed_folder_reports_moving_during_its_first_dispatched_rename() {
        let (_temp, p) = fixture();
        let parent = folder(ROOT_ID);
        Store::open(&p.metadata)
            .unwrap()
            .observe_node(&p.scope, &parent)
            .unwrap();
        let owner = p
            .journal
            .lock()
            .unwrap()
            .observe_namespace_file(p.scope.clone(), parent.clone())
            .unwrap()
            .id;
        let operation = rename(&p, owner, "Renamed indexed parent");
        assert_eq!(p.parent(&parent.id).await.unwrap(), parent);

        let claimed = claim(&p, operation);
        let (_, moving) = p.resolve_folder(&parent.id, None, None).await.unwrap();
        assert!(
            moving,
            "initially indexed folder lost moving flag during first dispatched rename"
        );
        assert!(matches!(
            p.parent_excluding(&parent.id, None, None).await,
            Err(UploadError::Uncertain)
        ));
        let own = p.parent_excluding(&parent.id, None, Some(operation)).await;
        assert_eq!(own.unwrap(), parent);

        let renamed = acknowledge(&p, &claimed, "renamed-version");
        assert_eq!(p.parent(&parent.id).await.unwrap(), renamed);
    }

    /// Only the exact place our receipt replaced is outdated metadata.
    #[tokio::test]
    async fn receipts_supersede_their_own_former_place_and_nothing_else() {
        let (_temp, p) = fixture();
        let (owner, parent) = confirmed_unindexed_directory(&p);
        let mut store = Store::open(&p.metadata).unwrap();
        store.observe_node(&p.scope, &parent).unwrap();
        let claimed = claim(&p, rename(&p, owner, "Renamed parent"));
        let renamed = acknowledge(&p, &claimed, "renamed-version");
        assert_eq!(p.parent(&parent.id).await.unwrap(), renamed);

        let elsewhere = Node {
            name: "Renamed on another device".into(),
            etag: Some("foreign-version".into()),
            ..parent.clone()
        };
        store.observe_node(&p.scope, &elsewhere).unwrap();
        assert_eq!(p.parent(&parent.id).await.unwrap(), elsewhere);

        store
            .observe_node(
                &p.scope,
                &Node {
                    package: true,
                    ..parent.clone()
                },
            )
            .unwrap();
        assert!(p.parent(&parent.id).await.is_err());
    }

    /// A create checkpoint outlives a rename of its folder, but only our own.
    #[tokio::test]
    async fn saved_create_follows_its_folder_through_our_own_receipts_only() {
        let (_temp, p) = fixture();
        let (owner, parent) = confirmed_unindexed_directory(&p);
        let (operation, request) = enqueue(&p, &parent.id);
        let UploadStep::Prepared(saved) = p
            .begin_upload_for_operation(&operation, &request, &CancellationToken::new())
            .await
            .unwrap()
        else {
            panic!("create must checkpoint before provider contact");
        };
        let claimed = claim(&p, rename(&p, owner, "Renamed parent"));
        let (unchanged, _) = p.restore(&operation, &request, &saved).unwrap();
        assert_eq!(unchanged.parent, parent);
        let renamed = acknowledge(&p, &claimed, "renamed-version");
        let (followed, _) = p.restore(&operation, &request, &saved).unwrap();
        assert_eq!(followed.parent, renamed);

        // A captured place our operations never started from is left alone, so
        // the adapter's live check reports the conflict.
        let foreign = Node {
            name: "Renamed on another device".into(),
            ..parent
        };
        assert_eq!(p.follow(0, &foreign).unwrap(), foreign);
    }

    #[tokio::test]
    async fn folder_is_in_use_only_while_a_dispatched_upload_writes_into_it() {
        let (_temp, p) = fixture();
        let parent = folder(ROOT_ID);
        Store::open(&p.metadata)
            .unwrap()
            .observe_node(&p.scope, &parent)
            .unwrap();
        let (_, _) = enqueue(&p, &parent.id);
        let (_, _) = enqueue(&p, ROOT_ID);
        let own = Uuid::new_v4();
        assert!(!p.folder_in_use(&parent.id, own).unwrap());
        p.journal.lock().unwrap().claim_next().unwrap().unwrap();
        assert!(p.folder_in_use(&parent.id, own).unwrap());
        assert!(
            !p.folder_in_use("FOLDER::com.apple.CloudDocs::other", own)
                .unwrap()
        );
    }

    #[test]
    fn folder_chain_uses_one_consistent_metadata_snapshot_across_hops() {
        let (_temp, p) = fixture();
        let mut forbidden = folder(ROOT_ID);
        forbidden.id = "FOLDER::com.apple.CloudDocs::forbidden".into();
        forbidden.name = "Deck.key".into();
        forbidden.package = true;

        let mut mid = folder(&forbidden.id);
        mid.id = "FOLDER::com.apple.CloudDocs::mid".into();
        mid.name = "Mid".into();

        let mut child = folder(&mid.id);
        child.id = "FOLDER::com.apple.CloudDocs::child".into();
        child.name = "Child".into();

        // State 1: Child -> Mid -> Deck.key (package) -> ROOT_ID (forbidden).
        {
            let mut store = Store::open(&p.metadata).unwrap();
            store.observe_node(&p.scope, &forbidden).unwrap();
            store.observe_node(&p.scope, &mid).unwrap();
            store.observe_node(&p.scope, &child).unwrap();
        }

        // Between hop 1 (reading Child) and hop 2 (reading Mid), a concurrent
        // writer commits State 2: Child -> Deck.key (package) and Mid -> ROOT_ID.
        // Neither State 1 nor State 2 allows Child, so stitching Child@State1 with
        // Mid@State2 must never produce a permitted chain.
        let metadata = p.metadata.clone();
        let scope = p.scope.clone();
        let child_under_pkg = Node {
            parent_id: Some(forbidden.id.clone()),
            ..child.clone()
        };
        let mid_under_root = Node {
            parent_id: Some(ROOT_ID.into()),
            ..mid
        };
        AFTER_FIRST_HOP.with(|slot| {
            slot.set(Some(Box::new(move || {
                let mut store = Store::open(&metadata).unwrap();
                store.observe_node(&scope, &child_under_pkg).unwrap();
                store.observe_node(&scope, &mid_under_root).unwrap();
            })));
        });

        let outcome = folder_chain(&p.metadata, &p.journal, &p.scope, &child.id, None);
        assert!(
            matches!(outcome, Err(UploadError::Invalid)),
            "inconsistent multi-hop snapshot accepted forbidden package ancestry"
        );
    }
}
