import QtQuick
import "logic.js" as L

// An account's "app icon": a squircle tile with the account's initial, on a
// hue picked by its cswap number, so accounts keep distinct colours.
Item {
    id: tile
    property var acct: null
    // the first letter of the account's label; the email's otherwise
    property string letter: acct ? L.initial(acct) : ""
    readonly property bool dead: !!acct && acct.usageStatus === "relogin_required"

    readonly property var hues: ["#4F7DD6", "#8A6AD8", "#2E9C94", "#C9823A", "#C95F8A", "#5E9A4E", "#7A8796"]
    readonly property color hue: acct ? hues[(Math.max(1, acct.number) - 1) % hues.length] : hues[6]

    property real size: 18
    implicitWidth: size
    implicitHeight: size
    width: implicitWidth
    height: implicitHeight

    SquircleRect {
        anchors.fill: parent
        radius: tile.size * 0.3
        opacity: tile.dead ? 0.55 : 1
        color: tile.hue
    }
    Text {
        anchors.centerIn: parent
        anchors.verticalCenterOffset: 0.25
        text: tile.letter
        color: "white"
        opacity: tile.dead ? 0.7 : 0.95
        font.family: "Inter"
        font.pixelSize: Math.round(tile.size * 0.52)
        font.styleName: "SemiBold"
    }
}
