#![allow(clippy::unwrap_used)]
use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Keys(Mutex<Option<String>>);
#[async_trait]
impl CredentialVault for Keys {
    async fn load(&self, _: &str) -> Result<Option<SecretString>> {
        Ok(self.0.lock().unwrap().clone().map(SecretString::from))
    }
    async fn save(&self, _: &str, value: SecretString) -> Result<()> {
        *self.0.lock().unwrap() = Some(value.expose_secret().to_owned());
        Ok(())
    }
    async fn remove(&self, _: &str) -> Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

fn inventory(store: &SealedSessionVault) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(&store.account_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn occupied_pending_slot_preserves_key_blob_and_remnant() {
    let root = tempfile::tempdir().unwrap();
    let account = Uuid::new_v4().to_string();
    let operation = Uuid::new_v4();
    let stores = [
        SealedSessionVault::new(root.path(), &account).unwrap(),
        SealedUploadCheckpointVault::new(root.path(), &account)
            .unwrap()
            .operation(&format!("upload/{operation}"))
            .unwrap(),
    ];
    for store in stores {
        let keys = Keys::default();
        let key_id = "synthetic-only";
        store
            .save_with(key_id, SecretString::from("original"), &keys)
            .await
            .unwrap();
        let blob = fs::read(store.path()).unwrap();
        let key = keys.0.lock().unwrap().clone();
        let pending = store
            .account_dir
            .join(format!("{}.pending", store.temp_prefix));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)
            .unwrap();
        file.write_all(b"retained unpublished synthetic bytes")
            .unwrap();
        file.sync_all().unwrap();
        let remnant = fs::read(&pending).unwrap();
        let identity = file.metadata().unwrap();
        let names = inventory(&store);
        let result = store
            .save_with(key_id, SecretString::from("replacement"), &keys)
            .await;
        assert!(
            result.is_err(),
            "occupied publication slot must refuse without replacing saved state"
        );
        assert!(fs::read(store.path()).unwrap() == blob);
        assert!(*keys.0.lock().unwrap() == key);
        assert!(fs::read(&pending).unwrap() == remnant);
        let after = fs::symlink_metadata(&pending).unwrap();
        assert_eq!((after.dev(), after.ino()), (identity.dev(), identity.ino()));
        assert_eq!(inventory(&store), names);
        assert!(
            store
                .load_with(key_id, &keys)
                .await
                .unwrap()
                .unwrap()
                .expose_secret()
                == "original"
        );
    }
}

fn lock_account_owner(store: &SealedSessionVault) -> File {
    store.private_account_dir().unwrap();
    let owner = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(store.account_dir.join("owner.lock"))
        .unwrap();
    owner.try_lock().unwrap();
    owner
}

fn write_pending(path: &Path, bytes: &[u8]) -> std::fs::Metadata {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    file.metadata().unwrap()
}

#[tokio::test]
async fn owned_session_save_quarantines_orphaned_pending_and_bounds_repeated_recovery() {
    let root = tempfile::tempdir().unwrap();
    let account = Uuid::new_v4().to_string();
    let store = SealedSessionVault::new(root.path(), &account).unwrap();
    let keys = Keys::default();
    let key_id = "synthetic-owned";
    let owner = lock_account_owner(&store);

    store
        .save_owned_with(key_id, SecretString::from("original"), &owner, &keys)
        .await
        .unwrap();

    let pending = store.account_dir.join(".icloud-session.pending");
    let quarantined = store
        .account_dir
        .join(".icloud-session.pending.quarantined");

    let first_bytes = b"first orphaned pending bytes";
    let first_meta = write_pending(&pending, first_bytes);

    store
        .save_owned_with(key_id, SecretString::from("recovered-v1"), &owner, &keys)
        .await
        .unwrap();

    assert!(!pending.exists());
    let q_first = fs::symlink_metadata(&quarantined).unwrap();
    assert_eq!(
        (q_first.dev(), q_first.ino()),
        (first_meta.dev(), first_meta.ino())
    );
    assert_eq!(fs::read(&quarantined).unwrap(), first_bytes);
    assert_eq!(
        store
            .load_with(key_id, &keys)
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "recovered-v1"
    );

    let second_bytes = b"second orphaned pending bytes";
    let second_meta = write_pending(&pending, second_bytes);

    store
        .save_owned_with(key_id, SecretString::from("recovered-v2"), &owner, &keys)
        .await
        .unwrap();

    assert!(!pending.exists());
    let q_second = fs::symlink_metadata(&quarantined).unwrap();
    assert_eq!(
        (q_second.dev(), q_second.ino()),
        (second_meta.dev(), second_meta.ino())
    );
    assert_eq!(fs::read(&quarantined).unwrap(), second_bytes);
    assert_eq!(
        store
            .load_with(key_id, &keys)
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "recovered-v2"
    );
    assert_eq!(
        inventory(&store),
        vec![
            std::ffi::OsString::from(".icloud-session.pending.quarantined"),
            std::ffi::OsString::from("icloud-session.sealed"),
            std::ffi::OsString::from("owner.lock"),
        ]
    );
}

#[tokio::test]
async fn owned_session_quarantine_refuses_unlocked_foreign_owner_checkpoints_and_unsafe_files() {
    let root = tempfile::tempdir().unwrap();
    let account = Uuid::new_v4().to_string();
    let store = SealedSessionVault::new(root.path(), &account).unwrap();
    let keys = Keys::default();
    let key_id = "synthetic-owned";
    store
        .save_with(key_id, SecretString::from("original"), &keys)
        .await
        .unwrap();
    let original_blob = fs::read(store.path()).unwrap();
    let pending = store.account_dir.join(".icloud-session.pending");
    let quarantined = store
        .account_dir
        .join(".icloud-session.pending.quarantined");

    // 1. Unlocked owner.lock must be refused even without an occupied pending slot,
    //    and also when `.icloud-session.pending` is occupied.
    let unlocked = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(store.account_dir.join("owner.lock"))
        .unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("unlocked"), &unlocked, &keys)
            .await
            .is_err()
    );
    write_pending(&pending, b"pending-remnant");
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("unlocked"), &unlocked, &keys)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&pending).unwrap(), b"pending-remnant");
    assert!(!quarantined.exists());

    // 2. Foreign locked file must be refused.
    let foreign = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.path().join("foreign.lock"))
        .unwrap();
    foreign.try_lock().unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("foreign"), &foreign, &keys)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&pending).unwrap(), b"pending-remnant");

    // 3. Non-private `0o644` owner.lock must be refused even when exclusively locked.
    let owner = lock_account_owner(&store);
    fs::set_permissions(
        store.account_dir.join("owner.lock"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("public-lock"), &owner, &keys)
            .await
            .is_err()
    );
    fs::set_permissions(
        store.account_dir.join("owner.lock"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::remove_file(&pending).unwrap();

    // 4. Checkpoint vaults must never self-heal or accept save_owned_with.
    let operation = Uuid::new_v4();
    let checkpoint = SealedUploadCheckpointVault::new(root.path(), &account)
        .unwrap()
        .operation(&format!("upload/{operation}"))
        .unwrap();
    let cp_keys = Keys::default();
    checkpoint
        .save_with("upload", SecretString::from("cp-original"), &cp_keys)
        .await
        .unwrap();
    let cp_owner = lock_account_owner(&checkpoint);
    let cp_pending = checkpoint.account_dir.join(".checkpoint.pending");
    write_pending(&cp_pending, b"cp-remnant");
    assert!(
        checkpoint
            .save_owned_with(
                "upload",
                SecretString::from("cp-replacement"),
                &cp_owner,
                &cp_keys
            )
            .await
            .is_err()
    );
    assert_eq!(fs::read(&cp_pending).unwrap(), b"cp-remnant");
    assert!(
        !checkpoint
            .account_dir
            .join(".checkpoint.pending.quarantined")
            .exists()
    );

    // 5. Unsafe `.icloud-session.pending` (symlink, directory, 0o644, hardlink, oversized) must refuse.
    let target = root.path().join("outside-target");
    fs::write(&target, b"outside").unwrap();
    std::os::unix::fs::symlink(&target, &pending).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("sym-pending"), &owner, &keys)
            .await
            .is_err()
    );
    assert!(
        fs::symlink_metadata(&pending)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_file(&pending).unwrap();

    fs::create_dir(&pending).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("dir-pending"), &owner, &keys)
            .await
            .is_err()
    );
    assert!(fs::symlink_metadata(&pending).unwrap().is_dir());
    fs::remove_dir(&pending).unwrap();

    write_pending(&pending, b"public-pending");
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("mode-pending"), &owner, &keys)
            .await
            .is_err()
    );
    fs::remove_file(&pending).unwrap();

    write_pending(&pending, b"hardlinked-pending");
    let hardlink = store.account_dir.join("extra-link");
    fs::hard_link(&pending, &hardlink).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("link-pending"), &owner, &keys)
            .await
            .is_err()
    );
    fs::remove_file(&hardlink).unwrap();
    fs::remove_file(&pending).unwrap();

    write_pending(&pending, &vec![b'x'; MAX_SEALED_BYTES as usize + 1]);
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("huge-pending"), &owner, &keys)
            .await
            .is_err()
    );
    fs::remove_file(&pending).unwrap();

    // 6. Unsafe `.icloud-session.pending.quarantined` (symlink, directory, 0o644) must refuse overwrite.
    write_pending(&pending, b"valid-pending");
    std::os::unix::fs::symlink(&target, &quarantined).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("sym-quarantined"), &owner, &keys)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), b"outside");
    fs::remove_file(&quarantined).unwrap();

    fs::create_dir(&quarantined).unwrap();
    assert!(
        store
            .save_owned_with(key_id, SecretString::from("dir-quarantined"), &owner, &keys)
            .await
            .is_err()
    );
    fs::remove_dir(&quarantined).unwrap();

    write_pending(&quarantined, b"public-quarantined");
    fs::set_permissions(&quarantined, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        store
            .save_owned_with(
                key_id,
                SecretString::from("mode-quarantined"),
                &owner,
                &keys
            )
            .await
            .is_err()
    );
    fs::remove_file(&quarantined).unwrap();
    fs::remove_file(&pending).unwrap();

    assert_eq!(fs::read(store.path()).unwrap(), original_blob);
}

