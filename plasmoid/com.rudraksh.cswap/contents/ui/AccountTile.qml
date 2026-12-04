import QtQuick
import "logic.js" as L

// An account's "app icon": a rounded tile with the account's initial, or,
// for the account in use, the Claude amoeba on coral.
Item {
    id: tile
    property var acct: null
    property bool busy: false
    readonly property bool inUse: !!acct && acct.active
    readonly property bool dead: !!acct && acct.usageStatus === "relogin_required"

    // muted hues, picked by the address so an account keeps its colour
    readonly property var hues: ["#4F7DD6", "#8A6AD8", "#2E9C94", "#C9823A", "#C95F8A", "#5E9A4E", "#7A8796"]
    readonly property color hue: {
        if (!acct) return hues[6]
        let h = 0
        for (let i = 0; i < acct.email.length; i++) h = (h * 31 + acct.email.charCodeAt(i)) >>> 0
        return hues[h % hues.length]
    }

    implicitWidth: 16.5
    implicitHeight: 16.5

    Rectangle {
        anchors.fill: parent
        radius: width * 0.26
        opacity: tile.dead ? 0.55 : 1
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.lighter(tile.inUse ? "#D97757" : tile.hue, 1.18) }
            GradientStop { position: 1; color: tile.inUse ? "#C4633F" : tile.hue }
        }
        border.width: 0.75
        border.color: Qt.rgba(1, 1, 1, 0.14)
    }
    Text {
        visible: !tile.inUse
        anchors.centerIn: parent
        anchors.verticalCenterOffset: 0.25
        text: tile.acct ? L.initial(tile.acct) : ""
        color: "white"
        opacity: tile.dead ? 0.7 : 0.95
        font.family: "Inter Variable"
        font.pixelSize: 10
        font.weight: 650
        font.variableAxes: ({ "wght": 650 })
    }
    AnimatedLogo {
        visible: tile.inUse
        anchors.centerIn: parent
        width: parent.width * 0.98
        height: width
        color: "white"
        spinning: tile.busy
    }
}
