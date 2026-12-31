.pragma library

var MAX_RAW_BYTES = 524288
var MAX_ACCOUNTS = 32
var MAX_RECENT = 6

function clampText(value, maxLen) {
  var limit = typeof maxLen === "number" && maxLen > 0 ? maxLen : 256
  var raw = String(value === undefined || value === null ? "" : value)
  var cleaned = raw.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g, "")
  return cleaned.length > limit ? cleaned.slice(0, limit - 1) + "…" : cleaned
}

// Neutralize HTML/QML RichText angle brackets before handing dynamic text to
// Omarchy-owned components (tooltips, Button labels) whose internal Text format
// the plugin does not own. PlainText elements inside the plugin use clampText.
function tooltipSafe(value, maxLen) {
  return clampText(value, maxLen)
    .replace(/</g, "\u2039")
    .replace(/>/g, "\u203A")
}

function nonNegInt(value) {
  var n = Number(value)
  if (!isFinite(n) || n < 0) return 0
  return Math.floor(n)
}

function providerTitle(providerId) {
  var id = String(providerId || "").toLowerCase()
  if (id === "onedrive" || id === "microsoft") return "OneDrive"
  if (id === "googledrive" || id === "google") return "Google Drive"
  if (id === "icloud") return "iCloud Drive"
  if (id === "dropbox") return "Dropbox"
  if (id === "nextcloud") return "Nextcloud"
  if (id === "ext.cirrove.s3") return "S3 Storage"
  if (id === "ext.cirrove.webdav") return "WebDAV"
  var external = /^ext\.[a-z0-9-]{1,32}\.([a-z0-9-]{1,32})$/.exec(id)
  if (external) {
    var name = external[1].replace(/-+/g, " ").trim()
    return clampText(name.replace(/\b[a-z]/g, function(c) { return c.toUpperCase() }) || "Cloud", 40)
  }
  return tooltipSafe(providerId || "Cloud", 40)
}

function isList(value) {
  return Array.isArray(value) || (!!value && typeof value === "object" && typeof value.length === "number")
}

function classifyAccount(acct) {
  var enabled = acct.enabled !== false
  var mounted = acct.mounted === true
  var st = String(acct.state || "")
  var stuck = nonNegInt(acct.stuck_changes)
  var failed = nonNegInt(acct.failed_uploads)
  // activity.verifying mirrors unconfirmed_changes. Only the pending queues are additional.
  var activity = acct.activity || {}
  var pending = nonNegInt(activity.pending_uploads) + nonNegInt(activity.pending_mutations)
  var unconfirmed = nonNegInt(acct.unconfirmed_changes)
  var refusal = acct.save_refusal !== undefined && acct.save_refusal !== null && String(acct.save_refusal) !== ""
  var jobs = isList(acct.jobs) ? acct.jobs : []
  var activeJobs = 0
  for (var i = 0; i < Math.min(jobs.length, 64); i++) {
    var jst = String(jobs[i] && jobs[i].state || "")
    if (jst === "running" || jst === "stopping") activeJobs += 1
  }

  var health = "idle"
  if (failed > 0 || stuck > 0 || refusal || st === "sign_in_required" || st === "error" || st === "conflict") {
    health = "attention"
  } else if (enabled && (!mounted || st === "updating_or_offline" || st === "starting" || pending > 0 || unconfirmed > 0 || activeJobs > 0)) {
    health = "working"
  } else if (mounted && st === "ready") {
    health = "ready"
  }

  var mountPath = clampText(acct.mount_path || "", 1024)
  if (mountPath.indexOf("/") !== 0) mountPath = ""

  return {
    id: clampText(acct.account_id || acct.label || "", 128),
    label: clampText(acct.label || acct.drive || providerTitle(acct.provider), 120),
    provider: clampText(acct.provider || "", 32).toLowerCase(),
    providerName: providerTitle(acct.provider),
    driveName: clampText(acct.drive || "", 120),
    enabled: enabled,
    mounted: mounted,
    driveState: clampText(st || (mounted ? "ready" : "unmounted"), 48),
    health: health,
    mountPath: mountPath,
    indexedItems: nonNegInt(acct.indexed_items),
    stuckChanges: stuck,
    failedUploads: failed,
    pendingChanges: pending,
    unconfirmedChanges: unconfirmed,
    activeJobs: activeJobs,
    recoveryOnly: acct.recovery_only === true,
    hasSaveRefusal: refusal,
    recent: []
  }
}

function parseStatus(rawInput) {
  var empty = {
    ok: false,
    daemonReachable: false,
    version: "",
    restartRequired: false,
    health: "idle",
    totalCount: 0,
    mountedCount: 0,
    readyCount: 0,
    workingCount: 0,
    attentionCount: 0,
    accounts: []
  }
  var doc = null
  if (rawInput && typeof rawInput === "object") {
    doc = rawInput
  } else {
    var text = String(rawInput || "")
    if (!text || text.length > MAX_RAW_BYTES) return empty
    try {
      doc = JSON.parse(text)
    } catch (e) {
      return empty
    }
  }
  if (!doc || typeof doc !== "object") return empty

  var rawAccounts = isList(doc.accounts) ? doc.accounts : []
  var accounts = []
  var mountedCount = 0
  var readyCount = 0
  var workingCount = 0
  var attentionCount = 0

  for (var i = 0; i < Math.min(rawAccounts.length, MAX_ACCOUNTS); i++) {
    var entry = rawAccounts[i]
    if (!entry || typeof entry !== "object") continue
    var item = classifyAccount(entry)
    if (item.mounted) mountedCount += 1
    if (item.health === "attention") attentionCount += 1
    else if (item.health === "working") workingCount += 1
    else if (item.health === "ready") readyCount += 1
    accounts.push(item)
  }

  var restartRequired = doc.restart_required === true
  var health = "idle"
  if (attentionCount > 0 || restartRequired) health = "attention"
  else if (workingCount > 0) health = "working"
  else if (readyCount > 0) health = "ready"

  return {
    ok: true,
    daemonReachable: true,
    version: clampText(doc.version || "", 48),
    restartRequired: restartRequired,
    health: health,
    totalCount: accounts.length,
    mountedCount: mountedCount,
    readyCount: readyCount,
    workingCount: workingCount,
    attentionCount: attentionCount,
    accounts: accounts
  }
}

