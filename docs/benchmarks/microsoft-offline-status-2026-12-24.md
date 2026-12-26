# Microsoft offline status, 24 December 2026

The earlier two-account and individual withdrawal trials changed both
network and credential environments. Do not attribute their sign-in
messages to missing network access alone.

Use one fresh read-only Business test connection with a private bus,
keyring, socket, mount and state. Establish the recipient identity,
primary drive, root and exact root marker bytes while online. Stop the
private service. In transient user services limit socket families to
AF_UNIX and assert IPv4 and IPv6 socket creation fail. Retain the same
UID. Compare a working private bus, an unavailable bus and an empty
private keyring. Expect offline status with an accessible valid grant,
a misleading sign-in prompt with unavailable keyring before correction,
and a genuine missing-credential indication when the keyring is empty.
After a correction expect a retryable failure when the keyring is
unreachable, while keeping the other cases unchanged. Check every
feed, read-only mount and marker after each restart. Repeat with the
original bus online to check recovery. Stop on any wrong identity,
writable mount or content mismatch. No cloud changes.

### Preflight correction

A user service with AF_UNIX only rejected both IP families and passed
the isolated keyring round trip, but could not mount FUSE. The unit
reported NoNewPrivs set. No feed result is inferred from this arm.
Conversely a separate user namespace mapped to root could not access
the private desktop bus in the first profile. That reproduces a keyring
problem independently of the provider, but changes the UID mapping.

Repeat with a new private profile. Start the private bus and keyring
inside a single user and mount namespace before connecting. Retain the
same UID mapping and keyring for online and network-isolated starts.
In each offline arm use a child network namespace with only loopback,
verify the socket environment and check access to the private keyring
separately. Test an absent bus and an empty collection in that same
network configuration. Predictions and mount checks remain unchanged.

The keyring process could not start under the mapped root UID. Mapping
the original user instead did not permit a child network namespace.
Use two complementary checks in a fresh ordinary-UID profile. The
AF_UNIX-only transient unit can exercise individual feed states because
the engine starts before mounting. Exclude its failed mount from path
and account-state claims. In a separate ordinary mounted run change
only the bus, without restricting the network. A missing bus or an empty
keyring cannot supply credentials for a provider request. For this
arm require the original marker and matching mount after each change.

## Results with one Business account

The primary and linked feeds agreed in every arm. Both IP socket
families were unavailable in each restricted unit. The working and
empty keyrings passed a synthetic write, read and removal check.

| IP sockets | Private keyring | Original feeds | Corrected feeds |
| --- | --- | --- | --- |
| Disabled | Original grant | offline | offline |
| Disabled | Bus unavailable | sign_in_required | offline |
| Disabled | Empty | sign_in_required | sign_in_required |
| Available | Bus unavailable | sign_in_required | offline |
| Available | Empty | sign_in_required | sign_in_required |
| Available | Original grant | ready | ready |

Only the IP-enabled rows exercised mounted reads. Each had the expected
read-only mount, account, drive, root and exact 24-byte marker. With the
corrected build the unavailable bus gave account state
`updating_or_offline`. Restoring the original bus and restarting the
private service returned both feeds to ready without a new sign-in.
The mount detached on shutdown. No cloud data changed.

The synthetic test
`unavailable_keyring_retries_without_requesting_another_sign_in`
failed against the original broker. After correction the same broker
makes zero token requests during the failed lookup and succeeds on the
next attempt after recovery. The empty-entry test still requires sign-in.
This establishes one cause of misleading sign-in prompts. It does not
identify the cause of each earlier two-account observation or demonstrate
automatic recovery in a running live daemon.
