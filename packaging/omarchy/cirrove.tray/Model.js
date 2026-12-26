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
  return clampText(providerId || "Cloud", 40)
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
  var unconfirmed = nonNegInt(acct.unconfirmed_changes)
  var refusal = acct.save_refusal !== undefined && acct.save_refusal !== null && String(acct.save_refusal) !== ""
  var jobs = isList(acct.jobs) ? acct.jobs : []
  var activeJobs = 0
  for (var i = 0; i < Math.min(jobs.length, 64); i++) {
    var jst = String(jobs[i] && jobs[i].state || "")
    if (jst && jst !== "succeeded") activeJobs += 1
  }

  var health = "idle"
  if (failed > 0 || stuck > 0 || refusal || st === "sign_in_required" || st === "error" || st === "conflict") {
    health = "attention"
  } else if (enabled && (!mounted || st === "updating_or_offline" || st === "starting" || unconfirmed > 0 || activeJobs > 0)) {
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
    extractRecentMap: extractRecentMap,
    parseRecentLines: parseRecentLines
  }
}
