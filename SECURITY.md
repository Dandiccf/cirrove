# Security

## Reporting a concern

Use [GitHub private vulnerability reporting](https://github.com/Dandiccf/cirrove/security/advisories/new).
If the form is unavailable, ask for a private contact in a public issue
without describing the problem there. See [GitHub's reporting instructions](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability).

Include the Cirrove version or commit, installation method, Linux distribution,
affected component and expected and observed behavior. For a cloud operation,
identify the provider and whether the connection allowed changes. Use invented
names and disposable examples. Keep credentials, cookies, signed URLs, sync
cursors, raw provider responses and personal file details out of reports.

Review any [diagnostic excerpt](docs/user-guide.md#diagnostics) before sharing
it privately. Connection labels and free text can identify people. Raw status
and service logs lack the diagnostic report's filtering.

## Supported versions

The [support policy](docs/distribution.md#supported-versions) covers the latest
regular release and its predecessor for one release cycle. Check the
[compatibility matrix](docs/compatibility.md) for tested environments.
Development builds can differ from packaged releases.

## Local and cloud data

Cirrove mounts cloud storage on Linux. On writable connections, changes
inside a mount can reach the provider, including removals. Never use a
live mount for test cleanup.

Cirrove stores OAuth grants in the desktop Secret Service. Native iCloud
sessions and iCloud upload checkpoints use sealed files with keys in the
desktop keyring. The index, cached content and pending edits can contain
private information. Keep the entire state directory private. In
0.5.1 and earlier, the `cirroved.service` user unit passes
`--state-dir ~/.local/state/cirrove` explicitly, whereas CLI and desktop
commands default to `$XDG_STATE_HOME/cirrove` when `XDG_STATE_HOME` is set
unless `--state-dir ~/.local/state/cirrove` (or `--state ~/.local/state/cirrove`
for offline recovery commands) is supplied; development builds after 0.5.1 use
`--state-dir %S/cirrove` in `cirroved.service` so the user unit follows
`$XDG_STATE_HOME` as well.

[Uninstalling packages](docs/user-guide.md#removing-cirrove) leaves user
state and keyring entries in place. Removing a connection with `cirrove forget`
or **Remove** moves its local account directory aside under `removed/` in the
state directory rather than deleting it (`cirrove local-data --discard-removed`
permanently deletes all set-aside directories in that state root, while keyring
entries stay until removed from the desktop keyring). Removing a local
connection and revoking cloud access are separate operations.

The [review record](docs/distribution.md#dependency-and-security-review)
and [25 December 2026 independent security review](docs/security-review-2026-12-25.md)
record the automated checks, covered components, resolved findings and scope
boundaries.
