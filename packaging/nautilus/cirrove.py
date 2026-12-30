"""Cirrove in Files: badges for what is kept offline, and the menu to change it.

Talks to the daemon's control socket the way the CLI does -- one line, one JSON
reply -- and uses ``status`` to locate mounted drives,
``paths`` for the state of the files a listing shows, ``pin-selected``/``unpin-selected`` for the
menu. The separate OneDrive access action checks one selection on demand.
The OneDrive deletion action checks each file with ``item-access`` and
sends ``delete-checked`` only after confirmation. Opening an item in the
browser asks ``item-web-url`` for its page and checks the origin again here.
Files asks about a listing's
entries one at a time, waiting for each answer,
so a badge costs one local round trip per file; ``paths`` takes many at once
for a client that can batch, and the menu uses it that way. Everything the
daemon does not answer degrades to no badge, never to a Files that hangs:
every call has a short timeout.

The badge work goes through GLib's asynchronous socket I/O, not Python
threads. Inside Files the interpreter is embedded, and a Python thread only
runs while the main thread is executing Python -- which it does only inside a
callback. A thread started from one ran for a moment and then stood still, the
socket reply in hand and no way to get the interpreter back. Gio callbacks are
main-thread callbacks and have it.

The functions above the classes carry the logic and know nothing of GTK; the
classes are the thin part Files calls. ``scripts/test-nautilus-extension.py``
holds the functions to what they promise, against a daemon that is only a
socket.
"""

from collections import Counter, namedtuple
import datetime
import gettext
import json
import os
import re
import socket
import sys
import time
import traceback
import uuid
from urllib.parse import urlsplit

SOCKET = os.path.join(
    os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}",
    "cirrove",
    "control.sock",
)
TIMEOUT = 3.0
APP_ID = "io.github.Dandiccf.Cirrove"
# Where an icon theme puts a scalable application icon. Checked on disk rather
# than asked of GtkIconTheme: this runs at import, before Files has a display,
# and a theme lookup there is both unavailable and slower than a stat.
ICON_SEARCH = [
    os.path.join(
        os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "icons"
    ),
    "/usr/local/share/icons",
    "/usr/share/icons",
]
# How long a status answer is trusted for the mount list. Mounts change when
# a person clicks Mount, which is not often; asking on every listing would be
# one more round trip in front of each.
STATUS_TTL = 5.0
# The daemon asks the provider for an item's page and gives up after seven
# seconds. Wait a little longer, so its reason arrives instead of a timeout.
BROWSER_TIMEOUT = 11.0
SHARING_PROVIDERS = ("onedrive", "googledrive", "nextcloud", "dropbox")
CONTROL_REQUEST_LIMIT = 8192
# The daemon's ceiling per request. Larger listings go in several.
PATHS_PER_REQUEST = 200
ICON = "io.github.Dandiccf.Cirrove-symbolic"
# One line per listing to stderr when set; off by default because a line per
# directory opened is noise in a journal that is read for other reasons.
DEBUG = bool(os.environ.get("CIRROVE_NAUTILUS_DEBUG"))


def _catalogue():
    """The same catalogue the window uses, found the same way.

    `crates/cirrove-desktop/src/i18n.rs` looks beside the binary first and falls
    back to `/usr/share/locale`; a developer install puts it under
    `~/.local/share/locale` and a package under `/usr/share/locale`. This file
    is not a binary, so it tries those two in that order instead of deriving a
    prefix. Until 2026-09-16 it translated nothing at all: every string here was
    hardcoded English, in a file manager that was otherwise German, and the
    owner looked straight past "Keep offline" three times in a German menu
    before finding it.
    """
    candidates = []
    override = os.environ.get("CIRROVE_LOCALE_DIR")
    if override:
        candidates.append(override)
    candidates.append(os.path.expanduser("~/.local/share/locale"))
    candidates.append("/usr/share/locale")
    for directory in candidates:
        try:
            return gettext.translation("cirrove", localedir=directory).gettext
        except (OSError, FileNotFoundError):
            continue
    return lambda text: text


_ = _catalogue()
# How many files the extension remembers so it can refresh them when what is
# kept offline changes behind Files. A window shows tens; this covers several,
# and the entries are small. Bounded because Files never says a file is gone.
REMEMBERED = 512
# How long to wait before opening the event subscription again. A daemon that
# is not running is the ordinary case at login, and a file manager must not
# spend a socket connect a second on it forever.
RECONNECT = [2.0, 5.0, 15.0, 60.0]


def encode_request_line(verb, body=None):
    """UTF-8 JSON line for the daemon socket; falls back only on lone surrogates."""
    if body is None:
        return (verb + "\n").encode("utf-8")
    try:
        return f"{verb} {json.dumps(body, ensure_ascii=False)}\n".encode("utf-8")
    except UnicodeEncodeError:
        return f"{verb} {json.dumps(body, ensure_ascii=True)}\n".encode("utf-8")


def request(verb, body=None, path=None):
    """One exchange with the daemon: the verb, an optional JSON body, one reply."""
    payload = encode_request_line(verb, body)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(TIMEOUT)
        stream.connect(path or SOCKET)
        stream.sendall(payload)
        chunks = []
        while True:
            data = stream.recv(65536)
            if not data:
                break
            chunks.append(data)
    return json.loads(b"".join(chunks))


def mounted_accounts(status):
    """``(mount_path, label)`` for every account the daemon has mounted."""
    return [
        (account["mount_path"], account["label"])
        for account in status.get("accounts", [])
        if account.get("mounted") and account.get("mount_path")
    ]


def locate(accounts, path):
    """The account a path lies in, and the path relative to its mount.

    The longest mount wins, so a drive mounted inside another's folder is not
    mistaken for a file of the outer one. The mount root itself is ``""``.
    """
    best = None
    for mount, label in accounts:
        mount = mount.rstrip("/")
        if path == mount:
            relative = ""
        elif path.startswith(mount + "/"):
            relative = path[len(mount) + 1 :]
        else:
            continue
        if best is None or len(mount) > len(best[0]):
            best = (mount, label, relative)
    return None if best is None else (best[1], best[2])


def emblem_names(search=None):
    """Which icon names the badges use.

    Cirrove's own where they are installed: flat and monochrome, a white mark
    on a dark disc with a light rim, so they read over a thumbnail of any
    colour and carry no brand colour into somebody's file list. The generic
    ones resolved here to a thin grey tick and a circular arrow that said
    nothing at all. The freedesktop ones where ours are not installed,
    because Files draws nothing at all for an icon name no theme provides --
    the badge would silently vanish rather than look generic. That happens on a
    machine with only the daemon package, whose icons ship beside the desktop.
    """
    for base in search if search is not None else ICON_SEARCH:
        apps = os.path.join(str(base), "hicolor", "scalable", "apps")
        if os.path.isfile(os.path.join(apps, f"{APP_ID}-kept.svg")) and os.path.isfile(
            os.path.join(apps, f"{APP_ID}-fetching.svg")
        ):
            return {"kept": f"{APP_ID}-kept", "fetching": f"{APP_ID}-fetching"}
    return {"kept": "emblem-ok-symbolic", "fetching": "emblem-synchronizing-symbolic"}


EMBLEMS = emblem_names()


def emblem_for(state, names=None):
    """The badge a state earns, or None for the ordinary on-demand file.

    Most files in a cloud drive are on demand; badging them all would say
    nothing. A pin earns a mark, and the mark says whether the content is
    actually here: a pin the daemon has not fetched yet reserves space and
    keeps nothing, and a badge that called that "available" would be a lie the
    user finds out about on the train.
    """
    names = names if names is not None else EMBLEMS
    if state.get("refusal") or not state.get("pinned") or state.get("cached_only"):
        return None
    if state.get("kind") == "folder":
        return names["kept"]
    if state.get("resident", 0) >= state.get("size", 0):
        return names["kept"]
    return names["fetching"]


def describe(state):
    """The words for the Cirrove column."""
    if state.get("refusal"):
        return ""
    pinned = state.get("pinned")
    if not pinned:
        return _("On demand")
    if state.get("cached_only"):
        return _("Current version cached temporarily")
    # Whole sentences, not a stem with a suffix glued on: a translator cannot
    # put "(folder)" where their language needs it if it arrives separately.
    inherited = pinned == "inherited"
    settled = state.get("kind") == "folder" or state.get("resident", 0) >= state.get("size", 0)
    if settled:
        return _("Kept offline through a folder") if inherited else _("Kept offline")
    percent = 100 * state.get("resident", 0) // max(state.get("size", 0), 1)
    template = (
        _("Kept offline through a folder · fetching {percent}%")
        if inherited
        else _("Kept offline · fetching {percent}%")
    )
    return template.format(percent=percent)


def human_bytes(n):
    """A short human size, so a property reads like the rest of the dialog."""
    n = float(n)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024 or unit == "TB":
            return f"{int(n)} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024


def properties(state, relative):
    """The Cirrove properties for one file, as ``(label, value)`` pairs, for the
    Alt+Enter dialog. Empty when the daemon could not answer (no section shown).

    The dialog already shows name, type, size and times; these are the things
    only Cirrove knows: whether the file is here or on demand, how much of it is
    on this computer, whether a pin keeps it, and where it is in the cloud.
    """
    if not state or state.get("refusal"):
        return []
    folder = state.get("kind") == "folder"
    pairs = [(_("Availability"), describe(state) or _("On demand"))]
    if not folder:
        size = state.get("size", 0)
        resident = state.get("resident", 0)
        if resident >= size and size > 0:
            # A cached copy without a pin is here now and may be reclaimed;
            # saying only "all 66.2 KB" beside "Availability: On demand" reads
            # as a contradiction and promises something nothing guarantees.
            template = (
                _("all {size}")
                if state.get("pinned") and not state.get("cached_only")
                else _("all {size}, until the space is needed")
            )
            pairs.append((_("On this computer"), template.format(size=human_bytes(size))))
        elif resident > 0:
            pairs.append((
                _("On this computer"),
                _("{here} of {total}").format(
                    here=human_bytes(resident), total=human_bytes(size)
                ),
            ))
        else:
            pairs.append((_("On this computer"), _("not downloaded yet")))
    pairs.append((
        _("Kept offline"),
        _("current version not protected") if state.get("cached_only") else {
            "direct": _("yes"),
            "inherited": _("yes, through a folder above"),
        }.get(state.get("pinned"), _("no")),
    ))
    pairs.append((_("Cloud location"), "/" + relative if relative else "/"))
    if state.get("item"):
        pairs.append((_("Provider item"), state["item"]))
    return pairs


def group_by_label(entries):
    """``[(label, relative, token)]`` -> ``{label: [(relative, token)]}``."""
    groups = {}
    for label, relative, token in entries:
        groups.setdefault(label, []).append((relative, token))
    return groups


def chunked(items, size):
    for start in range(0, len(items), size):
        yield items[start : start + size]


def path_states(reply, paths):
    """Match the whole ordered batch before publishing any result."""
    if not isinstance(reply, dict) or reply.get("refusal") is not None:
        return {}
    states = reply.get("states")
    if (not isinstance(states, list) or len(states) != len(paths)
            or any(not isinstance(state, dict) or state.get("path") != path
                   for state, path in zip(states, paths))):
        return {}
    return dict(zip(paths, states))


def states_for(label, entries, mount, path=None):
    """Query the selected connection. Older daemons must not fall back by label."""
    if not mount:
        return {}
    found = {}
    for chunk in chunked(entries, PATHS_PER_REQUEST):
        paths = [relative for relative, _ in chunk]
        try:
            reply = request("paths-selected", dict(selection=dict(mount, label=label), paths=paths), path)
        except (OSError, ValueError):
            return {}
        states = path_states(reply, paths)
        if not states:
            return {}
        found.update(states)
    return found


def plugin_provider(provider):
    # Match the two lowercase, 1..32 character segments in the plugin protocol.
    segment = r"[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?"
    return isinstance(provider, str) and re.fullmatch(rf"ext\.{segment}\.{segment}", provider) is not None


def supports_sharing(provider):
    return provider in SHARING_PROVIDERS or plugin_provider(provider)


