import QtQuick
import QtQuick.Effects

// Menu text as the user's Kvantum menus draw it (Rancho.kvconfig, kdeglobals
// menuFont "GitLab Sans,11,-1,5,580,…": 11 pt, weight 580, no letter spacing,
// no OpenType features):
//   hint: false -> an entry: plain [MenuItem] text.normal.color #ffffffCC;
//   hint: true  -> a hint (shortcut, detail): Kvantum's menu_vibrancy, i.e.
//                  glyphs laid down at alpha 8 (menu_vibrancy_alpha), then
//                  pushed by MultiEffect brightness 8.8 / contrast 7.0
//                  (menu_vibrancy_brightness / _contrast), the numbers the
//                  theme takes from MultiEffect, so the surface tints them.
// Keep the root a QtQuick Text: it stays crisp under the effect layer.
Text {
    id: label
    property bool hint: false
    property int weight: 580

    textFormat: Text.PlainText
    color: hint ? "#08FFFFFF" : "#CCFFFFFF"
    font.family: "GitLab Sans"
    font.pointSize: 11
    font.weight: weight
    // the variable font's wght axis, so 580 isn't snapped to a named instance
    font.variableAxes: ({ "wght": weight })
    font.letterSpacing: 0

    layer.enabled: hint && visible
    layer.smooth: true
    layer.textureSize: Qt.size(width * 2.2, height * 2.2)
    layer.effect: MultiEffect {
        brightness: 8.8
        contrast: 7.0
        saturation: 0.0
    }
}
