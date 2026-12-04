import QtQuick
import QtQuick.Effects

// A read-only usage bar: a capsule track with a fill.
//   track: always vibrant (white ink at 8/255 pushed by MultiEffect
//          brightness 1.45 / contrast 0.8: ~0.09 of added light, as bright
//          as the old 9% white track, below the grey hints);
//   fill:  the accent colour (settings "Bar colour", default #0169da), or,
//          with the accent off, the account names' vibrancy (MacWhiteLabel
//          "main": white 0.88, brightness 0.88 / contrast 0.1) at a lower
//          opacity (vibrantOpacity 0.30, the names use 0.48) so it reads
//          less white than the text.
// A stale reading dims the fill to 0.45.
Item {
    id: bar
    property real value: 0          // 0-100
    property bool dim: false
    property bool accent: root.barAccent
    property color fill: root.barColor
    property real vibrantOpacity: 0.30
    implicitHeight: 6

    Item {
        id: track
        anchors.fill: parent
        layer.enabled: true
        layer.effect: MultiEffect {
            brightness: 1.45
            contrast: 0.8
            saturation: 0.0
        }
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: Qt.rgba(1, 1, 1, 8 / 255)
        }
    }

    Item {
        id: fillBox
        readonly property real target: Math.max(0, Math.min(100, bar.value))
        height: parent.height
        width: target <= 0 ? 0 : Math.max(height, parent.width * target / 100)
        visible: width > 0
        Behavior on width { NumberAnimation { duration: 450; easing.type: Easing.OutCubic } }
        opacity: (bar.dim ? 0.45 : 1) * (bar.accent ? 1 : bar.vibrantOpacity)
        layer.enabled: !bar.accent && visible
        layer.effect: MultiEffect {
            brightness: 0.88
            contrast: 0.1
            saturation: 1.0
        }
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: bar.accent ? bar.fill : Qt.rgba(1, 1, 1, 0.88)
        }
    }
}