def supports_browser(provider):
    return provider == "icloud" or supports_sharing(provider)


def trusted_browser_url(url, provider, server=None):
    """Repeat the daemon's origin check before anything reaches a browser.

    Compared as text on purpose: the daemon sends a normalized address, so
    anything a URL parser would have to repair is refused instead. ``server`` is
    the configured Nextcloud base or the verified plugin origin from the reply.
    """
    def plain(value):
        return (isinstance(value, str) and len(value) <= 2048 and value.startswith("https://")
                and value.isascii() and value.isprintable() and not set(value) & set(' \\"<>'))

    if not plain(url) or not supports_browser(provider):
        return False
    host, slash, path = url[len("https://"):].partition("/")
    if not host or not slash or any(char in host for char in "@?#"):
        return False
    if provider == "icloud":
        return url in ("https://www.icloud.com/iclouddrive", "https://www.icloud.com/iclouddrive/")
    if plugin_provider(provider):
        if server != "https://" + host or any(c in host for c in "%^|") or host.endswith(":"):
            return False
        try:
            parsed = urlsplit(url)
            return bool(parsed.hostname) and parsed.port != 0
        except ValueError:
            return False
    if provider == "nextcloud":
        steps = path.split("?")[0].split("#")[0].lower().replace("%2e", ".").split("/")
        return (plain(server) and server.endswith("/") and url.startswith(server)
                and "?" not in server and "#" not in server
                and not {".", ".."} & set(steps)
                and re.fullmatch(r"(?:index\.php/)?f/[0-9]{1,32}|apps/files/|s/[A-Za-z0-9_-]+",
                                 url[len(server):]) is not None)
    if provider == "onedrive":
        return (host in ("onedrive.live.com", "1drv.ms")
                or any(host.endswith(domain) and host[0] != "."
                       for domain in (".onedrive.live.com", ".sharepoint.com", ".sharepoint-df.com")))
    return host in {"googledrive": ("drive.google.com", "docs.google.com"),
                    "dropbox": ("www.dropbox.com",)}.get(provider, ())


def trusted_sharing_url(url, provider, server=None):
    return supports_sharing(provider) and trusted_browser_url(url, provider, server)


def valid_share_expiration(date_text, required=False, max_days=None, today=None):
    """Validate an optional or required strict YYYY-MM-DD UTC expiration date."""
    if not isinstance(date_text, str):
        return False, None, _("Enter an expiration date as YYYY-MM-DD.")
    trimmed = date_text.strip()
    if not trimmed:
        if required:
            return False, None, _("An expiration date is required by server policy.")
        return True, None, None
    if (len(trimmed) != 10 or trimmed[4] != "-" or trimmed[7] != "-"
            or not (trimmed[:4].isdigit() and trimmed[5:7].isdigit() and trimmed[8:10].isdigit())):
        return False, None, _("Enter an expiration date as YYYY-MM-DD.")
    try:
        parsed = datetime.date.fromisoformat(trimmed)
    except ValueError:
        return False, None, _("Enter a valid calendar date as YYYY-MM-DD.")
    if isinstance(today, str):
        today_date = datetime.date.fromisoformat(today)
    elif isinstance(today, datetime.date):
        today_date = today
    else:
        today_date = datetime.datetime.now(datetime.timezone.utc).date()
    days_ahead = (parsed - today_date).days
    if days_ahead < 1:
        return False, None, _("Choose an expiration date after today.")
    if max_days is not None and days_ahead > max_days:
        return False, None, _("Choose an expiration date within {} days.").format(max_days)
    return True, trimmed, None


def localized_sharing_restriction(restriction_code, fallback=None):
    """Map a machine-readable daemon restriction code through gettext."""
    if restriction_code == "mount_root":
        return _("Sharing links apply to a specific file or folder. Open this drive in the browser to view or manage drive-level access.")
    if restriction_code == "read_only_mount":
        return _("Allow changes is off for this connection. Turn on Allow changes in Cirrove to create sharing links here, or open this item in the browser.")
    if restriction_code == "nextcloud_mutable_path":
        return _("Nextcloud's sharing API addresses items by path rather than immutable file ID, so Cirrove does not create Nextcloud sharing links directly. Open this item in Nextcloud in your browser to manage sharing safely.")
    if restriction_code == "dropbox_oauth_scope":
        return _("This Dropbox connection lacks the sharing.read or sharing.write permission needed to create links. Sign in again with Allow changes enabled, or manage sharing in Dropbox in your browser.")
    if restriction_code == "onenote_package":
        return _("OneNote notebooks and cloud packages cannot be shared with a link here. Open this item in the browser to manage notebook sharing.")
    if restriction_code == "shortcut_target":
        return _("Shortcuts cannot be shared directly. Open this item in the browser to manage sharing on its target.")
    if restriction_code == "permission_denied":
        return _("This account does not have permission to change sharing for this item. Open it in the browser to view current access.")
    if isinstance(fallback, str) and fallback:
        return _(fallback)
    return _("Sharing links cannot be created here. Open this item in the browser to manage sharing.")


def localized_sharing_refusal(code, *, creating=True):
    """Map a machine-readable daemon refusal code through gettext."""
    if code == "invalid_request":
        return _("The sharing request is not valid.")
    if code == "no_accounts":
        return _("This Cirrove service manages no accounts.")
    if code == "recovery_only":
        return _("This drive is mounted for recovery only.")
    if code == "mount_changed":
        return _("The drive or selection changed. Select the item again.")
    if code == "pending_upload":
        return _("This item has not been uploaded to the cloud yet. Try again after the upload.")
    if code == "unsupported_provider":
        return _("This provider does not support cloud sharing links in Cirrove.")
    if code == "not_found":
        return _("The item was not found in the cloud.")
    if code == "sign_in_required":
        return _("Sign in to this account again to manage sharing.")
    if code == "permission_denied":
        return _("This account does not have permission to change sharing for this item.")
    if code == "policy_restricted":
        return _("Sharing link creation is restricted by provider or server policy.")
    if code == "write_access_required":
        return _("Turn on Allow changes on this connection before creating a sharing link.")
    if code == "item_changed":
        return _("This item changed since sharing options were loaded. Reopen sharing and try again.")
    if code == "untrusted_url":
        return _("The provider returned an address that could not be verified.")
    if code == "uncertain":
        return _("Cirrove could not confirm whether the sharing link was created; check the item's sharing settings in the browser before trying again.")
    if code == "unavailable":
        return _("Sharing could not be checked with the provider. Try again.")
    if creating:
        return _("Cirrove could not create the sharing link.")
    return _("Cirrove could not open sharing for this item.")


def parse_sharing_reply(reply, provider):
    """Validate an item-sharing daemon reply before building any sharing UI."""
    if not isinstance(reply, dict) or reply.get("refusal") is not None:
        return None
    url = reply.get("url")
    server = reply.get("server")
    if not trusted_sharing_url(url, provider, server):
        return None
    item_name = reply.get("item_name")
    if item_name is not None and not isinstance(item_name, str):
        return None
    restriction = reply.get("restriction")
    if restriction is not None and not isinstance(restriction, str):
        return None
    restriction_code = reply.get("restriction_code")
    if restriction_code is not None and not isinstance(restriction_code, str):
        return None
    native_raw = reply.get("native")
    native = None
    if native_raw is not None:
        if not isinstance(native_raw, dict):
            return None
        conf = native_raw.get("confirmation")
        if not isinstance(conf, dict):
            return None
        collection = conf.get("collection")
        item_id = conf.get("item_id")
        revision = conf.get("revision")
        kind = conf.get("kind")
        if (not isinstance(collection, str) or not collection
                or not isinstance(item_id, str) or not item_id
                or (revision is not None and (not isinstance(revision, str) or not revision))
                or kind not in ("file", "folder", "package")):
            return None
        audiences = native_raw.get("audiences")
        access_levels = native_raw.get("access_levels")
        supports_exp = native_raw.get("supports_expiration")
        exp_required = native_raw.get("expiration_required")
        max_days = native_raw.get("max_expiration_days")
        if (not isinstance(audiences, list) or not audiences
                or any(a not in ("organization", "anyone") for a in audiences)
                or not isinstance(access_levels, list) or not access_levels
                or any(a not in ("view", "edit") for a in access_levels)
                or type(supports_exp) is not bool
                or type(exp_required) is not bool
                or (max_days is not None and (type(max_days) is not int or max_days <= 0))):
            return None
        native = {
            "confirmation": dict(
                collection=collection,
                item_id=item_id,
                kind=kind,
                **({"revision": revision} if revision is not None else {}),
            ),
            "audiences": list(audiences),
            "access_levels": list(access_levels),
            "supports_expiration": supports_exp,
            "expiration_required": exp_required,
            "max_expiration_days": max_days,
        }
    resolved_restriction = (
        ""
        if native is not None
        else localized_sharing_restriction(restriction_code, restriction)
    )
    return {
        "item_name": item_name or "",
        "url": url,
        "server": server,
        "native": native,
        "restriction": resolved_restriction,
        "restriction_code": restriction_code,
    }


def sharing_grant_summary(audience, access, expires_on=None):
    """Describe what a new sharing link will grant before confirmation."""
    if audience == "organization":
        base = (_("People signed in to your organization will be able to edit this item with this link.")
                if access == "edit"
                else _("People signed in to your organization will be able to view this item with this link."))
    else:
        base = (_("Anyone with this link will be able to edit this item.")
                if access == "edit"
                else _("Anyone with this link will be able to view this item."))
    trimmed = (expires_on or "").strip()
    if trimmed:
        return _("{} Expires on {}.").format(base, trimmed)
    return _("{} No expiration date.").format(base)


def build_create_share_link_request(selection, path, confirmation, audience, access, expires_on=None):
    body = {
        "selection": dict(selection),
        "path": path,
        "confirmation": dict(confirmation),
        "audience": audience,
        "access": access,
    }
    if expires_on:
        body["expires_on"] = expires_on
    return body


def sharing_request_fits(verb, body=None):
    """Ensure the serialized control line fits within the daemon's 8,192-byte limit."""
    return len(encode_request_line(verb, body)) <= CONTROL_REQUEST_LIMIT


def verify_created_share_reply(reply, provider, pinned_server):
    """Validate a create-share-link reply against the server pinned by item-sharing."""
    if reply is None:
        return None, _("Cirrove service is not reachable")
    if not isinstance(reply, dict):
        return None, localized_sharing_refusal("uncertain")
    if reply.get("refusal") is not None or reply.get("code") is not None:
        return None, localized_sharing_refusal(reply.get("code"), creating=True)
    if reply.get("server") != pinned_server:
        return None, localized_sharing_refusal("uncertain")
    link = reply.get("url")
    if not trusted_sharing_url(link, provider, pinned_server):
        return None, localized_sharing_refusal("uncertain")
    if provider == "dropbox" and not re.match(r"^/(scl|s|sh)/[^/]+", urlsplit(link).path):
        return None, localized_sharing_refusal("uncertain")
    return link, None


def valid_checked_file(target):
    """Match the service's CheckedFile and permanent_delete_version checks."""
    if not isinstance(target, dict):
        return False
    instance = target.get("engine_instance")
    if not isinstance(instance, str):
        return False
    try:
        if not uuid.UUID(instance).int:
            return False
    except ValueError:
        return False
    scope = target.get("scope")
    if not isinstance(scope, dict) or scope.get("provider") != "onedrive":
        return False
    path = target.get("path")
    version = target.get("version")
    fields = (path, version, target.get("item"), scope.get("account"), scope.get("collection"))
    if not all(isinstance(value, str) and value and "\0" not in value for value in fields):
        return False
    if any(part in ("", ".", "..") for part in path.split("/")):
        return False
    try:
        if len(version.encode("utf-8")) > 4096:
            return False
    except UnicodeEncodeError:
        return False
    if version != version.strip() or any(char in version for char in "\r\n*"):
        return False
    # A comma inside one quoted ETag is part of the revision.
    if version.startswith('"') and version.endswith('"'):
        return len(version) > 2 and '"' not in version[1:-1]
    return '"' not in version and "," not in version


