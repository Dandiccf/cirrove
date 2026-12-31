# ADR 0017: External providers run in their own process

Status: proposed for external provider protocol v1. The wire types are defined.
Host controls below are acceptance requirements for integration.

## Context

[ADR 0001](0001-provider-native-core.md) put provider semantics behind typed
interfaces. [ADR 0009](0009-a-second-provider.md) showed where they differ.
A third party should be able to ship a provider independently without getting
the daemon's address space, every connected account or a second implementation
of the journal.

Loading a Rust `.so` with `dlopen` ties the daemon to an unstable Rust ABI.
A C ABI still needs ownership, panic and allocator conventions plus an unsafe
loading boundary. Either library can read daemon memory or take down all mounts.
Sandboxing the process after loading it would also constrain the daemon.

## Decision

Give the adapter a subprocess and a versioned exchange over stdin and stdout.
Bind it to one account. Check the provider ID and protocol during handshake.
Use [the protocol crate](../../crates/cirrove-plugin-protocol/src/lib.rs) for
both envelopes. A big-endian u32 byte count precedes each of a UTF-8 JSON
header and a raw payload, including an empty payload. Reject lengths above
1 MiB and 16 MiB respectively before allocation. File ranges and upload chunks
avoid Base64 expansion and a second JSON representation. Ordinary safe Rust
I/O preserves `unsafe_code = "forbid"`.

Treat every response as untrusted. Require six independent controls.

1. **Installation.** Check path components, ownership and permissions, including
   `0700` private user directories. Refuse traversal, symlinks and foreign
   writers. Pin the approved executable's SHA-256, compare in constant time
   at launch and bind execution to the checked file. A digest detects a change.
   Publisher provenance requires separate verification.
2. **Process.** Start with `env_clear()`, close unrelated descriptors and use
   bubblewrap namespaces. Expose read-only runtime dependencies and private
   scratch space. Exclude the user's `$HOME`, D-Bus, desktop sockets, daemon
   state and cloud mounts. Fail closed if required isolation is unavailable.
3. **Credentials.** The daemon brokers Secret Service and checkpoint
   storage. Deliver only the selected account's needed secrets in the binary
   payload of `Handshake` or `VerifyAccount`. Keep both frame sections and
   child diagnostics out of logs.
4. **Origins.** Parse and check HTTPS origins against `allowed_url_origins`.
   Only `allow_configured_https_origin` can add the user's configured HTTPS
   origin. Validate dynamic endpoints and browser and sharing results before
   use. The plugin must also enforce its HTTP policy. A mount namespace cannot
   enforce an HTTPS allowlist.
5. **Write authority.** Require user consent and verified access. Gate every
   overwrite on `write_replace_if_match` and a server-enforced revision
   precondition at commit. Independently validate scope, identity, destination,
   type, size and revision evidence against the journal before advancing a
   receipt. Reconcile a lost response before retry. Retain ambiguous edits.
6. **Consent (planned UI).** Before connection, show the external publisher, binary identity,
   origins, credential exposure and requested access in the UI. Require explicit
   trust and separate write consent. Revisit trust on changes.

## Current integration and planned controls

Cirrove 0.9.2 supports installation and connection through GTK4 and the CLI.
GTK4 renders `fields` forms and manages credentials and access. Verification
remains CLI-only. Interactive publisher trust dialogs remain planned.

Usable v1 plugins MUST declare `auth.kind = "fields"`. For synthetic or
public fixtures with no credentials, use `{"kind":"fields","fields":[]}`.
There is no `"none"` variant. `auth.kind = "oauth2_pkce"` is reserved in the
v1 manifest and protocol. The service rejects it during verification and
connection with `plugin OAuth sign-in is unavailable`.

**Review third-party code and check that `/usr/bin/bwrap` is installed
and working before verification.** The CLI verifier, connection flow and
daemon startup use `AutoPreferBubblewrap`. If the Bubblewrap namespace
probe fails, `EnvironmentOnly` uses `env_clear()` and a private `TMPDIR`
without filesystem namespace isolation. The plugin then has your filesystem
access. Both modes allow network traffic. Verification runs the executable
before reporting the isolation mode.

| Action | CLI syntax |
| --- | --- |
| List and recheck pins | `cirrove plugin list [--state-dir <DIR>] [--json]` |
| Trust a user bundle | `cirrove plugin install <DIR> [--state-dir <DIR>]` |
| Run read-only checks | `cirrove plugin verify <DIR> [--field KEY=VALUE ...] [--secret KEY=VALUE ...] [--secret-env KEY=VARIABLE ...] [--secret-stdin KEY ...] [--json]` |
| Forget a user bundle | `cirrove plugin remove <PROVIDER_ID> [--state-dir <DIR>]` |
| Connect an account | `cirrove connect-plugin <PROVIDER_ID> --label <NAME> --mount-path <DIR> [--state-dir <DIR>] [--collection <ID>] [--write-access] [--field KEY=VALUE ...] [--secret KEY=VALUE ...] [--secret-env KEY=VARIABLE ...] [--secret-stdin KEY ...]` |

For the [guide's synthetic bundle](../plugin-authoring.md#verify-install-and-connect),
use `cirrove plugin verify ./ext.acme.archive --secret-stdin token`.
Installation records the directory in place and pins the executable digest. Pass
`--secret-stdin token` again when connecting and specify `--collection`
if the plugin returns multiple collections. Keep write consent separate.

## Consequences

The wire version replaces a shared compiler ABI. Framing adds copies, deadlines,
cancellation and child supervision. A process exit breaks a request without
unwinding the daemon. It says nothing about whether a dispatched write committed.
SQLite publication, FUSE, pins, recovery and desktop policy stay in Cirrove.

A networked plugin can misuse credentials it receives or misrepresent the
remote service. Neither confinement nor receipt checks prove remote honesty.
Start read-only and qualify each capability against the actual endpoint.
See the [authoring guide](../plugin-authoring.md) for the release gates.
