use crate::Store;

fn store() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().expect("fixture");
    let store = Store::open(temp.path().join("metadata.db")).expect("store");
    (temp, store)
}
const GIB: u64 = 1 << 30;

#[test]
fn a_reservation_that_does_not_fit_is_refused_rather_than_accepted_and_evicted() {
    let (_temp, mut store) = store();
    let budget = 4 * GIB;
    assert!(
        store
            .pin("scope", "first", false, 3 * GIB, budget)
            .expect("pin")
            .is_ok()
    );
    // The point of a reservation is that the second caller is told now. Accepting
    // this and letting eviction sort it out later is the behaviour being ruled out.
    let refusal = store
        .pin("scope", "second", false, 2 * GIB, budget)
        .expect("pin")
        .expect_err("second pin must not fit");
    assert_eq!(
        refusal,
        crate::pins::PinRefusal::WouldExceedBudget {
            requested: 2 * GIB,
            available: GIB,
        }
    );
    assert_eq!(store.reserved_bytes().expect("reserved"), 3 * GIB);
    assert_eq!(store.pins().expect("pins").len(), 1);
}
#[test]
fn raising_a_pin_counts_only_the_difference_against_the_budget() {
    let (_temp, mut store) = store();
    let budget = 4 * GIB;
    store
        .pin("scope", "item", false, GIB, budget)
        .expect("pin")
        .expect("fits");
    // Its own current reservation must not be counted against it, or growing a
    // pin would need room for both the old and the new size at once.
    store
        .pin("scope", "item", true, 4 * GIB, budget)
        .expect("pin")
        .expect("raising to the whole budget fits, because the old GiB is released");
    assert_eq!(store.reserved_bytes().expect("reserved"), 4 * GIB);
    let pins = store.pins().expect("pins");
    assert_eq!(pins.len(), 1, "re-pinning replaces rather than duplicates");
    assert!(pins[0].recursive, "the new mode replaces the old");
}
#[test]
fn a_pin_and_its_protected_blocks_survive_reopening_the_store() {
    let temp = tempfile::tempdir().expect("fixture");
    let path = temp.path().join("metadata.db");
    {
        let mut store = Store::open(&path).expect("store");
        store
            .pin("scope", "item", true, GIB, 4 * GIB)
            .expect("pin")
            .expect("fits");
        store
            .protect_blocks("scope", "item", &["aa".into(), "bb".into()])
            .expect("protect");
    }
    // A pin is an instruction, not derived state. Losing it across a restart
    // would take content offline that somebody asked to keep.
    let store = Store::open(&path).expect("reopen");
    assert_eq!(store.reserved_bytes().expect("reserved"), GIB);
    assert_eq!(store.protected_blocks().expect("blocks").len(), 2);
    assert!(store.pins().expect("pins")[0].recursive);
}
#[test]
fn unpinning_releases_both_the_reservation_and_the_protection() {
    let (_temp, mut store) = store();
    store
        .pin("scope", "item", false, GIB, 4 * GIB)
        .expect("pin")
        .expect("fits");
    store
        .protect_blocks("scope", "item", &["aa".into()])
        .expect("protect");
    assert!(store.unpin("scope", "item").expect("unpin"));
    assert_eq!(store.reserved_bytes().expect("reserved"), 0);
    assert!(
        store.protected_blocks().expect("blocks").is_empty(),
        "a released pin must stop protecting its blocks, or the cache keeps paying for it"
    );
    assert!(
        !store.unpin("scope", "item").expect("unpin"),
        "unpinning what is not pinned reports that rather than pretending"
    );
}

/// Protection follows a pin; it cannot exist without one.
///
/// Keeping something offline became a job on 2026-09-15, so the fetch outlives
/// the request that started it. A stop releases the pin while the fetch is
/// still running, and the job that finishes afterwards would have written
/// protection rows for a pin that is gone -- rows nothing would ever look at
/// again, over blocks eviction would never take. Cache capacity leaking away
/// with no field anywhere that would show it.
#[test]
fn blocks_cannot_be_protected_for_an_item_that_is_not_pinned() {
    let (_temp, mut store) = store();
    assert!(
        !store
            .protect_blocks("scope", "never-pinned", &["aa".into()])
            .expect("protect"),
        "an item with no pin has nothing to protect blocks on behalf of"
    );
    assert!(store.protected_blocks().expect("blocks").is_empty());

    store
        .pin("scope", "item", false, GIB, 4 * GIB)
        .expect("pin")
        .expect("fits");
    assert!(
        store
            .protect_blocks("scope", "item", &["aa".into()])
            .expect("protect"),
        "a pinned item does protect its blocks"
    );
    assert_eq!(store.protected_blocks().expect("blocks").len(), 1);

    // And the race itself: the pin goes while a fetch is still running, and the
    // fetch finishes afterwards.
    assert!(store.unpin("scope", "item").expect("unpin"));
    assert!(
        !store
            .protect_blocks("scope", "item", &["aa".into(), "bb".into()])
            .expect("protect"),
        "a fetch that finishes after its pin was released protects nothing"
    );
    assert!(
        store.protected_blocks().expect("blocks").is_empty(),
        "and leaves nothing behind either"
    );
}

