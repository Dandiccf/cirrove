import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Services.SystemTray
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

Panel {
  id: root
  moduleName: "io.github.dandiccf.cirrove"
  ipcTarget: "io.github.dandiccf.cirrove"
  manageIpc: false

  // Optional overrides for `omarchy agent look plugin --set ...` visual previews.
  property var previewData: null
  property string previewHealth: ""
  property var previewUpdate: null
  property var previewCompanion: null
  property var companionState: null
  // The look harness sets moduleName at creation, then applies --set overrides.
  readonly property bool previewing: moduleName === "preview" || previewCompanion !== null
    || hasPreviewData || hasPreviewUpdate || previewHealth !== ""
  readonly property var effectiveCompanion: previewCompanion || (previewing
    ? ({ cirroveInstalled: true, desktopInstalled: true }) : (companionState || ({})))
  readonly property bool onboarding: effectiveCompanion.cirroveInstalled === false
  readonly property bool autoSyncFolio: setting("autoSyncFolio", false) === true
  readonly property bool hideDuplicateTray: setting("hideDuplicateTray", false) === true
  readonly property var managers: {
    var c = effectiveCompanion
    var rows = []
    if (onboarding) return rows
    if (c.folioInstalled) {
      var actions = c.folioPluginState === "available" ? ["folio-enable"]
        : c.folioPluginState === "active" ? ["folio-sync", "open", "folio-disable"] : ["open"]
      rows.push({ name: "Folio", status: c.folioPluginState, actions: actions })
    }
    if (c.nautilusInstalled && c.nautilusExtensionActive)
      rows.push({ name: strings.t("panel.files"), status: "active", actions: [] })
    if (c.strataActive) rows.push({ name: "Strata", status: "active", actions: [] })
    if (c.yaziInstalled && (c.yaziPluginState === "active" || c.yaziPluginState === "available"))
      rows.push({ name: "Yazi", status: c.yaziPluginState,
        actions: c.yaziPluginState === "available" ? ["yazi-enable"] : [] })
    if ((sniItem || c.trayAvailable) && (!c.trayHidden || c.trayOwned))
      rows.push({ name: strings.t("panel.tray"), status: "available",
        actions: [c.trayHidden ? "restore-tray" : "hide-tray"] })
    return rows
  }

  function actionLabel(action) {
    var key = { "folio-sync": "sync", "folio-disable": "disable", "open": "open",
                "hide-tray": "hide", "restore-tray": "restore" }[action] || "enable"
    return strings.t("panel." + key)
  }

  property var daemonStatus: Model.parseStatus("")
  property var updateInfo: Model.parseUpdateInfo("")
  property bool statusLoadedOnce: false
  property bool refreshQueued: false
  property bool manualUpdateCheck: false
  property bool legacyUpdateFallback: false
  property string updateCheckFeedback: ""
  property double lastUpdateCheckMs: 0
  property string _stdoutBuffer: ""
  property string _updateStdoutBuffer: ""

  readonly property bool autoCheckUpdates: setting("checkUpdates", true) !== false
  readonly property int updateCheckIntervalMs: Math.max(1, Math.min(24, Number(setting("updateCheckHours", 6)) || 6)) * 3600000

  // Keyboard cursor state matching Omarchy's built-in panels (`omarchy.dropbox`, `omarchy.tailscale`).
  property bool cursorActive: false
  property string focusSection: "header"
  property int headerActionIndex: 0
  property int driveIndex: 0
  property string focusedDriveId: ""

  readonly property Item panelFlick: panel.loadedContent ? panel.loadedContent.panelFlick : null
  readonly property Item driveColumn: panel.loadedContent ? panel.loadedContent.driveColumn : null

  // Omarchy surface tokens:
  // - `bar.foreground` (`Commons.Color.bar.text`) & `bar.fontFamily` when hosted on a bar,
  //   falling back to `Commons.Color.popups.text` & `Style.font.family` off-bar.
  // - `barForeground` (from `Panel`: `bar ? bar.barForeground : ...`) for the bar strip icon
  //   so transparent/glassy bars keep wallpaper contrast and animate in sync with Bar.qml.
  // - `bar.urgent` (`Commons.Color.bar.active`) exclusively for actionable alerts.
  readonly property color foreground: bar ? bar.foreground : Commons.Color.popups.text
  readonly property color urgent: bar ? bar.urgent : Commons.Color.urgent
  readonly property color accent: Commons.Color.accent
  readonly property color dim: Qt.darker(foreground, 1.55)
  readonly property string fontFamily: bar ? bar.fontFamily : Style.font.family

  readonly property var sniItem: {
    if (previewing) return null
    var items = SystemTray.items.values
    for (var i = 0; i < items.length; i++) {
      if (items[i] && items[i].id === "cirrove") return items[i]
    }
    return null
  }
  readonly property string sniTooltipDesc: sniItem ? String(sniItem.tooltipDescription || "") : ""
  readonly property int sniStatusVal: sniItem ? Number(sniItem.status) : -1

  readonly property bool hasPreviewData: previewData !== null && previewData !== undefined && previewData !== ""
  readonly property bool hasPreviewUpdate: previewUpdate !== null && previewUpdate !== undefined && previewUpdate !== ""
  readonly property var effectiveStatus: hasPreviewData ? Model.parseStatus(previewData) : daemonStatus
  readonly property var effectiveUpdate: hasPreviewUpdate ? Model.parseUpdateInfo(previewUpdate) : updateInfo
  readonly property string effectiveHealth: {
    if (onboarding) return "idle"
    if (previewHealth !== "") return previewHealth
    if (effectiveStatus.daemonReachable) return effectiveStatus.health
    if (sniItem) {
      if (sniItem.status === Status.NeedsAttention) return "attention"
      if (sniItem.status === Status.Active) return "ready"
    }
    return "offline"
  }

  readonly property bool stripActive: effectiveHealth === "ready" || effectiveHealth === "working"
  readonly property color stripBaseColor: bar ? barForeground : Commons.Color.bar.text
  readonly property color barIconColor: effectiveHealth === "attention"
    ? urgent
    : (stripActive ? stripBaseColor : Qt.darker(stripBaseColor, 1.55))
  readonly property real barIconOpacity: effectiveHealth === "attention" || stripActive ? 1.0 : 0.6
  readonly property color panelIconColor: effectiveHealth === "attention"
    ? urgent
    : (stripActive ? foreground : dim)
  readonly property real panelIconOpacity: effectiveHealth === "attention" || stripActive ? 1.0 : 0.5

  readonly property bool showUpdateSection: !onboarding && effectiveUpdate.updateAvailable
  readonly property bool showRestartSection: !onboarding && effectiveStatus.restartRequired
  readonly property bool showEmptySection: onboarding || !effectiveStatus.daemonReachable || effectiveStatus.totalCount === 0
  readonly property bool showDrivesSection: !onboarding && effectiveStatus.accounts.length > 0

  readonly property string barTooltip: {
    var text = ""
    if (onboarding) text = strings.t("panel.get")
    else if (effectiveHealth === "offline") text = strings.t("tooltip.offline")
    else if (effectiveHealth === "attention") text = strings.t("tooltip.attention")
    else if (effectiveHealth === "working") text = strings.t("tooltip.working")
    else if (effectiveHealth === "ready") {
      var n = Math.max(1, effectiveStatus.readyCount)
      text = strings.tn("tooltip.ready", n).arg(Commons.I18n.formatNumber(n))
    } else {
      text = strings.t("tooltip.idle")
    }
    if (showUpdateSection) {
      text = text + " · " + strings.t("tooltip.updateAvailable").arg(effectiveUpdate.tag)
    }
    return Model.tooltipSafe(text, 180)
  }

  readonly property string summaryLine: {
    if (onboarding) return strings.t("panel.welcome")
    if (updateCheckFeedback === "checking") return strings.t("panel.checkingUpdates")
    if (updateCheckFeedback === "up_to_date") return strings.t("panel.upToDate")
    if (updateCheckFeedback === "failed") return strings.t("panel.updateCheckFailed")
    if (updateCheckFeedback === "integrationFailed") return strings.t("panel.integrationFailed")
    if (updateCheckFeedback === "folio-enable") return strings.t("panel.reloadFolio")
    if (updateCheckFeedback === "yazi-enable") return strings.t("panel.configureYazi")
    var st = effectiveStatus
    if (!st.daemonReachable) return strings.t("panel.serviceStopped")
    if (st.totalCount === 0) return strings.t("panel.empty")
    if (st.attentionCount > 0) {
      return strings.tn("summary.attention", st.attentionCount)
        .arg(Commons.I18n.formatNumber(st.attentionCount))
    }
    if (st.workingCount > 0) {
      return strings.tn("summary.working", st.workingCount)
        .arg(Commons.I18n.formatNumber(st.workingCount))
    }
    if (st.readyCount === st.totalCount) {
      return strings.tn("summary.allReady", st.readyCount)
        .arg(Commons.I18n.formatNumber(st.readyCount))
    }
    return strings.t("summary.partial")
      .arg(Commons.I18n.formatNumber(st.mountedCount))
      .arg(Commons.I18n.formatNumber(st.totalCount))
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  Commons.Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  QsMenuOpener { id: sniMenu; menu: root.sniItem ? root.sniItem.menu : null }

  component PlainText: Text {
    textFormat: Text.PlainText
    font.family: root.fontFamily
    color: root.foreground
  }

  function availableSections() {
    var list = onboarding ? [] : ["header"]
    if (showUpdateSection) list.push("update")
    if (showRestartSection) list.push("restart")
    if (showEmptySection) list.push("empty")
    if (showDrivesSection) list.push("drives")
    // Key by action, so a shifted row cannot inherit another action’s Enter.
    for (var i = 0; i < managers.length; ++i)
      for (var j = 0; j < managers[i].actions.length; ++j)
        list.push("manager:" + managers[i].actions[j])
    return list
  }

  function driveFocusKey(acct) {
    return acct && acct.id ? String(acct.id) : ""
  }

  function ensureCursor() {
    headerActionIndex = Math.max(0, Math.min(3, headerActionIndex))
    var accounts = effectiveStatus.accounts
    if (focusSection === "drives") {
      driveIndex = focusedDriveId === "" ? -1
        : accounts.findIndex(acct => driveFocusKey(acct) === focusedDriveId)
    } else {
      driveIndex = Math.max(0, Math.min(accounts.length - 1, driveIndex))
    }
    if (driveIndex < 0 || availableSections().indexOf(focusSection) === -1) {
      cursorActive = false
      focusedDriveId = ""
      driveIndex = 0
      focusSection = onboarding ? "empty" : "header"
      headerActionIndex = 0
    }
  }

  function moveCursor(dx, dy) {
    cursorActive = true
    ensureCursor()
    if (dx !== 0 && focusSection === "header") {
      headerActionIndex = Math.max(0, Math.min(3, headerActionIndex + (dx > 0 ? 1 : -1)))
      return
    }
    if (dy === 0) return
    var sections = availableSections()
    var pos = sections.indexOf(focusSection)
    if (pos === -1) pos = 0
    if (focusSection === "drives") {
      var nextDrive = driveIndex + (dy > 0 ? 1 : -1)
      if (nextDrive >= 0 && nextDrive < effectiveStatus.accounts.length) {
        setDriveCursor(nextDrive)
        return
      }
    }
    var nextPos = Math.max(0, Math.min(sections.length - 1, pos + (dy > 0 ? 1 : -1)))
    if (nextPos !== pos) {
      if (sections[nextPos] === "drives") {
        setDriveCursor(dy > 0 ? 0 : effectiveStatus.accounts.length - 1)
      } else {
        focusSection = sections[nextPos]
        scrollCursorIntoView()
      }
    }
  }

  function setHeaderCursor(idx) {
    cursorActive = true
    focusSection = "header"
    headerActionIndex = Math.max(0, Math.min(3, idx))
    if (panelFlick) panelFlick.contentY = 0
  }

  function setSectionCursor(sectionName) {
    cursorActive = true
    focusSection = sectionName
  }

  function setDriveCursor(idx) {
    cursorActive = true
    focusSection = "drives"
    driveIndex = idx
    focusedDriveId = driveFocusKey(effectiveStatus.accounts[idx])
    scrollCursorIntoView()
  }

  function selectedDrive() {
    var list = effectiveStatus.accounts
    if (!list || list.length === 0) return null
    return list[Math.max(0, Math.min(list.length - 1, driveIndex))]
  }

  function activateDrive(acct) {
    if (!acct) return
    if (acct.health === "attention") {
      launchDesktop()
    } else if (acct.mounted && acct.mountPath !== "") {
      openDriveFolder(acct.mountPath)
    } else if (!acct.recoveryOnly) {
      toggleDriveMount(acct)
    } else {
      launchDesktop()
    }
  }

  function activateCursor() {
    ensureCursor()
    if (!cursorActive) return
    if (focusSection === "header") {
      if (headerActionIndex === 1) requestUpdateCheck(true)
      else if (headerActionIndex === 2) refresh()
      else launchDesktop()
    } else if (focusSection === "update") {
      activateUpdate()
    } else if (focusSection === "restart" || focusSection === "empty") {
      launchDesktop()
    } else if (focusSection.startsWith("manager:")) {
      activateManager(focusSection.slice(8))
    } else if (focusSection === "drives") {
      activateDrive(selectedDrive())
    }
  }

  function scrollItemIntoView(item) {
    if (!panelFlick || !item) return
    Qt.callLater(function() {
      if (!item || !panelFlick) return
      var margin = Style.space(6)
      var point = item.mapToItem(panelFlick.contentItem, 0, 0)
      var top = point.y
      var bottom = top + item.height
      var viewTop = panelFlick.contentY
      var viewBottom = viewTop + panelFlick.height
      var maxY = Math.max(0, panelFlick.contentHeight - panelFlick.height)
      if (top < viewTop + margin) panelFlick.contentY = Math.max(0, top - margin)
      else if (bottom > viewBottom - margin) panelFlick.contentY = Math.min(maxY, bottom + margin - panelFlick.height)
    })
  }

  function scrollCursorIntoView() {
    if (focusSection === "header" && panelFlick) {
      panelFlick.contentY = 0
    } else if (focusSection === "drives" && driveColumn && driveIndex >= 0 && driveIndex < driveColumn.children.length) {
      scrollItemIntoView(driveColumn.children[driveIndex])
    } else if (panel.loadedContent) {
      var content = panel.loadedContent
      if (focusSection === "update") scrollItemIntoView(content.updateCard)
      else if (focusSection === "restart") scrollItemIntoView(content.restartCard)
      // Onboarding and the empty state share one card.
      else if (focusSection === "empty") scrollItemIntoView(content.emptyCard)
      else if (focusSection.startsWith("manager:")) {
        var index = managers.findIndex(row => row.actions.indexOf(focusSection.slice(8)) !== -1)
        if (index >= 0) scrollItemIntoView(content.managerRows.itemAt(index))
      }
    }
  }

  function runCompanion(action) {
    if (previewing || companionProcess.running || !bar) return
    var path = decodeURIComponent(String(Qt.resolvedUrl("companion.py")).replace(/^file:\/\//, ""))
    var argv = ["python3", path, action]
    if (action === "probe") {
      if (autoSyncFolio) argv.push("--auto-folio")
      if (hideDuplicateTray) argv.push("--hide-tray")
    }
    if ((action === "folio-disable" && autoSyncFolio) || (action === "restore-tray" && hideDuplicateTray))
      argv.push("--stop-auto")
    companionProcess.command = argv
    companionProcess.running = true
  }

  function refresh() {
    runCompanion("probe")
    requestStatus()
  }

  function activateManager(action) {
    if (previewing || !action) return
    if (action === "open") {
      close()
      Quickshell.execDetached(["folio"])
    } else runCompanion(action === "folio-sync" ? "folio-enable" : action)
  }

  function requestStatus() {
    if (previewing || !companionState || onboarding) return
    if (statusProcess.running) {
      refreshQueued = true
      return
    }
    refreshQueued = false
    _stdoutBuffer = ""
    statusProcess.command = ["cirrove", "status"]
    statusProcess.running = true
  }

  function requestUpdateCheck(manual) {
    if (previewing || !companionState || onboarding || updateCheckProcess.running) return
    manualUpdateCheck = manual === true
    legacyUpdateFallback = false
    if (manualUpdateCheck) {
      updateCheckFeedback = "checking"
      updateFeedbackTimer.stop()
    }
    _updateStdoutBuffer = ""
    updateCheckProcess.command = ["cirrove", "update", "--check-json"]
    updateCheckProcess.running = true
  }

  function maybeAutoCheckUpdates() {
    if (!autoCheckUpdates || hasPreviewUpdate || updateCheckProcess.running) return
    if (lastUpdateCheckMs > 0) {
      var elapsed = Date.now() - lastUpdateCheckMs
      if (elapsed >= 0 && elapsed < updateCheckIntervalMs) return
    }
    requestUpdateCheck(false)
  }

  function clearUpdateState() {
    updateInfo = Model.parseUpdateInfo("")
    updateCheckFeedback = ""
    lastUpdateCheckMs = Date.now()
  }

  function openReleasePage() {
    if (previewing) return
    var url = String(effectiveUpdate.releaseUrl || "")
    var tag = String(effectiveUpdate.tag || "")
    if (!Model.isStrictReleaseTag(tag) || url !== "https://github.com/Dandiccf/cirrove/releases/tag/" + tag) return
    close()
    Quickshell.execDetached(["xdg-open", url])
  }

  function launchPackageUpdate() {
    if (previewing) return
    var tag = String(effectiveUpdate.tag || "")
    if (!Model.isStrictReleaseTag(tag)) return
    if (!effectiveUpdate.canInstall) {
      openReleasePage()
      return
    }
    close()
    if (effectiveUpdate.supportsNoClosePrompt === false) {
      Quickshell.execDetached([
        "xdg-terminal-exec",
        "--app-id=org.omarchy.terminal",
        "--title=Cirrove",
        "-e",
        "/usr/bin/cirrove",
        "update",
        "--tag",
        tag
      ])
    } else {
      Quickshell.execDetached([
        "omarchy-launch-floating-terminal-with-presentation",
        "/usr/bin/cirrove",
        "update",
        "--tag",
        tag,
        "--no-close-prompt"
      ])
    }
  }

  function activateUpdate() {
    if (!showUpdateSection) return
    launchPackageUpdate()
  }

  function launchDesktop() {
    if (previewing) return
    close()
    if (onboarding || effectiveCompanion.desktopInstalled === false)
      Quickshell.execDetached(["xdg-open", "https://cirrove.org/#install"])
    else Quickshell.execDetached(["cirrove-desktop"])
  }

  function openDriveFolder(mountPath) {
    var clean = String(mountPath || "")
    if (previewing || clean.indexOf("/") !== 0) return
    close()
    Quickshell.execDetached(["xdg-open", clean])
  }

  function toggleDriveMount(account) {
    if (previewing || !account || !account.label || controlProcess.running) return
    var verb = account.enabled ? "disable" : "enable"
    controlProcess.command = ["cirrove", verb, "--", String(account.label)]
    controlProcess.running = true
  }

  function stateLabel(acct) {
    if (!acct) return ""
    if (acct.driveState === "sign_in_required") return strings.t("state.signIn")
    if (!acct.enabled || !acct.mounted) return strings.t("state.unmounted")
    if (acct.driveState === "linked_updates_unavailable") return strings.t("state.linkedWarning")
    if (acct.driveState === "updating_or_offline" || acct.driveState === "starting") return strings.t("state.updating")
    if (acct.health === "attention") return strings.t("state.attention")
    if (acct.health === "working") return strings.t("state.syncing")
    return strings.t("state.ready")
  }

  function stateDotColor(acct) {
    if (!acct) return dim
    if (acct.health === "attention") return urgent
    if (acct.health === "working") return accent
    if (acct.health === "ready") return foreground
    return dim
  }

  function issueSummary(acct) {
    if (!acct) return ""
    var parts = []
    if (acct.failedUploads > 0) {
      parts.push(strings.tn("drive.failedUploads", acct.failedUploads)
        .arg(Commons.I18n.formatNumber(acct.failedUploads)))
    }
    if (acct.stuckChanges > 0) {
      parts.push(strings.tn("drive.stuckChanges", acct.stuckChanges)
        .arg(Commons.I18n.formatNumber(acct.stuckChanges)))
    }
    var active = acct.pendingChanges + acct.unconfirmedChanges + acct.activeJobs
    if (active > 0) {
      parts.push(strings.tn("drive.pendingTransfers", active)
        .arg(Commons.I18n.formatNumber(active)))
    }
    return parts.join(" · ")
  }

  function accountMenuEntry(label) {
    if (!label) return null
    var map = Model.extractRecentMap(sniMenu.children.values)
    return map[label] || null
  }

  function findRecentSubmenu(children) {
    var list = children ? children : []
    for (var i = 0; i < Math.min(list.length || 0, 16); i++) {
      var entry = list[i]
      if (entry && !entry.isSeparator && entry.hasChildren) return entry
    }
    return null
  }

  function recentItemsFrom(children) {
    var list = children ? children : []
    var out = []
    for (var i = 0; i < list.length && out.length < 4; i++) {
      var entry = list[i]
      if (!entry || entry.isSeparator) continue
      var line = Model.clampText(entry.text || "", 180)
      if (line) out.push(line)
    }
    return out
  }

  Component.onCompleted: {
    Qt.callLater(function() { root.runCompanion("probe") })
    if (autoCheckUpdates && !previewing) startupUpdateDelay.restart()
  }
  // Exercise the lazy panel delegates too when rendering a fixture off the bar.
  onPreviewCompanionChanged: if (previewCompanion) Qt.callLater(function() { panel.ensureContent() })
  onAutoSyncFolioChanged: Qt.callLater(function() { root.runCompanion("probe") })
  onHideDuplicateTrayChanged: if (companionState) {
    runCompanion(hideDuplicateTray ? "probe" : "restore-tray")
  }
  onSniItemChanged: requestStatus()
  onSniTooltipDescChanged: requestStatus()
  onSniStatusValChanged: requestStatus()
  onEffectiveStatusChanged: {
    ensureCursor()
    // Resolve the row after the Repeater has replaced the old delegates.
    if (cursorActive && focusSection === "drives") Qt.callLater(function() {
      if (!cursorActive || focusSection !== "drives" || !driveColumn) return
      driveColumn.forceLayout()
      scrollCursorIntoView()
    })
  }
  onManagersChanged: ensureCursor()
  onOnboardingChanged: ensureCursor()
  onShowUpdateSectionChanged: ensureCursor()
  onShowRestartSectionChanged: ensureCursor()
  onShowEmptySectionChanged: ensureCursor()
  onShowDrivesSectionChanged: ensureCursor()

  onOpenedChanged: if (opened) {
    cursorActive = false
    if (panelFlick) panelFlick.contentY = 0
    refresh()
    maybeAutoCheckUpdates()
    Qt.callLater(function() { if (panel.loadedContent) panel.loadedContent.forceActiveFocus() })
  }

  Connections {
    target: sniMenu.children
    function onValuesChanged() { root.requestStatus() }
  }

  // Runs only while the panel is open AND a transfer/index job is actively moving;
  // an idle widget keeps zero rapid timers running.
  Timer {
    id: activeTransferTimer
    interval: 2500
    repeat: true
    running: root.opened && !root.previewing && root.effectiveHealth === "working"
    onTriggered: root.requestStatus()
  }

  Timer {
    id: startupUpdateDelay
    interval: 3500
    repeat: false
    onTriggered: root.maybeAutoCheckUpdates()
  }

  Timer {
    id: periodicUpdateTimer
    interval: root.updateCheckIntervalMs
    repeat: true
    running: root.autoCheckUpdates && !root.previewing
    onTriggered: root.maybeAutoCheckUpdates()
  }

  Timer {
    id: updateFeedbackTimer
    interval: 4000
    repeat: false
    onTriggered: root.updateCheckFeedback = ""
  }

  Timer {
    id: postActionSettle
    interval: 600
    repeat: false
    onTriggered: root.requestStatus()
  }

  Process {
    id: companionProcess
    stdout: StdioCollector { id: companionOut; waitForEnd: true }
    onExited: function(exitCode) {
      var raw = companionOut.text
      if (root.previewing || !raw || raw.length >= 16384) return
      try {
        var result = JSON.parse(raw)
        if (typeof result.cirroveInstalled !== "boolean") return
        var first = !root.companionState || root.onboarding
        root.companionState = result
        if (first && result.cirroveInstalled) root.requestStatus()
        if (result.failed || companionProcess.command[2] !== "probe") {
          root.updateCheckFeedback = result.failed ? "integrationFailed" : companionProcess.command[2]
          updateFeedbackTimer.restart()
        }
      } catch (e) { return }
    }
  }

  Process {
    id: statusProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: statusOut
      waitForEnd: true
      onStreamFinished: root._stdoutBuffer = text
    }
    onExited: function(exitCode) {
      var raw = String(statusOut.text || root._stdoutBuffer || "")
      root.statusLoadedOnce = true
      if (exitCode === 0) root.daemonStatus = Model.parseStatus(raw)
      else root.daemonStatus = Model.parseStatus("")
      if (root.refreshQueued) root.requestStatus()
    }
  }

  Process {
    id: controlProcess
    running: false
    command: []
    onExited: function() {
      root.requestStatus()
      postActionSettle.restart()
    }
  }

  Process {
    id: updateCheckProcess
    running: false
    command: []
    stdout: StdioCollector {
      id: updateOut
      waitForEnd: true
      onStreamFinished: root._updateStdoutBuffer = text
    }
    onExited: function(exitCode) {
      var raw = String(updateOut.text || root._updateStdoutBuffer || "")
      if (exitCode === 2 && !root.legacyUpdateFallback) {
        root.legacyUpdateFallback = true
        root._updateStdoutBuffer = ""
        updateCheckProcess.command = ["cirrove", "update"]
        updateCheckProcess.running = true
        return
      }
      var wasManual = root.manualUpdateCheck
      root.manualUpdateCheck = false
      root.legacyUpdateFallback = false
      if (exitCode === 0) {
        var parsed = Model.parseUpdateInfo(raw)
        if (parsed.ok) {
          root.updateInfo = parsed
          root.lastUpdateCheckMs = Date.now()
          if (wasManual) {
            root.updateCheckFeedback = parsed.updateAvailable ? "" : "up_to_date"
            if (!parsed.updateAvailable) updateFeedbackTimer.restart()
          } else {
            root.updateCheckFeedback = ""
          }
          return
        }
      }
      if (wasManual) {
        root.updateCheckFeedback = "failed"
        updateFeedbackTimer.restart()
      }
    }
  }

  ShellIpc {
    target: root.ipcTarget
    function open(): void { root.open() }
    function close(): void { root.close() }
    function show(): void { root.open() }
    function hide(): void { root.close() }
    function toggle(): void { root.toggle() }
    function refresh(): string { root.refresh(); return "ok" }
    function checkUpdates(): string { root.requestUpdateCheck(true); return "ok" }
    function clearUpdate(): string { root.clearUpdateState(); return "ok" }
    function probe(): string {
      return JSON.stringify({
        running: root.effectiveStatus.daemonReachable,
        sniPresent: !!root.sniItem,
        open: root.opened,
        health: root.effectiveHealth,
        accounts: root.effectiveStatus.totalCount,
        mounted: root.effectiveStatus.mountedCount,
        updateAvailable: root.effectiveUpdate.updateAvailable,
        updateTag: root.effectiveUpdate.tag,
        indicatorColor: root.barIconColor.toString()
      })
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    tooltipText: root.barTooltip
    iconComponent: Component {
      Item {
        CirroveIcon {
          id: stripIcon
          x: (parent.width - width) / 2
          y: (parent.height - height) / 2
          iconSize: button.iconSize
          color: root.barIconColor
          opacity: root.barIconOpacity
        }

        Rectangle {
          width: Math.max(6, Math.round(button.iconSize * 0.34))
          height: width
          radius: width / 2
          x: stripIcon.x + stripIcon.width - width * 0.72
          y: stripIcon.y - height * 0.18
          color: root.accent
          border.width: 1.5
          border.color: Commons.Color.background
          opacity: root.showUpdateSection ? 1.0 : 0.0
          scale: root.showUpdateSection ? 1.0 : 0.95
          Behavior on opacity {
            NumberAnimation { duration: Style.duration(180); easing.type: Easing.OutCubic }
          }
          Behavior on scale {
            NumberAnimation { duration: Style.duration(180); easing.type: Easing.Bezier; easing.bezierCurve: Style.easeOut }
          }
        }
      }
    }
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.RightButton) root.refresh()
      else if (mouseButton === Qt.MiddleButton) root.launchDesktop()
      else root.toggle()
    }
  }

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened && root.bar !== null
    focusTarget: panel.loadedContent
    contentWidth: panel.fittedContentWidth(Style.space(420))
    contentHeight: panel.fittedContentHeight(panel.loadedContentHeight, Style.space(560))

    content: PanelKeyCatcher {
      id: keyCatcher
      property alias panelFlick: panelFlick
      property alias driveColumn: driveColumn
      property alias managerRows: managerRows
      property alias updateCard: updateCard
      property alias restartCard: restartCard
      property alias emptyCard: emptyCard
      implicitHeight: column.implicitHeight
      anchors.fill: parent
      onMoveRequested: function(dx, dy) {
        if (!root.cursorActive) {
          root.cursorActive = true
          root.ensureCursor()
          root.scrollCursorIntoView()
          return
        }
        root.moveCursor(dx, dy)
      }
      onActivateRequested: if (root.cursorActive) root.activateCursor()
      onCloseRequested: root.close()
      onTabRequested: function(direction) { root.switchPanel(direction) }
      onTextKey: function(t) {
        if (t === "r" || t === "R") root.refresh()
        else if (t === "u" || t === "U") {
          if (root.showUpdateSection) root.activateUpdate()
          else root.requestUpdateCheck(true)
        } else if (t === "o" || t === "O") root.launchDesktop()
        else if (t === "f" || t === "F") {
          var selected = root.selectedDrive()
          if (selected && selected.mounted && selected.mountPath !== "") {
            root.openDriveFolder(selected.mountPath)
          }
        } else if (t === "m" || t === "M") {
          var target = root.selectedDrive()
          if (target && !target.recoveryOnly) root.toggleDriveMount(target)
        }
      }

      Flickable {
        id: panelFlick
        anchors.fill: parent
        contentWidth: width
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height
        ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

        Column {
          id: column
          width: panelFlick.width
          spacing: Style.space(12)

          Item {
            id: header
            width: parent.width
            implicitHeight: hero.implicitHeight
            readonly property bool checkUpdatesHasCursor: root.cursorActive
              && root.focusSection === "header"
              && root.headerActionIndex === 1
            readonly property bool refreshHasCursor: root.cursorActive
              && root.focusSection === "header"
              && root.headerActionIndex === 2
            readonly property bool settingsHasCursor: root.cursorActive
              && root.focusSection === "header"
              && root.headerActionIndex === 3
            readonly property bool checkUpdatesBusy: updateCheckProcess.running
            readonly property bool refreshBusy: statusProcess.running
            readonly property string checkUpdatesTip: Model.tooltipSafe(strings.t("panel.checkUpdates"), 80)
            readonly property string refreshTip: Model.tooltipSafe(strings.t("panel.refresh"), 80)
            readonly property string settingsTip: Model.tooltipSafe(strings.t("panel.settings"), 80)
            readonly property string versionLabel: Model.clampText(root.effectiveStatus.version, 32)
            readonly property bool hasUpdate: root.showUpdateSection
            function focusHeader(idx) { root.setHeaderCursor(idx) }
            function triggerCheckUpdates() { root.requestUpdateCheck(true) }
            function triggerRefresh() { root.refresh() }
            function triggerSettings() { root.launchDesktop() }

            PanelHero {
              id: hero
              width: parent.width
              title: "Cirrove"
              detail: Model.tooltipSafe(header.versionLabel, 14)
              meta: Model.tooltipSafe(root.summaryLine, 160)
              foreground: root.foreground
              fontFamily: root.fontFamily
              iconOpacity: root.panelIconOpacity
              iconComponent: Component {
                CirroveIcon {
                  iconSize: Style.font.display
                  color: root.panelIconColor
                }
              }
              trailingControl: Component {
                Row {
                  spacing: Style.spacing.xs

                  visible: !root.onboarding
                  PanelActionButton {
                    anchors.verticalCenter: parent.verticalCenter
                    iconText: "󰐕"
                    bordered: true
                    foreground: hero.foreground
                    fontFamily: hero.fontFamily
                    hasCursor: root.cursorActive && root.focusSection === "header" && root.headerActionIndex === 0
                    tooltipText: Model.tooltipSafe(strings.t("panel.connectDrive"), 80)
                    onHovered: function(on) { if (on) header.focusHeader(0) }
                    onClicked: root.launchDesktop()
                  }

                  PanelActionButton {
                    id: checkBtn
                    anchors.verticalCenter: parent.verticalCenter
                    iconText: "󰚰"
                    bordered: true
                    foreground: header.hasUpdate ? root.accent : hero.foreground
                    fontFamily: hero.fontFamily
                    enabled: !header.checkUpdatesBusy
                    hasCursor: header.checkUpdatesHasCursor
                    tooltipText: header.checkUpdatesTip
                    onHovered: function(on) { if (on) header.focusHeader(1) }
                    onClicked: header.triggerCheckUpdates()
                  }

                  PanelActionButton {
                    anchors.verticalCenter: parent.verticalCenter
                    iconText: "󰑐"
                    bordered: true
                    foreground: hero.foreground
                    fontFamily: hero.fontFamily
                    enabled: !header.refreshBusy
                    hasCursor: header.refreshHasCursor
                    tooltipText: header.refreshTip
                    onHovered: function(on) { if (on) header.focusHeader(2) }
                    onClicked: header.triggerRefresh()
                  }

                  PanelActionButton {
                    anchors.verticalCenter: parent.verticalCenter
                    iconText: "󰒓"
                    bordered: true
                    foreground: hero.foreground
                    fontFamily: hero.fontFamily
                    hasCursor: header.settingsHasCursor
                    tooltipText: header.settingsTip
                    onHovered: function(on) { if (on) header.focusHeader(3) }
                    onClicked: header.triggerSettings()
                  }
                }
              }
            }
          }

          // Available GitHub release announcement and one-click floating terminal installer.
          CursorSurface {
            id: updateCard
            visible: root.showUpdateSection
            width: parent.width
            bordered: true
            hasCursor: root.cursorActive && root.focusSection === "update"
            foreground: root.accent
            implicitHeight: updateRow.implicitHeight + Style.spacing.rowPaddingX

            MouseArea {
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onEntered: root.setSectionCursor("update")
              onClicked: root.activateUpdate()
            }

            RowLayout {
              id: updateRow
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.leftMargin: Style.space(10)
              anchors.rightMargin: Style.space(10)
              spacing: Style.space(8)

              ColumnLayout {
                Layout.fillWidth: true
                spacing: Style.space(2)

                PlainText {
                  Layout.fillWidth: true
                  text: strings.t("panel.updateTitle").arg(root.effectiveUpdate.tag)
                  color: root.foreground
                  font.pixelSize: Style.font.bodySmall
                  font.bold: true
                  wrapMode: Text.WordWrap
                }

                PlainText {
                  Layout.fillWidth: true
                  text: strings.t(
                    root.effectiveUpdate.canInstall
                      ? "panel.updateInstallHint"
                      : "panel.updateReleaseHint"
                  )
                  color: root.dim
                  font.pixelSize: Style.font.caption
                  wrapMode: Text.WordWrap
                }
              }

              PanelActionButton {
                visible: root.effectiveUpdate.canInstall
                iconText: "󰏌"
                bordered: true
                foreground: root.foreground
                fontFamily: root.fontFamily
                tooltipText: Model.tooltipSafe(strings.t("panel.openRelease"), 80)
                onClicked: root.openReleasePage()
              }

              Button {
                text: Model.tooltipSafe(
                  strings.t(
                    root.effectiveUpdate.canInstall
                      ? "panel.installUpdate"
                      : "panel.openRelease"
                  ),
                  60
                )
                bordered: true
                foreground: root.accent
                fontFamily: root.fontFamily
                fontSize: Style.font.bodySmall
                onClicked: root.activateUpdate()
              }
            }
          }

          // Package-update restart banner when a newer daemon binary is installed.
          CursorSurface {
            id: restartCard
            visible: root.showRestartSection
            width: parent.width
            bordered: true
            hasCursor: root.cursorActive && root.focusSection === "restart"
            foreground: root.urgent
            implicitHeight: restartRow.implicitHeight + Style.spacing.rowPaddingX

            MouseArea {
              anchors.fill: parent
              hoverEnabled: true
              enabled: !controlProcess.running
              cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
              onEntered: root.setSectionCursor("restart")
              onClicked: root.launchDesktop()
            }

            RowLayout {
              id: restartRow
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.leftMargin: Style.space(10)
              anchors.rightMargin: Style.space(10)
              spacing: Style.space(8)

              PlainText {
                Layout.fillWidth: true
                text: strings.t("panel.restartBanner")
                color: root.urgent
                font.pixelSize: Style.font.bodySmall
                wrapMode: Text.WordWrap
              }

              Button {
                text: Model.tooltipSafe(strings.t("panel.settings"), 60)
                bordered: true
                foreground: root.urgent
                fontFamily: root.fontFamily
                fontSize: Style.font.bodySmall
                enabled: !controlProcess.running
                onClicked: root.launchDesktop()
              }
            }
          }

          // Onboarding, stopped service or no connected drives.
          CursorSurface {
            id: emptyCard
            visible: root.showEmptySection
            width: parent.width
            bordered: true
            hasCursor: root.cursorActive && root.focusSection === "empty"
            foreground: root.foreground
            implicitHeight: emptyRow.implicitHeight + Style.spacing.rowPaddingX

            MouseArea {
              anchors.fill: parent
              hoverEnabled: true
              enabled: root.effectiveStatus.daemonReachable || !controlProcess.running
              cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
              onEntered: root.setSectionCursor("empty")
              onClicked: root.launchDesktop()
            }

            RowLayout {
              id: emptyRow
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              anchors.leftMargin: Style.space(10)
              anchors.rightMargin: Style.space(10)
              spacing: Style.space(8)

              PlainText {
                Layout.fillWidth: true
                text: root.onboarding ? strings.t("panel.onboarding") : !root.effectiveStatus.daemonReachable
                  ? strings.t("panel.serviceStopped")
                  : strings.t("panel.empty")
                color: root.dim
                font.pixelSize: Style.font.body
                wrapMode: Text.WordWrap
              }

              Button {
                text: Model.tooltipSafe(
                  strings.t(root.onboarding ? "panel.get"
                    : !root.effectiveStatus.daemonReachable ? "panel.settings" : "panel.connectDrive"),
                  60
                )
                bordered: true
                foreground: root.foreground
                fontFamily: root.fontFamily
                fontSize: Style.font.bodySmall
                enabled: root.effectiveStatus.daemonReachable || !controlProcess.running
                onClicked: root.launchDesktop()
              }
            }
          }

          PanelSeparator {
            visible: root.showDrivesSection
            foreground: root.foreground
          }

          Column {
            visible: root.showDrivesSection
            width: parent.width
            spacing: Style.space(10)

            PanelSectionHeader {
              text: Model.tooltipSafe(strings.t("panel.drivesSection"), 80)
              foreground: root.foreground
              fontFamily: root.fontFamily
            }

            Column {
              id: driveColumn
              width: parent.width
              spacing: Style.space(6)

              Repeater {
                model: root.effectiveStatus.accounts

                DriveRow {
                  required property var modelData
                  required property int index
                  width: driveColumn.width
                  drive: modelData
                  rowIndex: index
                }
              }
            }
          }

          PanelSeparator {
            visible: root.managers.length > 0
            foreground: root.foreground
          }

          Column {
            visible: root.managers.length > 0
            width: parent.width
            spacing: Style.space(4)

            PanelSectionHeader {
              text: Model.tooltipSafe(strings.t("panel.managers"), 80)
              foreground: root.foreground
              fontFamily: root.fontFamily
            }

            Repeater {
              id: managerRows
              model: root.managers
              delegate: RowLayout {
                id: manager
                required property var modelData
                required property int index
                width: parent.width
                spacing: Style.space(8)

                PlainText {
                  Layout.fillWidth: true
                  text: manager.modelData.name
                  font.pixelSize: Style.font.bodySmall
                  elide: Text.ElideRight
                }
                BorderSurface {
                  visible: manager.modelData.status !== "available"
                  implicitWidth: statusLabel.implicitWidth + Style.space(12)
                  implicitHeight: statusLabel.implicitHeight + Style.space(5)
                  radius: height / 2
                  color: "transparent"
                  borderSpec: Border.controlSpec("normal", root.dim, root.accent)
                  PlainText {
                    id: statusLabel
                    anchors.centerIn: parent
                    text: strings.t(manager.modelData.status === "custom" ? "panel.custom"
                      : manager.modelData.status === "packaged" ? "panel.packaged" : "panel.active")
                    color: root.foreground
                    font.pixelSize: Style.font.caption
                  }
                }
                Repeater {
                  model: manager.modelData.actions
                  delegate: Button {
                    required property string modelData
                    enabled: !companionProcess.running
                    text: Model.tooltipSafe(root.actionLabel(modelData), 40)
                    bordered: true
                    hasCursor: root.cursorActive && root.focusSection === "manager:" + modelData
                    onHovered: function(on) { if (on) root.setSectionCursor("manager:" + modelData) }
                    foreground: root.foreground
                    fontFamily: root.fontFamily
                    fontSize: Style.font.bodySmall
                    onClicked: root.activateManager(modelData)
                  }
                }
              }
            }
          }
        }
      }
    }
  }

  component DriveRow: CursorSurface {
    id: driveRow
    property var drive: null
    property int rowIndex: 0

    readonly property bool needsAttention: !!drive && drive.health === "attention"
    readonly property string issues: root.issueSummary(drive)
    readonly property var recentLines: root.opened && drive
      ? root.recentItemsFrom(recentSubOpener.children.values)
      : []

    QsMenuOpener {
      id: accountSubOpener
      menu: root.opened && driveRow.drive ? root.accountMenuEntry(driveRow.drive.label) : null
    }

    QsMenuOpener {
      id: recentSubOpener
      menu: root.opened ? root.findRecentSubmenu(accountSubOpener.children.values) : null
    }

    bordered: true
    hasCursor: root.cursorActive && root.focusSection === "drives" && root.driveIndex === rowIndex
    foreground: needsAttention ? root.urgent : root.foreground
    implicitHeight: cardColumn.implicitHeight + Style.spacing.rowPaddingX

    MouseArea {
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onEntered: root.setDriveCursor(driveRow.rowIndex)
      onClicked: root.activateDrive(driveRow.drive)
    }

    ColumnLayout {
      id: cardColumn
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(4)

      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)

        Rectangle {
          Layout.preferredWidth: Style.space(7)
          Layout.preferredHeight: Style.space(7)
          radius: width / 2
          color: root.stateDotColor(driveRow.drive)
        }

        PlainText {
          Layout.fillWidth: true
          text: driveRow.drive ? driveRow.drive.label : ""
          font.pixelSize: Style.font.body
          font.bold: true
          elide: Text.ElideRight
        }

        PlainText {
          text: driveRow.drive ? driveRow.drive.providerName : ""
          color: root.dim
          font.pixelSize: Style.font.caption
        }

        PanelActionButton {
          visible: !!driveRow.drive && driveRow.drive.mounted && driveRow.drive.mountPath !== ""
          iconText: "󰉋"
          foreground: root.foreground
          fontFamily: root.fontFamily
          tooltipText: Model.tooltipSafe(strings.t("drive.openFolder"), 60)
          onClicked: root.openDriveFolder(driveRow.drive.mountPath)
        }

        PanelActionButton {
          visible: driveRow.needsAttention
          iconText: "󰀦"
          foreground: root.urgent
          hoverColor: root.urgent
          fontFamily: root.fontFamily
          tooltipText: Model.tooltipSafe(strings.t("drive.review"), 60)
          onClicked: root.launchDesktop()
        }

        PanelActionButton {
          visible: !!driveRow.drive && !driveRow.drive.recoveryOnly
          iconText: driveRow.drive && driveRow.drive.enabled ? "󰏤" : "󰐊"
          foreground: root.foreground
          fontFamily: root.fontFamily
          enabled: !controlProcess.running
          tooltipText: Model.tooltipSafe(
            strings.t(driveRow.drive && driveRow.drive.enabled ? "drive.unmount" : "drive.mount"),
            60
          )
          onClicked: root.toggleDriveMount(driveRow.drive)
        }
      }

      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(6)

        PlainText {
          text: root.stateLabel(driveRow.drive)
          color: driveRow.needsAttention ? root.urgent : root.dim
          font.pixelSize: Style.font.caption
          font.bold: driveRow.needsAttention
        }

        PlainText {
          visible: !!driveRow.drive && driveRow.drive.mounted && driveRow.drive.indexedItems > 0
          Layout.fillWidth: true
          text: "· " + strings.tn("drive.items", driveRow.drive ? driveRow.drive.indexedItems : 0)
            .arg(Commons.I18n.formatNumber(driveRow.drive ? driveRow.drive.indexedItems : 0))
          color: root.dim
          font.pixelSize: Style.font.caption
          elide: Text.ElideRight
        }
      }

      PlainText {
        visible: driveRow.issues !== ""
        Layout.fillWidth: true
        text: driveRow.issues
        color: driveRow.drive && (driveRow.drive.failedUploads > 0 || driveRow.drive.stuckChanges > 0 || driveRow.drive.hasSaveRefusal)
          ? root.urgent
          : root.foreground
        font.pixelSize: Style.font.caption
        wrapMode: Text.WordWrap
      }

      ColumnLayout {
        visible: driveRow.recentLines.length > 0
        Layout.fillWidth: true
        spacing: Style.space(2)

        Repeater {
          model: driveRow.recentLines
          delegate: PlainText {
            required property string modelData
            Layout.fillWidth: true
            text: modelData
            color: root.dim
            font.pixelSize: Style.font.caption
            elide: Text.ElideRight
          }
        }
      }
    }
  }
}
