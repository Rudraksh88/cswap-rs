import QtQuick
import QtQuick.Effects
import "logic.js" as L

// One account, in panel coordinates (the item spans the panel; `menu` is the
// PopupContent that holds the shared metrics):
//   - a head: initial tile beside the name, its plan in a vibrant pill right
//     after it, and the email under them (unless the settings hide emails);
//     at the right edge a large vibrant check for the account in use, or
//     "Sign in again", "Switching…", "Paused", or the age of a stale reading;
//   - one line per limit window, as the macOS Claude menu and `cswap list`
//     show them: grey label left, "67% · resets 4h" right, a bar under them
//     with 7.5 px between the text's baseline and the bar.
// The whole block is one menu item: clicking it switches to the account (or
// signs in again when its login has expired), under the menu's concentric
// squircle highlight. The name is the label set in the settings, if any.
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
    readonly property bool showEmail: root.showEmails

    // The head starts 12 px down, about the highlight's side inset. With the
    // email the 26 px tile is centred on the two lines (name cap top to
    // email baseline); without it a 22 px tile is centred on the name.
    readonly property real tileSize: showEmail ? 26 : 22
    readonly property real nameBase: showEmail ? 22.3 : 28.35
    readonly property real mailBase: 38.8
    // the middle of the name's capitals: the pill and the check sit on it
    readonly property real rowCenter: nameBase - 5.35
    // where the window lines start
    readonly property real rowH: showEmail ? 47 : 38
    readonly property real lineH: 33
    // The last bar ends 24.5 into its line. Below it the block keeps what the
    // highlight keeps on its right and left (textX - hlX = 11.8) plus the
    // highlight's vertical margin, so the highlighted block is evenly inset.
    readonly property real lastLineEnd: windows.length ? 24.5 : 16
    readonly property real padB: menu.textX - menu.hlX + menu.vmargin

    width: parent ? parent.width : 365
    height: rowH + (Math.max(1, windows.length) - 1) * lineH + lastLineEnd + padB

    Highlight {
        x: menu.hlX
        y: menu.vmargin
        width: block.width - 2 * menu.hlX
        height: block.height - 2 * menu.vmargin
        radius: menu.hlRadius
        shown: mouse.containsMouse && block.actionable
    }

    // ---- head --------------------------------------------------------------------
    AccountTile {
        id: tile
        x: menu.textX
        size: block.tileSize
        y: block.showEmail ? (block.nameBase - 10.7 + block.mailBase) / 2 - height / 2 : 12
        acct: block.acct
        letter: root.labelFor(block.acct).charAt(0).toUpperCase()
    }
    MenuLabel {
        id: name
        x: tile.x + tile.width + 10
        y: block.nameBase - baselineOffset
        // leaves room for the pill after it and the right side
        width: Math.min(implicitWidth, right.x - 12 - (plan.visible ? plan.width + 8 : 0) - x)
        text: root.labelFor(block.acct)
        pt: 11
        elide: Text.ElideRight
    }
    // The plan ("P R O") in a pill, vibrant like the hints: the fill and the
    // label each go through the hint vibrancy once, as siblings. Nesting the
    // label inside the fill's effect layer pushed it twice and over-sharpened
    // it.
    Item {
        id: plan
        readonly property string label: block.acct.plan && block.acct.plan.label ? block.acct.plan.label : ""
        visible: label !== ""
        x: name.x + name.width + 8
        y: block.rowCenter - height / 2
        // letter spacing trails the last letter too; keep the ink centred
        width: planText.implicitWidth - planText.font.letterSpacing + 14
        height: 17
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: Qt.rgba(1, 1, 1, 0.008)
            layer.enabled: plan.visible
            layer.smooth: true
            layer.textureSize: Qt.size(width * 2.2, height * 2.2)
            layer.effect: MultiEffect {
                brightness: 8.8
                contrast: 7.0
                saturation: 0.0
            }
        }
        MenuLabel {
            id: planText
            x: 7
            anchors.verticalCenter: parent.verticalCenter
            anchors.verticalCenterOffset: 0.5
            hint: true
            instance: "Bold"
            text: plan.label
            pt: 7.5         // 10 px
            font.capitalization: Font.AllUppercase
            font.letterSpacing: 1.4
        }
    }
    MenuLabel {
        visible: block.showEmail
        x: name.x
        y: block.mailBase - baselineOffset
        width: Math.min(implicitWidth, menu.textR - x)
        hint: true
        text: block.acct.email
        pt: 10
        elide: Text.ElideMiddle
    }
    // right side: what is going on with the account, and the check for the
    // account in use
    Row {
        id: right
        x: menu.textR - width
        height: block.rowH
        spacing: 8
        MenuLabel {
            id: busyLabel
            visible: block.busy || block.paused
            y: block.nameBase - baselineOffset
            hint: true
            text: block.busy ? "Switching…" : "Paused"
            pt: 10
        }
        Text {
            id: relogin
            visible: block.dead && !busyLabel.visible
            y: block.nameBase - baselineOffset
            text: "Sign in again"
            color: "#FF7B6E"
            opacity: 0.92
            font.family: "Inter"
            font.pointSize: 10
            font.styleName: "SemiBold"
            // Inter's dynamic tracking at 13.33 px (see MenuLabel)
            font.letterSpacing: -0.0565
        }
        MenuLabel {
            visible: block.stale && !block.dead && !busyLabel.visible && text !== ""
            y: block.nameBase - baselineOffset
            hint: true
            text: L.ageText(block.acct, root.now).replace(/^updated /, "")
            pt: 10
        }
        // the account in use: a large check (the glyph of SF Symbols'
        // checkmark) drawn like the name, with MacWhiteLabel's "main"
        // vibrancy; its ink's top (the long stroke's round cap, 3.26 px into
        // the 18 px box) is level with the tile's top
        Item {
            visible: block.inUse
            width: 18; height: 18
            y: tile.y - 3.26
            opacity: 0.48
            layer.enabled: visible
            layer.smooth: true
            layer.textureSize: Qt.size(width * 3, height * 3)
            layer.effect: MultiEffect {
                brightness: 0.88
                contrast: 0.1
                saturation: 1.0
            }
            Image {
                anchors.fill: parent
                source: Qt.resolvedUrl("icons/check.svg")
                sourceSize: Qt.size(54, 54)
                smooth: true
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
                pt: 10
            }
            readonly property var line: L.windowLine(modelData, root.now)
            MenuLabel {
                x: menu.textR - implicitWidth
                anchors.baseline: winLabel.baseline
                hint: true
                text: parent.line.text
                pt: 10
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
        pt: 10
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