#[tokio::test]
async fn owned_session_save_and_writeback_refuse_unlocked_bystander_while_another_handle_holds_lock_ex()
 {
    let root = tempfile::tempdir().unwrap();
    let account = Uuid::new_v4().to_string();
    let store = SealedSessionVault::new(root.path(), &account).unwrap();
    let keys = Arc::new(Keys::default());
    let key_id = "synthetic-owned";
    store
        .save_with(key_id, SecretString::from("original"), keys.as_ref())
        .await
        .unwrap();
    let original_blob = fs::read(store.path()).unwrap();
    let pending = store.account_dir.join(".icloud-session.pending");
    let quarantined = store
        .account_dir
        .join(".icloud-session.pending.quarantined");

    // Process A (or another open file description) legitimately holds LOCK_EX.
    let real_owner = lock_account_owner(&store);
    let bystander = Arc::new(File::open(store.account_dir.join("owner.lock")).unwrap());

    // 1. Without `.icloud-session.pending` occupied: both `save_owned_with` and
    //    `OwnedSealedSession::store` must refuse the unlocked bystander handle.
    assert!(
        store
            .save_owned_with(
                key_id,
                SecretString::from("bystander-save"),
                &bystander,
                keys.as_ref()
            )
            .await
            .is_err(),
        "save_owned_with must reject an unlocked handle even when another fd holds LOCK_EX"
    );
    let owned_bystander = OwnedSealedSession::new(
        SealedSessionVault::new(root.path(), &account).unwrap(),
        key_id.into(),
        bystander.clone(),
        keys.clone(),
    );
    owned_bystander.load(key_id).await.unwrap().unwrap();
    assert!(
        owned_bystander
            .store(SecretString::from("bystander-writeback"), 1)
            .await
            .is_err(),
        "OwnedSealedSession::store without pending slot must still verify owner LOCK_EX"
    );
    assert_eq!(fs::read(store.path()).unwrap(), original_blob);

    // 2. With `.icloud-session.pending` occupied: both paths must also refuse
    //    without quarantining `.icloud-session.pending`.
    write_pending(&pending, b"pending-under-active-owner");
    assert!(
        store
            .save_owned_with(
                key_id,
                SecretString::from("bystander-pending-save"),
                &bystander,
                keys.as_ref()
            )
            .await
            .is_err(),
        "save_owned_with with pending slot must reject unlocked bystander handle"
    );
    assert!(
        owned_bystander
            .store(SecretString::from("bystander-pending-writeback"), 2)
            .await
            .is_err(),
        "OwnedSealedSession::store with pending slot must reject unlocked bystander handle"
    );
    assert_eq!(fs::read(&pending).unwrap(), b"pending-under-active-owner");
    assert!(!quarantined.exists());
    assert_eq!(fs::read(store.path()).unwrap(), original_blob);

    // Keep real_owner alive across every bystander assertion above.
    drop(real_owner);
}
