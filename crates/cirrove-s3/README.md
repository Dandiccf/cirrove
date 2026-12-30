# Cirrove S3 reference plugin

`cirrove-provider-s3` serves protocol v1 over stdin and stdout. Run
`cirrove-provider-s3 --manifest` to print its embedded manifest. The test
suite exercises the executable against a synthetic S3 endpoint. It does
not establish compatibility with any particular service or enable a mount.

## Connection

Supply the HTTPS service origin (without the bucket), signing region,
bucket, access key ID and optional key prefix as public configuration.
Path-style addressing is the default. Set `path_style` to `false` to
address the bucket as a subdomain. For R2 the signing region can be
`auto`. The plugin does not follow redirects. The separate
`--test-loopback` mode accepts only a local HTTP test listener.

The host passes the secret access key and optional session token as JSON
in the credential payload. The collection ID is the bucket name, and the
verified subject includes the endpoint, region, access key ID, bucket
and normalized prefix. Keep the opaque cursors and upload checkpoints
private. Changing credentials may invalidate a saved checkpoint.

## Integration limits

- Writes require explicit opt-in at handshake. Only use writable mode
  with a service that enforces the signed conditions, including destination
  conditions on copy and completion and source conditions on delete.
  An implementation that silently ignores a condition cannot be detected
  reliably by a preflight read. S3 deletion may be irreversible.
- A file move is copy followed by delete. Both keys may remain after
  interruption. The returned destination has a **new ID**. The current
  core journal requires the old ID for relocation receipts. Keep mounted
  relocation disabled until the host supports this identity change.
  Single-request copy is limited to 5 GiB. Folder moves are unsupported.
- Empty-folder removal deletes only a matching zero-byte marker after
  listing the prefix. A concurrent child can keep the folder visible.
- Uploads use at most 10,000 parts of 8 MiB each. Configure bucket
  lifecycle cleanup for abandoned multipart uploads, including a lost
  initiation response. A missing upload session alone cannot confirm
  publication. Reconciliation checks the destination for the unique
  upload marker and expected length.
- Full snapshots assume lexically ordered keys. Very deep trees may
  require ListObjectsV2 `start-after` within a provider page to fit the
  frame limit. Unsafe path components and nonempty trailing-slash
  objects fail the listing rather than silently aliasing another item.