def role_expiry_valid(expires_ms):
    """The service sends an absolute signed 64-bit Unix timestamp in milliseconds."""
    return expires_ms is None or (
        type(expires_ms) is int and 0 < expires_ms < (1 << 63)
        and time.time_ns() // 1_000_000 < expires_ms
    )


def valid_item_rights(rights):
    return isinstance(rights, dict) and all(type(rights.get(key)) is bool for key in ("add", "edit", "delete"))


def checkout_hold(reply):
    return reply.get("checked_out") is True and reply.get("checkout_blocks_replacement") is True


def valid_comparison_key(value):
    return (isinstance(value, str) and len(value) == 64
            and all(c in "0123456789abcdef" for c in value))


def rename_source(reply):
    """An unknown file policy still permits checking Add on the parent."""
    parent = reply.get("folder_identity")
    if not valid_comparison_key(parent):
        return None
    route = reply.get("shortcut_path")
    rights = reply.get("item_rights")
    retention = reply.get("retention")
    if (reply.get("versioned_file") is not True or reply.get("selected_shortcut")
            or checkout_hold(reply) or not reply.get("writable_mount")
            or (rights is not None and (not valid_item_rights(rights)
                                        or not rights["edit"] or not rights["delete"]))
            or (isinstance(retention, dict) and retention.get("metadata_update_allowed") is False)
            or not isinstance(route, list)
            or not all(isinstance(hop, list) and len(hop) == 2
                       and all(isinstance(part, str) and part for part in hop) for hop in route)):
        return None
    target = reply.get("target")
    if target is not None and target.get("engine_instance") != reply.get("engine_instance"):
        return None
    if target is not None:
        return target
    # A legacy location alone cannot distinguish replacement at the same path.
    revision = reply.get("source_revision")
    if not valid_comparison_key(revision):
        return None
    return reply.get("move_source")


def access_summary(reply, account, relative):
    """Describe the snapshot without showing raw service text or identities."""
    if (not isinstance(reply, dict) or reply.get("refusal") is not None
            or type(reply.get("writable_mount")) is not bool
            or not role_expiry_valid(reply.get("direct_role_expires_ms"))):
        return None
    rights = reply.get("item_rights")
    if rights is not None and not valid_item_rights(rights):
        return None
    # File and folder scopes can legitimately name a linked library.
    # Compare the source account, not the primary drive ID.
    scopes = []
    if reply.get("folder_scope") is not None:
        if (reply.get("versioned_file", False) is not False
                or reply.get("target") is not None or reply.get("move_source") is not None):
            return None
        scopes.append(reply["folder_scope"])
    if reply.get("target") is not None and reply.get("move_source") is not None:
        return None
    for key in ("target", "move_source"):
        source = reply.get(key)
        if source is not None:
            if not isinstance(source, dict) or source.get("path") != relative:
                return None
            scopes.append(source.get("scope"))
    if any(not isinstance(scope, dict) or scope.get("provider") != "onedrive"
           or scope.get("account") != account or not isinstance(scope.get("collection"), str)
           or not scope["collection"]
           for scope in scopes):
        return None
    if (reply.get("versioned_file") is True and not reply.get("selected_shortcut")
            and reply.get("target") is None and reply.get("move_source") is None):
        return None
    roles = {
        "read": _("Direct role: Read"),
        "write": _("Direct role: Write"),
        "owner": _("Direct role: Owner"),
        "unknown": _("Direct role: Unknown"),
    }
    role = reply.get("direct_role")
    if not isinstance(role, str) or role not in roles:
        return None
    lines = [roles[role], _("Mount: Read-write") if reply["writable_mount"] else _("Mount: Read-only")]
    if not reply["writable_mount"] and rights is not None:
        def flag(value):
            return _("yes") if value else _("no")

        if reply.get("folder_scope") is not None:
            lines.append(_("SharePoint reports for item: Add {}, Delete {}").format(
                flag(rights["add"]), flag(rights["delete"])))
        elif reply.get("versioned_file") is True:
            lines.append(_("SharePoint reports for item: Edit {}, Delete {}").format(
                flag(rights["edit"]), flag(rights["delete"])))
    pages = reply.get("permission_pages")
    if isinstance(pages, dict) and pages.get("site_groups") is True:
        lines.append(_("SharePoint lists site groups. Your membership and effective rights are unverified."))
    if role == "unknown":
        if isinstance(pages, dict) and pages.get("empty") is True:
            lines.append(_("OneDrive returned no sharing entries. You may still have access."))
        else:
            lines.append(_("OneDrive can omit your role even when you have access."))
    if reply.get("selected_shortcut") is True:
        lines.append(_("The role applies to the shortcut target."))
    # Missing origin metadata does not establish an item-specific grant.
    if role != "unknown" and reply.get("inheritance_reported") is True:
        lines.append(_("OneDrive reports an inherited grant for this role."))
    else:
        lines.append(_("Inheritance is unknown."))
    inquiry = reply.get("inquiry")
    if isinstance(inquiry, dict) and inquiry.get("groups") is True:
        group = reply.get("group_role")
        if not isinstance(group, str) or not role_expiry_valid(reply.get("group_role_expires_ms")):
            group = None
        lines.append({
            "read": _("Group role: Read"),
            "write": _("Group role: Write"),
            "owner": _("Group role: Owner"),
        }.get(group, _("Group role: Unknown")))
        if group in ("read", "write", "owner") and reply.get("group_inheritance_reported") is True:
            lines.append(_("OneDrive reports an inherited grant for this group role."))
    if (reply.get("named_edit_link") is True
            and role_expiry_valid(reply.get("named_edit_link_expires_ms"))):
        lines.append(_("An edit link lists this account. Access through the link is unverified."))
    if reply.get("folder_scope") is not None:
        if reply.get("failed_creation_permission") is True:
            lines.append(_("A previous attempt to create a file in this folder failed with a permission error. Check unresolved saves before trying again."))
        if rights is None:
            lines.append(_("Folder: Add right unknown. Sharing roles alone cannot confirm creation."))
            if (isinstance(inquiry, dict) and inquiry.get("path") == "."
                    and reply.get("root_without_list_item") is True):
                lines.append(_("SharePoint returned no list item for this root. Check the destination subfolder separately."))
        if not reply["writable_mount"]:
            lines.append(_("Create files or folders: Read-only mount"))
        elif rights is not None:
            lines.append(_("Create files or folders: SharePoint reports add rights. Creation unverified")
                         if rights["add"] else _("Create files or folders: SharePoint reports no add right"))
        elif role in ("write", "owner"):
            lines.append(_("Create files or folders: Permission unverified"))
        else:
            lines.append(_("Create files or folders: No direct write grant reported"))
    if (relative != "." and not reply.get("selected_shortcut")
            and (reply.get("versioned_file") is True or reply.get("folder_scope") is not None)):
        retention = reply.get("retention")
        if reply.get("folder_scope") is not None:
            lines.append(_("Rename or move: Cirrove does not support moving or renaming OneDrive folders"))
        elif not reply["writable_mount"]:
            lines.append(_("Rename or move: Read-only mount"))
        elif isinstance(retention, dict) and retention.get("metadata_update_allowed") is False:
            lines.append(_("Rename or move: Blocked by retention"))
        elif checkout_hold(reply):
            lines.append(_("Rename or move: Held by checkout"))
        elif (reply.get("retention_check_failed") is True
              and (rights is None or (rights["edit"] and rights["delete"]))):
            lines.append(_("Rename or move: Retention policy unknown"))
        elif rights is not None:
            if not rights["edit"]:
                lines.append(_("Rename: SharePoint reports no edit right"))
            elif reply.get("versioned_file") and not rights["delete"]:
                lines.append(_("Rename: SharePoint reports no delete right on the file"))
            else:
                lines.append(_("Rename: SharePoint reports edit rights. Rename unverified"))
            if not rights["delete"]:
                lines.append(_("Move to another folder: SharePoint reports no delete right on the source"))
            elif not rights["edit"]:
                lines.append(_("Move to another folder: SharePoint reports no edit right on the source"))
            else:
                lines.append(_("Move to another folder: Check Add on the destination"))
        else:
            lines.append(_("Rename or move: Permission unverified"))
        if not reply["writable_mount"]:
            lines.append(_("Recycle bin: Read-only mount"))
        elif isinstance(retention, dict) and retention.get("delete_allowed") is False:
            lines.append(_("Recycle bin: Blocked by retention"))
        elif checkout_hold(reply):
            lines.append(_("Recycle bin: Held by checkout"))
        elif rights is not None and not rights["delete"]:
            lines.append(_("Recycle bin: SharePoint reports no delete right"))
        elif reply.get("retention_check_failed") is True:
            lines.append(_("Recycle bin: Retention policy unknown"))
        elif rights is not None:
            lines.append(_("Recycle bin: SharePoint reports delete rights. Recycling unverified"))
        else:
            lines.append(_("Recycle bin: Permission unverified"))
    if reply.get("versioned_file") is True:
        if reply.get("checked_out") is True:
            held = reply.get("checkout_blocks_replacement")
            if held is True:
                lines.append(_("Cirrove holds replacement uploads because it cannot match the checkout to your account."))
            elif held is False:
                lines.append(_("The checkout matches your account."))
            else:
                lines.append(_("The document is checked out. Checkout ownership is unknown."))
        retention = reply.get("retention")
        if reply.get("retention_check_failed") is True:
            lines.append(_("The retention policy check failed."))
        elif isinstance(retention, dict):
            if retention.get("content_update_allowed") is False:
                lines.append(_("Retention policy blocks content updates."))
            if retention.get("metadata_update_allowed") is False:
                lines.append(_("Retention policy blocks metadata updates."))
            if retention.get("delete_allowed") is False:
                lines.append(_("Retention policy blocks deletion."))
            if retention.get("record_locked") is True:
                lines.append(_("Retention record: Locked"))
        if not reply.get("selected_shortcut"):
            if not reply["writable_mount"]:
                lines.append(_("Replacement: Read-only mount"))
            elif isinstance(retention, dict) and retention.get("content_update_allowed") is False:
                lines.append(_("Replacement: Blocked by retention"))
            elif checkout_hold(reply):
                lines.append(_("Replacement: Held by checkout"))
            elif reply.get("checked_out") is True and reply.get("checkout_blocks_replacement") is not False:
                lines.append(_("Replacement: Checkout ownership unknown"))
            elif rights is not None and not rights["edit"]:
                lines.append(_("Replacement: SharePoint reports no edit right"))
            elif reply.get("retention_check_failed") is True:
                lines.append(_("Replacement: Retention policy unknown"))
            elif rights is not None:
                lines.append(_("Replacement: SharePoint reports edit rights. Upload unverified"))
            elif role not in ("write", "owner"):
                lines.append(_("Replacement: No direct write grant reported"))
            else:
                lines.append(_("Replacement: Write permission unverified"))
        if reply.get("pending_content_update") is True:
            lines.append(_("OneDrive reports a pending content update. Wait for it to finish before deleting this file permanently."))
        if reply.get("pending_local_changes") is True:
            lines.append(_("Resolve local changes to this file before deleting it permanently."))
        if verified_for_confirmation(reply):
            lines.append(_("Permanent deletion confirmation: Local file checks passed"))
        else:
            lines.append(_("Permanent deletion confirmation: Unavailable"))
    lines.append(_("Group and link access may differ. These checks do not confirm permission to make changes."))
    return "\n".join(lines)


def verified_for_confirmation(reply):
    """A direct role is only a prerequisite for showing the second question."""
    if not isinstance(reply, dict) or reply.get("retention_check_failed", False) is not False:
        return False
    if not role_expiry_valid(reply.get("direct_role_expires_ms")):
        return False
    rights = reply.get("item_rights")
    if rights is not None and (not valid_item_rights(rights) or not rights["delete"]):
        return False
    checked_out = reply.get("checked_out")
    if checked_out is not None and checked_out is not False:
        return False
    retention = reply.get("retention")
    if retention is not None:
        if not isinstance(retention, dict):
            return False
        allowed = retention.get("delete_allowed")
        if allowed is not None and allowed is not True:
            return False
    return (
        reply.get("refusal") is None
        and reply.get("pending_content_update", False) is False
        and reply.get("pending_local_changes", False) is False
        and reply.get("writable_mount") is True
        and reply.get("versioned_file") is True
        and reply.get("folder_scope") is None
        and reply.get("move_source") is None
        and reply.get("selected_shortcut", False) is False
        and valid_checked_file(reply.get("target"))
        and reply["target"].get("require_delete_right", False) is (rights is not None)
        and reply.get("engine_instance") == reply["target"]["engine_instance"]
        and reply.get("direct_role") in ("write", "owner")
    )


