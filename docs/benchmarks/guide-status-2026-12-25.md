# Diagnostics when a service answers, 25 December 2026

## Registration

Compare the local 0.4.0 package CLI, installed Arch 0.5.0-1 CLI and
development CLI using a private Unix socket, an empty substitute journal
and no real accounts. Give each CLI the same synthetic status for a
compatible protocol, a newer protocol and a missing protocol field.
Then provide an invalid status, an empty response, a delayed response
and an absent socket. Predict that a malformed reply and a timeout
are described as unreachable, and that a readable protocol mismatch
is printed without explaining the incompatibility. Require distinct
explanations in the development report. A valid version difference
with matching protocol must not trigger the incompatibility warning.
Retain the journal section on every failure. Repeat after correction.

## Results

The local CLI from the previously verified 0.4.0 Arch package, the
installed 0.5.0-1 CLI and the earlier 0.5.1 development binary agreed
in every case. The corrected binary produced the same classification
in two independent runs with fresh private sockets and Btrfs temporary
storage. The stub journal marker survived every case. All services
except the absent case accepted exactly the status request.

| Synthetic service | Both releases and earlier development build | Revised development build |
| --- | --- | --- |
| Version 0.3.8, protocol 1 | Protocol 1 | Protocol 1, no warning |
| Protocol 2 | Protocol 2 | Incompatible, expected 1 |
| No protocol field | Protocol 0 | Incompatible, expected 1 |
| Invalid status field | Not reachable | Invalid reply |
| Closed without data | Not reachable | Invalid reply |
| No response for 3.6 seconds | Not reachable, timeout in detail | Status request timed out |
| Absent socket | Not reachable | Not reachable |

Both the invalid-response and incompatible-protocol tests in
[diagnose_cli.rs](../../crates/cirrove-service/tests/diagnose_cli.rs)
failed before the change. All four CLI tests passed afterward. The
report does not reproduce parser messages or the rejected field.
These synthetic replies cover the reporting path only. No package,
running user service, account or cloud data was changed.

## Mixed package comparison — registration

Run each CLI against the actual 0.4.0, 0.5.0 and local 0.5.1 daemon.
Use fresh empty profiles, no network, a private socket per daemon and a
substitute journal. Require all nine version pairs to show the actual
service and CLI versions, protocol 1 and zero mounts, with no mismatch
warning. Expect no account migration or browser use. Run twice.

### Mixed package results

All nine pairings passed twice, with 18 successful previews and no
incompatibility warning. Each of six service processes started on
a fresh profile and exited cleanly after its three clients finished.
Every preview named both versions correctly, reported protocol 1,
showed zero mounts and an empty account list, and included the
substitute journal marker. Both passes had the same outcomes.

The two 0.4.0 binaries came from the Arch package with SHA-256
`bf5a6471e9db64bbdef558bd13946060e0dcc16a3e16bfcfb645612f3f76ac5a`.
The 0.5.0 pair came from the installed Arch package and 0.5.1 from
the local debug build. Each pass ran in a disconnected Bubblewrap
namespace with Btrfs-backed profiles and temporary storage. This
covers a status request on an empty profile only. It does not show
that different releases can share a populated state directory.

## Recovery preview compatibility, 25 December 2026

Use the same three version pairs as the status comparison. Run
`cirrove keep-both --label work --check` with a private socket on
each empty service profile. Interpose a recording Unix socket and
relay the request to the actual service. Record only command names,
exit status and error categories. Expect the two package clients to
reject the option before contacting any service. Expect the current
client to send one preview inquiry and never send a queue command.
Check whether the client explains a missing service feature and whether
it distinguishes an empty profile. Stop on any unexpected request.
Use isolated Btrfs storage and no network. Repeat after any correction.

Two complete runs after correction agreed on all nine outcomes.
The table gives the exit code and the observed result per invocation.

| CLI | Service 0.4.0 | Service 0.5.0 | Service 0.5.1 development |
| --- | --- | --- | --- |
| 0.4.0 | 2, option rejected | 2, option rejected | 2, option rejected |
| 0.5.0 | 2, option rejected | 2, option rejected | 2, option rejected |
| 0.5.1 development | 1, check or update service | 1, check or update service | 1, no account |

The two release clients made zero requests. The development client
sent exactly one `keep-both-check` per invocation. Neither run sent
a queue command. Before correction, both older services produced a
missing-field diagnostic in the development client. The regression
test reproduced that failure with an incomplete reply before the fix.
An unreadable reply can also have other causes, so the message asks
the user to check the service without inferring its version.

These were empty Btrfs profiles with networking isolated. They test
protocol compatibility only. They do not establish upload behavior
or independent reader approval.
