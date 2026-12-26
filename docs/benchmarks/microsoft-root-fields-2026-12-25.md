# SharePoint library root fields, 25 December 2026

## Question and prediction

Does addressing the drive root directly return a list item or rights
missing from the drive item by ID? Use the same four mounted library
views as the [root menu comparison](microsoft-root-menu-2026-12-25.md).
Compare the standard development request with a second GET for
`/drives/{drive-id}/root` using the same select and expand. Check that
the response identifies the configured folder and collection. Record
only whether the drive item carries a list ID, local item number,
expanded list item, fields and PermMask. No raw replies or identifiers.
Use one existing file from the team library as a positive control on
both accounts. Expect no list item and no mask at either root despite
a list ID. Expect both on the file. Check unchanged upload journals,
including the two existing failed uploads. No save or permission change.

The [drive item resource](https://learn.microsoft.com/en-us/graph/api/resources/driveitem?view=graph-rest-1.0)
allows a nullable list item. The [drive item GET](https://learn.microsoft.com/en-us/graph/api/driveitem-get?view=graph-rest-1.0)
accepts delegated file access. The separate [site list item GET](https://learn.microsoft.com/en-us/graph/api/listitem-get?view=graph-rest-1.0)
requires delegated Sites.Read.All or higher. Exclude that route and
do not expand the application's permissions.

## Results

The temporary comparison build used the standard Graph client in
three private services with four mounted views. Both requests returned
the expected folder and collection for both users on both libraries.

| Observation | By ID, four roots | Direct root, four roots | Team file by ID, two users |
| --- | --- | --- | --- |
| List identifier | 4 | 4 | 2 |
| Local item number | 0 | 0 | 2 |
| Expanded list entry | 0 | 0 | 2 |
| Fields and rights mask | 0 | 0 | 2 |

The alternate address supplied no missing rights. The comparison
request is absent from the product. A missing list entry in a reply
does not prove that the library has no permissions or that its
subfolders share the same rights. Both team views and both restricted
views detached. The owner had four completed uploads in the restricted
library and the team journal had one. The recipient retained the same
two failed attempts with matching digests and no acknowledged bytes.

## Client follow-up

Expect a notice on all four root inquiries when Graph identifies
a list but omits both the local number and list item. Require the
notice for direct and group checks in Files and the CLI, alongside
the existing unknown Add indication. The owner role and read-only
mount must still be distinguished. Recheck both failed uploads after
shutdown. No extra Graph request is needed for the notice.

### Client result

The service, CLI and Files tests each failed before implementation.
After waiting for the four mounts to become ready, the revised
development service and CLI reported the missing entry on all four
roots. The development Files extension with simulated folder and
dialog controls used the live sockets. Its direct and group checks
agreed with the CLI on the notice, unknown Add, owner observation,
sharing entry category and mount policy. No installed window was
tested. Both restricted uploads remained failed with one attempt each,
zero acknowledged bytes and matching original digests after shutdown.
All four mounts detached. The product reports a boolean observation
without exposing list identifiers or changing write eligibility.

## Destination recheck

Can a changed destination survive the second source inquiry? Simulate
a revoked Add right, replacement, route change, omitted comparison
value, a root with missing evidence and a stable folder. Require the
latest Add result on the same destination. A replacement or route
change must prevent a combined result. For Files, test the current
folder after a fresh file inquiry.

Use both team views and the existing synthetic control file. Check
the current folder through the CLI with and without group access.
Predict an unknown Add right with the missing entry notice, a
read-only restriction for A and an unverified rename for B. Exercise
the Files action for B with simulated user controls and the private
service. Expect alternating file, parent, file and parent inquiries.
Verify both files against the reference bytes before and after,
with one completed upload unchanged. Do not actually rename or move.

### Destination result

Before the change the CLI fixture still reported positive destination
Add after the simulated revocation. The Files tests also failed before
the second parent inquiry was implemented. The revised clients reported
the latest right, withheld the comparison on a changed folder and
explained the missing list entry at the root. All 14 CLI move tests,
71 extension tests and four translation tests passed.

The four CLI runs across two accounts and two group settings matched
the prediction. In the Files extension, the simulated action on B's
file used the live service and made four item inquiries in the expected
order. It reported the missing list entry and unknown Add. The bytes
matched in both views before and after. The team journal still held
one completed upload after both mounts detached. The live grants
were stable. The revocation and replacement cases were simulations.
The inquiries are sequential, so they cannot guarantee the rights
at the time of a later move.

## Previous creation failures in the selected folder

Before changing the service, compare a failed creation with a recorded
permission error to an older unclassified failure, another parent and
another drive in a synthetic account. Expect the existing inquiry to
omit the information in all cases. Require a warning only for an
unresolved creation permission failure on the selected folder. Never
infer current Add rights or identify the save in the reply.

Compare the recipient's two test libraries on private copies with
the same read and write settings after checking the stopped journals.
Predict a warning at the restricted root and none at the team root.
Both Add results should remain unknown. Check the original two failed
attempts and team receipt again. No retry or cloud write.

### Creation history result

The initial service, CLI and Files tests missed the warning. The
revised synthetic test identified all three recorded permission
categories, excluded the unclassified failure and both unrelated
locations, and kept the failed save exportable. Returning the test
save to Pending cleared the warning in the journal query.

Two private services ran concurrently on detached profile copies.
Both views for B were writable and the additional team
view for A was read-only. Direct and group CLI inquiries showed the warning
only at the restricted root for B. All six inquiries reported unknown
Add rights. The Files summary function used the same live sockets
and matched the three direct results. No installed window was tested.
Both services stopped and all three mounts detached. The two failed
records and the team receipt matched the originals after shutdown,
including both original failure digests. No cloud changes were made.

The final query binds the provider from the selected scope instead
of assuming OneDrive. A read-only check on both detached journal
copies reproduced the results with the OneDrive provider and found
no match for another provider. This evidence concerns past attempts
and cannot determine the current site group membership or Add right.