#[test]
fn overlapping_pins_keep_independent_owners_after_reopen_and_release() {
    for (first, last) in [("folder", "child"), ("child", "folder")] {
        let (temp, mut store) = store();
        for item in [first, last] {
            store
                .pin("library", item, item == "folder", 61, 122)
                .expect("pin")
                .expect("fits");
            assert!(
                store
                    .protect_blocks("library", item, &["aa".into()])
                    .expect("protect")
            );
        }
        drop(store);
        let mut store = Store::open(temp.path().join("metadata.db")).expect("reopen");
        assert_eq!(store.protected_blocks().expect("unique").len(), 1);
        assert!(store.unpin("library", last).expect("release newest"));
        assert_eq!(store.blocks_of("library", first).expect("survivor"), ["aa"]);
        assert_eq!(store.reserved_bytes().expect("reservation"), 61);
        assert!(store.unpin("library", first).expect("last owner"));
        assert!(store.protected_blocks().expect("released").is_empty());
    }
}

#[test]
fn schema_eight_retains_recorded_blocks_and_rolls_back_a_failed_copy() {
    for broken in [false, true] {
        let (temp, mut store) = store();
        let path = temp.path().join("metadata.db");
        let pin = store
            .pin("library", "child", false, 61, 122)
            .expect("pin")
            .expect("fits");
        store
            .db
            .execute_batch(
                "DROP TABLE pin_blocks;
             CREATE TABLE pin_blocks (key TEXT PRIMARY KEY,scope TEXT NOT NULL,item TEXT NOT NULL);
             CREATE INDEX pin_block_owner ON pin_blocks(scope,item);
             INSERT INTO pin_blocks VALUES ('aa','library','child');
             PRAGMA user_version=8;",
            )
            .expect("legacy layout");
        if broken {
            // SQLite allows a NULL text primary key on the legacy rowid table.
            store
                .db
                .execute_batch("INSERT INTO pin_blocks VALUES (NULL,'library','child');")
                .expect("invalid legacy key");
        }
        drop(store);
        if broken {
            assert!(Store::open(&path).is_err());
            assert_eq!(crate::schema_version(&path).expect("schema"), 8);
            let db = rusqlite::Connection::open(&path).expect("inspect");
            let count: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM pin_blocks INDEXED BY pin_block_owner",
                    [],
                    |row| row.get(0),
                )
                .expect("original table and index");
            assert_eq!(count, 2);
            assert!(db.prepare("SELECT * FROM pin_block_owners").is_err());
            continue;
        }
        let mut store = Store::open(&path).expect("migrate");
        assert_eq!(
            crate::schema_version(&path).expect("schema"),
            crate::SCHEMA_VERSION
        );
        assert_eq!(store.pins().expect("pins"), [pin]);
        assert_eq!(
            store.blocks_of("library", "child").expect("retained"),
            ["aa"]
        );
        store
            .pin("library", "folder", true, 61, 122)
            .expect("pin")
            .expect("fits");
        store
            .protect_blocks("library", "folder", &["aa".into()])
            .expect("shared");
        store
            .protect_blocks("library", "child", &["bb".into()])
            .expect("replacement");
        assert_eq!(store.blocks_of("library", "folder").expect("old"), ["aa"]);
        assert_eq!(store.blocks_of("library", "child").expect("new"), ["bb"]);
    }
}

#[test]
fn pin_budget_is_checked_after_the_concurrent_reservation_commits() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BLOCKED: AtomicBool = AtomicBool::new(false);
    let (temp, mut contender) = store();
    contender
        .db
        .busy_handler(Some(|attempt| {
            BLOCKED.store(true, Ordering::Release);
            std::thread::sleep(std::time::Duration::from_millis(1));
            attempt < 5000
        }))
        .expect("busy handler");
    let mut first = Store::open(temp.path().join("metadata.db")).expect("second connection");
    let tx = first
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .expect("writer");
    tx.execute(
        "INSERT INTO pins(scope,item,recursive,reserved,created) VALUES('scope','first',0,8,1)",
        [],
    )
    .expect("first reservation");
    let task = std::thread::spawn(move || contender.pin("scope", "other", false, 8, 10));
    let start = std::time::Instant::now();
    while !BLOCKED.load(Ordering::Acquire) {
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        std::thread::yield_now();
    }
    tx.commit().expect("commit");
    assert!(
        task.join().expect("contender").expect("pin").is_err(),
        "concurrent pin exceeded the shared budget"
    );
}
