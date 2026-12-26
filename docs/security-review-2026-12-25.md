# Independent security review, 25 December 2026

This document records the cross-provider independent security review of
Cirrove `0.5.1` for Milestone 6
([product-milestones.md](product-milestones.md#6-installable-onedrive-10)
and [distribution.md](distribution.md#dependency-and-security-review)).
Sensitive probe transcripts and throwaway test keys remain in private local
storage (`.local-state/m6-security-review-20261225/`) and are not committed.

## 1. Reviewer, reviewed version and environment

| Field | Value |
| --- | --- |
| Reviewer | `Claude Opus 5.6` (`claude-opus-5-6`, Anthropic, via Claude Code; no sub-agents) |
| Review type | Cross-provider AI code audit and isolated `bwrap` adversarial testing (Round 1 + Re-checks #1–#4) |
| Date | 25 December 2026 |
| Base commit | `52503d4144843879b5f1641b08ff43f0a83edc26` plus working-tree fixes (`source_reviewed_with_untracked.txt`, 666 tracked and untracked files, SHA-256 `a0fa604eba93d3a2d98c54e2b9a5818dfcd7b7b867f12db745b948821bc71107`) |
| `cirrove` (`0.5.1`) SHA-256 | `a82b7707d812eee176f25e8d570ec5acb419c6ac62af6cddde7ef4eb223932bb` |
| `cirroved` (`0.5.1`) SHA-256 | `714077a1a2a0828c8cbf34e2e70b7f792c1efdd2672300d5f3d06539593f266e` |
| `cirrove-desktop` (`0.5.1`) SHA-256 | `9d72735710223a3df149eb26c668a828176c558434461596bc3994f34f8c7e6c` |
| `cirrove-tray` (`0.5.1`) SHA-256 | `af942d690ccf349cbe9def948d960b4a5eaa64b4470abeec24d5fd23157bde8d` |
| Sandbox & filesystem | `bwrap` with isolated user, PID, network, IPC and UTS namespaces (loopback only, host state/config/mount/runtime masked with `tmpfs`); scratch storage asserted as `btrfs` via `findmnt` |

## 2. Covered components and checks by mandatory area

All eleven workspace crates (`cirrove-allocator`, `cirrove-auth`,
`cirrove-core`, `cirrove-desktop`, `cirrove-dropbox`,
`cirrove-googledrive`, `cirrove-icloud`, `cirrove-nextcloud`,
`cirrove-onedrive`, `cirrove-service`, `cirrove-store`),
[`.cargo/audit.toml`](../.cargo/audit.toml), `Cargo.lock`,
`packaging/systemd/cirroved.service`, the Arch/Debian/Fedora package recipes,
`packaging/nautilus/cirrove.py` and `packaging/dolphin/` were covered:

1. **Sign-in and credential handling**
   ([`cirrove-auth`](../crates/cirrove-auth/src/lib.rs),
   [`cirrove-onedrive`](../crates/cirrove-onedrive/src/lib.rs),
   [`cirrove-googledrive`](../crates/cirrove-googledrive/src/lib.rs),
   [`cirrove-dropbox`](../crates/cirrove-dropbox/src/lib.rs),
   [`cirrove-nextcloud`](../crates/cirrove-nextcloud/src/lib.rs),
   [`cirrove-icloud`](../crates/cirrove-icloud/src/lib.rs),
   [`sealed_session.rs`](../crates/cirrove-icloud/src/sealed_session.rs)):
   - Verified `127.0.0.1`-only loopback callback listener, PKCE `S256`,
     ID-token signature/issuer/audience/nonce checks and account-bound token
     refresh. Wrong, missing or replayed OAuth `state`, replayed authorization
     codes, mismatched `Host`, `POST` bodies and 40 KiB oversized requests all
     returned HTTP `400` without disturbing the pending login.
   - Exercised 20 hostile Nextcloud sign-in responses (`file:`, `javascript:`
     and `--flag` login URLs, off-origin login/poll/server endpoints, path
     traversal and NUL bytes in user IDs and DAV `href`s, plain HTTP and URL
     userinfo); all 20 were refused and `xdg-open` always received a single
     validated HTTPS URL argument. HTTP `307` redirects at login, poll, profile
     and WebDAV steps sent zero requests or credentials to a second origin.
   - Verified Secret Service keyring storage, `0600` `accounts.json` creation
     under `umask 0000`, absence of credentials from disk and `RUST_LOG=trace`
     output, and AES-256-GCM random-nonce account-bound AAD sealing (`0600` in
     `0700` directories) for native iCloud sessions and upload checkpoints.
     Removed `Debug` derives from `DownloadLocation` and `DownloadToken` (`I2`)
     and added `(st_dev, st_ino)` fd verification and bounded reads in
     `read_sealed` (`I3`).
2. **Storage of local data**
   ([`cirrove-store`](../crates/cirrove-store/src/lib.rs),
   [`blocks.rs`](../crates/cirrove-store/src/blocks.rs),
   [`content.rs`](../crates/cirrove-service/src/content.rs),
   [`journal/`](../crates/cirrove-service/src/journal.rs),
   [`native_import.rs`](../crates/cirrove-service/src/native_import.rs),
   [`accounts.rs`](../crates/cirrove-service/src/accounts.rs)):
   - Verified `0700` directory and `0600` file enforcement under `umask 0000`
     (refusing `0777`, `0755`, `0701` and symlinked state/socket directories),
     SHA-256-addressed content-cache filenames (preventing remote ID path
     traversal), component-by-component `O_NOFOLLOW` local export checks,
     in-memory iWork ZIP validation (`..`, absolute paths, control characters,
     duplicate/overlapping entries, ZIP64, special files and 64 MiB archive /
     decompressed caps), and separation of network `.await` points from
     settings locks and SQLite transactions.
   - Resolved **`F1` (Medium)**, **`F4` / `N1` (Low)**, **`N2` (Low)** and **`N3` (Low)**:
     `discard_set_aside` now opens `state` and `removed` with
     `O_DIRECTORY | O_NOFOLLOW`, verifies UID, `0700` permissions and matching
     `st_dev`, parses `/proc/self/mountinfo` as raw bytes split strictly on
     `b'\n'` and ASCII `b' '` (allowing empty `mount_source` such as blank-source
     `tmpfs` while failing closed on malformed lines in both `discard_set_aside`
     and `manager::mount_record_at_bytes`, and catching bind mounts even when
     `root` or state paths contain `NBSP`, `U+3000`, `CR`, `FF`, `VT`, `NEL` or
     non-UTF-8 bytes), requires every entry in `removed/` to be a
     `<uuid>-<timestamp>` directory before unlinking via descriptor-relative
     `openat`/`unlinkat`, and `Settings` / `connect-*` resolve intermediate
     symlinks component-by-component up to 40 hops before applying `..` so any
     mount path overlapping or enclosing the state directory (including dangling
     and `symlink/..` chains) is refused while broken external symlinks on one
     saved account do not take other accounts offline. Re-checks #2–#4 passed
     `48/48` adversarial `bwrap` disposal scenarios (`0` victim files deleted,
     whereas `43/48` deleted victim data on `0.5.0` as a sensitivity control),
     `20/20` `N2` blank-source/malformed `mountinfo` probes, `78/78` named
     symlink/availability/containment probes (`p22` + `p24`) and `4,200/4,200`
     randomized symlink-graph equivalence checks (`p25` + `p26`). `Store::open`
     and `BlockIndex::open` pre-create `metadata.db` and `blocks.db` with `0600`
     (`create_new`) and tighten existing files via path-based `chmod` without
     opening/closing descriptors that would release SQLite's POSIX `fcntl`
     locks (`11,705` lock samples retained).
3. **Mounted writes, FUSE, control socket and file-manager integrations**
   ([`filesystem.rs`](../crates/cirrove-service/src/filesystem.rs),
   [`lib.rs`](../crates/cirrove-service/src/lib.rs),
   [`manager.rs`](../crates/cirrove-service/src/manager.rs),
   [`engine.rs`](../crates/cirrove-service/src/engine.rs),
   [`cirrove.py`](../packaging/nautilus/cirrove.py),
   [`packaging/dolphin/`](../packaging/dolphin)):
   - Live control-socket probes confirmed `8,192`-byte frames succeed,
     `8,193`-byte and `64 MiB` frames are reset without unbounded allocation,
     non-UTF-8/malformed/deeply nested JSON is rejected, stalled clients time
     out at `3.0 s`, and unconfirmed permanent deletion and competing daemons
     are refused.
   - Source audit confirmed FUSE mounts omit `allow_other`, set `nosuid`,
     `nodev` and `default_permissions`, reject empty, `.`, `..`, `/` and NUL
     remote names, return `EROFS` on read-only connections, re-verify OneDrive
     item identity/version before permanent deletion (refusing folders and
     shortcuts), and pass structured JSON without shell command execution in
     both Nautilus and Dolphin integrations.
4. **Diagnostic output and logging**
   ([`diagnostics.rs`](../crates/cirrove-service/src/diagnostics.rs),
   [`cirrove.rs`](../crates/cirrove-service/src/bin/cirrove.rs),
   [`failures.rs`](../crates/cirrove-desktop/src/model/failures.rs)):
   - Verified `cirrove diagnose` `0600` exclusive file creation under
     `umask 0000` (refusing existing files and dangling symlinks), single-arg
     `journalctl` `--since` handling across seven injection payloads, `5.0 s`
     timeout and `1 MiB` output cap, sanitized `io::ErrorKind` desktop failure
     models, and expanded redaction (**`F2`**) covering JWTs, `Bearer`/`Basic`
     headers, Google (`ya29.`, `1//`), Dropbox (`sl.`), Microsoft (`M.C`,
     `M.R`), Nextcloud app passwords, hyphenated `key="…"` cookies
     (`X-APPLE-WEBAUTH-TOKEN`), `ws://`/`wss://`/`davs://` URLs, 64-hex
     digests and `.sharepoint.com`/`.1drv.com`/`.icloud-content.com` hostnames
     (25 fuzz runs clean).
5. **Package updates, build and supply-chain posture**
   ([`package_update.rs`](../crates/cirrove-service/src/package_update.rs),
   [`package_updates.rs`](../crates/cirrove-desktop/src/ui/package_updates.rs),
   [`cirrove-allocator`](../crates/cirrove-allocator/src/lib.rs),
   [`.cargo/audit.toml`](../.cargo/audit.toml),
   [`packaging/`](../packaging)):
   - Verified HTTPS-only release checks, strict GitHub host allowlist and
     3-redirect cap, `2 MiB` metadata and `256 MiB` package caps, regular
     SemVer tag and `^[A-Za-z0-9._-]+$` filename validation, `create_new`
     staging, mandatory SHA-256 verification before `sudo` argv execution (no
     shell string), `UMask=0077` in `cirroved.service`, absence of destructive
     maintainer scripts, commit-pinned CI workflow actions, accurate workspace
     `unsafe_code` disclosure (**`F3`**) and `RUSTSEC-2023-0071` public-key-only
     production usage (**`I8`**).

## 3. Disposition of findings and follow-up decisions

| ID | Severity | Disposition | Resolution / follow-up decision |
| --- | --- | --- | --- |
| `F1` | Medium | **Closed** | Pre-fix failing tests (`discard_refuses_symlinked_removed_directory_and_non_set_aside_entries`, `settings_refuse_mount_paths_inside_or_enclosing_state_directory`, `settings_refuse_dangling_symlink_pointing_into_state_directory`, `mountinfo_guard_refuses_mounts_at_or_beneath_removed`); `O_DIRECTORY \| O_NOFOLLOW` descriptor-relative deletion, byte-exact `mountinfo` check and state/mount disjointness verified across `48/48` `bwrap` probes in Re-check #2. |
| `F2` | Low | **Closed** | Pre-fix failing test (`provider_tokens_bearer_headers_cookies_and_non_http_urls_are_redacted`); extended `diagnostics::redact_text`. Remaining free-text shapes (`access_token:…` with colon, query substrings outside URLs, `host:port`) are accepted heuristic limits covered by the user guide's manual-review warning. |
| `F3` | Low | **Closed** | Updated [distribution.md](distribution.md#dependency-and-security-review) to document `unsafe_code = "forbid"` in 10 crates and `deny` + three audited glibc calls (`mallinfo2`, `malloc_trim`) in `cirrove-allocator`. |
| `F4` | Low | **Closed** | Pre-fix failing test (`store_creates_database_file_with_owner_only_permissions`); `metadata.db`, `blocks.db` and new `-wal`/`-shm` files are created `0600` even under `umask 0000`. |
| `N1` | Low | **Closed** | Pre-fix failing test (`second_store_open_preserves_sqlite_posix_locks_and_blocks_db_is_private`); `ensure_private_database_file` uses `create_new(0600)` only when absent and path-based `chmod` otherwise, preserving SQLite POSIX `fcntl` locks (`11,705` live daemon samples in Re-check #3). |
| `N2` | Low | **Closed** | Pre-fix failing tests (`mount_record_at_detects_empty_source_mounts`, `mountinfo_guard_refuses_mounts_at_or_beneath_removed`); `parse_mountinfo_line` accepts empty `mount_source` (`tmpfs  rw`) while requiring `super_options`, and `validate_mount_directory` / `recover_disconnected_mount` use byte-level `mount_record_at_bytes` failing closed on malformed lines (`20/20` `bwrap` probes in Re-checks #3 and #4). |
| `N3` | Low | **Closed** | Pre-fix failing tests (`dangling_external_mount_symlink_on_one_account_does_not_block_loading_disabling_or_forgetting`, `symlink_parent_traversal_follows_intermediate_symlinks_before_dotdot`); `resolve_path_following_symlinks` expands intermediate symlinks up to 40 hops before applying `..` (matching kernel `realpath`) and distinguishes `Complete`, `SymlinkLoop` (`ELOOP`) and `Inaccessible` (`EACCES`) so broken external symlinks on one saved account leave healthy accounts, `disable`, `forget` and `--discard-removed` operational while failing closed on any state-directory overlap or mode-`000` parent (`40/40` availability checks, `25/25` `p22`, `53/53` `p24`, `3/3` `p27` and `4,200/4,200` randomized graph probes in Re-checks #3 and #4). |
| `I1` | Informational | **Accepted** | OAuth authorization URL (with `state`) is passed as `xdg-open`'s argv; authorization-code interception remains mitigated by PKCE `S256` and loopback callback binding. |
| `I2` | Informational | **Closed** | Removed `Debug` from `DownloadLocation` and `DownloadToken` in `cirrove-icloud`. |
| `I3` | Informational | **Closed** | `read_sealed` verifies `(st_dev, st_ino)` equivalence on the open descriptor and bounds reads with `take(MAX_SEALED_BYTES + 1)`. |
| `I4` | Informational | **Accepted** | Control socket mode is tightened immediately after `bind` inside a `0700` parent runtime directory, so other local users cannot traverse to it. |
| `I5` | Informational | **Accepted** | Same-UID 200-connection flood temporarily delays/resets `status` and recovers cleanly afterwards; no cross-user boundary exists because the socket directory is `0700`. |
| `I6` | Informational | **Accepted** | Opt-in `RUST_LOG=trace` records provider server hostnames without credentials; normal logs and `cirrove diagnose` redact private hosts. |
| `I7` | Informational | **Accepted** | The in-app package updater verifies HTTPS GitHub release digests before `sudo` installation but does not verify separate Sigstore build attestations; [user-guide.md](user-guide.md) documents manual `gh attestation verify` and future signed APT/COPR channels remain separate open scope. |
| `I8` | Informational | **Closed** | Clarified in [`.cargo/audit.toml`](../.cargo/audit.toml) that synthetic RSA keys appear only in unit tests and never in production code. |

Additional low-priority hardening noted for future consideration: using Linux
`openat2(..., RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS)` in `discard_set_aside`
would also close same-user concurrent bind-mount races and `/proc/<pid>/root`
cross-namespace state paths without relying solely on `/proc/self/mountinfo`.

## 4. Exclusions and scope boundaries

- **Reviewer independence boundary:** Performed by an independent cross-provider
  AI model (`Claude Opus 5.6`), not an external human security consultancy or
  penetration-testing engagement.
- **No live cloud or production signing targets:** Live Microsoft, Google,
  Dropbox, Nextcloud and Apple servers were not attacked or mutated; all network
  probes used local TLS/HTTP mocks over sandbox loopback. Production APT/COPR
  repository signing keys and GitHub organization controls were outside scope
  (see [local APT channel test](distribution.md#local-apt-channel-test)).
- **Kernel FUSE boundary:** Sustained live FUSE mounts and kernel-driver fuzzing
  requiring writable host `/sys/fs/fuse/connections` were excluded to avoid any
  interaction with the host's live mount; FUSE mount flags, read-only `EROFS`
  handlers and filename validation were audited in source (and covered by the
  existing mounted integration suite).
- **Threat model exclusions:** Root-level or kernel attackers, physical/cold-boot
  extraction of unlocked desktop keyrings, and post-exploitation of an already
  compromised same-UID session beyond the filesystem/mount containment guards
  above.
