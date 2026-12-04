import QtQuick
import "logic.js" as L

// One account, in panel coordinates (the item spans the panel; `menu` is the
// PopupContent that holds the shared metrics):
//   - a row: initial tile, name, a coral dot when it is the account in use,
//     and the plan on the right (or "Sign in again", "Switching…", "Paused");
//   - one line per limit window, as the macOS Claude menu and `cswap list`
//     show them: grey label left, "67% · resets 4h" right, a bar under them.
// The whole block is one menu item: clicking it switches to the account (or
// signs in again when its login has expired), under the menu's concentric
// squircle highlight.
Item {
    id: block
    property var acct
    property bool busy: false
    signal activated()

    readonly property bool inUse: !!acct.active
    readonly property bool dead: acct.usageStatus === "relogin_required"
    readonly property bool paused: !!acct.disabled
    readonly property bool actionable: (dead || !inUse) && !paused && !busy && root.busyNumber === ""
    readonly property var usage: L.usageOf(acct)
    readonly property bool stale: L.isStale(acct) || dead
    readonly property var windows: L.windowsOf(usage)
    // why there is no reading, when there is none
    readonly property string status: usage || dead ? "" : (L.statusText(acct) || "No reading yet")

    readonly property real rowH: 30
    readonly property real lineH: 29
    readonly property real padB: 9

    width: parent ? parent.width : 320
    height: rowH + Math.max(1, windows.length) * lineH - (windows.length ? 0 : 6) + padB

    SquircleRect {
        x: menu.hlX
        y: menu.vmargin
        width: block.width - 2 * menu.hlX
        height: block.height - 2 * menu.vmargin
        radius: menu.hlRadius
        color: Qt.rgba(1, 1, 1, 0.10)
        opacity: mouse.containsMouse && block.actionable ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 90 } }
    }

    // ---- row ---------------------------------------------------------------------
    AccountTile {
        id: tile
        x: menu.textX
        y: 17 - height / 2
        acct: block.acct
    }
    MacLabel {
        id: name
        x: tile.x + tile.width + 9
        y: 22.3 - baselineOffset
        width: Math.min(implicitWidth, right.x - 26 - x)
        variant: "main"
        text: L.displayName(block.acct, root.accounts)
        font.pointSize: 11
        __fontWeight: 580
        font.letterSpacing: 0
        elide: Text.ElideRight
    }
    Rectangle {
        visible: block.inUse
        width: 7; height: 7
        radius: 3.5
        x: name.x + name.width + 7
        y: 17 - height / 2
        color: "#D97757"
    }
    // right side: plan, or what is going on with the account
    Item {
        id: right
        x: menu.textR - width
        width: busyLabel.visible ? busyLabel.implicitWidth : (relogin.visible ? relogin.implicitWidth : planRow.width)
        height: block.rowH
        MacLabel {
            id: busyLabel
            visible: block.busy || block.paused
            anchors.right: parent.right
            y: 21.8 - baselineOffset
            variant: "sub"
            text: block.busy ? "Switching…" : "Paused"
            font.pointSize: 10
            __fontWeight: 450
        }
        Text {
            id: relogin
            visible: block.dead && !busyLabel.visible
            anchors.right: parent.right
            y: 21.8 - baselineOffset
            text: "Sign in again"
            color: "#FF7B6E"
            opacity: 0.92
            font.family: "Inter Variable"
            font.pointSize: 10
            font.weight: 560
            font.variableAxes: ({ "wght": 560 })
        }
        Row {
            id: planRow
            visible: !busyLabel.visible && !relogin.visible
            anchors.right: parent.right
            spacing: 0
            MacLabel {
                visible: block.stale && text !== ""
                y: 21.8 - baselineOffset
                variant: "sub"
                text: L.ageText(block.acct, root.now).replace(/^updated /, "") + (plan.visible ? "  ·  " : "")
                font.pointSize: 10
                __fontWeight: 450
            }
            Text {
                id: plan
                visible: text !== ""
                y: 21.8 - baselineOffset
                text: block.acct.plan && block.acct.plan.label ? block.acct.plan.label : ""
                color: "#E3B868"
                opacity: 0.9
                font.family: "Inter Variable"
                font.pointSize: 10
                font.weight: 620
                font.variableAxes: ({ "wght": 620 })
            }
        }
    }

    // ---- limit windows --------------------------------------------------------------------
    Repeater {
        model: block.windows
        Item {
            required property var modelData
            required property int index
            y: block.rowH + index * block.lineH
            width: block.width
            height: block.lineH
            MacLabel {
                id: winLabel
                x: name.x
                y: 11 - baselineOffset
                variant: "sub"
                text: modelData.label
                font.pointSize: 10
                __fontWeight: 450
            }
            readonly property var line: L.windowLine(modelData, root.now)
            MacLabel {
                x: menu.textR - implicitWidth
                anchors.baseline: winLabel.baseline
                variant: "sub"
                text: parent.line.text
                font.pointSize: 10
                __fontWeight: 450
            }
            UsageBar {
                x: name.x
                y: 16
                width: menu.textR - x
                implicitHeight: 5
                value: parent.line.pct
                dim: block.stale
            }
        }
    }
    MacLabel {
        visible: block.status !== ""
        x: name.x
        y: block.rowH + 11 - baselineOffset
        width: menu.textR - x
        variant: "sub"
        text: block.status
        font.pointSize: 10
        __fontWeight: 450
        elide: Text.ElideRight
    }

    MouseArea {
        id: mouse
        x: menu.hlX
        width: block.width - 2 * menu.hlX
        height: block.height
        hoverEnabled: true
        cursorShape: block.actionable ? Qt.PointingHandCursor : Qt.ArrowCursor
        onClicked: if (block.actionable) block.activated()
    }
}
