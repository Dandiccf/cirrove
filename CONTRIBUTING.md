# Contributing to Cirrove

Cirrove is early-stage infrastructure. Start with a focused issue or draft change
that states the behavior, its failure cases and the validation evidence.

Read [Architecture](docs/architecture.md) and [Roadmap](docs/roadmap.md). Run the
checks in [Development](docs/development.md). Keep provider details out of the
filesystem layer and long network requests out of database transactions.

Tests should cover behavior and failure boundaries: dropped requests, interrupted
pagination, stale cursors, authentication expiry, throttling and concurrent reads.
Use fake providers and sanitized fixtures by default. A passing mock test is not a
claim that a real account has been validated.

Never include access/refresh tokens, signed download URLs, account identifiers,
real filenames, tenant configuration or user documents in fixtures or issue logs.
Use scoped synthetic examples. Do not run mutation tests against production drives.

Changes are contributed under Apache-2.0. Preserve attribution when importing code;
do not copy code from another project without checking license compatibility.
Keep changes small enough to review and update the implemented/planned distinction
in the README when capabilities change.

## Building and submitting a cloud storage plugin

External storage adapters (`ext.<vendor>.<name>`) run in their own sandboxed
process and inherit Cirrove's FUSE mount, SQLite index, GTK4 setup form,
Omarchy bar panel and all seven file-manager integrations without UI code:

1. Start from [docs/plugin-authoring.md](docs/plugin-authoring.md) or hand the
   standalone specification [docs/PLUGIN_AGENT_SPEC.md](docs/PLUGIN_AGENT_SPEC.md)
   to your coding agent. Use `"kind": "fields"` authentication (`oauth2_pkce`
   is reserved) and default to read-only access.
2. Exercise the twelve synthetic loopback fault-injection cases, check your
   tree locally with `python3 scripts/audit-plugin-submission.py --repo-dir <DIR> --expected-id ext.<vendor>.<name> --commit-sha <40-HEX-SHA>`,
   and run `cirrove plugin verify` in an isolated environment.
3. Open a [Cloud Plugin Submission issue](https://github.com/Dandiccf/cirrove/issues/new?template=plugin_submission.yml)
   with a pinned 40-character commit SHA:
   - **Community Directory track (any language, author-hosted repository):**
     after passing the Stage-1 deterministic static baseline, Stage-2 pinned-commit
     security audit and maintainer sign-off, your plugin is listed at that exact
     commit SHA on `cirrove.org/plugins.html`.
   - **Official Core Bundling track (Rust + `cirrove-plugin-sdk`, Apache-2.0):**
     propose a pull request to ship alongside `ext.cirrove.s3` and `ext.cirrove.webdav`
     in Cirrove's native Linux packages.
