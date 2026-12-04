import QtQuick

// The reference's slider without its knob (usage is read-only): a 6 px
// capsule track with a blue fill.
Item {
    id: bar
    property real value: 0          // 0-100
    property bool dim: false
    property color fill: "#3A7BF6"
    implicitHeight: 6

    Rectangle {
        anchors.fill: parent
        radius: height / 2
        color: Qt.rgba(1, 1, 1, 0.09)
    }
    Rectangle {
        readonly property real target: Math.max(0, Math.min(100, bar.value))
        height: parent.height
        radius: height / 2
        width: target <= 0 ? 0 : Math.max(height, parent.width * target / 100)
        color: bar.fill
        opacity: bar.dim ? 0.45 : 1
        Behavior on width { NumberAnimation { duration: 450; easing.type: Easing.OutCubic } }
    }
}
