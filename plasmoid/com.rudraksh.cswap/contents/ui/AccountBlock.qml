import QtQuick
import "logic.js" as L

// One account, in panel coordinates (the item spans the panel; `menu` is the
// PopupContent that holds the shared metrics):
//   - a head: initial tile beside two lines, the name (with a coral dot when
//     it is the account in use) over the email; the plan on the right (or
//     "Sign in again", "Switching…", "Paused");
//   - one line per limit window, as the macOS Claude menu and `cswap list`
//     show them: grey label left, "67% · resets 4h" right, a bar under them
//     with 7.5 px between the text's baseline and the bar.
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

    // name baseline, email baseline, where the window lines start
    readonly property real nameBase: 22.3
    readonly property real mailBase: 38.8
    readonly property real rowH: 47
    readonly property real lineH: 33
    readonly property real padB: 9

    width: parent ? parent.width : 320
    height: rowH + Math.max(1, windows.length) * lineH - (windows.length ? 0 : 9) + padB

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
        size: 26
        // centred on the two lines: name cap top to email baseline
        y: (block.nameBase - 10.7 + block.mailBase) / 2 - height / 2
        acct: block.acct
    }
    MenuLabel {
        id: name
        x: tile.x + tile.width + 10
        y: block.nameBase - baselineOffset
        width: Math.min(implicitWidth, right.x - 26 - x)
        text: L.displayName(block.acct, root.accounts)
        font.pointSize: 11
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
    MenuLabel {
        x: name.x
        y: block.mailBase - baselineOffset
        width: Math.min(implicitWidth, menu.textR - x)
        hint: true
        text: block.acct.email
        font.pointSize: 10
        elide: Text.ElideMiddle
    }
    // right side: plan, or what is going on with the account
    Item {
        id: right
        x: menu.textR - width
        width: busyLabel.visible ? busyLabel.implicitWidth : (relogin.visible ? relogin.implicitWidth : planRow.width)
        height: block.rowH
        MenuLabel {
            id: busyLabel
            visible: block.busy || block.paused
            anchors.right: parent.right
            y: block.nameBase - baselineOffset
            hint: true
            text: block.busy ? "Switching…" : "Paused"
            font.pointSize: 10
        }
        Text {
            id: relogin
            visible: block.dead && !busyLabel.visible
            anchors.right: parent.right
            y: block.nameBase - baselineOffset
            text: "Sign in again"
            color: "#FF7B6E"
            opacity: 0.92
            font.family: "GitLab Sans"
            font.pointSize: 10
            font.styleName: "SemiBold"
        }
        Row {
            id: planRow
            visible: !busyLabel.visible && !relogin.visible
            anchors.right: parent.right
            spacing: 0
            MenuLabel {
                visible: block.stale && text !== ""
                y: block.nameBase - baselineOffset
                hint: true
                text: L.ageText(block.acct, root.now).replace(/^updated /, "") + (plan.visible ? "  ·  " : "")
                font.pointSize: 10
            }
            Text {
                id: plan
                visible: text !== ""
                y: block.nameBase - baselineOffset
                text: block.acct.plan && block.acct.plan.label ? block.acct.plan.label : ""
                color: "#E3B868"
                opacity: 0.9
                font.family: "GitLab Sans"
                font.pointSize: 10
                font.styleName: "SemiBold"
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
            MenuLabel {
                id: winLabel
                x: name.x
                y: 12 - baselineOffset
                hint: true
                text: modelData.label
                font.pointSize: 10
            }
            readonly property var line: L.windowLine(modelData, root.now)
            MenuLabel {
                x: menu.textR - implicitWidth
                anchors.baseline: winLabel.baseline
                hint: true
                text: parent.line.text
                font.pointSize: 10
            }
            UsageBar {
                x: name.x
                y: 19.5
                width: menu.textR - x
                implicitHeight: 5
                value: parent.line.pct
                dim: block.stale
            }
        }
    }
    MenuLabel {
        visible: block.status !== ""
        x: name.x
        y: block.rowH + 12 - baselineOffset
        width: menu.textR - x
        hint: true
        text: block.status
        font.pointSize: 10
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
