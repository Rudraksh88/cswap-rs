import QtQuick
import QtQuick.Effects

// Menu text as the user's Kvantum menus draw it (Rancho.kvconfig, kdeglobals
// menuFont "GitLab Sans,11,-1,5,580,…,SemiBold": 11 pt, the SemiBold
// instance, no letter spacing, no OpenType features):
//   hint: false -> an entry: plain [MenuItem] text.normal.color #ffffffCC;
//   hint: true  -> a hint (shortcut, detail): Kvantum's menu_vibrancy, i.e.
//                  glyphs laid down at alpha 8 (menu_vibrancy_alpha), then
//                  pushed by MultiEffect brightness 8.8 / contrast 7.0
//                  (menu_vibrancy_brightness / _contrast), the numbers the
//                  theme takes from MultiEffect, so the surface tints them.
//
// The weight is picked by `instance`, a named instance of the variable
// GitLabSans.ttf: Regular (wght 400), Medium 500, SemiBold 580, Bold 660,
// ExtraBold 780, as kdeglobals picks "SemiBold". Measured in Qt 6.12:
// font.variableAxes has no effect on this font (every wght renders the
// matched instance), and font.weight above an instance makes Qt embolden it
// synthetically (700 = Bold 660 smeared heavier). The instances of one file
// share a FreeType face, so mixing weight/axes requests even changes other
// text. styleName alone renders every instance exactly.
// Keep the root a QtQuick Text: it stays crisp under the effect layer.
Text {
    id: label
    property bool hint: false
    property string instance: "SemiBold"

    textFormat: Text.PlainText
    color: hint ? "#08FFFFFF" : "#CCFFFFFF"
    font.family: "GitLab Sans"
    font.pointSize: 11
    font.styleName: instance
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