def menu_label(states, folders):
    """What the standard offline action should say, and whether pressing it un-keeps.

    The caller used to ask the label whether this was an un-keep, with
    ``text.startswith("Stop")``. That reads the user interface to decide what
    the program does, and it survived only as long as the label was English:
    the first translation would have turned every "stop keeping" into a "keep".

    Every selected item pinned in its own right -> offer to stop. Anything
    else -> offer to keep, which also covers a mix: keeping what is already
    kept is harmless, while un-keeping something the user did not mean is a
    loss they notice offline.
    """
    if states and all(s.get("pinned") == "direct" for s in states):
        return _("Stop keeping offline"), True
    if folders and len(states) == len(folders):
        text = _("Keep folder offline") if len(folders) == 1 else _("Keep folders offline")
        return text, False
    return _("Keep offline"), False


class Refreshes:
    """Decides, from the daemon's event stream, when Files must ask again.

    Files asks about a path when it lists a directory and then keeps the
    answer. So a pin made anywhere else -- the Cirrove window, the command
    line, another session -- left a stale badge sitting in an open Files window
    until something unrelated made it re-list. That is not a delay; it is a
    window that says the opposite of the truth for as long as it is left open.

    The daemon's account event carries ``kept_generation``, a number that moves
    when what the account keeps offline changes: a pin made or released, or one
    of its files arriving. A number rather than a path, because the event
    channel carries no paths -- which is the right decision for a channel a
    tray also reads -- so this says only "ask again about what you are showing".

    Priming is not a change. A subscription opens with current state, and a
    client that treated those as changes would refresh every open window every
    time it reconnected.
    """

    def __init__(self):
        self._kept = {}
        self._priming = True

    def observe(self, event):
        """The account labels whose entries are now stale. Possibly empty."""
        kind = (event or {}).get("event")
        if kind == "ready":
            self._priming = False
            return set()
        if kind == "lagged":
            # Intermediate states were dropped, so nothing held here is known to
            # be current. Everything is stale, and the re-priming that follows
            # is a record rather than a change.
            self._priming = True
            return {label for label, _ in self._kept.values()}
        if kind != "account":
            return set()
        label = event.get("label") or ""
        key = event.get("account_id") or label
        before = self._kept.get(key)
        now = event.get("kept_generation", 0)
        self._kept[key] = (label, now)
        if self._priming or before is None or before[1] == now:
            return set()
        return {label}


class Shown:
    """What has been badged, so it can be badged again when the answer changes.

    Bounded, because Files never says a file has gone: an unbounded registry in
    a process that runs for the length of a login session is a leak with a
    schedule. The oldest entry goes, which is the one least likely still to be
    on screen.
    """

    def __init__(self, limit=None):
        self._limit = REMEMBERED if limit is None else limit
        self._files = {}

    def remember(self, label, relative, file):
        key = (label, relative)
        if key not in self._files and len(self._files) >= self._limit:
            self._files.pop(next(iter(self._files)))
        self._files.pop(key, None)
        self._files[key] = file

    def labels(self):
        return {label for label, _ in self._files}

    def under(self, label):
        """Everything remembered from one account, newest last."""
        return [file for (shown, _), file in self._files.items() if shown == label]

    def __len__(self):
        return len(self._files)


OneDriveMount = namedtuple("OneDriveMount", "account drive path root")


def access_inquiry(label, relative, mount):
    return dict(label=label, path=relative,
                selection=dict(account=mount.account, drive=mount.drive,
                               root=mount.root, mount=mount.path))


def offline_mounts(status, *, require_writer=False):
    """Only unambiguous active mounts can receive a menu action."""
    result = {}
    if not isinstance(status, dict) or not isinstance(status.get("accounts"), list):
        return result
    if not all(isinstance(row, dict) for row in status["accounts"]):
        return result
    rows = [row for row in status["accounts"] if row.get("mounted") is True]
    keys = ("label", "account_id", "mount_path")
    counts = {key: Counter(row[key] for row in rows if isinstance(row.get(key), str))
              for key in keys}
    for row in rows:
        if not all(isinstance(row.get(key), str) and counts[key][row[key]] == 1 for key in keys):
            continue
        # Legacy services omit the hint. Item checks remain mandatory.
        if require_writer and row.get("writable_mount", True) is not True:
            continue
        label = row["label"]
        path = row["mount_path"]
        mount = dict(account=row.get("account_id"), provider=row.get("provider"),
                     drive=row.get("drive_id"), root=row.get("root_id"), mount=path)
        if (label and path.startswith("/") and not row.get("recovery_only")
                and all(isinstance(value, str) and value and "\0" not in value
                        for value in mount.values())):
            result[label] = mount
    return result


def onedrive_mounts(status, *, require_writer=False):
    """Bind the menu to its source mount, which can contain linked drives."""
    return {label: OneDriveMount(m["account"], m["drive"], m["mount"], m["root"])
            for label, m in offline_mounts(status, require_writer=require_writer).items() if m["provider"] == "onedrive"}


def owns_selection(accounts, label, mount, located):
    """A child mount can hide a selected item under an unchanged parent."""
    for file, selected_label, relative, _ in located:
        if selected_label != label or file.is_gone():
            return False
        location = file.get_location()
        expected = mount.path.rstrip("/")
        if relative:
            expected += "/" + relative
        if location is None or location.get_path() != expected or locate(accounts, expected) != (label, relative):
            return False
    return True


def current_selection(status, label, mount, located, *, require_writer=False):
    if onedrive_mounts(status, require_writer=require_writer).get(label) != mount:
        return False
    try:
        return owns_selection(mounted_accounts(status), label, mount, located)
    except (AttributeError, KeyError, TypeError):
        return False


def supports_capability(reply, name, min_version=1):
    """Check whether a ``capabilities`` reply advertises ``name >= min_version``."""
    if not isinstance(reply, dict):
        return False
    caps = reply.get("capabilities")
    if not isinstance(caps, dict):
        return False
    version = caps.get(name)
    return type(version) is int and version >= min_version


class Mounts:
    """The daemon's mount list, trusted for ``STATUS_TTL`` after each answer."""

    def __init__(self, socket_path=None):
        self._path = socket_path
        self.generation = 0
        self._at = 0.0
        self._accounts = []
        self.providers = {}
        self.onedrive = {}
        self.deletion_mounts = {}
        self.offline = {}
        self._capabilities = None

    def _daemon_capabilities(self):
        if self._capabilities is None:
            try:
                reply = request("capabilities", path=self._path)
                caps = reply.get("capabilities", {})
                self._capabilities = caps if isinstance(caps, dict) else {}
            except (OSError, ValueError, AttributeError):
                return {}
        return self._capabilities

    def opens_in_browser(self):
        """Whether the daemon can look up pages. Asked once per status answer,
        and only for a selection that could use it."""
        ver = self._daemon_capabilities().get("item-web-url")
        return type(ver) is int and ver >= 1

    def manages_sharing(self):
        """Whether the daemon supports item-sharing."""
        ver = self._daemon_capabilities().get("item-sharing")
        return type(ver) is int and ver >= 1

    def creates_share_links(self):
        """Whether the daemon supports create-share-link."""
        ver = self._daemon_capabilities().get("create-share-link")
        return type(ver) is int and ver >= 1

    def still_selected(self, label, mount, located, *, require_writer=False):
        mounts = self.deletion_mounts if require_writer else self.onedrive
        return (mount is not None and mounts.get(label) == mount
                and owns_selection(self._accounts, label, mount, located))

    def invalidate(self):
        self.generation += 1
        self.adopt(None)
        self._at = float("-inf")

    def fresh(self):
        return time.monotonic() - self._at <= STATUS_TTL

    def cached(self):
        """What is known, without asking."""
        return list(self._accounts)

    def adopt(self, status):
        """Take a status answer, or None for a daemon that did not answer."""
        self._accounts = mounted_accounts(status) if status else []
        # The next answer may come from a different version of the daemon.
        self._capabilities = None
        self.onedrive = onedrive_mounts(status)
        self.deletion_mounts = onedrive_mounts(status, require_writer=True)
        self.offline = offline_mounts(status)
        self.providers = {
            account["label"]: account.get("provider")
            for account in (status or {}).get("accounts", [])
            if account.get("mounted") and account.get("label")
        }
        self._at = time.monotonic()

    def accounts(self):
        """The list, asked for synchronously when stale."""
        if not self.fresh():
            try:
                self.adopt(request("status", path=self._path))
            except (OSError, ValueError):
                self.adopt(None)
        return self.cached()

    def locate(self, path):
        return locate(self.accounts(), path)


# Everything below is what Files calls; nothing above needs it.
try:
    from gi import require_version

    # GNOME 47+ ships Nautilus 4.1; Ubuntu 24.04 (GNOME 46) ships 4.0.
    for _nautilus_api in ("4.1", "4.0"):
        try:
            require_version("Nautilus", _nautilus_api)
            break
        except ValueError:
            continue
    else:
        raise ValueError("Nautilus 4.1 or 4.0 typelib is required")
    require_version("Gtk", "4.0")
    require_version("Gdk", "4.0")
    from gi.repository import Gdk, Gio, GLib, GObject, Gtk, Nautilus, Pango
except (ImportError, ValueError):  # pragma: no cover - the tests import without Files
    Gdk = Gio = GLib = GObject = Gtk = Nautilus = Pango = None


# Neither of the two exchanges below may hold a reference to itself.
#
# A badge request carries the provider object Files handed over, which is a
# reference on an object Files owns. Written as nested functions, the one
# that reads named itself to read again, and a function that names itself
# is a cycle: when the reply had been delivered nothing let go of it, and
# the provider waited with it for the garbage collector. Files 51 frees its
# list of provider objects on the way out and only then shuts Python down,
# so one released as late as that -- by the collector's last pass -- was
# unlinked from a list already freed, and Files segfaulted on exit. An
# object whose callbacks are its bound methods has no such cycle: Gio holds
# the method, the method holds the object, and when Gio is done both go.


class _Request:
    """One line to the daemon and its reply, released when it is delivered."""

    def __init__(self, payload, on_reply, timeout=TIMEOUT, *, uncertain_on_drop=False):
        self._payload = payload
        self._timeout = int(timeout)
        self._on_reply = on_reply
        self._received = bytearray()
        self._uncertain_on_drop = uncertain_on_drop

    def start(self, path):
        client = Gio.SocketClient.new()
        client.set_timeout(self._timeout)
        client.connect_async(Gio.UnixSocketAddress.new(path or SOCKET), None, self._connected)

    def _finish(self, reply):
        # Let go of the callback before calling it: what it holds is then
        # released when it returns, whoever still holds this object.
        on_reply, self._on_reply = self._on_reply, None
        if on_reply is None:
            return
        try:
            on_reply(reply)
        except Exception:  # noqa: BLE001 - a callback must not take Files down
            traceback.print_exc(file=sys.stderr)

    def _dropped_reply(self):
        return {"code": "uncertain"} if self._uncertain_on_drop else None

    def _connected(self, client, result):
        try:
            connection = client.connect_finish(result)
        except GLib.Error:
            self._finish(None)
            return
        try:
            # A short line into a local socket: the kernel takes it whole.
            connection.get_output_stream().write_all(self._payload, None)
        except GLib.Error:
            self._finish(self._dropped_reply())
            return
        connection.get_input_stream().read_bytes_async(
            65536, GLib.PRIORITY_DEFAULT, None, self._read_more, connection
        )

    def _read_more(self, stream, result, connection):
        try:
            data = stream.read_bytes_finish(result).get_data()
        except GLib.Error:
            self._finish(self._dropped_reply())
            return
        if data:
            self._received.extend(data)
            stream.read_bytes_async(
                65536, GLib.PRIORITY_DEFAULT, None, self._read_more, connection
            )
            return
        try:
            connection.close(None)
        except GLib.Error:
            pass
        if not self._received:
            self._finish(self._dropped_reply())
            return
        try:
            reply = json.loads(bytes(self._received))
        except ValueError:
            reply = self._dropped_reply()
        else:
            if self._uncertain_on_drop and not isinstance(reply, dict):
                reply = self._dropped_reply()
        self._finish(reply)


