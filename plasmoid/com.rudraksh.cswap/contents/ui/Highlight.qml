import QtQuick
import QtQuick.Effects

// The hover highlight: the menu's concentric squircle, vibrant like the text
// so it lightens the glass under it instead of laying grey over it. Same
// mechanism as the hints (white ink at alpha 8/255 pushed above its alpha by
// MultiEffect), but toned down: per channel the added light is
// alpha * (1 + contrast/2 + brightness) = 8/255 * 2.55 ~ 0.08, where the
// hint recipe (8.8 / 7.0) would add ~0.42.
Item {
    id: hl
    property real radius: 9.8
    property bool shown: false

    opacity: shown ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 90 } }

    layer.enabled: opacity > 0
    layer.smooth: true
    layer.effect: MultiEffect {
        brightness: 1.15
        contrast: 0.8
        saturation: 0.0
    }
    SquircleRect {
        anchors.fill: parent
        radius: hl.radius
        color: Qt.rgba(1, 1, 1, 8 / 255)
    }
}
