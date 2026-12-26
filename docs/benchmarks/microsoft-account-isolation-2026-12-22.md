# Two Microsoft accounts, 22 December 2026

**Both file arms passed on 24 December 2026.** This functional trial covers
[M4](../product-milestones.md#microsoft-accounts). It grants no access.
Follow the [isolation and consent rules](../onedrive-live-validation.md#before-a-trial).

## Question and prediction

Can two simultaneous Microsoft mounts with the same relative filename
keep bytes, role observations and offline pins separate across sign-in
and a cold service restart? We predict that each online read returns
only its own baseline bytes, signing back into A preserves B, and only
the selected pin survives as a pin. Unpinned cached data may still be
readable offline. A cache hit alone cannot establish a pin.

## Prerequisites and comparisons

Use two approved, distinct test identities A and B on an isolated
desktop. Confirm different accounts, storage roots, mount paths and
private local state. Require existing disposable files with identical
relative names and length, different contents and independently recorded
direct roles, preferably different. Obtain private baseline copies outside
the mounts. If fixtures are missing, stop before creating or sharing data.

Before each arm record a private run manifest with the build and binary
digests, commands, expected duration, desktop, matching daemon and client,
private disk-backed TMPDIR and SQLITE_TMPDIR and their findmnt filesystem
types. Exclude overlapping measurements and compilation. Use fresh test
state for each arm. Never restart a production or measured daemon.

1. Mount both read-only. Compare each mount alone against its baseline,
   then start concurrent reads with fresh file handles. Check full bytes,
   role reports and initial unpinned state. Record privately whether
   drive IDs, item IDs and versions match between accounts.
2. In arm one pin only A locally. In arm two reverse sign-in order and
   pin only B. Wait for pin completion. Reauthenticate A in each arm,
   check both identities and mounts again, then repeat concurrent reads
   and role and pin comparisons. Keep B mounted during reauthentication.
3. Disconnect only the isolated desktop, restart its test service offline
   and reopen both paths. Require exact pinned bytes. An unavailable
   unpinned file is acceptable. Any bytes returned must match that
   account. Check both pin states independently. Reconnect and verify
   both versions against the original baselines.

## Decision and record

Stop on a wrong account, unexpected write, cross-account bytes, pin or
role, changed fixture, or impact outside the test desktop. A setup
failure, unknown role without a usable comparison, or missing observation
leaves the criterion open. Require both arms to pass. Record each arm
and phase below using aliases and equality outcomes only. Document any
correction here before changing the ledger. No performance inference.

| Arm | Baseline and concurrent reads | After sign-in | Offline restart | Reconnected |
| --- | --- | --- | --- | --- |
| A pinned | Exact | Exact, B retained | Exact, A only pinned | Versions unchanged |
| B pinned | Exact | Exact, B retained | Exact, B only pinned | Versions unchanged |

## Read-only readiness check, 24 December 2026

Before the file trial, can two new Business users share one isolated
service? Compare A and B on Hyprland with matching 0.5.1 development
binaries, a private bus, keyring, state and socket. Expect distinct users
and primary drives, two concurrent read-only mounts and successful
parallel root listings. Check identities and mount policy before listing.
Stop on unexpected consent, drive ambiguity, a mismatched account or
write access. Do not upload controls or change shares. Empty roots can
establish availability only. This check cannot close the file trial.

For the second readiness step, sign A back in while B stays online.
Expect B's mount ID to stay unchanged before, during and after login.
Check B during the prompt, then compare both users, roots and drives
against their original values and repeat parallel listings. Finally
restart only the test service online and repeat the identity and listing
checks. An online restart cannot demonstrate offline availability.

### Account picker check

With both test accounts ready after the online restart, select B in
A's reauthentication prompt. Expect an explicit different-account
refusal, unchanged identities and storage roots, and both accounts ready
again without intervention. Stop if Cirrove accepts the substitution.

### Observations

One isolated 0.5.1 development client and matching service ran on
Hyprland with a private session bus, keyring, socket and state. Both
temporary directory variables pointed to the same disk-backed Btrfs
directory. The private manifest records the binary digests and commands.

Each sign-in offered one Business drive. Both accounts reached ready
with a successful feed refresh. The two Graph users, Cirrove account
IDs, credential references, drives and roots differed. Each service
record matched the stored selection and its own read-only FUSE mount.

| Step | Observation |
| --- | --- |
| First connection of both users | Three paired listings with both directory handles open returned zero entries on each side. |
| A suspended at the sign-in prompt | B retained its mount ID and returned three empty listings. |
| A signed in again | A initially reported an update in progress. Both reached ready without intervention. B retained its mount ID. |
| Online restart of the private service | Both feeds recorded successful refreshes after startup. The original identities, drives and roots matched. |
| B selected when signing A back in | The CLI rejected the different account and exited with status 1. Both original connections returned to ready. |

Three paired empty listings passed again after each of the last three
steps. Both test mounts detached on clean shutdown. No file, permission
or sharing change was attempted. Empty roots cannot expose a mix-up of
file contents or establish offline isolation.

## Local kernel comparison, 24 December 2026

Can two simultaneous FUSE mounts backed by deterministic providers
preserve different bytes for the same path, drive ID, item ID and version?
Use fresh state per arm and pin the first account in one arm and the
second in the other. Expect both warm files to retain their respective
bytes through a cold engine restart with providers offline, and only the
selected file to retain a direct pin. Require concurrent reads through
the kernel with no provider reads on restart. A deliberately identical
second payload must fail the comparison. This exercises no Microsoft
service and cannot establish a live file or permission result.

### Kernel observations

The negative control supplied the first account's payload for both
files. The second byte comparison failed as predicted. With distinct
17-byte payloads, both pin selections passed in
`real_two_accounts_keep_same_path_bytes_and_pins_separate_offline` in
[read_only.rs](../../crates/cirrove-service/tests/read_only.rs).
Both mounts returned their own bytes before and after the engines
reopened offline. Both path reports identified the file with all 17
bytes resident and no refusal. Only the selected account reported a
direct pin. Neither provider received another range read during the
offline comparisons. The private temporary directories were on Btrfs.
The separate live results follow below.

## Live file comparison, 24 December 2026

With upload approval, each user uploaded a new private 24-byte text file
through OneDrive at the same relative path. The local controls differed.
OneDrive's Manage Access view independently showed each user as sole
owner of their own file. Neither file was shared or removed.

Both arms used matching 0.5.1 development binaries on Hyprland with fresh
state, a private session bus, keyring, socket and two read-only FUSE
mounts. Private manifests record digests and disk-backed Btrfs temporary
directories. Sign-in order was A then B and B then A. Each primary drive,
root and user matched the earlier readiness baseline. Drive IDs, item IDs,
ETags and content versions differed between users and matched across arms.

Each arm started with neither file pinned. Before pinning, after pinning,
after reauthenticating A, after a network-isolated restart and after
reconnection, each file matched its own local control individually and
in three paired reads with fresh handles. The files stayed fully resident.
Only the chosen pin was reported after pinning. B retained its mount ID
across A's sign-in. Online direct roles were Owner throughout. After
reconnection both accounts reached ready with new successful refreshes,
unchanged item identities and versions. Equal owner roles cannot test
different grants or effective write access.

The first offline setup restricted socket families and prevented FUSE
mounting. A namespace using the ordinary UID also failed to mount.
The successful cold starts used user, mount and network namespaces with
the local user mapped to namespace root and only loopback present.
The kernel reported generic FUSE with each expected Cirrove source and
read-only flag. The offline service reported sign-in required for both
users. The namespace also changed the credential environment, so this
does not isolate the cause of that message. Online restarts recovered
without another sign-in. Cached unpinned reads were allowed by the plan.

A repeat offline check enumerated both directories and queried the
Nautilus extension against the running service for each mount. Its badge
and menu functions returned the kept emblem and stop action only for
the pinned file, and no emblem and the keep action for the other.
This checked extension decisions, not rendered pixels. All test services
stopped. The test did not change production mounts or network settings.

A later [single-account comparison](microsoft-offline-status-2026-12-24.md#results-with-one-business-account)
separated network loss from keyring failure. The original two-account
run did not isolate these conditions.