// Parse recent activity lines exposed by cirrove-tray's DBusMenu (which already
// enforces the user's hide-recent-activity privacy setting).
function extractRecentMap(menuChildren) {
  var byLabel = {}
  var list = menuChildren ? menuChildren : []
  var count = Math.min(list.length || 0, 64)
  for (var i = 0; i < count; i++) {
    var row = list[i]
    if (!row || row.isSeparator || !row.hasChildren) continue
    var title = clampText(row.text || "", 200)
    var split = title.indexOf(" — ")
    if (split === -1) split = title.indexOf(" · ")
    var label = split > 0 ? title.slice(0, split).trim() : title.trim()
    if (label) byLabel[label] = row
  }
  return byLabel
}

var RELEASE_TAG_PATTERN = /^v[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}$/
var RELEASE_URL_PREFIX = "https://github.com/Dandiccf/cirrove/releases/tag/"
var LEGACY_UP_TO_DATE_PATTERN = /^Cirrove\s+([0-9]+\.[0-9]+\.[0-9]+[^\s]*)\s+is up to date\.\s*$/m
var LEGACY_AVAILABLE_PATTERN = /^Cirrove\s+(v[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4})\s+is available\.\s+See\s+(https:\/\/github\.com\/Dandiccf\/cirrove\/releases\/tag\/v[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4})\s*$/m

function isStrictReleaseTag(tag) {
  var raw = String(tag === undefined || tag === null ? "" : tag)
  return RELEASE_TAG_PATTERN.test(raw)
}

function parseUpdateInfo(rawInput) {
  var empty = {
    ok: false,
    supportsNoClosePrompt: true,
    installedVersion: "",
    canInstall: false,
    updateAvailable: false,
    tag: "",
    version: "",
    releaseUrl: ""
  }
  var doc = null
  if (rawInput && typeof rawInput === "object") {
    doc = rawInput
  } else {
    var text = String(rawInput || "")
    if (!text || text.length > MAX_RAW_BYTES) return empty
    try {
      doc = JSON.parse(text)
    } catch (e) {
      var upMatch = text.match(LEGACY_UP_TO_DATE_PATTERN)
      if (upMatch) {
        return {
          ok: true,
          supportsNoClosePrompt: false,
          installedVersion: clampText(upMatch[1], 48),
          canInstall: true,
          updateAvailable: false,
          tag: "",
          version: "",
          releaseUrl: ""
        }
      }
      var availMatch = text.match(LEGACY_AVAILABLE_PATTERN)
      if (availMatch && isStrictReleaseTag(availMatch[1]) && availMatch[2] === RELEASE_URL_PREFIX + availMatch[1]) {
        return {
          ok: true,
          supportsNoClosePrompt: false,
          installedVersion: "",
          canInstall: true,
          updateAvailable: true,
          tag: availMatch[1],
          version: availMatch[1].slice(1),
          releaseUrl: availMatch[2]
        }
      }
      return empty
    }
  }
  if (!doc || typeof doc !== "object") return empty

  var installed = clampText(doc.installed_version || "", 48)
  var canInstall = doc.can_install === true
  var supportsNoClosePrompt = doc.supports_no_close_prompt !== false
  if (doc.update_available !== true) {
    return {
      ok: true,
      supportsNoClosePrompt: supportsNoClosePrompt,
      installedVersion: installed,
      canInstall: canInstall,
      updateAvailable: false,
      tag: "",
      version: "",
      releaseUrl: ""
    }
  }

  var tag = String(doc.tag || "").trim()
  var url = String(doc.release_url || "").trim()
  if (!isStrictReleaseTag(tag) || url !== RELEASE_URL_PREFIX + tag) {
    return {
      ok: true,
      supportsNoClosePrompt: supportsNoClosePrompt,
      installedVersion: installed,
      canInstall: false,
      updateAvailable: false,
      tag: "",
      version: "",
      releaseUrl: ""
    }
  }

  return {
    ok: true,
    supportsNoClosePrompt: supportsNoClosePrompt,
    installedVersion: installed,
    canInstall: canInstall,
    updateAvailable: true,
    tag: tag,
    version: tag.slice(1),
    releaseUrl: url
  }
}

function parseRecentLines(rawText) {
  var lines = String(rawText || "").split("\n")
  var result = []
  for (var i = 0; i < lines.length && result.length < MAX_RECENT; i++) {
    var trimmed = clampText(lines[i].trim(), 180)
    if (!trimmed || trimmed === "nothing in the journal") continue
    result.push(trimmed)
  }
  return result
}

if (typeof module !== "undefined") {
  module.exports = {
    clampText: clampText,
    tooltipSafe: tooltipSafe,
    providerTitle: providerTitle,
    classifyAccount: classifyAccount,
    parseStatus: parseStatus,
    isStrictReleaseTag: isStrictReleaseTag,
    parseUpdateInfo: parseUpdateInfo,
    extractRecentMap: extractRecentMap,
    parseRecentLines: parseRecentLines
  }
}
