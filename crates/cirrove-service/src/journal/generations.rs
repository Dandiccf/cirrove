//! A later local edit follows a confirmed receipt, including intervening renames.
use super::*;
use cirrove_core::mutation::{MutationIntent, MutationReceipt, MutationRequest};
use rusqlite::Transaction;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WriteBase {
    pub predecessor: Uuid,
    pub resolved: bool,
}
/// Kept for callers of the initial upload-only generation API.
pub type UploadBase = WriteBase;

pub(super) fn migrate(db: &mut Connection, version: u32) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS upload_successor
        ON uploads(json_extract(body,'$.base.predecessor'))
        WHERE json_type(body,'$.base.predecessor')='text';",
    )?;
    tx.pragma_update(None, "user_version", version.max(4))?;
    tx.commit()?;
    Ok(())
}

pub(super) fn migrate_dependencies(db: &mut Connection, version: u32) -> Result<()> {
    if version >= 6 {
        // Missing lineage in an already migrated journal is corruption, not an
        // invitation to rebuild only part of its causal relationships.
        db.prepare("SELECT predecessor,successor FROM write_successors LIMIT 0")?;
        return Ok(());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS write_successors (
        predecessor TEXT PRIMARY KEY, successor TEXT NOT NULL UNIQUE);
        INSERT OR IGNORE INTO write_successors
        SELECT json_extract(body,'$.base.predecessor'),id FROM uploads
        WHERE json_type(body,'$.base.predecessor')='text';",
    )?;
    tx.pragma_update(None, "user_version", 6)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn insert_dependency(
    tx: &Transaction<'_>,
    id: Uuid,
    sequence: u64,
    base: Option<&WriteBase>,
) -> Result<()> {
    let Some(base) = base else { return Ok(()) };
    let previous: Option<i64> = tx
        .query_row(
            "SELECT sequence FROM write_queue WHERE id=?1",
            [base.predecessor.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    if base.resolved
        || !previous.is_some_and(|previous| previous > 0 && (previous as u64) < sequence)
    {
        return Err(JournalError::Stale);
    }
    if tx.execute(
        "INSERT OR IGNORE INTO write_successors(predecessor,successor) VALUES(?1,?2)",
        params![base.predecessor.to_string(), id.to_string()],
    )? != 1
    {
        return Err(JournalError::Stale);
    }
    Ok(())
}

pub(super) enum Operation {
    Upload(UploadRecord),
    Mutation(MutationRecord),
}
impl Operation {
    pub(super) fn scope(&self) -> &Scope {
        match self {
            Self::Upload(r) => &r.scope,
            Self::Mutation(r) => &r.request.scope,
        }
    }
    pub(super) fn sequence(&self) -> u64 {
        match self {
            Self::Upload(r) => r.sequence,
            Self::Mutation(r) => r.sequence,
        }
    }
    fn kind(&self) -> Option<NodeKind> {
        match self {
            Self::Upload(_) => Some(NodeKind::File),
            Self::Mutation(r) => match &r.request.intent {
                MutationIntent::CreateFolder { .. } => Some(NodeKind::Folder),
                MutationIntent::Relocate { before, .. } => Some(before.kind.clone()),
                // A removal leaves no node behind, so it contributes no kind to
                // the generation, folders included.
                MutationIntent::RemoveFile { .. }
                | MutationIntent::RemoveFolder { .. }
                | MutationIntent::TrashNativeDocument { .. } => None,
            },
        }
    }
    pub(super) fn confirmed_node(&self) -> Option<Node> {
        match self {
            Self::Upload(r) if r.state == UploadState::Uploaded => r.remote.clone(),
            Self::Mutation(r) if r.state == MutationState::Applied => match &r.receipt {
                Some(receipt @ MutationReceipt::Upsert(node)) if r.request.accepts(receipt) => {
                    Some(node.clone())
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl UploadJournal {
    pub(super) fn operation(&self, id: Uuid) -> Result<Operation> {
        match self.get(id) {
            Ok(r) => Ok(Operation::Upload(r)),
            Err(JournalError::Missing) => self.mutation(id).map(Operation::Mutation),
            Err(e) => Err(e),
        }
    }
    /// Resolve the provider item identity that a future edit or namespace
    /// change on `object` will act upon once preceding local operations settle.
    ///
    /// During an unacknowledged atomic replacement, `object.remote` still holds
    /// the old source stream (or `None` for a new local temporary file) while
    /// `object.latest` already targets the destination chain.
    pub(crate) fn target_remote_id(&self, object: &NamespaceObject) -> Result<Option<String>> {
        let Some(mut current) = object.latest else {
            return Ok(object.remote.as_ref().map(|node| node.id.clone()));
        };
        for _ in 0..10_000 {
            let op = self.operation(current)?;
            if op.scope() != &object.scope {
                return Err(JournalError::Corrupt);
            }
            if let Some(confirmed) = op.confirmed_node() {
                return Ok(Some(confirmed.id));
            }
            let base = match &op {
                Operation::Upload(record) => record.base.as_ref(),
                Operation::Mutation(record) => record.base.as_ref(),
            };
            if let Some(base) = base
                && !base.resolved
            {
                current = base.predecessor;
                continue;
            }
            return Ok(match op {
                Operation::Upload(record) => match record.intent {
                    UploadIntent::Create { .. } => None,
                    UploadIntent::Replace { item, .. } => Some(item),
                },
                Operation::Mutation(record) => record
                    .request
                    .intent
                    .before()
                    .map(|before| before.id.clone()),
            });
        }
        Err(JournalError::Corrupt)
    }
    pub(super) fn ensure_successor_free(&self, predecessor: Uuid) -> Result<()> {
        self.operation(predecessor)?;
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM write_successors WHERE predecessor=?1)",
            [predecessor.to_string()],
            |r| r.get(0),
        )?;
        if exists {
            Err(JournalError::Stale)
        } else {
            Ok(())
        }
    }
    pub(super) fn upload_intent_after(&self, predecessor: Uuid) -> Result<(Scope, UploadIntent)> {
        match self.operation(predecessor)? {
            Operation::Upload(r) if r.representation.is_file_bytes() => Ok((r.scope, r.intent)),
            Operation::Upload(_) => Err(JournalError::Intent),
            Operation::Mutation(r) => match r.request.intent {
                MutationIntent::Relocate { before, .. } if before.kind == NodeKind::File => Ok((
                    r.request.scope,
                    // This is a pending plan. Eligibility always requires rebinding
                    // to the preceding validated receipt before any provider call.
                    UploadIntent::Replace {
                        item: before.id,
                        expected_etag: before
                            .etag
                            .unwrap_or_else(|| "cirrove-pending-receipt".into()),
                    },
                )),
                _ => Err(JournalError::Intent),
            },
        }
    }
    /// Seal a newer save after a save or file relocation. A conflict retains and
    /// blocks the linear chain; only a confirmed receipt supplies its remote base.
    pub fn enqueue_after(&mut self, predecessor: Uuid, bytes: impl Read) -> Result<UploadRecord> {
        self.enqueue_after_all(predecessor, &[], bytes)
    }
    /// Use one confirmed content base, while also waiting for operations on other
    /// objects. Atomic replacement needs both sides' earlier changes to finish;
    /// an ordering prerequisite must never substitute its identity or ETag.
    pub fn enqueue_after_all(
        &mut self,
        predecessor: Uuid,
        prerequisites: &[Uuid],
        bytes: impl Read,
    ) -> Result<UploadRecord> {
        let (scope, intent) = self.upload_intent_after(predecessor)?;
        self.ensure_successor_free(predecessor)?;
        self.enqueue_generation(
            scope,
            intent,
            WriteOrder {
                base: Some(WriteBase {
                    predecessor,
                    resolved: false,
                }),
                prerequisites: prerequisites.to_vec(),
            },
            None,
            bytes,
        )
    }

    pub(super) fn validate_mutation_base(
        &self,
        predecessor: Uuid,
        request: &MutationRequest,
    ) -> Result<()> {
        let previous = self.operation(predecessor)?;
        if matches!(&previous, Operation::Upload(row) if !row.representation.is_file_bytes()) {
            return Err(JournalError::Intent);
        }
        if previous.scope() != &request.scope || request.scope.account != self.account {
            return Err(JournalError::Account);
        }
        let before = request.intent.before().ok_or(JournalError::Intent)?;
        if previous.kind().as_ref() != Some(&before.kind) || before.target.is_some() {
            return Err(JournalError::Intent);
        }
        // A newly created local file does not have an ETag yet. Validate the
        // local shape/destination, then replace the source from its receipt at claim.
        //
        // `RemoveFolder` is deliberately absent, and this was tried. Chaining a
        // folder removal to its own creation receipt fails against Graph: the
        // eTag a folder carries in its create response is not the one it has a
        // moment later, so the conditional DELETE loses its precondition and the
        // removal lands in `Conflict` -- after `rmdir` has already told the
        // caller it succeeded. Measured on a live drive: fourteen of fourteen
        // chained folder removals conflicted, five of five unchained ones
        // applied. `Writeback::rmdir` refuses the window with `EBUSY` instead,
        // which is the honest answer, and `a_folder_removal_cannot_be_chained_to_its_own_creation`
        // holds the reason here.
        let mut preview = request.clone();
        let source = match &mut preview.intent {
            MutationIntent::Relocate { before, .. } | MutationIntent::RemoveFile { before } => {
                before
            }
            _ => return Err(JournalError::Intent),
        };
        source.etag = Some("cirrove-pending-receipt".into());
        preview.validate().map_err(|_| JournalError::Intent)
    }

    pub(super) fn resolve_ready_generations(&mut self) -> Result<bool> {
        let destinations = self.resolve_ready_destinations()?;
        // Resolve a bounded batch across both operation kinds before allowing
        // either worker to claim. A newly assigned ID must reserve its resources
        // before any younger independent-looking operation can overtake it.
        let ready = "SELECT 'upload' AS kind,u.id,u.sequence AS sequence FROM uploads u JOIN write_queue p
            ON p.id=json_extract(u.body,'$.base.predecessor')
            WHERE u.state IN ('pending','preparing') AND p.complete=1 AND json_extract(u.body,'$.base.resolved')=0
            UNION ALL
            SELECT 'mutation' AS kind,m.id,m.sequence AS sequence FROM mutations m JOIN write_queue p
            ON p.id=json_extract(m.body,'$.base.predecessor')
            WHERE m.state='pending' AND p.complete=1 AND json_extract(m.body,'$.base.resolved')=0";
        let rows = {
            let mut query = self
                .db
                .prepare(&format!("{ready} ORDER BY sequence LIMIT 256"))?;
            query
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (kind, id) in rows {
            let id = Uuid::parse_str(&id).map_err(|_| JournalError::Corrupt)?;
            if kind == "upload" {
                self.resolve_upload(id)?;
            } else {
                self.resolve_mutation(id)?;
            }
        }
        let waiting: bool = self
            .db
            .query_row(&format!("SELECT EXISTS({ready})"), [], |r| r.get(0))?;
        Ok(destinations && !waiting)
    }
    /// The exact completed source already used to resolve this upload intent.
    /// A provider may need it before a metadata refresh indexes a new remote ID.
    pub(crate) fn confirmed_upload_base(&self, id: Uuid) -> Result<Option<Node>> {
        let record = self.get(id)?;
        let Some(base) = record.base.as_ref() else {
            return Ok(None);
        };
        if !base.resolved {
            return Err(JournalError::Stale);
        }
        if package_replacement::original(&record.representation).is_some() {
            return working::native::successors::confirmed_base(self, &record).map(Some);
        }
        let node = self
            .base_node(base, &record.scope, record.sequence)?
            .ok_or(JournalError::Stale)?;
        if node.kind != NodeKind::File
            || node.package
            || node.target.is_some()
            || !matches!(&record.intent, UploadIntent::Replace { item, expected_etag }
                if item == &node.id && Some(expected_etag) == node.etag.as_ref())
        {
            return Err(JournalError::Stale);
        }
        Ok(Some(node))
    }

    pub(crate) fn confirmed_replace_source(
        &self,
        record: &UploadRecord,
    ) -> Option<(String, String)> {
        if !record.representation.is_file_bytes() {
            return None;
        }
        let UploadIntent::Replace { item, .. } = &record.intent else {
            return None;
        };
        let valid_file = |node: &Node| -> Option<(String, String)> {
            if &node.id != item
                || node.kind != NodeKind::File
                || node.package
                || node.target.is_some()
                || node.name.is_empty()
            {
                return None;
            }
            let raw_parent = node.parent_id.as_deref().filter(|p| !p.is_empty())?;
            let parent = self
                .provider_parent(&record.scope, raw_parent)
                .ok()
                .filter(|p| !p.is_empty())?;
            Some((parent, node.name.clone()))
        };
        if let Some(base) = self.confirmed_upload_base(record.id).ok().flatten()
            && let Some(found) = valid_file(&base)
        {
            return Some(found);
        }
        if let Some(original) = record
            .identity_handoff
            .as_ref()
            .and_then(|reservation| reservation.metadata_original())
            && let Some(found) = valid_file(original)
        {
            return Some(found);
        }
        if let Some(object) = self.namespace_for_operation(record.id).ok().flatten() {
            if let Some(remote) = object.remote.as_ref()
                && let Some(found) = valid_file(remote)
            {
                return Some(found);
            }
            if let Some(working_id) = object.working_file
                && let Ok(working) = self.working_file(working_id)
                && let Some(initial) = working.initial_remote.as_ref()
                && let Some(found) = valid_file(initial)
            {
                return Some(found);
            }
        }
        None
    }

    /// A sealed ordinary stream's receipt can authorize its exact successor
    /// removal or relocation before the metadata index sees it.
    /// This supplies identity authority only; the provider still verifies the
    /// indexed parent chain and the current remote revision independently.
    pub(crate) fn confirmed_file_mutation_base(
        &self,
        id: Uuid,
        request: &MutationRequest,
    ) -> Result<Option<Node>> {
        let (sequence, state, body): (i64, String, String) = self
            .db
            .query_row(
                "SELECT sequence,state,body FROM mutations WHERE id=?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(JournalError::Missing)?;
        let mutation: MutationRecord = serde_json::from_str(&body)?;
        if mutation.id != id
            || sequence <= 0
            || sequence as u64 != mutation.sequence
            || mutation.request != *request
            || request.scope.account != self.account
            || request.validate().is_err()
        {
            return Err(JournalError::Stale);
        }
        let (before, unlinked) = match &request.intent {
            MutationIntent::RemoveFile { before } => (before, true),
            MutationIntent::Relocate { before, .. } => (before, false),
            _ => return Ok(None),
        };
        let Some(base) = &mutation.base else {
            return Ok(None);
        };
        let phase_matches = match mutation.state {
            MutationState::Pending => state == "pending" && mutation.attempt.is_none(),
            MutationState::Applying => state == "applying" && mutation.attempt.is_some(),
            _ => false,
        };
        if !phase_matches
            || !base.resolved
            || !mutation.local_ready
            || mutation.prepared_item.is_some()
            || mutation.receipt.is_some()
            || mutation.verified_content.is_some()
            || before.kind != NodeKind::File
            || before.package
            || before.target.is_some()
            || before.content_revision().is_none()
        {
            return Err(JournalError::Stale);
        }
        let (upload_sequence, upload_state, body): (i64, String, String) = self
            .db
            .query_row(
                "SELECT sequence,state,body FROM uploads WHERE id=?1",
                [base.predecessor.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(JournalError::Stale)?;
        let upload: UploadRecord = serde_json::from_str(&body)?;
        if upload.id != base.predecessor
            || upload_sequence <= 0
            || upload_sequence as u64 != upload.sequence
            || upload.sequence >= mutation.sequence
            || upload_state != "uploaded"
            || upload.state != UploadState::Uploaded
            || upload.scope != request.scope
            || !upload.representation.is_file_bytes()
            || upload.intent.validate().is_err()
            || upload.base.as_ref().is_some_and(|base| !base.resolved)
            || upload.package_completion.is_some()
            || upload.attempt.is_some()
            || upload.remote.as_ref() != Some(before)
            || upload.size != before.size
            || upload.transferred_bytes != upload.size
            || (upload.identity_handoff.is_none()
                && !match &upload.intent {
                    UploadIntent::Create { parent, name } => {
                        before.parent_id.as_ref() == Some(parent) && &before.name == name
                    }
                    UploadIntent::Replace { item, .. } => &before.id == item,
                })
            || (upload.identity_handoff.is_some()
                && upload
                    .ordinary_handoff_receipt()
                    .is_none_or(|(current, _)| current != before))
        {
            return Err(JournalError::Stale);
        }
        if unlinked
            && let Some(confirmed) =
                self.confirmed_atomic_cleanup_base(&mutation, &upload, before)?
        {
            return Ok(Some(confirmed));
        }
        let owner = self
            .namespace_for_operation(id)?
            .ok_or(JournalError::Stale)?;
        let working_id = upload.working_file.ok_or(JournalError::Stale)?;
        if owner.scope != request.scope
            || owner.unlinked != unlinked
            || owner.follows_remote
            || !owner.remote_owned
            || owner.native_archive.is_some()
            || (unlinked && owner.latest != Some(id))
            || owner.remote.as_ref() != Some(before)
            || owner.remote_sequence != upload.sequence
            || owner.working_file != Some(working_id)
            || mutation.working_file != Some(working_id)
            || owner.node.kind != NodeKind::File
            || owner.node.package
            || owner.node.target.is_some()
        {
            return Err(JournalError::Stale);
        }
        let working = self.working_file(working_id)?;
        if working.id != working_id
            || working.native
            || working.scope != request.scope
            || working.unlinked != unlinked
            || working.latest != owner.latest
            || working.node != owner.node
        {
            return Err(JournalError::Stale);
        }
        // Local saves can advance both heads while a relocation waits for
        // its direct predecessor. Follow only incomplete, ordered successors
        // on this stream. No newer receipt may have reached this owner.
        let bound: bool = self.db.query_row(
            "WITH RECURSIVE descendants(id,sequence) AS (
                 SELECT ?2,?5
                 UNION ALL
                 SELECT q.id,q.sequence FROM descendants d
                 JOIN write_successors s ON s.predecessor=d.id
                 JOIN write_queue q ON q.id=s.successor AND q.sequence>d.sequence AND q.complete=0
                 JOIN namespace_operations n ON n.operation=q.id AND n.object=?3
                 LEFT JOIN uploads u ON u.id=q.id AND u.sequence=q.sequence
                 LEFT JOIN mutations m ON m.id=q.id AND m.sequence=q.sequence
                 WHERE json_extract(coalesce(u.body,m.body),'$.working_file')=?6
                   AND json_extract(coalesce(u.body,m.body),'$.base.predecessor')=d.id
             )
             SELECT EXISTS(SELECT 1 FROM descendants WHERE id=?7)
             AND NOT EXISTS(SELECT 1 FROM namespace_operations n JOIN write_queue q ON q.id=n.operation
                            WHERE n.object=?3 AND q.sequence>?4 AND q.complete=1)
             AND EXISTS(SELECT 1 FROM write_successors WHERE predecessor=?1 AND successor=?2)
             AND (SELECT count(*) FROM namespace_operations
                  WHERE operation IN (?1,?2) AND object=?3)=2
             AND EXISTS(SELECT 1 FROM namespace_objects WHERE id=?3)
             AND EXISTS(SELECT 1 FROM write_queue WHERE id=?1 AND sequence=?4 AND complete=1)
             AND EXISTS(SELECT 1 FROM write_queue WHERE id=?2 AND sequence=?5 AND complete=0)
             AND NOT EXISTS(SELECT 1 FROM file_replacements
                  WHERE id IN (?1,?2) OR cleanup IN (?1,?2) OR source=?3 OR victim=?3)
             AND NOT EXISTS(SELECT 1 FROM native_working_operations
                  WHERE operation IN (?1,?2) OR owner=?3 OR working=?6)
             AND NOT EXISTS(SELECT 1 FROM native_working_heads
                  WHERE working=?6 OR json_extract(body,'$.owner')=?3)
             AND NOT EXISTS(SELECT 1 FROM native_working_bindings WHERE working=?6)
             AND NOT EXISTS(SELECT 1 FROM native_temporary_streams WHERE working=?6 OR owner=?3)
             AND NOT EXISTS(SELECT 1 FROM native_detached_streams WHERE working=?6 OR owner=?3)",
            params![
                upload.id.to_string(),
                id.to_string(),
                owner.id.to_string(),
                upload_sequence,
                sequence,
                working_id.to_string(),
                owner.latest.map(|latest| latest.to_string()),
            ],
            |row| row.get(0),
        )?;
        if !bound {
            return Err(JournalError::Stale);
        }
        Ok(Some(before.clone()))
    }

    /// A completed atomic takeover separately owns its old temporary source.
    /// That cleanup has no working stream: its exact historical source receipt
    /// and completed target are the authority, even after the visible owner retires.
    fn confirmed_atomic_cleanup_base(
        &self,
        remove: &MutationRecord,
        source: &UploadRecord,
        before: &Node,
    ) -> Result<Option<Node>> {
        let row: Option<(String, String, String, String, String)> = self
            .db
            .query_row(
                "SELECT id,source,victim,cleanup,body FROM file_replacements WHERE cleanup=?1",
                [remove.id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, source_id, victim_id, cleanup_id, body)) = row else {
            return Ok(None);
        };
        let replacement: ReplacementRecord = serde_json::from_str(&body)?;
        let roles = [
            replacement.source,
            replacement.victim,
            replacement.cleanup_object,
        ];
        if id != replacement.id.to_string()
            || source_id != replacement.source.to_string()
            || victim_id != replacement.victim.to_string()
            || cleanup_id != replacement.cleanup.to_string()
            || replacement.cleanup != remove.id
            || replacement.id == source.id
            || replacement.id == remove.id
            || source.id == remove.id
            || roles.iter().collect::<std::collections::HashSet<_>>().len() != roles.len()
            || !replacement.local_ready
            || !replacement.remote_applied
            || replacement.rescued_as.is_some()
            || remove.working_file.is_some()
        {
            return Err(JournalError::Stale);
        }
        let (sequence, state, body): (i64, String, String) = self
            .db
            .query_row(
                "SELECT sequence,state,body FROM uploads WHERE id=?1",
                [replacement.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(JournalError::Stale)?;
        let target: UploadRecord = serde_json::from_str(&body)?;
        let Some((current, backup)) = target.ordinary_handoff_receipt() else {
            return Err(JournalError::Stale);
        };
        let owner = self.namespace_object(replacement.source)?;
        let victim = self.namespace_object(replacement.victim)?;
        let cleanup = self.namespace_object(replacement.cleanup_object)?;
        let original = victim.remote.as_ref().ok_or(JournalError::Stale)?;
        let UploadIntent::Replace {
            item,
            expected_etag,
        } = &target.intent
        else {
            return Err(JournalError::Stale);
        };
        let mut expected_cleanup = before.clone();
        expected_cleanup.id = format!("local-{}", replacement.cleanup_object);
        if target.id != replacement.id
            || sequence <= 0
            || sequence as u64 != target.sequence
            || state != "uploaded"
            || target.state != UploadState::Uploaded
            || target.sequence <= source.sequence
            || target.sequence >= remove.sequence
            || target.scope != remove.request.scope
            || !target.representation.is_file_bytes()
            || target.intent.validate().is_err()
            || target.sha256.len() != 64
            || !target
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || target.attempt.is_some()
            || target.package_completion.is_some()
            || target.base.as_ref().is_some_and(|base| !base.resolved)
            || target.transferred_bytes != target.size
            || target.size != source.size
            || target.sha256 != source.sha256
            || target.working_file != source.working_file
            || current.id == before.id
            || backup.id == before.id
            || item != &original.id
            || Some(expected_etag) != original.etag.as_ref()
            || backup.id != original.id
            || backup.size != original.size
            || original.kind != NodeKind::File
            || original.package
            || original.target.is_some()
            || current.name != victim.node.name
            || !identity_handoff::confirmed_parent_route(
                &self.db,
                &target.scope,
                victim.node.parent_id.as_deref(),
                current.parent_id.as_deref(),
            )?
            || source.identity_handoff.as_ref().is_some_and(|r| {
                r.atomic_source
                    .is_some_and(|target| target != replacement.id)
            })
            || target
                .identity_handoff
                .as_ref()
                .is_none_or(|r| r.atomic_source.is_some())
            || owner.id != replacement.source
            || victim.id != replacement.victim
            || cleanup.id != replacement.cleanup_object
            || owner.scope != target.scope
            || victim.scope != target.scope
            || cleanup.scope != target.scope
            || owner.node.kind != NodeKind::File
            || owner.node.package
            || owner.node.target.is_some()
            || victim.node.kind != NodeKind::File
            || victim.node.package
            || victim.node.target.is_some()
            || owner.native_archive.is_some()
            || victim.native_archive.is_some()
            || cleanup.native_archive.is_some()
            || !victim.unlinked
            || victim.remote_owned
            || !cleanup.unlinked
            || !cleanup.remote_owned
            || cleanup.follows_remote
            || cleanup.revision != 1
            || cleanup.working_file.is_some()
            || cleanup.latest != Some(remove.id)
            || cleanup.remote.as_ref() != Some(before)
            || cleanup.remote_sequence != source.sequence
            || cleanup.node != expected_cleanup
            || cleanup.names != owner.names
        {
            return Err(JournalError::Stale);
        }
        // Preserve the source-before route independently of the destination.
        // A cross-directory takeover changes the visible owner, not this receipt.
        let source_original = self.confirmed_upload_base(source.id)?;
        if let Some(original) = &source_original {
            if original.kind != NodeKind::File
                || original.package
                || original.target.is_some()
                || original.name != before.name
                || original.parent_id != before.parent_id
            {
                return Err(JournalError::Stale);
            }
        } else if !matches!(&source.intent, UploadIntent::Create { parent, name }
            if before.parent_id.as_ref() == Some(parent) && &before.name == name)
        {
            return Err(JournalError::Stale);
        }
        let scope = serde_json::to_string(&target.scope)?;
        let remote_identity = serde_json::to_string(&(&target.scope, &before.id))?;
        let bound: bool = self.db.query_row(
            "SELECT
             EXISTS(SELECT 1 FROM write_queue WHERE id=?1 AND sequence=?4 AND complete=1)
             AND EXISTS(SELECT 1 FROM write_queue WHERE id=?2 AND sequence=?5 AND complete=1)
             AND EXISTS(SELECT 1 FROM write_queue WHERE id=?3 AND sequence=?6 AND complete=0)
             AND EXISTS(SELECT 1 FROM write_successors WHERE predecessor=?1 AND successor=?3)
             AND EXISTS(SELECT 1 FROM write_prerequisites WHERE operation=?2 AND predecessor=?1)
             AND EXISTS(SELECT 1 FROM write_prerequisites WHERE operation=?3 AND predecessor=?2)
             AND EXISTS(SELECT 1 FROM namespace_operations WHERE operation=?1 AND object=?7)
             AND EXISTS(SELECT 1 FROM namespace_operations WHERE operation=?2 AND object=?7)
             AND EXISTS(SELECT 1 FROM namespace_operations WHERE operation=?3 AND object=?9)
             AND (SELECT count(*) FROM namespace_objects
                  WHERE id IN (?7,?8,?9) AND scope=?10
                    AND id=json_extract(body,'$.id')
                    AND working IS json_extract(body,'$.working_file'))=3
             AND EXISTS(SELECT 1 FROM namespace_remote WHERE identity=?11 AND object=?9)
             AND NOT EXISTS(SELECT 1 FROM native_working_operations
                  WHERE operation IN (?1,?2,?3) OR owner IN (?7,?8,?9) OR working IN (?12,?13))
             AND NOT EXISTS(SELECT 1 FROM native_working_heads
                  WHERE working IN (?12,?13) OR json_extract(body,'$.owner') IN (?7,?8,?9))
             AND NOT EXISTS(SELECT 1 FROM native_working_bindings WHERE working IN (?12,?13))
             AND NOT EXISTS(SELECT 1 FROM native_temporary_streams
                  WHERE working IN (?12,?13) OR owner IN (?7,?8,?9))
             AND NOT EXISTS(SELECT 1 FROM native_detached_streams
                  WHERE working IN (?12,?13) OR owner IN (?7,?8,?9))",
            params![
                source.id.to_string(),
                target.id.to_string(),
                remove.id.to_string(),
                source.sequence as i64,
                target.sequence as i64,
                remove.sequence as i64,
                owner.id.to_string(),
                victim.id.to_string(),
                cleanup.id.to_string(),
                scope,
                remote_identity,
                source.working_file.map(|id| id.to_string()),
                target.working_file.map(|id| id.to_string())
            ],
            |row| row.get(0),
        )?;
        if !bound {
            return Err(JournalError::Stale);
        }
        Ok(Some(before.clone()))
    }

    fn base_node(&self, base: &WriteBase, scope: &Scope, sequence: u64) -> Result<Option<Node>> {
        let previous = self.operation(base.predecessor)?;
        if previous.scope() != scope || previous.sequence() >= sequence {
            return Ok(None);
        }
        Ok(previous.confirmed_node().filter(|n| n.target.is_none()))
    }
    fn resolve_upload(&mut self, id: Uuid) -> Result<()> {
        let mut record = self.get(id)?;
        if package_replacement::original(&record.representation).is_some() {
            return working::native::successors::resolve(self, record);
        }
        let base = record.base.as_ref().ok_or(JournalError::Corrupt)?;
        let intent = self
            .base_node(base, &record.scope, record.sequence)?
            .and_then(|node| {
                if node.kind != NodeKind::File {
                    return None;
                }
                Some(UploadIntent::Replace {
                    item: node.id,
                    expected_etag: node.etag?,
                })
            });
        if !intent.as_ref().is_some_and(|i| i.validate().is_ok()) {
            record.state = UploadState::Failed;
            return self.save(&record);
        }
        record.intent = intent.ok_or(JournalError::Corrupt)?;
        record.base.as_mut().ok_or(JournalError::Corrupt)?.resolved = true;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for key in mutations::upload_resources(&record.scope, &record.intent)? {
            tx.execute(
                "INSERT OR IGNORE INTO write_resources(id,resource) VALUES(?1,?2)",
                params![id.to_string(), key],
            )?;
        }
        tx.execute(
            "UPDATE uploads SET resource=?2,body=?3 WHERE id=?1",
            params![
                id.to_string(),
                resource(&record.intent, &record.scope)?,
                serde_json::to_string(&record)?
            ],
        )?;
        tx.commit()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("generations::resolve_upload");
        Ok(())
    }
    fn resolve_mutation(&mut self, id: Uuid) -> Result<()> {
        let mut record = self.mutation(id)?;
        let base = record.base.as_ref().ok_or(JournalError::Corrupt)?;
        let node = self.base_node(base, &record.request.scope, record.sequence)?;
        let valid = node.as_ref().is_some_and(|node| {
            record
                .request
                .intent
                .before()
                .is_some_and(|before| before.kind == node.kind)
        });
        if !valid {
            record.state = MutationState::Failed;
            return self.save_mutation(&record);
        }
        let node = node.ok_or(JournalError::Corrupt)?;
        // The confirmed node carries the real ETag, replacing the placeholder the
        // preview validated against. `record.request.validate()` below rejects
        // anything that did not actually get one, so a placeholder can never
        // reach the provider. What it cannot check is whether that ETag is still
        // current, which is why folder removals are not chained -- see
        // `validate_mutation_base`.
        match &mut record.request.intent {
            MutationIntent::Relocate { before, .. } | MutationIntent::RemoveFile { before } => {
                *before = node
            }
            _ => return Err(JournalError::Corrupt),
        }
        if record.request.validate().is_err() {
            record.state = MutationState::Failed;
            return self.save_mutation(&record);
        }
        record.base.as_mut().ok_or(JournalError::Corrupt)?.resolved = true;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for key in mutations::mutation_resources(&record.request)? {
            tx.execute(
                "INSERT OR IGNORE INTO write_resources(id,resource) VALUES(?1,?2)",
                params![id.to_string(), key],
            )?;
        }
        tx.execute(
            "UPDATE mutations SET body=?2 WHERE id=?1",
            params![id.to_string(), serde_json::to_string(&record)?],
        )?;
        tx.commit()?;
        #[cfg(feature = "test-support")]
        crate::journal::durable::record("generations::resolve_mutation");
        Ok(())
    }
}
