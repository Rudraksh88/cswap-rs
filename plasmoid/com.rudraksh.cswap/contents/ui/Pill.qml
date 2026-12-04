import QtQuick

// macOS capsule button: 16 px tall, translucent fill, 10 px semibold text.
Rectangle {
    id: pill
    property alias text: label.text
    property bool interactive: false
    property color tint: "transparent"
    signal clicked()
    implicitWidth: label.implicitWidth + 17.5
    implicitHeight: 16
    radius: height / 2
    color: tint.a > 0 ? Qt.alpha(tint, mouse.containsMouse ? 0.42 : 0.30)
                      : Qt.rgba(1, 1, 1, interactive && mouse.containsMouse ? 0.16 : 0.10)
    Behavior on color { ColorAnimation { duration: 120 } }
    MacLabel {
        id: label
        anchors.centerIn: parent
        variant: "main"
        font.pixelSize: 10
        __fontWeight: 600
        font.letterSpacing: 0
    }
    MouseArea {
        id: mouse
        anchors.fill: parent
        anchors.margins: -3
        enabled: pill.interactive
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: pill.clicked()
    }
}
