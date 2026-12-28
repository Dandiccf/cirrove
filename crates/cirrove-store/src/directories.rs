//! Row-based directory snapshots and ordered, incremental metadata reads.
use super::*;

pub(super) fn migrate(tx: &rusqlite::Transaction<'_>, version: u32) -> Result<()> {
    if version < 5 {
        tx.execute_batch(
            "CREATE TABLE directory_entries (
                scope TEXT NOT NULL, parent TEXT NOT NULL, id TEXT NOT NULL,
                name TEXT NOT NULL, body TEXT NOT NULL,
                PRIMARY KEY(scope,parent,id),
                FOREIGN KEY(scope,parent) REFERENCES directories(scope,parent) ON DELETE CASCADE
            );
            CREATE INDEX directory_entry_name ON directory_entries(scope,parent,name,id);
            CREATE INDEX IF NOT EXISTS node_parent_name ON nodes(scope,json_extract(body,'$.parent_id'),json_extract(body,'$.name'),id);
            CREATE INDEX IF NOT EXISTS observed_parent_name ON observed(scope,json_extract(body,'$.parent_id'),json_extract(body,'$.name'),id);",
        )?;
        // Legacy arrays are expanded only during this atomic migration. A bad
        // body or duplicate identity aborts without dropping the original data.
        let invalid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM directories WHERE json_type(body)!='array')",
            [],
            |r| r.get(0),
        )?;
        if invalid {
            return Err(StoreError::InvalidDirectorySnapshot);
        }
        tx.execute_batch(
            "INSERT INTO directory_entries(scope,parent,id,name,body)
                SELECT d.scope,d.parent,json_extract(j.value,'$.id'),json_extract(j.value,'$.name'),j.value
                FROM directories d,json_each(d.body) j;
            ALTER TABLE directories DROP COLUMN body;",
        )?;
    }
    Ok(())
}
pub(super) fn validate(db: &Connection) -> Result<()> {
    db.prepare("SELECT e.body,d.source_revision FROM directory_entries e JOIN directories d ON e.scope=d.scope AND e.parent=d.parent LIMIT 0")?;
    Ok(())
}

#[cfg(test)]
mod tests;

// Both sides of each UNION have matching name/identity indexes. SQLite can
// merge ordered rows instead of constructing an in-memory sort of the directory.
// Unary + prevents the revision filter from selecting the competing revision
// index followed by a full sort. Revisions and their bound parameters are i64;
// dropping SQL affinity here does not change their numeric comparison. Tests
// assert zero SORT and FULLSCAN operations on both listing paths.
const SNAPSHOT_CHILDREN: &str = "SELECT e.body,e.name AS name,e.id AS id FROM directory_entries e
    WHERE e.scope=?1 AND e.parent=?2
    AND NOT EXISTS(SELECT 1 FROM observed o WHERE o.scope=e.scope AND o.id=e.id AND +o.source_revision>?3)
    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=e.scope AND a.id=e.id AND a.source_revision>?3)
    UNION ALL SELECT o.body,json_extract(o.body,'$.name') AS name,o.id AS id FROM observed o
    WHERE o.scope=?1 AND json_extract(o.body,'$.parent_id')=?2 AND +o.source_revision>?3
    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=o.scope AND a.id=o.id AND a.source_revision>?3)
    ORDER BY name,id";
const INDEXED_CHILDREN: &str =
    "SELECT n.body,json_extract(n.body,'$.name') AS name,n.id AS id FROM nodes n
    WHERE n.scope=?1 AND json_extract(n.body,'$.parent_id')=?2
    AND NOT EXISTS(SELECT 1 FROM observed o WHERE o.scope=n.scope AND o.id=n.id)
    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=n.scope AND a.id=n.id)
    UNION ALL SELECT o.body,json_extract(o.body,'$.name') AS name,o.id AS id FROM observed o
    WHERE o.scope=?1 AND json_extract(o.body,'$.parent_id')=?2
    ORDER BY name,id";

