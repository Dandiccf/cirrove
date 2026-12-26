# Isolated OneDrive upload validation

These developer checks make **real cloud changes**. Use only a disposable
test account on an isolated desktop with approval for the specific operations
in the chosen check. Follow the [live trial prerequisites](onedrive-live-validation.md#before-a-trial).
A separate state directory alone does not isolate cloud data. Each check
creates its own uniquely named folder and synthetic files. The ordinary
mount supports both read-only and writable connections.

## Connect a separate test grant

In your own Microsoft app registration, add Microsoft Graph **delegated**
`Files.ReadWrite.All` alongside `User.Read`. Use the same native `http://localhost`
redirect and PKCE setup from [OneDrive setup](onedrive-setup.md). No client secret
or application permission is required. Tenant consent policy can still require an
administrator. Changing the registration alone does not update an existing grant.

Run from a local checkout on the isolated test desktop, outside cloud
mounts. Use the same shell for this procedure. The setup creates a
private directory for this trial. Record its absolute path privately.
Keep all daemons away from this state. Stop if any command fails.
Never substitute an old validation directory. Separate grants can
[point to the same live drive](validation.md#historical-microsoft-connections-23-december-2026).

```sh
unset trial_state
cargo build --workspace --locked &&
mkdir -p -m 700 .local-state &&
trial_state=$(mktemp -d "$PWD/.local-state/write-validation.XXXXXXXX") &&
printf '%s\n' "$trial_state" &&
./target/debug/cirrove connect \
  --label upload-validation \
  --client-id YOUR_APPLICATION_CLIENT_ID \
  --mount-path "${trial_state:?}/mount" \
  --state-dir "${trial_state:?}" \
  --write-access
```

Select the intended account in Microsoft's browser dialog, grant consent, and
choose the intended Documents drive in the CLI. An explicit `--drive-id` can skip
the drive picker when you already know the selected ID. Check the displayed account
and tenant before running the write command.

### Disable the test connection before validation

`connect --write-access` requires an explicit state path and saves the
connection **enabled**. A daemon managing that state could mount it.
After a successful sign-in, disable only this test connection. Always
pass the same absolute state path, including to `disable` and `accounts`.

```sh
./target/debug/cirrove disable upload-validation --state-dir "${trial_state:?}"
./target/debug/cirrove accounts --state-dir "${trial_state:?}"
```

Check privately that the intended test identity and drive appear, the
mount path matches and the status reads **disabled**. Stop on any mismatch
or command failure. Disabling automatic mounting preserves the write grant.
A disabled read-only account cannot run these checks. If another operation
owns the connection, wait for it to finish and recheck the account.

## Run the basic provider checks

```sh
./target/debug/cirrove validate-onedrive-uploads \
  --label upload-validation \
  --state-dir "${trial_state:?}"
```

The command requires an idle, disabled account with explicit write consent. It
acquires the account's operation and ownership locks before using its credentials.
The dedicated state and operation locks do not prevent writes to the same
cloud drive from another connection.

Checks currently cover:

- A file larger than one upload fragment, including Unicode and punctuation in its name.
- Independent content readback and SHA-256 verification.
- Failure on a colliding new name, followed by verification of the original bytes.
- Empty-file creation and readback.
- Deferred, conditional replacement of this run's own file.
- Rejection of the previous revision and verification of the replacement bytes.
- A competing edit after a replacement has staged all bytes, but before its final
  commit. The competing content must remain intact and the upload must report conflict.
  Development builds check the item again after the competing edit. A
  conflict here can occur before any final commit reaches the provider.
  This scenario alone cannot demonstrate that the provider enforced
  the final If-Match header.

The folder name is persisted locally before creation. A lost folder-creation
response stops that run rather than reusing an existing directory. Local events,
immutable snapshots and upload receipts remain in `write-checks/<UUID>/` inside the
test state. Session URLs stay exclusively in the Cirrove credential vault.

The test folder and local data are **retained for inspection**, including on failure.
There is no automatic cleanup of failed or uncertain operations. Running the command
again starts a new isolated folder; it does not silently resume the preceding suite.
The underlying transfer journal supports recovery, but an explicit interrupted-suite
resume/cleanup workflow remains to be added.

## Check namespace changes

Use the same separate disabled account and write grant:

```sh
./target/debug/cirrove validate-onedrive-mutations \
  --label upload-validation \
  --state-dir "${trial_state:?}"
```

Each run creates `Cirrove-Namespace-Validation-<UUID>` and accepts no existing cloud
target as an argument. It creates synthetic files, renames and moves them, reads
back their bytes, rejects a colliding destination and stale rename, conditionally
deletes a disposable fixture, and verifies that a stale delete preserves its newer
revision. Folder rename/move checks retain an existing child and verify its bytes.

The deliberate successful deletion applies only to a file created by that run.
Other fixture files, conflicts and local snapshots remain for review. Private
receipts live in `namespace-checks/<UUID>/`. The command does not implement recursive
folder removal, automatic cleanup or writable FUSE. Lost results can need manual
review; it never treats a failed lookup alone as proof of deletion.

## Check a real notification-session renewal

The notification validator can remain connected for the adapter's real renewal
interval, without accelerating its clock:

```sh
./target/debug/cirrove validate-onedrive-notifications \
  --label upload-validation \
  --state-dir "${trial_state:?}" \
  --check-renewal
```

It first performs the existing create/two-rename notification checks on its own
unique fixture. It then waits for the healthy subscription's approximately
50-minute renewal, requires a new subscription to connect, and performs one more
conditional rename. A fresh notification-triggered delta must contain that change.
The initial connection must have lasted at least 49 minutes; waiting for renewal
is bounded at 55 minutes. Keep the process running and the machine awake for the
check. A failed or interrupted session is incomplete evidence, not a passing renewal.

The command holds the separate validation account's owner lock for its lifetime.
Other mutation validators must wait for it to finish. Its private event log records
the waiting, renewal and reconnection stages. It retains its generated cloud folder,
never modifies the ordinary service, and does not validate suspend/resume or
application-visible updates after renewal. Those remain separate gates.

## Check directory freshness through an actual mount

Use the same separate, disabled account and explicit write grant, in a desktop
session with `/dev/fuse`, `fusermount3` and an unlocked Secret Service keyring:

```sh
./target/debug/cirrove validate-onedrive-freshness \
  --label upload-validation \
  --state-dir "${trial_state:?}"
```

The command creates `Cirrove-Freshness-Validation-<UUID>` and temporarily mounts
only that new folder, read-only. A validation-only adapter supplies a baseline
containing just this root and disables notifications; it never requests Graph
delta or file content. Actual directory listings use the normal Graph adapter,
service activity worker, metadata store and kernel FUSE projection.

After completing the first real listing, it creates one child folder and renames
only that child twice, using Unicode names. Each conditional rename first verifies
that the fixture still has its expected name and parent. The check reads directory
names through the mount until the change appears. It records acknowledgement-to-
visibility timing and directory-page counts privately in `freshness-checks/<UUID>/`.
An additional baseline cannot satisfy a passing check. Results apply to this
selected drive and small fixture, not large directories or desktop window updates.

The temporary engine and mount stop on success, error, timeout or handled Ctrl+C.
Generated cloud folders and private evidence remain for review. Account settings,
the ordinary daemon and its existing mount are not changed. This is directory-only
validation: it neither establishes content download performance nor enables writes
through mounted paths. Running it again creates a new fixture; it does not accept
an existing cloud folder as a mutation target.

## Check application saves through a writable mount

```sh
./target/debug/cirrove validate-onedrive-writable \
  --label upload-validation \
  --state-dir "${trial_state:?}"
```

This developer-only command requires `python3` for a separate application process,
plus the same disabled test grant and FUSE prerequisites. It creates a new
`Cirrove-Mounted-Write-Validation-<UUID>` folder and mounts only that fixture.
The provider wrapper accepts new files only under the new root and replacements
and conditional file cleanup only for identities returned by this run's validated
upload receipts. Scope, original parent, regular-file type, non-shortcut identity
and non-root target are checked before namespace calls. Existing account files,
folders and other drives cannot be selected as cleanup targets.

The separate application first creates one Unicode-named file and fsyncs two
synthetic versions. It then performs two temporary-file atomic replacements,
reusing the temporary name. Each replacement must preserve the previous open
descriptor's bytes and zero link count while the new pathname exposes the source
inode and bytes. The command waits for automatic uploads and conditional source
cleanup, then independently verifies the cloud destination and source absence.

A third source is uploaded, closed and retired from working storage. The check
stops the session, reopens its metadata and journal, and remounts the same fixture.
It verifies that source and target still have no working copies, then performs a
third atomic replacement. Eight upload receipts and three conditional source
cleanups must complete; the final cloud listing contains only the test document.
Local rename/application time is recorded separately from cloud verification time.
Each session stops on success, error, timeout or handled Ctrl+C. The first mounted
phase has a five-minute deadline; the remounted phase has a three-minute deadline.

The metadata baseline contains only the generated root; full-account delta/push
and performance are outside this check. Events, working bytes and immutable saves
remain in `mounted-write-checks/<UUID>/`. The cloud fixture and final document are
retained, including on failure; only disposable source files created by this run
are conditionally deleted as part of the tested replacement. The installed service
and ordinary mounts are not reconfigured. This does not establish
ordinary editor/office compatibility, writable folder hierarchies, physical power
loss recovery or broad personal/business provider coverage. A remount in this
validator is not a complete-machine restart or an OAuth reauthentication test.

## Limits of these checks

A passing check covers only its selected account and tested operations. Broader
concurrent changes (rename, move, delete), actual process interruption, personal and
business differences, quota/lock failures, and ordinary application compatibility
through writable FUSE still require validation. If a provider rejects conditional final commit,
the adapter stops and retains the local edit; it does not fall back to unconditional
replacement. See [the save contract](adr/0002-durable-local-edits.md).

Keep live account evidence private. Public regression tests and reports must use
synthetic identities and data.

References: [Microsoft consent and token flow](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow),
[upload-session contract](https://learn.microsoft.com/en-us/graph/api/driveitem-createuploadsession?view=graph-rest-1.0).