def request_async(verb, body, on_reply, path=None, timeout=TIMEOUT, *, uncertain_on_drop=False):
    """``request`` on GLib's loop: ``on_reply(dict)``, or ``on_reply(None)``
    for a daemon that did not answer, always from the main thread."""
    _Request(
        encode_request_line(verb, body),
        on_reply,
        timeout,
        uncertain_on_drop=uncertain_on_drop,
    ).start(path)


def request_mutation_async(verb, body, on_reply, path=None, timeout=TIMEOUT):
    """Send a state-changing request; post-connect drops report ``uncertain``."""
    _Request(
        encode_request_line(verb, body),
        on_reply,
        timeout,
        uncertain_on_drop=True,
    ).start(path)


def dialog_parent():
    app = Gio.Application.get_default()
    return app.get_active_window() if app is not None and isinstance(app, Gtk.Application) else None


def alert_dialog(message):
    # The C varargs constructor is unavailable through introspection.
    return Gtk.AlertDialog(message=message)


def present_sharing_dialog(label, mount, relative, parsed, *, can_create=True):
    """Native GTK4 sharing dialog inside GNOME Files."""
    dialog = Gtk.Window(
        title=_("Manage Sharing"),
        modal=True,
        transient_for=dialog_parent(),
        default_width=500,
        default_height=420,
    )
    dialog.set_destroy_with_parent(True)

    keys = Gtk.EventControllerKey()
    keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)

    def on_key(controller, key, _code, _state):
        if key == Gdk.KEY_Escape:
            win = controller.get_widget()
            if win is not None:
                win.close()
            return True
        return False

    keys.connect("key-pressed", on_key)
    dialog.add_controller(keys)

    content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
    content.set_margin_top(14)
    content.set_margin_bottom(14)
    content.set_margin_start(16)
    content.set_margin_end(16)
    dialog.set_child(content)

    item_title = parsed["item_name"] or (relative.rsplit("/", 1)[-1] if relative else label)
    heading = Gtk.Label(label=item_title, xalign=0)
    heading.add_css_class("title-3")
    heading.set_wrap(True)
    heading.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
    content.append(heading)

    account_line = Gtk.Label(label=f"{label} · {mount['provider']}", xalign=0)
    account_line.add_css_class("dim-label")
    content.append(account_line)

    browser_btn = Gtk.Button(label=_("Open Sharing in Browser"), halign=Gtk.Align.START)

    def open_page(_btn):
        if not trusted_sharing_url(parsed["url"], mount["provider"], parsed.get("server")):
            alert_dialog(_("Cirrove could not open sharing for this item.")).show(dialog)
            return
        try:
            opened = Gio.AppInfo.launch_default_for_uri(parsed["url"], None)
        except GLib.Error:
            opened = False
        if not opened:
            alert_dialog(_("Could not open the browser.")).show(dialog)

    browser_btn.connect("clicked", open_page)
    content.append(browser_btn)

    native = parsed.get("native")
    if native is None or not can_create:
        if native is not None and not can_create:
            restriction_text = _(
                "This Cirrove service cannot manage cloud sharing. Update Cirrove first."
            )
        else:
            restriction_text = parsed.get("restriction") or _(
                "Sharing links cannot be created here. Open this item in the browser to manage sharing."
            )
        restriction = Gtk.Label(label=restriction_text, xalign=0)
        restriction.set_wrap(True)
        content.append(restriction)
    else:
        audience_codes = native["audiences"]
        audience_labels = [
            _("People in your organization") if a == "organization" else _("Anyone with the link")
            for a in audience_codes
        ]
        aud_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        aud_lbl = Gtk.Label(label=_("Audience"), xalign=0, hexpand=True)
        aud_drop = Gtk.DropDown.new_from_strings(audience_labels)
        aud_box.append(aud_lbl)
        aud_box.append(aud_drop)
        content.append(aud_box)

        access_codes = native["access_levels"]
        access_labels = [
            _("Can edit") if a == "edit" else _("Can view")
            for a in access_codes
        ]
        acc_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        acc_lbl = Gtk.Label(label=_("Access"), xalign=0, hexpand=True)
        acc_drop = Gtk.DropDown.new_from_strings(access_labels)
        acc_box.append(acc_lbl)
        acc_box.append(acc_drop)
        content.append(acc_box)

        exp_entry = Gtk.Entry()
        exp_entry.set_placeholder_text("YYYY-MM-DD")
        if native["supports_expiration"]:
            exp_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
            exp_lbl = Gtk.Label(label=_("Expiration date (YYYY-MM-DD)"), xalign=0)
            exp_box.append(exp_lbl)
            exp_box.append(exp_entry)
            if native["expiration_required"]:
                hint_text = _("An expiration date is required by server policy.")
            elif native["max_expiration_days"]:
                hint_text = _("Optional future UTC date (at most {} days ahead).").format(
                    native["max_expiration_days"]
                )
            else:
                hint_text = _("Optional future UTC date in YYYY-MM-DD format.")
            hint_lbl = Gtk.Label(label=hint_text, xalign=0)
            hint_lbl.add_css_class("dim-label")
            hint_lbl.set_wrap(True)
            exp_box.append(hint_lbl)
            content.append(exp_box)

        summary_lbl = Gtk.Label(xalign=0)
        summary_lbl.set_wrap(True)
        content.append(summary_lbl)

        status_lbl = Gtk.Label(xalign=0)
        status_lbl.set_wrap(True)
        status_lbl.set_visible(False)
        content.append(status_lbl)

        def current_choice():
            aud = audience_codes[min(aud_drop.get_selected(), len(audience_codes) - 1)]
            acc = access_codes[min(acc_drop.get_selected(), len(access_codes) - 1)]
            exp = exp_entry.get_text() if native["supports_expiration"] else ""
            return aud, acc, exp

        def refresh_summary(*_args):
            aud, acc, exp = current_choice()
            summary_lbl.set_text(sharing_grant_summary(aud, acc, exp))

        created_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        created_box.set_visible(False)
        created_summary_lbl = Gtk.Label(xalign=0)
        created_summary_lbl.add_css_class("dim-label")
        created_summary_lbl.set_wrap(True)
        created_entry = Gtk.Entry(editable=False)
        created_btns = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        copy_btn = Gtk.Button(label=_("Copy Link"))
        open_link_btn = Gtk.Button(label=_("Open Link"))
        created_btns.append(copy_btn)
        created_btns.append(open_link_btn)
        created_box.append(created_summary_lbl)
        created_box.append(created_entry)
        created_box.append(created_btns)

        def clear_created_link():
            created_summary_lbl.set_text("")
            created_entry.set_text("")
            created_box.set_visible(False)

        def on_option_changed(*_args):
            clear_created_link()
            status_lbl.set_visible(False)
            refresh_summary()

        aud_drop.connect("notify::selected", on_option_changed)
        acc_drop.connect("notify::selected", on_option_changed)
        exp_entry.connect("changed", on_option_changed)
        refresh_summary()

        def copy_link(btn):
            link = created_entry.get_text()
            root = btn.get_root()
            if link and root is not None:
                root.get_clipboard().set(link)

        def open_created(_btn):
            link = created_entry.get_text()
            if link and trusted_sharing_url(link, mount["provider"], parsed.get("server")):
                try:
                    Gio.AppInfo.launch_default_for_uri(link, None)
                except GLib.Error:
                    pass

        copy_btn.connect("clicked", copy_link)
        open_link_btn.connect("clicked", open_created)

        create_btn = Gtk.Button(label=_("Create Sharing Link"), halign=Gtk.Align.START)
        create_btn.add_css_class("suggested-action")

        def set_controls_sensitive(sensitive):
            aud_drop.set_sensitive(sensitive)
            acc_drop.set_sensitive(sensitive)
            exp_entry.set_sensitive(sensitive)
            create_btn.set_sensitive(sensitive)

        def on_create(_btn):
            clear_created_link()
            aud, acc, raw_exp = current_choice()
            if native["supports_expiration"]:
                ok, normalized, err_msg = valid_share_expiration(
                    raw_exp,
                    required=native["expiration_required"],
                    max_days=native["max_expiration_days"],
                )
                if not ok:
                    status_lbl.set_text(err_msg)
                    status_lbl.set_visible(True)
                    return
            else:
                normalized = None
            submitted_summary = sharing_grant_summary(aud, acc, normalized or "")
            req = build_create_share_link_request(
                dict(mount, label=label),
                relative,
                native["confirmation"],
                aud,
                acc,
                normalized,
            )
            if not sharing_request_fits("create-share-link", req):
                status_lbl.set_text(_("The selected path is too long for a Cirrove sharing request."))
                status_lbl.set_visible(True)
                return
            status_lbl.set_visible(False)
            set_controls_sensitive(False)

            def on_created(reply):
                set_controls_sensitive(True)
                link, err_text = verify_created_share_reply(
                    reply, mount["provider"], parsed.get("server")
                )
                if err_text is not None:
                    clear_created_link()
                    status_lbl.set_text(err_text)
                    status_lbl.set_visible(True)
                    return
                created_summary_lbl.set_text(submitted_summary)
                created_entry.set_text(link)
                created_box.set_visible(True)

            def on_capabilities_checked(caps_reply):
                if caps_reply is None:
                    set_controls_sensitive(True)
                    clear_created_link()
                    status_lbl.set_text(_("Cirrove service is not reachable"))
                    status_lbl.set_visible(True)
                    return
                if not supports_capability(caps_reply, "create-share-link", 1):
                    set_controls_sensitive(True)
                    clear_created_link()
                    status_lbl.set_text(
                        _("This Cirrove service cannot manage cloud sharing. Update Cirrove first.")
                    )
                    status_lbl.set_visible(True)
                    return
                request_async(
                    "create-share-link",
                    req,
                    on_created,
                    timeout=BROWSER_TIMEOUT,
                    uncertain_on_drop=True,
                )

            request_async("capabilities", None, on_capabilities_checked, timeout=TIMEOUT)

        create_btn.connect("clicked", on_create)
        content.append(create_btn)
        content.append(created_box)

    close_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, halign=Gtk.Align.END)
    close_btn = Gtk.Button(label=_("Close"))
    close_btn.connect("clicked", lambda btn: btn.get_root().close() if btn.get_root() else None)
    close_box.append(close_btn)
    content.append(close_box)

    dialog.present()


