# Creation failures on 25 December 2026

## Question and prediction

Can Cirrove distinguish an explicit missing Add right from a permission
failure without a rights mask? Use the same restricted SharePoint test
library as the [root comparison](microsoft-root-menu-2026-12-25.md).
Check A and B on their independent private mounts and preserve the
older failed save on B. Require A to see Owner, B to see Unknown with
an empty grant listing and neither to see a reported mask. Check both
journals and the original export before starting.

Attempt one new exclusive synthetic file on B under a unique name not
present on either account. Predict a failed creation with a generic
permission error after the initial destination check, without evidence
of an explicit missing Add right. If the file arrives, record that
instead. No retry, discard, keep-both or grant change. Check the
journal, service recent response, CLI output and the exact local export
on failure. Check the owner's independent listing. Restart only these
test services and repeat the observations. Retain the test data.

In loopback fixtures, compare a validated no-Add mask, a forbidden
metadata request and a forbidden upload session allocation. Expect
separate retained results. Only the first two are known to have
stopped before a fresh creation request. Require the previous proof
of nondispatch for direct retry. Never infer it from diagnostic text.

## Results

The two private services used independent test profiles and btrfs
temporary storage. Both reported the expected roles and no rights mask.
B received an empty permission listing. The older 39-byte save exported
exactly before the new attempt. Its original operation retained one
failed attempt, zero acknowledged bytes and no recorded creation reason.

The new exclusive 46-byte save reached the local journal. It failed
once with zero acknowledged bytes. The worker recorded a permission
error without proof that creation stopped before dispatch. Neither
the operation nor the access inquiry reported an explicit missing Add
right. This observation does not identify the HTTP request, sharing rule
or cause of the earlier failure. A's mounted listing lacked the new name.

Both before and after the private services restarted, the recent and
failed lists agreed with the journal. The CLI described a permission
error in both sections. The two exports of each operation matched the
original bytes. Both records retained one attempt each. A's journal
still had four uploaded operations. All test mounts detached. The two
failed operations remain available locally on B. No retry was requested.

## Loopback controls

The new journal assertions initially saw no diagnostic in all three
cases. The CLI and desktop fixtures also initially lacked the new text.
With the changes the worker preserved three distinct outcomes across
journal reopen.

| Observation | Stored creation detail | Implication |
| --- | --- | --- |
| Validated parent mask without Add | `missing_add_right` | Cirrove stopped this step before its write |
| Forbidden destination lookup before creation | `permission_before_dispatch` | No fresh create dispatched, exact right unknown |
| Forbidden upload session allocation | `permission` | No specific missing right established |

The no-Add fixture also checked a rights change after the upload session
opened. No content request followed the denial. On explicit retry the
fresh, unsent creation returned to Pending. The allocated session
retained its checkpoint and required verification. Both retries cleared
the diagnostic. The separate journal evidence for retry safety remains
authoritative.

## Scope of the lookup

The [Microsoft Graph list permissions endpoint](https://learn.microsoft.com/en-us/graph/api/list-list-permissions?view=graph-rest-1.0)
requires at least delegated Sites.Read.All and lists permission entries.
Cirrove requests Graph file scopes. The older [SharePoint list effective permissions API](https://learn.microsoft.com/en-us/previous-versions/office/sharepoint-visio/jj247044%28v%3Doffice.15%29)
describes a separate SharePoint endpoint. Neither endpoint was called.
No new permissions were requested. The observed root remains unknown
before creation.
