# User guide and support policy review, 22 December 2026

This is an AI second reading of the development checkout based on
`52503d41`. It records the guide as it stood before corrections. Line
numbers below refer to that snapshot. A human reader still needs to
follow the instructions on a packaged installation. This review does
not sign off milestone 6.

I compared the [guide](user-guide.md), [support policy](distribution.md#supported-versions),
package definitions and command implementations. I checked the local
0.5.1 debug CLI with `--version` and `--help` only. I also checked the
argument declarations for `paths`, `unpin`, `forget` and `diagnose`
at the 0.5.0 release tag (`3b83c7e3`). No service, live account, journal
or package manager was used. I did not perform the separate synthetic
diagnostic run described in the acceptance ledger.

## Correct before following the instructions

1. **Removal and recovery.** Guide lines 451–468 omit the requirement to
   disable the connection and imply recovery within an hour. Before
   uninstalling, check for pending changes, finish uploads and preserve
   any recovery copies outside the mount. For a connection labelled
   `work`, run `cirrove disable work`, wait for the mount to stop, then
   use `cirrove forget work`. Stop if it reports unsent changes.
   [accounts.rs](../crates/cirrove-service/src/accounts.rs) lines
   1904–1947 remove the settings entry and set aside the account directory.
   There is no one-hour restore guarantee. Lines 2059–2080 make
   `local-data --discard-removed` apply to **all** set-aside directories
   in that state directory. Review `cirrove local-data` first.
   [lib.rs](../crates/cirrove-service/src/lib.rs) lines 228–239 use
   `XDG_STATE_HOME` when configured. The desktop keyring is separate.
2. **Account selection.** Guide lines 323–327 give the account as a
   positional argument to `paths`. It becomes another path, leaving
   account selection unspecified. Use `cirrove paths --label work Documents/Reports`.
   Give a complete unpin example such as `cirrove unpin work --path Documents/Reports`.
   See [CLI declarations](../crates/cirrove-service/src/bin/cirrove.rs)
   lines 939–948 and 1009–1016 and the release declarations at 927 and 997.
3. **Arch package selection.** Guide line 49 uses a wildcard that can
   include debug packages and older builds. The shell ignores the
   explanatory comment. Use the exact paths printed by the
   [builder](../scripts/build-arch-package.sh) lines 70–72 and 100–105.
   Include Dolphin only for installations that need it.

## Troubleshooting and supported versions

- Guide lines 404–406 treat every browser launch failure as a missing
  `xdg-open`. [accounts.rs](../crates/cirrove-service/src/accounts.rs)
  lines 336–343 and 403–406 distinguish an absent launcher from a
  launcher that cannot open the default HTTP or HTTPS browser. Give
  separate instructions for those messages.
- Guide lines 408–415 promise an hour at most, yet the
  [recorded trial](benchmarks/revoked-grant-and-reauthentication.json)
  observed 66 minutes. Describe the observation without a fixed upper
  bound. Withdrawal of app consent differs from losing access to one file.
- Guide lines 83–101 promise both GNOME extras automatically. The
  [Debian control file](../packaging/debian/control) line 28 and
  [Fedora spec](../packaging/rpm/cirrove.spec) lines 57–58 list recommendations.
  The [Arch recipe](../packaging/arch/PKGBUILD) lines 111–113 lists
  optional dependencies. Tell readers to check installation and
  enablement if the icon is missing. Debian control defines core and
  desktop packages only, so qualify the Dolphin instructions by platform.
- Guide lines 476–488 and distribution lines 383–390 agree on the latest
  regular release plus its predecessor for one cycle. The release page
  referenced at distribution lines 3–7 names Fedora 42 while the policy
  says “current Fedora”. Distinguish the version used to build RPMs from
  the target policy. Link each tested desktop and distribution to its
  actual installation evidence. A local 0.5.1 build cannot establish a
  change in release or support status.

## Diagnostics

Guide lines 424–447 match the command options and implementation in
[cirrove.rs](../crates/cirrove-service/src/bin/cirrove.rs) lines 983–998
and 2233–2295. The CLI supplies the minus sign for the journal duration,
so `--since 15min` is correct. The default is two hours. Failed journal
collection can yield an empty excerpt. Standard output bypasses file
creation. File output uses exclusive creation with mode 0600.
[diagnostics.rs](../crates/cirrove-service/src/diagnostics.rs) lines
44–63 preserve connection labels. The guide's warning about free text
and labels is important. Mirror it in `diagnose --help`, where “account
names” can be read as including those labels.

For the remaining reader check, use a disposable profile on a supported
package installation. Follow the corrected account-selection instructions
with two labels. Compare the preview and a saved diagnostic excerpt in
a private directory, check overwrite refusal and identify the visible
labels before sharing anything. Record the package versions, desktop,
ambiguous steps and outcome without attaching raw diagnostics.

## Corrections after the review

The [guide](user-guide.md) now gives the account selector for path status,
complete pin and unpin examples, the unmount and disable steps before
removal, and the scope of permanent disposal. It distinguishes keyring and
state storage, uses the Arch builder's exact package list, explains the
optional GNOME integrations and identifies the available Dolphin packages.
Browser troubleshooting separates missing and unsuccessful launchers.
The 66-minute observation is labelled as one trial. The [support policy](distribution.md#supported-versions)
distinguishes the build environment from historical Fedora install evidence.

I compared the revised examples with the argument forms and options in
nine local help screens (`pin`, `paths`, `pins`, `unpin`, `jobs`, `stop`,
`disable`, `forget`, `local-data`). I also checked the integration package
names against the three recipes and verified the support section links.
The development CLI now warns that connection labels remain visible
and free text may contain personal details. The
[CLI test](../crates/cirrove-service/tests/cli_help.rs) reproduced the
missing warning and passed after the change. The packaged walkthrough
remains open.

## Follow-up on development commands

The guide distinguishes the recorded-drive unpin option from the 0.5.0
command and explains metadata checks on read-only mounts. A
[synthetic status check](validation.md#integrated-development-check-and-diagnostic-follow-up-22-december-2026)
also found relative pin paths and job filenames visible in diagnostics.
The development CLI now masks these fields. The packaged walkthrough
should include a disposable pin and job with recognisable sample names.
Check labels and counters separately from paths and free text.

## Follow-up on recovery and sign-in

An additional AI review compared the guide with the desktop model, sign-in
dialog, working-copy export warning and CLI. The guide now distinguishes
a failed upload from an interrupted local write, separates activity labels
from `cirrove recent` output, and describes iCloud sign-in and the status
protocol warning. The independent walkthrough remains open.

## Release instructions follow-up

The [0.5.0 release](https://github.com/Dandiccf/cirrove/releases/tag/v0.5.0)
lists core packages for Arch, Ubuntu and Fedora. At tag `v0.5.0`
(`3b83c7e3`), `ConnectIcloud` accepts the guide's label, Apple ID, mount
path and state directory. New trials now point to the 0.5.0 release
instructions instead of 0.2.0. The release's desktop update action starts
a manual check. Commit `51d22a24` added the daily option after that tag.
The guide now identifies that option as a development feature. These
checks cover source and the public asset list. No installation or Apple
sign-in was performed.

## Reporting policy follow-up

The former [security policy](../SECURITY.md) still described a metadata
client without mounts, uploads or sign-in. It now points to the same
support window and diagnostic precautions as the guide. The storage
summary follows [account setup](../crates/cirrove-service/src/accounts.rs),
[upload checkpoint selection](../crates/cirrove-service/src/manager.rs)
and [iCloud session storage](../crates/cirrove-icloud/src/sealed_session.rs).
The independent reader should check the reporting route without submitting
a report and compare the stated retention of local data with the removal
instructions. This source comparison provides no independent sign-off.

## Offline selection follow-up

The [command help and service tests](validation.md#selected-mount-for-offline-files-22-december-2026)
cover the positional account label and primary drive lookup. In the
packaged walkthrough, use the same relative path on two connections.
Check which account receives the pin and compare the `pins` and `paths`
results. Record the desktop and daemon versions separately.

## OneDrive conflict recovery follow-up

The [guide](user-guide.md#when-the-cloud-refuses-a-change) now places
export before **Keep both copies**. The [journal](../crates/cirrove-service/src/journal/rescue.rs)
resolves original operations when it queues a copy. The [export path](../crates/cirrove-service/src/journal/export.rs)
does not accept a resolved OneDrive save. The CLI at `v0.5.0` and in
this checkout provides the save UUID in `recent` and the `export-save`
command. The independent installed walkthrough should check the order,
the private destination, and the difference between queueing and upload
completion using only approved disposable data.

## Installed CLI walkthrough, 24 December 2026

On Arch Linux with Hyprland, the installed core, desktop and Dolphin
packages were 0.5.0-1. The CLI and daemon binaries reported 0.5.0.
The installed CLI ran in a disposable profile with a private socket,
two synthetic account rows and a substitute journal command. No live
journal, production socket or cloud account was used.

The 15-minute preview and saved report matched byte for byte. The file
mode was 0600. The repeated save refused to overwrite it and preserved
its bytes. The journal command received the requested 15 minutes and
defaulted to two hours on the attempt without a time option. Both
connection labels were visible. Recognizable email addresses and
absolute paths were masked. A relative pin path remained visible.
An HTTP address with a query immediately after the hostname also kept
the private hostname and query inside the URL placeholder.

The regression test
`diagnostic_urls_hide_private_hosts_and_pathless_queries` failed before
the change. All ten diagnostic tests passed after it. A fresh 0.5.1
development CLI repeated the walkthrough with the same fixture. All
three synthetic markers were absent and both labels were retained.
The guide now warns users of 0.5.0 to inspect URL placeholders too.
The installed package remains unchanged. This automated exercise does
not supply the independent reader or security sign-off.

## Packaged account selection, 24 December 2026

The [two-label walkthrough](benchmarks/guide-two-labels-2026-12-24.md#result)
used two read-only accounts on the same library. The guide's pin,
path status, pin list, jobs and unpin examples selected the intended
account. An immediate pin list lagged path status after all four
changes. Both selections persisted across separate service restarts.
An independent reader should check whether the revised instructions
make it clear when to wait, how to check the selected account and
why cached bytes may remain after unpinning.

## Journal collection comparison, 24 December 2026

The GitHub release list showed [0.5.0](https://github.com/Dandiccf/cirrove/releases/tag/v0.5.0)
and [0.4.0](https://github.com/Dandiccf/cirrove/releases/tag/v0.4.0) as the
two most recent regular releases. I compared the installed Arch 0.5.0-1
CLI with the CLI extracted from the published 0.4.0-1 x86_64 Arch package
after checking the package against GitHub's SHA-256 digest. The installed
packages and running service were left alone. All invocations used an
absent private socket, disposable working directories and synthetic logs.

With a substitute journal command, both published versions and the
earlier development CLI gave identical reports for a missing program,
an exit failure with partial output and an empty successful result.
The [new CLI test](../crates/cirrove-service/tests/diagnose_cli.rs)
failed before the change. The revised development CLI distinguishes
all three outcomes and discards output on failure. All four builds
produced matching preview and file contents, mode 0600 and refused to
overwrite the saved report. The default time window was two hours.

A second comparison used systemd 262 and a separate binary journal made
with systemd-journal-remote. A wrapper added only the explicit journal
file to the real journalctl invocation. Two service entries were 65 and
3 minutes old at creation. A third entry named another service. The
15-minute query selected the newer service entry alone and the default
included both service entries in all three versions tested. None included
the other service or the sample email address. A synthetic hostname
different from this desktop's survived in both release reports. The
revised CLI requests omission of the journal hostname field. An empty
one-minute query and an invalid time expression produced the expected
distinct messages in the revised build.

These checks cover the CLI on one Arch-based host. They supply no
independent reader approval. A reviewer should check that the guide
makes the distinction between an unavailable journal and an empty
result clear and that it identifies both supported release versions.

## Status collection comparison, 25 December 2026

The [seven private socket cases](benchmarks/guide-status-2026-12-25.md)
show why a report from 0.4.0 or 0.5.0 can say the service is unreachable
even though it responded. The [service result instructions](user-guide.md#reading-the-service-result)
separate the release behavior from the new diagnostic messages.
An independent reader should check whether the instructions help them
distinguish a missing service from an incompatible version and locate
the journal excerpt even when status collection fails.

## Recovery preview comparison, 25 December 2026

The [nine client and service combinations](benchmarks/guide-status-2026-12-25.md#recovery-preview-compatibility-25-december-2026)
show why both components need preview support. Ask an independent
reader what they would do if their CLI rejected `--check`. They
should be able to explain why dropping the flag could prevent a
later export using the original ID.

## Journal limits, 25 December 2026

The [CLI tests](../crates/cirrove-service/tests/diagnose_cli.rs) used
a substitute journal reader and an absent service socket. Before the
change, a reader that closed stdout and slept for eight seconds delayed
the report until exit. A 1 MiB plus one byte excerpt also passed through.
Both regression tests failed on that build.

The revised CLI accepts exactly 1 MiB. It omits the whole excerpt on
overflow or timeout, including when the reader keeps its pipe open.
The saved report still gives the service status. Ask the independent
reader how they would investigate an incident from an hour ago when
a five-minute interval would miss it.

## Local format warnings, 25 December 2026

The [offline comparison](benchmarks/microsoft-overlapping-pins-2026-12-25.md#startup-diagnostic-comparison)
checked the generic and specific index failures. Manager tests also
covered a newer journal. A GTK fixture displayed both warnings and
cleared them on reconnect in English and German. The German run used
a German system locale and high contrast. These automated checks
leave the independent walkthrough open.

## Cross-provider independent review and isolated walkthrough, 25 December 2026

On 25 December 2026 a cross-provider reviewer (`Claude Opus 5.6` via
Claude Code, with no sub-agents) independently audited
[user-guide.md](user-guide.md),
[distribution.md](distribution.md#supported-versions),
[SECURITY.md](../SECURITY.md) and this review record across four
rounds (initial audit plus three re-checks) against both the packaged
`0.5.0-1` binaries (`/usr/bin/cirrove`
`9104b94d08fe00ed58f3e98db8263fb0fa6c3bd08bf225e91a11d895d1a727ac`,
`/usr/bin/cirroved`
`97e1070bada9f9b2ab2da442723fa3bc14f27f1363b96d72ec784fafc9957393`),
the `v0.4.0` and `v0.5.0` tagged sources, and the `0.5.1` development
build (`cirrove`
`3076d3ff1d7535a311c7d642f82c7b0c55c224d538a544985703247d644b1498`,
`cirroved`
`76ae39f5fc56b9543c5bce12e824bbc55898395a8daab9016e25bed977a80205`,
`cirrove-desktop`
`ac6b5ba90324ba6055aa8d15ae21a5418a26ede430954757de867818a8f3c2d3`;
`docs/user-guide.md`
`db77397cd7b6f4f4ea0fbe19ed1f553e9c495eac1d73ac363c8136acf2f51c7c`).
Every Cirrove execution ran inside `bwrap` (`--unshare-pid --unshare-net
--unshare-ipc`) with host state, config, mount and runtime paths masked
and `TMPDIR` / `SQLITE_TMPDIR` asserted on `btrfs` via `findmnt`.

### Findings and resolutions across the four rounds

- **Connection removal safety (`G1`, `G10`, `R1`, `R2`, `R5`, `N1`, `N2`):**
  Round 1 found that `0.4.0` and `0.5.0` `unsent_uploads` excluded
  `failed` saves, clamped the scan to the oldest 1,000 upload rows,
  ignored unapplied folder mutations and dirty working files, and still
  counted `resolved` originals after **Keep both copies** as unsent.
  Pre-fix failing tests
  (`forget_refuses_failed_saves_and_unbounded_rows_beyond_one_thousand`
  and
  `forget_allows_removal_after_keep_both_resolves_original_and_copy_uploads`)
  reproduced both defects before `UploadJournal::unsent_work()` replaced
  the bounded scan with an unbounded SQL count across uploads, mutations
  and dirty working files (`28/28` synthetic `forget` cases verified on
  `0.5.1`, including journals initialized by `0.5.0`). Re-checks #1 and #2
  caught that `status` and `recent` do not report an unmounted drive's
  journal, that `recovery-saves` requires `--label` and `--after`
  pagination plus `export-save --offline`, and that `"resolved"` and
  `"preparing"` entries cannot be exported via `export-save`. Re-check #3
  verified `11/11` prescribed offline exports exiting `0` on both
  `0.5.0-1` and `0.5.1` (with default and custom `XDG_STATE_HOME`), with
  zero unsent file bytes lost before `forget`.
- **State paths, downgrade behavior, Nextcloud writes, version markers
  and package instructions (`G2`–`G9`, `G12`–`G16`, `R6`, `N3`, `N4`):**
  Documented `cirroved.service`'s explicit `--state-dir ~/.local/state/cirrove`
  versus `XDG_STATE_HOME` (`--state-dir` for `disable`/`enable`/`forget`/`local-data`,
  `--state` for offline recovery commands), the shared `metadata.db`
  schema upgrade that prevents `0.5.0` `cirroved` from starting after a
  development run, `0.4.0`/`0.5.0` versus development differences for
  `keep-both --check`, `item-access`, `recent` UUIDs and failure reasons,
  Nextcloud opt-in `--write-access` / **Allow changes**, the OneDrive
  folder rename/move exception, `diagnose --since` help wording and
  bounded local `journalctl` inspection, per-distribution removal
  commands (`systemctl --user disable --now cirroved`, `pacman -R`,
  `dnf remove`, `apt purge`), exact Arch builder paths in
  [distribution.md](distribution.md), and two stale heading anchors in
  [roadmap.md](roadmap.md) and [validation.md](validation.md).
- **Diagnostic free-text redaction (`G11`, `R3`, `R4`, `N6`):**
  Pre-fix failing tests
  (`single_quoted_paths_spaced_paths_and_bracketed_emails_are_redacted`
  and
  `key_quoted_apostrophe_and_multiword_paths_redact_without_eating_diagnostics`)
  reproduced leaks in single-quoted paths, `key='…'` / `key="…"`
  attributes, internal apostrophes (`Bob's`), angle-bracketed emails and
  paths, and multi-word unquoted paths ending in a slash segment or
  filename extension, while preserving `I/O error`, `0.5.1-1.fc42` and
  `client/server`. In Re-check #3, `32/33` probe cases redacted cleanly
  on `0.5.1`, and the guide explicitly discloses the remaining heuristic
  limits (unquoted folder names with spaces and no trailing slash or
  extension, and quotes embedded inside surrounding punctuation).

### Non-blocking low notes and scope boundaries

- **Low notes left open:** In `0.5.1`, up to five words immediately after
  an unquoted `<path>` can be folded into `<path>` if one of those words
  has a file-like extension such as `cirroved.service` or `metadata.db`
  (`N5`). When a mount never came up, the window button label reads
  **Cancel mount** rather than **Unmount** (`O1`). Exporting an unsent
  save offline intentionally leaves it queued in the journal, so `0.5.1`
  `forget` still requires `--discard-unsent` when discarding an unuploaded
  save after export, as its refusal message states (`O2`).
- **Scope boundaries:** This sign-off is an independent cross-provider AI
  walkthrough using isolated `bwrap` sandboxes and synthetic journals,
  status sockets and log streams; it did not use `/dev/fuse`, live cloud
  accounts, a desktop keyring, package-manager transactions on the host,
  or a human reader clicking through the graphical session.
