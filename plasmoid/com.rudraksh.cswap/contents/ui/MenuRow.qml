import QtQuick

// A menu item with the Kvantum menu's metrics (the "Rancho" liquid-glass
// theme), in panel coordinates; `menu` is the PopupContent with the shared
// values. 11 pt label in the menu font (GitLab Sans) at the text inset, an
// optional grey Inter detail right-aligned, a concentric squircle highlight
// on hover.
Item {
    id: row
    property string text
    property string detail: ""
    signal clicked()

    width: parent ? parent.width : 320
    height: menu.itemH
    opacity: enabled ? 1 : 0.6     // menu_disabled_opacity

    Highlight {
        x: menu.hlX
        y: menu.vmargin
        width: row.width - 2 * menu.hlX
        height: row.height - 2 * menu.vmargin
        radius: menu.hlRadius
        shown: mouse.containsMouse && row.enabled
    }
    MenuLabel {
        id: label
        x: menu.textX
        y: row.height / 2 + 5.3 - baselineOffset
        width: Math.min(implicitWidth, (detailText.visible ? detailText.x - 12 : menu.textR) - x)
        text: row.text
        menuFont: true      // the Kvantum menu font, as in every other menu
        // a disabled entry is a hint in Kvantum (menu_vibrancy draws "the
        // entries that are disabled"), with the row's 0.6 on top: dimmer
        // than the grey details
        hint: !row.enabled
        instance: "SemiBold"
        pt: 11
        elide: Text.ElideRight
    }
    MenuLabel {
        id: detailText
        visible: row.detail !== ""
        x: menu.textR - implicitWidth
        anchors.baseline: label.baseline
        hint: true
        text: row.detail
        pt: 10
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
