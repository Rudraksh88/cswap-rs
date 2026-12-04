import QtQuick

// A footer item ("… Settings…", "Quit …" in the reference), in panel
// coordinates: 24 px tall, 13 px label 14.5 px from the panel edge, optional
// grey detail right-aligned 15 px from the other edge. Hover draws the same
// rounded highlight as the expanded account row, 7 px inside the panel.
Item {
    id: row
    property string text
    property string detail: ""
    signal clicked()

    width: parent ? parent.width : 300
    height: 24
    opacity: enabled ? 1 : 0.45

    Rectangle {
        x: 7
        width: parent.width - 14.5
        height: parent.height
        radius: 8
        color: Qt.rgba(1, 1, 1, 0.09)
        visible: mouse.containsMouse && row.enabled
    }
    MacLabel {
        id: label
        x: 14.5
        y: row.height / 2 + 4.7 - baselineOffset
        width: Math.min(implicitWidth, (detailText.visible ? detailText.x - 10 : row.width - 15) - x)
        variant: "main"
        text: row.text
        font.pixelSize: 13
        __fontWeight: 450
        font.letterSpacing: -0.1
        elide: Text.ElideRight
    }
    MacLabel {
        id: detailText
        visible: row.detail !== ""
        x: row.width - 15 - implicitWidth
        anchors.baseline: label.baseline
        variant: "sub"
        text: row.detail
        font.pixelSize: 11
        __fontWeight: 400
        font.letterSpacing: 0
    }
    MouseArea {
        id: mouse
        anchors.fill: parent
        anchors.leftMargin: 7
        anchors.rightMargin: 7.5
        hoverEnabled: true
        enabled: row.enabled
        onClicked: row.clicked()
    }
}
