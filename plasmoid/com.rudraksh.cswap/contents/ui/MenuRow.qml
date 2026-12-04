import QtQuick

// A menu item with the Kvantum menu's metrics (the "Rancho" liquid-glass
// theme), in panel coordinates; `menu` is the PopupContent with the shared
// values. 11 pt label at the text inset, optional grey detail right-aligned,
// a concentric squircle highlight on hover.
Item {
    id: row
    property string text
    property string detail: ""
    signal clicked()

    width: parent ? parent.width : 320
    height: menu.itemH
    opacity: enabled ? 1 : 0.6     // menu_disabled_opacity

    SquircleRect {
        x: menu.hlX
        y: menu.vmargin
        width: row.width - 2 * menu.hlX
        height: row.height - 2 * menu.vmargin
        radius: menu.hlRadius
        color: Qt.rgba(1, 1, 1, 0.10)
        opacity: mouse.containsMouse && row.enabled ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 90 } }
    }
    MacLabel {
        id: label
        x: menu.textX
        y: row.height / 2 + 5.3 - baselineOffset
        width: Math.min(implicitWidth, (detailText.visible ? detailText.x - 12 : menu.textR) - x)
        variant: "main"
        text: row.text
        font.pointSize: 11
        __fontWeight: 580
        font.letterSpacing: 0
        elide: Text.ElideRight
    }
    MacLabel {
        id: detailText
        visible: row.detail !== ""
        x: menu.textR - implicitWidth
        anchors.baseline: label.baseline
        variant: "sub"
        text: row.detail
        font.pointSize: 10
        __fontWeight: 450
    }
    MouseArea {
        id: mouse
        x: menu.hlX
        width: row.width - 2 * menu.hlX
        height: row.height
        hoverEnabled: true
        enabled: row.enabled
        onClicked: row.clicked()
    }
}
