import QtQuick
import QtQuick.Window
import "logic.js" as L

// One account, laid out like an app block of the reference menu, in panel
// coordinates (the item spans the 300 px panel; logical px measured at 2x):
//   collapsed: tile, name and grey detail with a › on a 26 px row, then a
//              bar of the window closest to its limit and its percentage;
//              blocks on a 60 px pitch (60.5 in the reference), a hairline
//              between them;
//   open:      the row on a rounded highlight with a ⌄, then sub-items
//              (every limit window with its own bar, a status line when there
//              is one, then the account's action), indented to 38.5 px.
Item {
    id: block
    property var acct
    property bool first: false
    property bool open: false
    property bool busy: false
    signal toggle()
    signal act()

    readonly property bool dead: acct.usageStatus === "relogin_required"
    readonly property var usage: L.usageOf(acct)
    readonly property bool stale: L.isStale(acct) || dead
    readonly property var limit: L.binding(usage)
    readonly property var windows: L.windowsOf(usage)
    readonly property string status: dead || acct.usageStatus === "ok" ? "" : L.statusText(acct)
    readonly property real hairline: 1 / Math.max(1, Screen.devicePixelRatio)

    width: parent ? parent.width : 300
    height: open ? 35 + windows.length * 40 + (status !== "" ? 22 : 0) + 22 + 12 : 60

    // ---- the row -------------------------------------------------------------
    Rectangle {
        visible: !block.first && !block.open
        x: 14
        width: block.width - 28
        height: block.hairline
        antialiasing: true
        color: Qt.rgba(1, 1, 1, 0.12)
    }
    Rectangle {
        x: 7
        width: block.width - 14.5
        height: 26
        radius: 10
        color: Qt.rgba(1, 1, 1, block.open ? 0.09 : (rowMouse.containsMouse ? 0.05 : 0))
        Behavior on color { ColorAnimation { duration: 120 } }
    }
    AccountTile {
        x: 15.5
        y: 13 - height / 2
        acct: block.acct
        busy: block.busy
    }
    MacLabel {
        id: name
        x: 42.5
        y: 17.7 - baselineOffset
        width: Math.min(implicitWidth, detail.x - 12 - x)
        variant: "main"
        text: L.displayName(block.acct, root.accounts)
        font.pixelSize: 13
        __fontWeight: 450
        font.letterSpacing: -0.1
        elide: Text.ElideRight
    }
    MacLabel {
        id: detail
        visible: !block.dead || block.busy
        x: 269.5 - implicitWidth
        anchors.baseline: name.baseline
        variant: "sub"
        text: block.busy ? "Switching…" : L.accountDetail(block.acct)
        font.pixelSize: 11
        __fontWeight: 400
    }
    Text {
        visible: block.dead && !block.busy
        x: 269.5 - implicitWidth
        anchors.baseline: name.baseline
        text: "Sign in again"
        color: "#FF7B6E"
        opacity: 0.9
        font.family: "Inter Variable"
        font.pixelSize: 11
        font.weight: 500
        font.variableAxes: ({ "wght": 500 })
    }
    Glyph {
        name: block.open ? "chevron-down" : "chevron-right"
        width: block.open ? 10 : 6
        height: block.open ? 6 : 10
        x: block.open ? 285 - 9.65 : 285 - 5.4
        y: 13 - height / 2
        tint: 0.6
    }
    MouseArea {
        id: rowMouse
        x: 7
        width: block.width - 14.5
        height: 26
        hoverEnabled: true
        onClicked: block.toggle()
    }

    // ---- collapsed: the binding window -------------------------------------------
    UsageBar {
        visible: !block.open
        x: 16
        y: 37.25
        width: 231.75
        value: block.limit ? block.limit.pct : 0
        dim: block.stale
    }
    MacLabel {
        visible: !block.open
        x: 285 - implicitWidth
        y: 44.25 - baselineOffset
        variant: "sub"
        text: block.limit ? Math.round(block.limit.pct) + "%" : "—"
        font.pixelSize: 11
        __fontWeight: 400
    }

    // ---- open: sub-items --------------------------------------------------------------
    Column {
        visible: block.open
        y: 35
        width: block.width

        Repeater {
            model: block.open ? block.windows : []
            Item {
                required property var modelData
                width: block.width
                height: 40
                Glyph {
                    name: modelData.icon
                    width: 13; height: 13
                    x: 21.75 - 6.5
                    y: 11 - 6.5
                    tint: 0.72
                }
                MacLabel {
                    id: winLabel
                    x: 38.5
                    y: 15 - baselineOffset
                    variant: "main"
                    text: modelData.label
                    font.pixelSize: 11
                    __fontWeight: 500
                    font.letterSpacing: 0
                }
                MacLabel {
                    x: 285 - implicitWidth
                    anchors.baseline: winLabel.baseline
                    variant: "sub"
                    text: L.windowDetail(modelData)
                    font.pixelSize: 11
                    __fontWeight: 400
                }
                UsageBar {
                    x: 38.5
                    y: 27
                    width: 247.75 - x
                    value: Math.max(L.pct(modelData.w), 0)
                    dim: block.stale
                }
                MacLabel {
                    x: 285 - implicitWidth
                    y: 34 - baselineOffset
                    variant: "sub"
                    text: L.pct(modelData.w) < 0 ? "—" : Math.round(L.pct(modelData.w)) + "%"
                    font.pixelSize: 11
                    __fontWeight: 400
                }
            }
        }

        // why the reading is missing or old
        Item {
            visible: block.status !== ""
            width: block.width
            height: 22
            MacLabel {
                x: 38.5
                y: 15 - baselineOffset
                width: 285 - x
                variant: "sub"
                text: block.status
                font.pixelSize: 11
                __fontWeight: 400
                elide: Text.ElideRight
            }
        }

        // the account's action: in use ✓, use it, or sign in again
        Item {
            id: action
            readonly property bool current: block.acct.active && !block.dead
            readonly property bool clickable: !current && !block.acct.disabled && !block.busy
            width: block.width
            height: 22
            Rectangle {
                x: 7
                width: block.width - 14.5
                height: parent.height
                radius: 7
                color: Qt.rgba(1, 1, 1, 0.09)
                visible: actMouse.containsMouse && action.clickable
            }
            Glyph {
                name: block.dead ? "login" : (block.acct.disabled ? "pause" : (action.current ? "user-check" : "swap"))
                width: 13; height: 13
                x: 21.75 - 6.5
                y: 11 - 6.5
                tint: 0.72
            }
            MacLabel {
                x: 38.5
                y: 15 - baselineOffset
                variant: "main"
                text: block.dead ? "Sign In Again…"
                    : block.acct.disabled ? "Paused in cswap"
                    : action.current ? "Current Account"
                    : block.busy ? "Switching…" : "Use This Account"
                font.pixelSize: 11
                __fontWeight: 500
                font.letterSpacing: 0
                opacity: block.acct.disabled ? 0.6 : 1
            }
            Glyph {
                visible: action.current
                name: "check"
                width: 11; height: 10
                x: 284 - 10.4
                y: 11 - 5
            }
            MouseArea {
                id: actMouse
                x: 7
                width: block.width - 14.5
                height: parent.height
                hoverEnabled: true
                enabled: action.clickable
                onClicked: block.act()
            }
        }
    }
}
