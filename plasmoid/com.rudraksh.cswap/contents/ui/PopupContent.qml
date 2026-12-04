import QtQuick
import QtQuick.Layouts
import QtQuick.Window
import "logic.js" as L

// The menu, laid out on docs/ref/target-zoundry-menu.png (logical px measured
// at 2x): a 300 px panel; bold title and grey subtitle 16.5 px in, a 1 px
// separator inset 14 px; one block per account on a 60.5 px pitch; footer
// items on 24 px. Everything is placed in panel coordinates: `panel` sits at
// the window's origin, so the surface's padding (the glass's, or the theme
// frame's) only decides how far the item reaches, not where things land.
Item {
    id: menu

    readonly property real panelW: 300
    // PlasmaWindow (AppletPopup) exposes its padding; elsewhere (desktop,
    // design harness) assume the Zephyr frame's 4 / 8.
    readonly property var win: Window.window
    readonly property bool hasPadding: !!win && win.leftPadding !== undefined
    readonly property real padL: hasPadding ? win.leftPadding : 4
    readonly property real padR: hasPadding ? win.rightPadding : 4
    readonly property real padT: hasPadding ? win.topPadding : 8
    readonly property real padB: hasPadding ? win.bottomPadding : 8

    readonly property var accounts: root.shownAccounts
    readonly property var best: L.bestCandidate(accounts, root.activeAccount)
    readonly property int sessions: {
        let n = 0
        for (const g of root.instances) n += g.sessions
        return n
    }
    // The open account: "" follows the account in use, "-" closes all.
    property string openKey: ""
    readonly property string openEmail: openKey === "" ? (root.activeAccount ? root.activeAccount.email : "") : openKey

    readonly property string subtitle: {
        if (root.errorText !== "") return root.errorText
        if (!root.payload) return "Loading…"
        if (root.fetching) return "Updating…"
        const n = accounts.length
        const age = L.ageText(root.activeAccount, root.now)
        return (n === 1 ? "1 account" : n + " accounts") + (age ? " · " + age : "")
    }

    implicitWidth: panelW - padL - padR
    implicitHeight: body.height - padT - padB
    Layout.preferredWidth: implicitWidth
    Layout.minimumWidth: implicitWidth
    Layout.maximumWidth: implicitWidth
    Layout.preferredHeight: implicitHeight
    Layout.minimumHeight: implicitHeight
    Layout.maximumHeight: implicitHeight

    Connections {
        target: root
        function onPopupShownChanged() {
            if (!root.popupShown) return
            menu.openKey = ""
            amoeba.pulse()
        }
    }

    component Separator: Item {
        width: menu.panelW
        height: 1
        Rectangle {
            x: 14
            width: parent.width - 28
            height: 1
            color: Qt.rgba(1, 1, 1, 0.10)
        }
    }

    Column {
        id: body
        x: -menu.padL
        y: -menu.padT
        width: menu.panelW

        // ---- header: title, subtitle, amoeba (click to refresh) ------------------
        Item {
            width: menu.panelW
            height: 50
            MacLabel {
                x: 16.5
                y: 25 - baselineOffset
                variant: "main"
                text: "Claude"
                font.pixelSize: 13
                __fontWeight: 700
                font.letterSpacing: 0
            }
            MacLabel {
                x: 16.5
                y: 39 - baselineOffset
                width: Math.min(implicitWidth, refreshHit.x - 8 - x)
                variant: "sub"
                text: menu.subtitle
                font.pixelSize: 11
                __fontWeight: 400
                elide: Text.ElideRight
            }
            Rectangle {
                id: refreshHit
                width: 28; height: 28
                radius: 14
                x: 285 - width + 3
                y: 27.5 - height / 2
                color: Qt.rgba(1, 1, 1, refreshMouse.containsMouse ? 0.09 : 0)
                Behavior on color { ColorAnimation { duration: 120 } }
                AnimatedLogo {
                    id: amoeba
                    anchors.centerIn: parent
                    width: 24; height: 24
                    color: "#D97757"
                    breathing: root.fetching
                    spinning: root.busyNumber !== ""
                }
                MouseArea {
                    id: refreshMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: root.refresh(true)
                }
            }
        }
        Separator {}
        Item { width: 1; height: 6 }

        // ---- accounts -----------------------------------------------------------------
        Repeater {
            model: menu.accounts
            AccountBlock {
                required property var modelData
                required property int index
                acct: modelData
                first: index === 0
                open: modelData.email === menu.openEmail
                busy: root.busyNumber === String(modelData.number)
                onToggle: menu.openKey = open ? "-" : modelData.email
                onAct: {
                    if (dead) { root.closePopup(); root.inTerminal("login " + modelData.number) }
                    else root.switchTo(modelData)
                }
            }
        }
        Item {
            visible: menu.accounts.length === 0 && !!root.payload
            width: menu.panelW
            height: 30
            MacLabel {
                x: 16.5
                y: 17 - baselineOffset
                variant: "sub"
                text: "No accounts yet"
                font.pixelSize: 11
                __fontWeight: 400
            }
        }

        // ---- footer -------------------------------------------------------------------------
        Item { width: 1; height: 2 }
        Separator {}
        Item { width: 1; height: 4 }
        MenuRow {
            visible: menu.best !== null
            text: menu.best ? "Switch to " + L.displayName(menu.best.acct, root.accounts) : ""
            detail: menu.best ? Math.round(menu.best.pct) + "% used" : ""
            onClicked: root.switchTo(menu.best.acct)
        }
        MenuRow {
            text: "Add Account…"
            onClicked: { root.closePopup(); root.inTerminal("login") }
        }
        MenuRow {
            text: "Open Dashboard…"
            detail: menu.sessions > 0 ? (menu.sessions === 1 ? "1 session" : menu.sessions + " sessions") : ""
            onClicked: { root.closePopup(); root.inTerminal("tui") }
        }
        MenuRow {
            text: "Settings…"
            onClicked: { root.closePopup(); root.openSettings() }
        }
        Item { width: 1; height: 5.5 }
    }

    // transient notice, over the footer
    Rectangle {
        x: (menu.panelW - width) / 2 - menu.padL
        y: body.height - menu.padT - height - 10
        visible: opacity > 0
        opacity: root.notice !== "" ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 180 } }
        width: Math.min(menu.panelW - 32, noticeLabel.implicitWidth + 24)
        height: 24
        radius: 12
        color: "#3A7BF6"
        MacLabel {
            id: noticeLabel
            anchors.centerIn: parent
            width: Math.min(implicitWidth, menu.panelW - 56)
            variant: "main"
            font.pixelSize: 11
            __fontWeight: 600
            elide: Text.ElideRight
            text: root.notice
        }
    }
}
