# OneDrive setup

Cirrove includes a built-in public Microsoft Entra desktop registration
(`801c6e3b-330d-4798-bf3d-2cd04f7c683e`, verified publisher domain
`cirrove.org`, default authority `common`) and never reuses another cloud
client's identity or credentials. Personal OneDrive accounts and work or school
tenants where user consent is allowed — or where an administrator approves
access — can sign in directly without creating an app registration.

Organizations that restrict third-party applications (or require Microsoft
Partner Network publisher verification or a tenant-internal registration) can
enter their own Microsoft Entra **Application (client) ID (optional)** and
**Tenant (optional)** in the Cirrove window, or pass `--client-id` and
`--tenant` to `cirrove connect`. Custom builds can also replace the compiled
default via `CIRROVE_MICROSOFT_CLIENT_ID`.

The first connection described below requests **read-only** access. Cirrove also
supports explicit writable connections; see the
[user guide](user-guide.md#connecting-a-drive) for **Allow changes**.

The [regular release](https://github.com/Dandiccf/cirrove/releases/latest)
provides packages and installation commands. For an existing installation, see
[Installing](user-guide.md#installing).

## Connect with Cirrove's built-in Microsoft sign-in

In the **Cirrove** desktop window, click **+** (or **Connect a drive**), keep
**Provider** set to **OneDrive**, enter a **Name**, leave **Application (client)
ID (optional)** blank, and click **Sign in with Microsoft**.

From a source build or terminal (requires Linux, a working desktop Secret
Service keyring, `xdg-open`, `/dev/fuse` and `fusermount3`; on Arch the runtime
helper is provided by `fuse3`, and the kernel must advertise
`FUSE_DIRECT_IO_ALLOW_MMAP` for application memory-mapping support):

```sh
cargo build --workspace --locked
./target/debug/cirrove keyring-check
./target/debug/cirrove connect \
  --label onedrive \
  --mount-path "$HOME/Cloud/Cirrove-OneDrive"
```

The browser opens Microsoft's account selector. After sign-in, Cirrove shows the
verified user and tenant, followed by drive choices with their types and web
addresses. Choose your OneDrive or SharePoint library. The connection is saved
only after that drive's root is verified.

## Optional: Register your own Microsoft Entra desktop application

If your work or school tenant blocks external applications or you want a
dedicated development registration, register your own public desktop client in
Microsoft Entra. Starting with a personal Microsoft account and no development
directory? Follow
[Personal Microsoft development setup](microsoft-developer-setup.md) first; it
covers Azure signup, the initial Entra directory, costs, registration and both
private/work connections. The shorter steps below assume you already have a
suitable directory.

1. Open the [Microsoft Entra admin center](https://entra.microsoft.com/), choose
   your tenant, then **Entra ID → App registrations → New registration**. Name it
   `Cirrove development`.
2. If the app and all intended work accounts belong to the **same tenant**, you can
   use **Single tenant** and that Directory (tenant) ID. For an app in your own
   development directory that should access personal OneDrive and work accounts in
   other tenants, choose **Any Entra ID Tenant + Personal Microsoft accounts**.
   In that case, pass `--tenant common` below; the development directory's ID is
   retained for administration, not used as the sign-in authority for those accounts.
3. Record the **Application (client) ID**. These IDs identify the application and
   tenant; they are not client secrets. See Microsoft's
   [registration instructions](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app).
4. Open **Authentication (Preview)** (or **Authentication**), then **Redirect URI
   configuration → Add Redirect URI**. In the platform chooser, select **Mobile
   and desktop applications**, enter `http://localhost` as a custom redirect URI
   (or select it if offered), and select **Configure**. Save any pending changes.
   In the older portal, the equivalent button is **Platform configurations → Add
   a platform**. See Microsoft's [current redirect setup](https://learn.microsoft.com/en-us/entra/identity-platform/how-to-add-redirect-uri).
   Cirrove listens on an ephemeral loopback port. Microsoft ignores that port when
   matching a localhost redirect.
   See the [redirect rules](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url).
5. Under **API permissions**, add Microsoft Graph **delegated** permissions
   `User.Read` and `Files.Read.All` (plus `Files.ReadWrite.All` if you plan to
   use **Allow changes** / `--write-access`). `Files.Read.All` includes files
   accessible to the signed-in user, which is needed for linked SharePoint
   libraries. Cirrove also requests `openid`, `profile` and `offline_access`
   during consent. Your tenant's policy may require an administrator to approve
   consent. See the
   [permissions reference](https://learn.microsoft.com/en-us/graph/permissions-reference#filesreadall).

This is a public desktop client using authorization code flow with PKCE. Do not
create a client secret, enable implicit grants, or add application-wide permissions.

Pass your custom registration on the CLI with `--client-id` and `--tenant` (or
enter them in **Application (client) ID (optional)** and **Tenant (optional)**
in the Cirrove window):

```sh
./target/debug/cirrove connect \
  --label work-onedrive \
  --client-id YOUR_APPLICATION_ID \
  --tenant YOUR_TENANT_ID \
  --mount-path "$HOME/Cloud/Cirrove-Work"
```

### Choose a library by SharePoint site

In Cirrove 0.9.0, paste the site address into **SharePoint site URL
(optional)** under **Microsoft sign-in**. Leave **Drive ID (optional)**
blank. After sign-in, choose a library from the list. The window uses the
same discovery as the CLI. The [recorded trial](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026)
used the CLI. The window has synthetic coverage.

On the command line, add
`--sharepoint-site https://tenant.sharepoint.com/sites/team` to
`cirrove connect`. Replace the example with the site address.
The CLI lists your personal drives first, then adds distinct libraries
from that site. Compare the location and drive ID for duplicate names.
Enter the library number or press Enter to cancel.

Use a site under `/sites/` or `/teams/` with a single site name
containing ASCII letters, digits, hyphens, underscores or periods.
The command requires a personal drive and access to list the site
libraries. For a known library ID, omit the site option and use the
direct lookup below.

### Select a SharePoint document library directly

Enter the Microsoft Graph drive ID in **Drive ID
(optional)** under **Microsoft sign-in**. After browser sign-in, check the
library shown in the window and select it. Leave the field blank for the
usual list of drives. If several drives have the same name, both the
window and the CLI show their drive IDs. Check the ID before selecting
a row or typing its number.

In the CLI, add `--drive-id YOUR_LIBRARY_DRIVE_ID`
to the `cirrove connect` command above for the same direct lookup. Choose a separate label and empty mount directory for each connection.
Direct lookup skips the personal drive and drive-list requests. A site URL, folder ID or
sharing link cannot be used as the drive ID. Cirrove still needs access to the
library root. Both [direct mounting and selection by number](benchmarks/microsoft-drive-selection-2026-12-22.md#site-assisted-list-trial-24-december-2026) passed on a test team site.

Use a new, empty directory outside other cloud mounts. Existing Stratosync, rclone
or other clients are not changed. Configuration and metadata default to
`$XDG_STATE_HOME/cirrove` (usually `~/.local/state/cirrove`); secrets are stored only
in the desktop keyring. `--state-dir` supports a separate development installation.

## Start and control the service

New connections start enabled. Skip the start command if a running
service already manages this state. For developer write checks use the
[separate disabled test connection](write-validation.md#disable-the-test-connection-before-validation)
instead of starting a daemon on the validation state.

```sh
./target/debug/cirroved
```

In another terminal:

```sh
./target/debug/cirrove status
./target/debug/cirrove accounts
./target/debug/cirrove disable onedrive
./target/debug/cirrove enable onedrive
./target/debug/cirrove reauth onedrive
```

(Substitute `work-onedrive` if you connected under the custom-registration label above.)

The service notices account changes within about five seconds. Ejecting an enabled
mount is treated as accidental and triggers another mount attempt. Use `disable`
when you intend to leave it unmounted. Local files placed into an ejected mount
point are preserved: Cirrove refuses to mount over them.

`reauth` temporarily disables only that account, waits for its workers to stop,
and verifies the same Microsoft identity before replacing its credentials.
Cirrove also checks the saved drive's root ID.
If the root changed, check which library the connection points to before
trying again. A new library needs its own connection. If the command is
killed during sign-in, use `enable` to restore the desired mount state.
An unlocked desktop keyring is needed for sign-in and credential refresh.

The unit template in `packaging/systemd/cirroved.service` supports login startup;
it is not installed by building the project. Enabled on a real account it has been
verified across a reboot -- clean unmount on stop, and back by itself at the next
login with its index and mount intact -- and across a short suspend/resume, which
left the daemon the same process. A separate [deep-suspend record](benchmarks/deep-suspend-beyond-token-lifetime.json)
now covers one 90-minute suspend beyond token expiry; broader acceptance remains
separate from this setup guide.
Its daemon and FUSE sessions must remain in the same user's desktop session.
Offline pins, the tray and Files integration are implemented; see the
[user guide](user-guide.md) for their installation and use. Uploads require a
connection explicitly configured to allow changes; this read-only bootstrap does
not grant write access.

## Rename or move a folder

On a writable connection, you can rename an ordinary folder or move it
to another folder in the same OneDrive or SharePoint library. You can
change the name during the move and move a nested folder back to the
drive root. Choose an unused name. Cirrove moves the folder by its
Microsoft item ID, so its children do not need to be uploaded again.

Where SharePoint reports permissions, the source folder needs Edit and
Delete, and the receiving folder needs Add. For a rename in place, the
receiving folder is the current parent. Microsoft can still refuse the
operation. A local rename can finish before Microsoft responds. Check
Transfers for conflicts if the folder changed remotely or the destination
name was taken.

The drive root, OneNote notebooks and other packages, and shortcuts
cannot themselves be moved or renamed this way. Moves between drives
or libraries are unsupported. The [mounted folder tests](compatibility.md#development-coverage)
use synthetic data. Live trials of file moves do not validate folder moves.
