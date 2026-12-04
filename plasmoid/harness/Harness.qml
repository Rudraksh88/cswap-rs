// Design harness: renders the widget's popup over a blurred wallpaper the
// way Plasma's glass dialog does, then saves a PNG and quits.
//   QML_XHR_ALLOW_FILE_READ=1 qml Harness.qml -- --payload=P --wall=W --out=O [--busy=N] [--notice=T] [--light]
//     [--hide=EMAIL,EMAIL] (hidden accounts) [--no-email] [--label=EMAIL=LABEL ...]
//     [--shoot=MS] (when to capture; --notice lands at 1900 ms)
//     [--notice-clear=MS] (clear the notice again) [--fetch-at=MS] (start a refresh)
//     [--no-anim] [--no-accent] [--bar-color=#RRGGBB]
import QtQuick
import QtQuick.Window
import QtQuick.Effects
import "../com.rudraksh.cswap/contents/ui"
import "../com.rudraksh.cswap/contents/ui/logic.js" as L

Window {
    id: win
    width: 440
    height: 900
    visible: true
    color: "black"

    function arg(name, fallback) {
        for (const a of Qt.application.arguments)
            if (a.startsWith("--" + name + "=")) return a.slice(name.length + 3)
        return fallback
    }
    function flag(name) { return Qt.application.arguments.indexOf("--" + name) >= 0 }

    Theme { id: theme; dark: !win.flag("light") }

    Item {
        id: root
        property var payload: null
        readonly property var accounts: payload && payload.accounts ? payload.accounts : []
        readonly property var activeAccount: {
            for (const a of accounts) if (a.active) return a
            return null
        }
        readonly property var instances: payload && payload.runningInstances ? payload.runningInstances : []
        readonly property var hiddenEmails: win.arg("hide", "").split(",").filter(e => e !== "")
        readonly property var shownAccounts: accounts.filter(a => a.active || hiddenEmails.indexOf(a.email) < 0)
        readonly property bool showEmails: !win.flag("no-email")
        readonly property bool animateLogo: !win.flag("no-anim")
        readonly property bool barAccent: !win.flag("no-accent")
        readonly property color barColor: win.arg("bar-color", "#0169da")
        // --label=EMAIL=LABEL (repeatable)
        readonly property var accountLabels: {
            const m = {}
            for (const a of Qt.application.arguments) {
                if (!a.startsWith("--label=")) continue
                const e = a.slice(8), i = e.indexOf("=")
                if (i > 0) m[e.slice(0, i)] = e.slice(i + 1)
            }
            return m
        }
        function labelFor(a) { return a ? (accountLabels[a.email] || L.displayName(a, accounts)) : "" }
        property string errorText: win.arg("error", "")
        property bool fetching: win.flag("fetching")
        property string busyNumber: win.arg("busy", "")
        property string notice: ""
        property double now: Date.now()
        property bool expanded: false
        readonly property bool popupShown: expanded
        property bool onDesktop: false
        function closePopup() {}
        function refresh(f) {}
        function switchTo(a) {}
        function switchBest() {}
        function inTerminal(a) {}
        function openSettings() {}
    }

    Image {
        id: wall
        anchors.fill: parent
        visible: !win.flag("plain")
        source: win.flag("plain") ? "" : "file://" + win.arg("wall", "")
        fillMode: Image.PreserveAspectCrop
        sourceSize.width: 1600
    }

    Item {
        id: dialog
        x: 70; y: 60
        width: full.implicitWidth + 8
        height: full.implicitHeight + 16

        ShaderEffectSource {
            id: behind
            sourceItem: wall
            sourceRect: Qt.rect(dialog.x - 40, dialog.y - 40, dialog.width + 80, dialog.height + 80)
            visible: false
        }
        Item {
            id: blurred
            anchors.fill: parent
            visible: false
            layer.enabled: true
            MultiEffect {
                x: -40; y: -40
                width: dialog.width + 80; height: dialog.height + 80
                source: behind
                blurEnabled: true
                blur: 1.0
                blurMax: 64
                saturation: 0.45
            }
        }
        Rectangle { id: mask; anchors.fill: parent; radius: 18; visible: false; layer.enabled: true }
        MultiEffect {
            visible: !win.flag("plain")
            anchors.fill: parent
            source: blurred
            maskEnabled: true
            maskSource: mask
        }
        Rectangle {
            anchors.fill: parent
            radius: 18
            color: win.flag("plain") ? "#0f0f0f" : (theme.dark ? "#0d0d0d" : "#f4f1ec")
            opacity: win.flag("plain") ? 1 : (theme.dark ? 0.66 : 0.72)
            border.width: 1
            border.color: theme.dark ? Qt.rgba(1, 1, 1, 0.10) : Qt.rgba(0, 0, 0, 0.1)
        }
        PopupContent {
            id: full
            x: 4; y: 8
        }
    }

    Timer {
        id: shoot
        interval: Number(win.arg("shoot", "2600"))
        onTriggered: win.contentItem.grabToImage(r => {
            r.saveToFile(win.arg("out", "/tmp/harness.png"))
            Qt.quit()
        })
    }
    Timer {
        interval: 1900
        running: win.arg("notice", "") !== ""
        onTriggered: root.notice = win.arg("notice", "")
    }
    // --fetch-at=MS: start a refresh then ("· Updating…")
    Timer {
        interval: Number(win.arg("fetch-at", "0"))
        running: interval > 0
        onTriggered: root.fetching = true
    }
    // --notice-clear=MS: clear the notice again (a quick swap and back)
    Timer {
        interval: Number(win.arg("notice-clear", "0"))
        running: interval > 0
        onTriggered: root.notice = ""
    }

    Component.onCompleted: {
        const xhr = new XMLHttpRequest()
        xhr.open("GET", "file://" + arg("payload", ""), false)
        xhr.send()
        root.payload = JSON.parse(xhr.responseText)
        root.expanded = true
        shoot.start()
    }
}
