// Offscreen shell for test-omarchy-plugin.py. Use Omarchy's own registry and
// widget settings, with a delayed FileView write after the IPC reply.
import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import "BarModel.js" as BarModel

ShellRoot {
    id: shell
    readonly property string plugin: Quickshell.env("PLUGIN")
    readonly property var defaults: JSON.parse(Quickshell.env("FIXTURE"))
    property var config: defaults
    property var widget: null
    property string loaded: ""
    property bool started: false
    property bool ignoreNextWrite: Quickshell.env("CASE") === "ignored"

    FileView {
        id: file
        path: Quickshell.env("HOME") + "/.config/omarchy/shell.json"
        atomicWrites: true
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: shell.config = text().trim() ? JSON.parse(text()) : shell.defaults
        onLoadFailed: shell.config = shell.defaults
    }
    Timer {
        id: flush
        property string pending
        interval: 125
        onTriggered: file.setText(pending)
    }
    IpcHandler {
        target: "shell"
        function reloadConfig(): void { file.reload() }
        function rescanPlugins(): void { registry.rescan() }
        function reloadPlugins(): void {
            shell.unload()
            registry.rescan()
        }
        function finish(): void { Qt.callLater(Qt.quit) }
        function listPlugins(): string {
            return JSON.stringify([{id: "cirrove.tray", enabled: registry.inBar("cirrove.tray")}])
        }
        function setBarWidget(id: string, key: string, value: string, selector: string): string {
            if (shell.ignoreNextWrite) {
                shell.ignoreNextWrite = false
                console.log("ignored tray write")
                return "ok"
            }
            return registry.setBarWidget(id, key, JSON.parse(value.slice(5)), JSON.parse(selector)) || "ok"
        }
        function setPluginEnabled(id: string, enabled: string): string {
            return registry.setEnabled(id, enabled === "true") ? "ok" : "failed"
        }
        function disableLegacy(): string {
            return registry.setEnabled("cirrove.tray", false) ? "ok" : "failed"
        }
    }
    PluginRegistry {
        id: registry
        shellConfigProvider: () => shell.config
        shellConfigMutator: change => {
            const next = JSON.parse(JSON.stringify(shell.config))
            change(next)
            shell.config = next
            flush.pending = JSON.stringify(next)
            flush.start()
        }
        onScanFinished: {
            shell.syncWidget()
            if (!shell.started && installedPlugins["cirrove.tray"]) {
                shell.started = true
                if (Quickshell.env("MANUAL")) console.log("fixture ready")
                else start.start()
            }
        }
        onLocalPluginChanged: rescanTimer.restart()
    }
    Timer { id: rescanTimer; interval: 150; onTriggered: registry.rescan() }
    FloatingWindow {
        implicitHeight: 65
        implicitWidth: 250
        Item { id: host; anchors.fill: parent }
    }
    QtObject {
        id: bar
        property bool vertical: false
        property int barSize: 32
        property color foreground: "gray"
        property color barForeground: "white"
        property color urgent: "red"
        property string fontFamily: "sans-serif"
        property bool foregroundAnimationEnabled: false
        function hideTooltip(item) {}
        function showTooltip(item, text) {}
    }
    function unload() {
        if (widget) widget.destroy()
        widget = null
        loaded = ""
    }
    onConfigChanged: Qt.callLater(syncWidget)
    function syncWidget() {
        const manifest = registry.installedPlugins[plugin]
        const location = registry.findBarLocation(config, plugin, "")
        const path = manifest && location.found && registry.isEnabled(plugin) ? manifest.entryPoints.barWidget : ""
        if (loaded !== path) unload()
        if (!path) return
        const entry = Util.normalizeLayout(config.bar.layout)[location.section][location.index]
        const settings = BarModel.entrySettings(entry)
        if (!widget) {
            const component = Qt.createComponent(registry.entryPointUrl(manifest, "barWidget"))
            if (component.status !== Component.Ready) {
                console.error(component.errorString())
                Qt.quit()
                return
            }
            widget = component.createObject(host, {settings: settings, bar: bar, height: 32})
            loaded = path
        } else widget.settings = settings
        console.log("loaded", loaded, location.section, location.index, widget.autoCheckUpdates,
                    widget.updateCheckIntervalMs / 3600000)
    }
    // A conflicting widget already runs its own startup check. Count that
    // separately, then observe a full 3500 ms startup interval after rollback.
    Timer {
        id: start
        interval: Quickshell.env("CASE") === "conflict" ? 4200 : 250
        onTriggered: helper.running = true
    }
    Process {
        id: helper
        command: ["sh", "-c", 'echo start >> "$HOME/mock"; exec "$INSTALLER" "$ACTION"']
        stderr: StdioCollector { onStreamFinished: console.log(text.trim()) }
        onExited: function(code) {
            console.log("helper exit", code)
            settle.start()
        }
    }
    Timer {
        id: settle
        interval: 4200
        onTriggered: {
            console.log("final", shell.loaded || "absent")
            Qt.quit()
        }
    }
}