fn read_source(
    db: &Connection,
    key: &str,
    parent: &str,
    require_snapshot: bool,
) -> Result<Option<(&'static str, Option<i64>)>> {
    let revision = db
        .query_row(
            "SELECT source_revision FROM directories WHERE scope=?1 AND parent=?2",
            params![key, parent],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let sql = if revision.is_some() {
        SNAPSHOT_CHILDREN
    } else {
        if require_snapshot {
            return Ok(None);
        }
        let complete = db
            .query_row(
                "SELECT cursor IS NOT NULL FROM feeds WHERE scope=?1",
                [key],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        if !complete {
            return Ok(None);
        }
        // Feed entries describe provider objects, not representations synthesized
        // inside a package. An unknown package directory therefore needs its own
        // provider fetch even when the feed is complete; an indexed empty result
        // would make unopened packages appear permanently empty.
        // A filtered drive feed can omit a shared folder below a private
        // parent. Resolving its shortcut observes the folder by ID, but the
        // drive cursor says nothing about the contents of that folder.
        let needs_listing = db
            .query_row(
                "SELECT json_extract(body,'$.package') OR
                    (foreground AND json_extract(body,'$.kind')='folder' AND
                     NOT EXISTS(SELECT 1 FROM nodes WHERE scope=?1 AND id=?2))
                 FROM (
                    SELECT body,1 AS foreground FROM observed WHERE scope=?1 AND id=?2
                    UNION ALL SELECT body,0 FROM nodes WHERE scope=?1 AND id=?2
                ) LIMIT 1",
                params![key, parent],
                |row| row.get::<_, Option<bool>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or(false);
        if needs_listing {
            return Ok(None);
        }
        INDEXED_CHILDREN
    };
    Ok(Some((sql, revision)))
}

pub(super) fn child_on(
    db: &Connection,
    scope: &Scope,
    parent: &str,
    name: &str,
    require_snapshot: bool,
) -> Result<Option<Option<Node>>> {
    let key = Store::key(scope)?;
    let Some((sql, revision)) = read_source(db, &key, parent, require_snapshot)? else {
        return Ok(None);
    };
    // Keep exactly the same overlay/absence ordering as READDIR. SQLite pushes
    // the name restriction into both indexed UNION arms; regression tests bound
    // VM work as well as checking the result, including absent names.
    let query = name_query(sql);
    let body: Option<String> = db
        .query_row(&query, params![key, parent, revision, name], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(Some(
        body.map(|body| serde_json::from_str(&body)).transpose()?,
    ))
}

pub(super) fn children_for_overlay_on(
    db: &Connection,
    scope: &Scope,
    parent: &str,
    name: &str,
    extra_ids: &[String],
    require_snapshot: bool,
) -> Result<Option<Vec<Node>>> {
    let key = Store::key(scope)?;
    let Some((sql, revision)) = read_source(db, &key, parent, require_snapshot)? else {
        return Ok(None);
    };
    let query = sql
        .replace("e.parent=?2", "e.parent=?2 AND e.name=?4")
        .replace(
            "json_extract(n.body,'$.parent_id')=?2",
            "json_extract(n.body,'$.parent_id')=?2 AND json_extract(n.body,'$.name')=?4",
        )
        .replace(
            "json_extract(o.body,'$.parent_id')=?2",
            "json_extract(o.body,'$.parent_id')=?2 AND json_extract(o.body,'$.name')=?4",
        )
        .replace("ORDER BY name,id", "ORDER BY id");
    let mut seen = std::collections::HashSet::new();
    let mut nodes = Vec::new();
    {
        let mut stmt = db.prepare(&query)?;
        let rows = stmt.query_map(params![&key, parent, revision, name], |row| {
            row.get::<_, String>(0)
        })?;
        for row in rows {
            let node: Node = serde_json::from_str(&row?)?;
            seen.insert(node.id.clone());
            nodes.push(node);
        }
    }
    if !extra_ids.is_empty() {
        if let Some(rev) = revision {
            let mut stmt = db.prepare(
                "SELECT e.body FROM directory_entries e
                    WHERE e.scope=?1 AND e.parent=?2 AND e.id=?4
                    AND NOT EXISTS(SELECT 1 FROM observed o WHERE o.scope=e.scope AND o.id=e.id AND +o.source_revision>?3)
                    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=e.scope AND a.id=e.id AND a.source_revision>?3)
                 UNION ALL SELECT o.body FROM observed o
                    WHERE o.scope=?1 AND o.id=?4 AND json_extract(o.body,'$.parent_id')=?2 AND +o.source_revision>?3
                    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=o.scope AND a.id=o.id AND a.source_revision>?3)
                 LIMIT 1",
            )?;
            for id in extra_ids {
                if seen.contains(id) {
                    continue;
                }
                if let Some(body) = stmt
                    .query_row(params![&key, parent, rev, id], |row| {
                        row.get::<_, String>(0)
                    })
                    .optional()?
                {
                    let node: Node = serde_json::from_str(&body)?;
                    seen.insert(node.id.clone());
                    nodes.push(node);
                }
            }
        } else {
            let mut stmt = db.prepare(
                "SELECT n.body FROM nodes n
                    WHERE n.scope=?1 AND n.id=?3 AND json_extract(n.body,'$.parent_id')=?2
                    AND NOT EXISTS(SELECT 1 FROM observed o WHERE o.scope=n.scope AND o.id=n.id)
                    AND NOT EXISTS(SELECT 1 FROM observed_absent a WHERE a.scope=n.scope AND a.id=n.id)
                 UNION ALL SELECT o.body FROM observed o
                    WHERE o.scope=?1 AND o.id=?3 AND json_extract(o.body,'$.parent_id')=?2
                 LIMIT 1",
            )?;
            for id in extra_ids {
                if seen.contains(id) {
                    continue;
                }
                if let Some(body) = stmt
                    .query_row(params![&key, parent, id], |row| row.get::<_, String>(0))
                    .optional()?
                {
                    let node: Node = serde_json::from_str(&body)?;
                    seen.insert(node.id.clone());
                    nodes.push(node);
                }
            }
        }
        nodes.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    }
    Ok(Some(nodes))
}

fn name_query(sql: &str) -> String {
    // Restrict each arm of the same visibility query. An outer WHERE wrapper
    // uses the name indexes but sorts matching identities in a temporary table;
    // this form instead merges the two already identity-ordered index ranges.
    // These are internal constant queries, never caller-supplied SQL.
    sql.replace("e.parent=?2", "e.parent=?2 AND e.name=?4")
        .replace(
            "json_extract(n.body,'$.parent_id')=?2",
            "json_extract(n.body,'$.parent_id')=?2 AND json_extract(n.body,'$.name')=?4",
        )
        .replace(
            "json_extract(o.body,'$.parent_id')=?2",
            "json_extract(o.body,'$.parent_id')=?2 AND json_extract(o.body,'$.name')=?4",
        )
        .replace("ORDER BY name,id", "ORDER BY id LIMIT 1")
}

pub(super) fn read_on<T>(
    db: &Connection,
    scope: &Scope,
    parent: &str,
    consume: impl FnOnce(&mut dyn Iterator<Item = Result<Node>>) -> T,
    require_snapshot: bool,
) -> Result<Option<T>> {
    let key = Store::key(scope)?;
    let Some((sql, revision)) = read_source(db, &key, parent, require_snapshot)? else {
        return Ok(None);
    };
    let mut statement = db.prepare(sql)?;
    let mut rows = if let Some(revision) = revision {
        statement.query(params![key, parent, revision])?
    } else {
        statement.query(params![key, parent])?
    };
    let mut done = false;
    let mut iter = std::iter::from_fn(|| {
        if done {
            return None;
        }
        match rows.next() {
            Ok(Some(row)) => Some((|| {
                let body: String = row.get(0)?;
                Ok(serde_json::from_str(&body)?)
            })()),
            Ok(None) => {
                done = true;
                None
            }
            Err(error) => {
                done = true;
                Some(Err(error.into()))
            }
        }
    });
    Ok(Some(consume(&mut iter)))
}

pub(super) fn visit_on(
    db: &Connection,
    scope: &Scope,
    parent: &str,
    mut visit: impl FnMut(Node) -> Result<()>,
) -> Result<bool> {
    Ok(read_on(
        db,
        scope,
        parent,
        |rows| {
            for node in rows {
                visit(node?)?;
            }
            Ok::<_, StoreError>(())
        },
        false,
    )?
    .transpose()?
    .is_some())
}

pub(super) fn write_snapshot(
    tx: &rusqlite::Transaction<'_>,
    scope: &Scope,
    parent: &str,
    nodes: &[Node],
    seen: i64,
    source_revision: i64,
) -> Result<()> {
    let key = Store::key(scope)?;
    tx.execute(
        "INSERT INTO directories(scope,parent,seen,source_revision) VALUES(?1,?2,?3,?4)
        ON CONFLICT(scope,parent) DO UPDATE SET seen=excluded.seen,source_revision=excluded.source_revision",
        params![key,parent,seen,source_revision],
    )?;
    tx.execute(
        "DELETE FROM directory_entries WHERE scope=?1 AND parent=?2",
        params![key, parent],
    )?;
    tx.execute(
        "DELETE FROM directory_sources WHERE scope=?1 AND parent=?2",
        params![key, parent],
    )?;
    let mut insert = tx.prepare(
        "INSERT INTO directory_entries(scope,parent,id,name,body) VALUES(?1,?2,?3,?4,?5)",
    )?;
    for node in nodes {
        insert.execute(params![
            key,
            parent,
            node.id,
            node.name,
            serde_json::to_string(node)?
        ])?;
    }
    Ok(())
}

/// Canonical known-directory membership for one provider identity. All UNION
/// arms retain READDIR's observation/absence precedence; primary keys bound work
/// to this ID rather than decoding/scanning the directory.
pub(super) fn child_id_on(
    db: &Connection,
    scope: &Scope,
    parent: &str,
    id: &str,
) -> Result<Option<Option<Node>>> {
    let key = Store::key(scope)?;
    let Some((sql, revision)) = read_source(db, &key, parent, false)? else {
        return Ok(None);
    };
    let query = sql
        .replace("e.parent=?2", "e.parent=?2 AND e.id=?4")
        .replace("n.scope=?1", "n.scope=?1 AND n.id=?4")
        .replace("o.scope=?1", "o.scope=?1 AND o.id=?4")
        .replace("ORDER BY name,id", "LIMIT 1");
    let body: Option<String> = db
        .query_row(&query, params![key, parent, revision, id], |r| r.get(0))
        .optional()?;
    let node: Option<Node> = body.map(|body| serde_json::from_str(&body)).transpose()?;
    if node.as_ref().is_some_and(|node| node.id != id) {
        return Err(StoreError::OutOfOrder);
    }
    Ok(Some(node))
}