if Nautilus is not None:

    def browser_item(mounts, located):
        """Open one item's page. The provider is only asked after the click."""
        _file, label, relative, _is_dir = located[0]
        mount = mounts.offline.get(label)
        if (mount is None or not supports_browser(mount["provider"])
                or not hasattr(Gtk, "AlertDialog") or "\0" in relative
                or any(0xD800 <= ord(c) <= 0xDFFF for c in relative)
                or (relative and any(part in ("", ".", "..") for part in relative.split("/")))
                or not mounts.opens_in_browser()):
            return None
        # The callbacks hold names only, never the object Files handed over.
        body = dict(selection=dict(mount, label=label), path=relative)

        def failed(code=None):
            if code == "pending_upload":
                message = _("This item has not been uploaded to the cloud yet. Try again after the upload.")
            else:
                message = _("Cirrove could not open this item in the browser.")
            alert_dialog(message).show(dialog_parent())

        def answered(reply):
            if not isinstance(reply, dict) or reply.get("refusal") is not None:
                failed(reply.get("code") if isinstance(reply, dict) else None)
                return
            if not trusted_browser_url(reply.get("url"), mount["provider"], reply.get("server")):
                failed()
                return
            try:
                opened = Gio.AppInfo.launch_default_for_uri(reply["url"], None)
            except GLib.Error:
                opened = False
            if not opened:
                failed()

        def activate(_item):
            if mounts.offline.get(label) != mount:
                failed()
                return
            request_async("item-web-url", body, answered, timeout=BROWSER_TIMEOUT)

        item = Nautilus.MenuItem(name="CirroveNautilus::open_in_browser",
                                 label=_("Open in Browser"), icon=ICON)
        item.connect("activate", activate)
        return item

    def sharing_item(mounts, located):
        """Manage cloud sharing or create a confirmed sharing link for one item."""
        _file, label, relative, _is_dir = located[0]
        mount = mounts.offline.get(label)
        if (mount is None or not supports_sharing(mount["provider"])
                or not hasattr(Gtk, "AlertDialog") or "\0" in relative
                or any(0xD800 <= ord(c) <= 0xDFFF for c in relative)
                or (relative and any(part in ("", ".", "..") for part in relative.split("/")))
                or not mounts.manages_sharing()):
            return None
        body = dict(selection=dict(mount, label=label), path=relative)

        def failed(code=None):
            if code == "too_long":
                message = _("The selected path is too long for a Cirrove sharing request.")
            elif code is not None:
                message = localized_sharing_refusal(code, creating=False)
            else:
                message = _("Cirrove could not open sharing for this item.")
            alert_dialog(message).show(dialog_parent())

        def answered(reply):
            parsed = parse_sharing_reply(reply, mount["provider"])
            if parsed is None:
                failed(reply.get("code") if isinstance(reply, dict) else None)
                return
            if parsed.get("native") is None:
                present_sharing_dialog(label, mount, relative, parsed, can_create=False)
                return

            def checked_capabilities(caps_reply):
                if isinstance(caps_reply, dict):
                    caps = caps_reply.get("capabilities")
                    if isinstance(caps, dict):
                        mounts._capabilities = caps
                present_sharing_dialog(
                    label,
                    mount,
                    relative,
                    parsed,
                    can_create=supports_capability(caps_reply, "create-share-link", 1),
                )

            request_async("capabilities", None, checked_capabilities, timeout=TIMEOUT)

        def activate(_item):
            if mounts.offline.get(label) != mount:
                failed()
                return
            if not sharing_request_fits("item-sharing", body):
                failed("too_long")
                return
            request_async("item-sharing", body, answered, timeout=BROWSER_TIMEOUT)

        item = Nautilus.MenuItem(name="CirroveNautilus::manage_sharing",
                                 label=_("Manage Sharing…"), icon=ICON)
        item.connect("activate", activate)
        return item

    def access_item(mounts, located):
        """One explicit inquiry. No provider lookup while building the menu."""
        file, label, relative, is_dir = located[0]
        mount = mounts.onedrive.get(label)
        if mount is None or not hasattr(Gtk, "AlertDialog"):
            return None
        # locate() uses an empty relative path at the exact mount point.
        # Only the access protocol uses ".". Never pass it to pin or delete.
        if not relative and is_dir:
            relative = "."
        elif any(part in ("", ".", "..") for part in relative.split("/")):
            return None

        inquiry = access_inquiry(label, relative, mount)

        def matches_root(reply):
            return (reply.get("folder_scope") == dict(provider="onedrive", account=mount.account,
                                                       collection=mount.drive)
                    and reply.get("selected_shortcut") is False
                    and reply.get("shortcut_path") == [])

        def still_current(status):
            return (mounts.still_selected(label, mount, located)
                    and current_selection(status, label, mount, located))

        def unavailable():
            alert_dialog(_("Could not verify OneDrive access. Select the item again.")).show(dialog_parent())

        def inquire(request, checked):
            def start(status):
                if not still_current(status):
                    unavailable()
                    return
                request_async("item-access", request, checked)

            request_async("status", None, start)

        def check(request, present):
            def refreshed(reply, status):
                detail = access_summary(reply, mount.account, relative)
                if (not detail or reply.get("inquiry") != request
                        or ("expected_engine" in request
                            and reply.get("engine_instance") != request["expected_engine"])
                        or ("expected_item" in request
                            and reply.get("item_identity") != request["expected_item"])
                        or (relative == "." and not matches_root(reply))
                        or (is_dir and reply.get("versioned_file") is True)
                        or (not is_dir and reply.get("folder_scope") is not None)
                        or not still_current(status)):
                    unavailable()
                    return
                dialog = alert_dialog(_("OneDrive access for {}").format(file.get_name()))
                dialog.set_detail(detail)
                present(dialog, reply, detail)

            def checked(reply):
                request_async("status", None, lambda status: refreshed(reply, status))

            inquire(request, checked)

        def check_folder(original, instance):
            # Compare both selections again before presenting the current
            # Add bit. A folder grant can change while the file is checked.
            bound = dict(inquiry, expected_engine=instance)
            parent = relative.rpartition("/")[0] or "."
            request = dict(bound, path=parent)

            def matches_parent(folder):
                return (access_summary(folder, mount.account, parent)
                        and (parent != "." or matches_root(folder))
                        and folder.get("inquiry") == request
                        and folder.get("engine_instance") == instance
                        and folder.get("folder_scope") == rename_source(original)["scope"]
                        and folder.get("folder_identity") == original["folder_identity"]
                        and folder.get("shortcut_path") == original["shortcut_path"]
                        and folder["writable_mount"])

            def checked(folder):
                if not matches_parent(folder):
                    unavailable()
                    return

                def recheck(dialog, fresh, _detail):
                    if (rename_source(fresh) != rename_source(original)
                            or fresh.get("folder_identity") != original["folder_identity"]
                            or fresh.get("source_revision") != original.get("source_revision")
                            or fresh.get("shortcut_path") != original["shortcut_path"]):
                        unavailable()
                        return

                    def present(latest, status):
                        detail = access_summary(fresh, mount.account, relative)
                        if (not still_current(status) or not detail or not matches_parent(latest)
                                or latest.get("item_identity") != folder.get("item_identity")
                                or latest.get("selected_shortcut") != folder.get("selected_shortcut")):
                            unavailable()
                            return
                        rights = latest.get("item_rights")
                        if rights is None:
                            note = _("Current folder: Add right unknown. Rename unverified.")
                            if parent == "." and latest.get("root_without_list_item") is True:
                                note += "\n" + _("SharePoint returned no list item for this root. Check the destination subfolder separately.")
                        elif rights["add"]:
                            note = _("Current folder: SharePoint reports add rights. Rename unverified.")
                        else:
                            note = _("Current folder: No Add right reported. Cirrove blocks the file rename.")
                        if latest.get("failed_creation_permission") is True:
                            note += "\n" + _("A previous attempt to create a file in this folder failed with a permission error. Check unresolved saves before trying again.")
                        dialog.set_detail(note + "\n\n" + detail)
                        dialog.show(dialog_parent())

                    def refreshed(latest):
                        request_async("status", None, lambda status: present(latest, status))

                    inquire(request, refreshed)

                check(bound, recheck)

            inquire(request, checked)

        def offer_checks(dialog, reply, _detail):
            instance = reply.get("engine_instance")
            try:
                if not isinstance(instance, str) or not uuid.UUID(instance).int:
                    dialog.show(dialog_parent())
                    return
            except ValueError:
                dialog.show(dialog_parent())
                return

            identity = reply.get("item_identity")
            buttons = [_("Close")]
            group_choice = folder_choice = None
            if valid_comparison_key(identity):
                group_choice = len(buttons)
                buttons.append(_("Check group access"))
            if rename_source(reply):
                folder_choice = len(buttons)
                buttons.append(_("Check current folder"))
            if len(buttons) == 1:
                dialog.show(dialog_parent())
                return

            def answered(source, result):
                try:
                    choice = source.choose_finish(result)
                except GLib.Error:
                    return
                if folder_choice is not None and choice == folder_choice:
                    check_folder(reply, instance)
                    return
                if group_choice is None or choice != group_choice:
                    return
                # Ask again for the complete snapshot. Never combine a new
                # group answer with a role retained from the first dialog.
                request = dict(inquiry, groups=True, expected_engine=instance, expected_item=identity)
                check(request, lambda fresh, _reply, _detail: fresh.show(dialog_parent()))

            dialog.set_buttons(buttons)
            dialog.set_cancel_button(0)
            dialog.set_default_button(0)
            dialog.choose(dialog_parent(), None, answered)

        item = Nautilus.MenuItem(name="CirroveNautilus::check_access",
                                 label=_("Check OneDrive access…"), icon=ICON)
        item.connect("activate", lambda _item: check(inquiry, offer_checks))
        return item

    class _Subscription:
        """The daemon's event stream, released when it ends."""

        def __init__(self, on_event, on_end):
            self._on_event = on_event
            self._on_end = on_end

        def start(self, path):
            client = Gio.SocketClient.new()
            client.connect_async(Gio.UnixSocketAddress.new(path or SOCKET), None, self._connected)

        def _end(self):
            on_end, self._on_end = self._on_end, None
            self._on_event = None
            if on_end is None:
                return
            try:
                on_end()
            except Exception:  # noqa: BLE001 - a callback must not take Files down
                traceback.print_exc(file=sys.stderr)

        def _connected(self, client, result):
            try:
                connection = client.connect_finish(result)
                connection.get_output_stream().write_all(b"subscribe\n", None)
            except GLib.Error:
                self._end()
                return
            stream = Gio.DataInputStream.new(connection.get_input_stream())
            stream.read_line_async(GLib.PRIORITY_DEFAULT, None, self._read_line, connection)

        def _read_line(self, stream, result, connection):
            try:
                line, _ = stream.read_line_finish_utf8(result)
            except GLib.Error:
                self._end()
                return
            if line is None:
                self._end()
                return
            try:
                self._on_event(json.loads(line))
            except ValueError:
                pass
            except Exception:  # noqa: BLE001
                traceback.print_exc(file=sys.stderr)
            stream.read_line_async(GLib.PRIORITY_DEFAULT, None, self._read_line, connection)

    def subscribe_async(on_event, on_end, path=None):
        """Open the daemon's event stream and call ``on_event(dict)`` per line.

        ``on_end()`` when the stream ends, for a caller that reconnects. Over
        GLib's asynchronous I/O for the same reason everything else here is: a
        Python thread inside Files runs only while the main thread is executing
        Python, which it does only inside a callback.
        """
        _Subscription(on_event, on_end).start(path)

    class CirroveExtension(
        GObject.GObject,
        Nautilus.InfoProvider,
        Nautilus.ColumnProvider,
        Nautilus.MenuProvider,
        Nautilus.PropertiesModelProvider,
    ):
        def __init__(self):
            super().__init__()
            # One line at load, so "is it even loaded" has an answer in the
            # journal; nothing per file.
            print(f"cirrove: Files extension loaded, daemon at {SOCKET}", file=sys.stderr)
            self._mounts = Mounts()
            self._pending = []
            self._flush_scheduled = False
            self._cancelled = set()
            self._shown = Shown()
            self._refreshes = Refreshes()
            self._reconnects = 0
            self._watch()

        # -- staying current ------------------------------------------------

        def _watch(self):
            """Follow the daemon's event stream, reopening it when it ends."""

            def invalidate():
                self._mounts.invalidate()
                for label in self._shown.labels():
                    self._refresh(label)

            def event(payload):
                self._reconnects = 0
                changed = self._refreshes.observe(payload)
                if (payload or {}).get("event") in ("mount", "account_removed", "lagged"):
                    invalidate()
                    return
                for label in changed:
                    self._refresh(label)

            def ended():
                invalidate()
                # A daemon that restarted, or one that was never there. Back
                # off rather than spin: at login this runs before the service.
                delay = RECONNECT[min(self._reconnects, len(RECONNECT) - 1)]
                self._reconnects += 1
                GLib.timeout_add_seconds(int(delay), self._reopen)

            subscribe_async(event, ended)

        def _reopen(self):
            self._watch()
            return False

        def _refresh(self, label):
            """Ask Files to come back for everything shown from this account."""
            stale = self._shown.under(label)
            if DEBUG:
                print(
                    f"cirrove: {label}: what is kept changed, refreshing {len(stale)} entries",
                    file=sys.stderr,
                )
            for file in stale:
                try:
                    file.invalidate_extension_info()
                except Exception:  # noqa: BLE001
                    traceback.print_exc(file=sys.stderr)



        # -- badges ---------------------------------------------------------

        def update_file_info_full(self, provider, handle, closure, file):
            location = file.get_location()
            path = location.get_path() if location else None
            if not path:
                return Nautilus.OperationResult.COMPLETE
            if DEBUG:
                print(f"cirrove: asked about {path!r}", file=sys.stderr)
            # The common case -- a file nowhere near a mount, mounts known --
            # is answered here with no I/O at all.
            if self._mounts.fresh() and locate(self._mounts.cached(), path) is None:
                return Nautilus.OperationResult.COMPLETE
            # The provider Files handed over is what the completion must name;
            # the Python `self` may be a different wrapper of the same object,
            # and a completion under the wrong one leaves the listing's state
            # machine waiting on the first file forever.
            self._pending.append((path, (file, handle, closure, provider)))
            if not self._flush_scheduled:
                self._flush_scheduled = True
                # Files asks about a directory's entries one at a time and waits
                # for each answer before the next, so there is no burst to
                # collect; the next loop turn is soon enough, and a wait here
                # would be paid once per file.
                GLib.idle_add(self._flush)
            return Nautilus.OperationResult.IN_PROGRESS

        def cancel_update(self, provider, handle):
            self._cancelled.add(handle)

        def _flush(self):
            batch, self._pending = self._pending, []
            self._flush_scheduled = False
            if self._mounts.fresh():
                self._dispatch(batch)
            else:

                generation = self._mounts.generation

                def adopted(status):
                    if generation != self._mounts.generation:
                        for _, token in batch:
                            self._complete(token, {})
                        return
                    self._mounts.adopt(status)
                    self._dispatch(batch)

                request_async("status", None, adopted)
            return False

        def _dispatch(self, batch):
            per_label = {}
            for path, token in batch:
                located = locate(self._mounts.cached(), path)
                if located is None:
                    self._complete(token, {})
                    continue
                label, relative = located
                self._shown.remember(label, relative, token[0])
                per_label.setdefault(label, []).append((relative, token))
            for label, entries in per_label.items():
                for chunk in chunked(entries, PATHS_PER_REQUEST):
                    self._ask(label, chunk)

        def _ask(self, label, chunk):
            mount = self._mounts.offline.get(label)
            if not mount:
                for _, token in chunk:
                    self._complete(token, {})
                return
            paths = [relative for relative, _ in chunk]
            generation = self._mounts.generation

            def answered(reply):
                states = path_states(reply, paths)
                if generation != self._mounts.generation or self._mounts.offline.get(label) != mount:
                    states = {}
                if DEBUG:
                    badged = sum(1 for s in states.values() if emblem_for(s))
                    print(
                        f"cirrove: {label}: asked about {len(chunk)}, "
                        f"{len(states)} answered, {badged} badged",
                        file=sys.stderr,
                    )
                for relative, token in chunk:
                    file = token[0]
                    location = None if file.is_gone() else file.get_location()
                    expected = mount["mount"].rstrip("/") + ("/" + relative if relative else "")
                    current = (location and location.get_path() == expected
                               and locate(self._mounts.cached(), expected) == (label, relative))
                    self._complete(token, states.get(relative, {}) if current else {})

            request_async("paths-selected", dict(selection=dict(mount, label=label), paths=paths), answered)

        def _complete(self, token, state):
            file, handle, closure, provider = token
            if handle in self._cancelled:
                self._cancelled.discard(handle)
                return
            if DEBUG:
                print(f"cirrove: completing {file.get_name()!r}: {describe(state)!r}", file=sys.stderr)
            try:
                emblem = emblem_for(state)
                if emblem:
                    file.add_emblem(emblem)
                file.add_string_attribute("cirrove_status", describe(state))
            except Exception:  # noqa: BLE001
                traceback.print_exc(file=sys.stderr)
            Nautilus.info_provider_update_complete_invoke(
                closure, provider, handle, Nautilus.OperationResult.COMPLETE
            )

        # -- the column -----------------------------------------------------

        def get_columns(self):
            return [
                Nautilus.Column(
                    name="CirroveNautilus::status",
                    attribute="cirrove_status",
                    label="Cirrove",
                    description=_("Whether the file is kept offline"),
                )
            ]

        # -- the Alt+Enter properties -------------------------------------

        def get_models(self, files):
            """A "Cirrove" section in the properties dialog for one of our files.

            Synchronous, like every properties provider: the dialog waits for
            it. One file at a time -- the dialog for a multi-file selection has
            no place for per-file cloud state -- and only for a file on a
            mount, asked with one `paths` request (3 s cap, like the rest).
            """
            try:
                if len(files) != 1:
                    return []
                located = self._located(files)
                if DEBUG:
                    print(f"cirrove: get_models for {len(files)} file(s), located={bool(located)}", file=sys.stderr)
                if not located:
                    return []
                _file, label, relative, _is_dir = located[0]
                states = states_for(label, [(relative, None)], self._mounts.offline.get(label))
                pairs = properties(states.get(relative, {}), relative)
                if DEBUG:
                    print(f"cirrove: get_models pairs={pairs}", file=sys.stderr)
                if not pairs:
                    return []
                items = Gio.ListStore.new(Nautilus.PropertiesItem)
                for name, value in pairs:
                    items.append(Nautilus.PropertiesItem(name=name, value=value))
                return [Nautilus.PropertiesModel(title="Cirrove", model=items)]
            except Exception:  # noqa: BLE001 - a properties provider must not crash the dialog
                traceback.print_exc(file=sys.stderr)
                return []

        # -- the menu -------------------------------------------------------

        def _located(self, files):
            # One mount snapshot for the whole selection, even across a TTL boundary.
            accounts = self._mounts.accounts()
            located = []
            for file in files:
                location = file.get_location()
                path = location.get_path() if location else None
                if not path:
                    continue
                where = locate(accounts, path)
                if where is None:
                    continue
                label, relative = where
                located.append((file, label, relative, file.is_directory()))
            return located

        def _offline_items(self, located):
            """Build both offline choices from the same selected-mount reply."""
            if not located:
                return []
            labels = {label for _, label, _, _ in located}
            if len(labels) != 1:
                # Two drives in one selection: which account would the pin
                # go to is not a question a menu item should guess at.
                return []
            label = labels.pop()
            mount = self._mounts.offline.get(label)
            paths = [relative for _, _, relative, _ in located]
            if mount is None or any("\0" in path or any(part in ("", ".", "..")
                                    for part in path.split("/")) for path in paths):
                return []
            states = states_for(label, [(path, None) for path in paths], mount)
            if any(path not in states or states[path].get("refusal") for path in paths):
                return []
            ordered = [states[path] for path in paths]
            folders = [entry for entry in located if entry[3]]
            text, unpin = menu_label(ordered, folders)

            def action(name, caption, stop):
                item = Nautilus.MenuItem(name=name, label=caption, icon=ICON)
                item.connect("activate", self._on_activate, label, located, stop, mount)
                return item

            items = []
            if (unpin and len(ordered) == 1 and not folders
                    and ordered[0].get("kind") == "file" and ordered[0].get("cached_only") is True):
                items.append(action("CirroveNautilus::refresh_offline",
                                    _("Keep current version offline"), False))
            items.append(action("CirroveNautilus::keep_offline", text, unpin))
            return items

        def get_file_items(self, *args):
            files = args[0] if len(args) == 1 else args[1]
            located = self._located(files)
            items = self._offline_items(located) if len(located) == len(files) else []
            if len(located) == len(files) == 1:
                browser = browser_item(self._mounts, located)
                if browser:
                    items.append(browser)
                sharing = sharing_item(self._mounts, located)
                if sharing:
                    items.append(sharing)
                access = access_item(self._mounts, located)
                if access:
                    items.append(access)
            destroy = self._destroy_item(located) if len(located) == len(files) else None
            if destroy:
                items.append(destroy)
            return items

        def _destroy_item(self, located):
            """Delete without the recycle bin. Files only, and it asks first.

            An ordinary delete in this menu is recoverable and stays that way;
            nothing configures that off. This is the second gesture ADR 0008
            describes, and it is the only entry here that destroys anything, so
            it names itself plainly rather than hiding behind "Delete".
            """
            if not hasattr(Gtk, "AlertDialog") or not located or any(is_dir for _, _, _, is_dir in located):
                # The daemon refuses a folder, so offering one here would only
                # be an invitation to be told no.
                return None
            labels = {label for _, label, _, _ in located}
            if len(labels) != 1:
                return None
            label = labels.pop()
            provider = self._mounts.providers.get(label)
            if provider not in ("onedrive", "googledrive") or len(located) > PATHS_PER_REQUEST:
                return None
            mount = self._mounts.deletion_mounts.get(label)
            if provider == "onedrive" and mount is None:
                return None
            item = Nautilus.MenuItem(
                name="CirroveNautilus::delete_permanently",
                label=(_("Check access before permanent deletion…") if provider == "onedrive"
                       else _("Delete permanently (no recycle bin)")),
            )
            item.connect("activate", self._on_destroy, label, located, provider, mount)
            return item

        def _on_destroy(self, _menu, label, located, provider, mount):
            if provider == "onedrive":
                self._check_next_file(label, located, mount, 0)
            else:
                self._confirm_destroy(label, located)

        def _check_next_file(self, label, located, mount, index, targets=(), earliest_expiry=None):
            def expired():
                alert_dialog(_("The OneDrive role check is no longer valid. Select the files again. Nothing was deleted.")).show(dialog_parent())

            def refuse(reply=None):
                retention = reply.get("retention") if isinstance(reply, dict) else None
                if isinstance(reply, dict) and reply.get("pending_content_update") is True:
                    message = _("OneDrive reports a pending content update. Wait for it to finish before deleting this file permanently.")
                elif isinstance(reply, dict) and reply.get("pending_local_changes") is True:
                    message = _("Resolve local changes to this file before deleting it permanently.")
                elif isinstance(reply, dict) and reply.get("checked_out") is True:
                    message = _("Cirrove does not permanently delete checked-out OneDrive files. Nothing was deleted.")
                elif isinstance(retention, dict) and retention.get("delete_allowed") is False:
                    message = _("The OneDrive retention policy prevents deletion. Nothing was deleted.")
                elif isinstance(reply, dict) and reply.get("retention_check_failed") is True:
                    message = _("Could not check the OneDrive retention policy. Nothing was deleted.")
                elif isinstance(reply, dict) and valid_item_rights(reply.get("item_rights")) and not reply["item_rights"]["delete"]:
                    message = _("SharePoint reports no delete right for this file. Nothing was deleted.")
                elif (isinstance(reply, dict) and reply.get("refusal") is None
                      and isinstance(reply.get("target"), dict) and reply.get("engine_instance") is None):
                    message = _("Update the service before permanently deleting OneDrive files. Nothing was deleted.")
                else:
                    message = _("Could not verify a direct OneDrive write role and a writable file. Nothing was deleted.")
                alert_dialog(message).show(dialog_parent())

            if not self._mounts.still_selected(label, mount, located, require_writer=True):
                refuse()
                return
            if not role_expiry_valid(earliest_expiry):
                expired()
                return
            if index == len(located):
                # Paths and versions can differ for one file under two aliases.
                identities = {(t["scope"]["account"], t["scope"]["collection"], t["item"])
                              for t in targets}
                if len(identities) != len(targets):
                    alert_dialog(_("The selection includes the same OneDrive file more than once. Select it only once. Nothing was deleted.")).show(dialog_parent())
                    return
                # The menu may outlive the status cache. Check the original
                # mount once more without blocking the Files main thread.
                def refreshed(status):
                    if (not current_selection(status, label, mount, located, require_writer=True)
                            or not self._mounts.still_selected(label, mount, located, require_writer=True)):
                        refuse()
                    elif not role_expiry_valid(earliest_expiry):
                        expired()
                    else:
                        self._confirm_destroy(label, located, targets, mount, earliest_expiry)

                request_async("status", None, refreshed)
                return

            inquiry = access_inquiry(label, located[index][2], mount)

            def checked(reply):
                if not isinstance(reply, dict) or reply.get("inquiry") != inquiry:
                    refuse()
                    return
                if (verified_for_confirmation(reply)
                        and reply["target"]["path"] == located[index][2]
                        and reply["target"]["scope"]["account"] == mount.account):
                    if targets and targets[0]["engine_instance"] != reply["engine_instance"]:
                        alert_dialog(_("OneDrive connection restarted. Select the files again. Nothing was deleted.")).show(dialog_parent())
                        return
                    # Keep the earliest deadline local, separate from the
                    # checked identities sent to the service after confirmation.
                    expiry = reply.get("direct_role_expires_ms")
                    if expiry is None or (earliest_expiry is not None and earliest_expiry < expiry):
                        expiry = earliest_expiry
                    self._check_next_file(label, located, mount, index + 1, targets + (reply["target"],), expiry)
                elif isinstance(reply, dict) and not role_expiry_valid(reply.get("direct_role_expires_ms")):
                    expired()
                else:
                    refuse(reply)

            request_async("item-access", inquiry, checked)

        def _delete_next_checked(self, label, located, targets, mount, index, earliest_expiry=None):
            if index == len(targets):
                return
            # Files already removed by this batch can legitimately be gone.
            pending = located[index:]
            if not self._mounts.still_selected(label, mount, pending, require_writer=True):
                alert_dialog(_("Permanent deletion stopped. Check which files remain.")).show(dialog_parent())
                return
            target = targets[index]

            def done(reply):
                located[index][0].invalidate_extension_info()
                rows = reply.get("deletions") if isinstance(reply, dict) else None
                if (isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict)
                        and not reply.get("refusal") and not rows[0].get("refusal")
                        and rows[0].get("path") == target["path"] and rows[0].get("removed") is True):
                    self._delete_next_checked(label, located, targets, mount, index + 1, earliest_expiry)
                else:
                    alert_dialog(
                        _("Permanent deletion stopped. Check which files remain.")
                    ).show(dialog_parent())

            # The dialog or previous deletion may outlive the cached status.
            def refreshed(status):
                if (not current_selection(status, label, mount, pending, require_writer=True)
                        or not self._mounts.still_selected(label, mount, pending, require_writer=True)):
                    alert_dialog(_("Permanent deletion stopped. Check which files remain.")).show(dialog_parent())
                    return
                if not role_expiry_valid(earliest_expiry):
                    message = (_("The OneDrive role check is no longer valid. Select the files again. Nothing was deleted.")
                               if index == 0 else _("Permanent deletion stopped. Check which files remain."))
                    alert_dialog(message).show(dialog_parent())
                    return
                request_async("delete-checked", {"label": label, "target": target, "confirmed": True}, done)

            request_async("status", None, refreshed)

        def _confirm_destroy(self, label, located, targets=None, mount=None, earliest_expiry=None):
            # Use the same mount-relative paths as the checked request.
            # Basenames alone are ambiguous in search results.
            dialog = Gtk.Window(title=_("Delete permanently"), modal=True, transient_for=dialog_parent(),
                                default_width=480, default_height=400)
            dialog.set_destroy_with_parent(True)
            content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
            dialog.set_child(content)
            content.set_margin_top(12)
            content.set_margin_bottom(12)
            content.set_margin_start(16)
            content.set_margin_end(16)
            prompt = Gtk.Label(label=_("Delete the selected files permanently?"), xalign=0)
            prompt.add_css_class("title-3")
            prompt.set_wrap(True)
            content.append(prompt)
            warning = Gtk.Label(label=_("These files will bypass the recycle bin and cannot be recovered."), xalign=0)
            warning.set_wrap(True)
            content.append(warning)
            summary = Gtk.Label(label=_("{} ({} selected)").format(label, len(located)), xalign=0)
            summary.set_wrap(True)
            summary.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
            summary.set_lines(2)
            summary.set_ellipsize(Pango.EllipsizeMode.END)
            content.append(summary)
            display = dialog.get_display()
            if display is not None and not getattr(display, "_cirrove_delete_css", False):
                provider = Gtk.CssProvider()
                provider.load_from_data(
                    b"scrolledwindow.cirrove-delete-scroll {"
                    b"  border: 2px solid transparent;"
                    b"  border-radius: 6px;"
                    b"  padding: 4px;"
                    b"}"
                    b"scrolledwindow.cirrove-delete-scroll.cirrove-focused {"
                    b"  border-color: currentColor;"
                    b"}"
                )
                Gtk.StyleContext.add_provider_for_display(
                    display, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
                )
                display._cirrove_delete_css = True

            scroll = Gtk.ScrolledWindow(vexpand=True)
            scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            scroll.add_css_class("cirrove-delete-scroll")
            rows = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
            attrs = Pango.AttrList()
            attrs.insert(Pango.attr_insert_hyphens_new(False))
            for _file, _label, path, _is_dir in located:
                # Quoting keeps newlines and literal backslashes distinguishable.
                row = Gtk.Label(label=json.dumps(path, ensure_ascii=False), xalign=0)
                row.set_wrap(True)
                row.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
                row.set_attributes(attrs)
                rows.append(row)
            scroll.set_child(rows)

            def sync_scroll_focusable(adj, *_args):
                upper, page = adj.get_upper(), adj.get_page_size()
                if not isinstance(upper, (int, float)) or not isinstance(page, (int, float)):
                    return
                overflows = upper > page + 1.0 and page > 0.0
                if scroll.get_focusable() != overflows:
                    scroll.set_focusable(overflows)

            vadj = scroll.get_vadjustment()
            vadj.connect("changed", sync_scroll_focusable)
            vadj.connect("notify::page-size", sync_scroll_focusable)
            sync_scroll_focusable(vadj)

            def mark_scroll_focus(window, _property):
                if window.get_focus() == scroll:
                    scroll.add_css_class("cirrove-focused")
                else:
                    scroll.remove_css_class("cirrove-focused")

            dialog.connect("notify::focus-widget", mark_scroll_focus)
            content.append(scroll)
            actions = Gtk.Box(spacing=8, halign=Gtk.Align.END)
            cancel = Gtk.Button(label=_("Cancel"))
            delete = Gtk.Button(label=_("Delete permanently"))
            delete.add_css_class("destructive-action")
            # Some high contrast themes draw no focus ring on a destructive
            # button. Reserve the indicator space so Tab never moves a button.
            def mark_focus(window, _property, button, marker):
                marker.set_opacity(1.0 if window.get_focus() == button else 0.0)

            for action in (cancel, delete):
                marker = Gtk.Image.new_from_icon_name("go-next-symbolic")
                marker.set_opacity(0.0)
                dialog.connect("notify::focus-widget", mark_focus, action, marker)
                actions.append(marker)
                actions.append(action)
            content.append(actions)
            dialog.set_default_widget(cancel)
            dialog.set_focus(cancel)

            def cycle_focus(direction):
                sync_scroll_focusable(vadj)
                targets = [scroll, cancel, delete] if scroll.get_focusable() else [cancel, delete]
                cur = dialog.get_focus()
                try:
                    idx = targets.index(cur)
                except ValueError:
                    idx = None
                if direction == Gtk.DirectionType.TAB_BACKWARD:
                    nxt = len(targets) - 1 if idx is None else (idx - 1) % len(targets)
                else:
                    nxt = 0 if idx is None else (idx + 1) % len(targets)
                dialog.set_focus_visible(True)
                targets[nxt].grab_focus()

            def handle_move_focus(window, direction):
                if direction in (Gtk.DirectionType.TAB_FORWARD, Gtk.DirectionType.TAB_BACKWARD):
                    cycle_focus(direction)
                    window.stop_emission_by_name("move-focus")

            dialog.connect("move-focus", handle_move_focus)

            # Do not keep the window alive through its own callbacks.
            def escape(controller, key, _code, state):
                win = controller.get_widget()
                if key == Gdk.KEY_Escape:
                    win.close()
                    return True
                if isinstance(state, int) or hasattr(Gdk, "ModifierType"):
                    mods = Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK
                    if not bool(state & mods):
                        if (
                            not bool(state & Gdk.ModifierType.SHIFT_MASK)
                            and win is not None
                            and win.get_focus() == scroll
                            and scroll.get_focusable()
                        ):
                            lower, upper, page, step_inc, cur = (
                                vadj.get_lower(),
                                vadj.get_upper(),
                                vadj.get_page_size(),
                                vadj.get_step_increment(),
                                vadj.get_value(),
                            )
                            if (
                                all(isinstance(v, (int, float)) for v in (lower, upper, page, cur))
                                and upper > page + 1.0
                                and page > 0.0
                            ):
                                max_val = max(lower, upper - page)
                                base_step = step_inc if isinstance(step_inc, (int, float)) else 0.0
                                step = max(base_step, max(page * 0.2, 24.0))
                                target = None
                                if key in (Gdk.KEY_Down, Gdk.KEY_KP_Down):
                                    target = min(max_val, max(lower, cur + step))
                                elif key in (Gdk.KEY_Up, Gdk.KEY_KP_Up):
                                    target = min(max_val, max(lower, cur - step))
                                elif key in (Gdk.KEY_Home, Gdk.KEY_KP_Home):
                                    target = lower
                                elif key in (Gdk.KEY_End, Gdk.KEY_KP_End):
                                    target = max_val
                                if target is not None:
                                    if abs(target - cur) > 1e-6:
                                        vadj.set_value(target)
                                    return True
                        if key == Gdk.KEY_ISO_Left_Tab or (
                            key in (Gdk.KEY_Tab, Gdk.KEY_KP_Tab)
                            and bool(state & Gdk.ModifierType.SHIFT_MASK)
                        ):
                            cycle_focus(Gtk.DirectionType.TAB_BACKWARD)
                            return True
                        if key in (Gdk.KEY_Tab, Gdk.KEY_KP_Tab):
                            cycle_focus(Gtk.DirectionType.TAB_FORWARD)
                            return True
                return False

            keys = Gtk.EventControllerKey()
            keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
            keys.connect("key-pressed", escape)
            dialog.add_controller(keys)
            cancel.connect("clicked", lambda button: button.get_root().close())

            def confirmed(button):
                window = button.get_root()
                if window is None or not window.get_visible():
                    return
                button.disconnect(handler)
                window.destroy()
                if targets is not None:
                    self._delete_next_checked(label, located, targets, mount, 0, earliest_expiry)
                    return
                body = {
                    "label": label,
                    "paths": [relative for _, _, relative, _ in located],
                    # The person was asked, in the dialogue above. The daemon
                    # cannot see one and refuses without this.
                    "confirmed": True,
                }

                def done(reply):
                    if DEBUG:
                        print(f"cirrove: delete-permanently -> {reply}", file=sys.stderr)
                    for file, _, _, _ in located:
                        file.invalidate_extension_info()

                request_async("delete-permanently", body, done)

            handler = delete.connect("clicked", confirmed)
            dialog.present()
            dialog.set_focus_visible(True)
            cancel.grab_focus()

        def get_background_items(self, *args):
            folder = args[0] if len(args) == 1 else args[1]
            located = self._located([folder])
            items = self._offline_items(located)
            if located and located[0][3]:
                access = access_item(self._mounts, located)
                if access:
                    items.append(access)
            return items

        def _on_activate(self, _menu, label, located, unpin, mount):
            if self._mounts.offline.get(label) != mount:
                return
            for file, _, relative, is_dir in located:
                body = dict(mount, label=label, path=relative, recursive=is_dir)

                def changed(reply, file=file):
                    if DEBUG:
                        print("cirrove: offline action finished", file=sys.stderr)
                    # A fresh badge, whatever the daemon decided.
                    file.invalidate_extension_info()

                request_async("unpin-selected" if unpin else "pin-selected", body, changed)
