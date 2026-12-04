import QtQuick
import QtQuick.Effects

// The popup's text.
//   Inter (the static Inter.ttc, one face per weight) with Inter's dynamic
//   metrics (rsms.me/inter dynmetrics): tracking in em =
//   -0.0223 + 0.185 * e^(-0.1745 * size in px), e.g. -0.12 px at 11 pt,
//   -0.06 px at 10 pt. `menuFont: true` instead uses the Kvantum menu font
//   (kdeglobals menuFont "GitLab Sans,11,…,580,…,SemiBold", no tracking),
//   kept for the title and the footer's menu items.
//   hint: false -> an entry. In Inter (account names) it is MacWhiteLabel's
//                  "main" vibrancy: white 0.88 at opacity 0.48, pushed by
//                  MultiEffect brightness 0.88 / contrast 0.1. In the menu
//                  font (footer items) plain #ffffffCC, the Kvantum
//                  [MenuItem] color, unless `vibrant` is set (the title).
//   hint: true  -> a hint (detail), Medium in Inter: Kvantum's
//                  menu_vibrancy, glyphs laid down at alpha 8 then pushed by
//                  MultiEffect brightness 8.8 / contrast 7.0, so the glass
//                  tints them.
// Sizes go through `pt` (points; 11 pt = 14.67 px), which the tracking is
// computed from, so set `pt`, not font.pointSize / font.pixelSize.
//
// Weights are picked by `instance` (font.styleName), never font.weight /
// font.variableAxes. Measured in Qt 6.12 with the variable GitLabSans.ttf:
// axes are ignored, a weight above an instance is emboldened synthetically,
// and the instances of one file share a FreeType face, so mixed requests
// even change other text. Named instances render exactly.
// Keep the root a QtQuick Text: it stays crisp under the effect layer.
Text {
    id: label
    property bool hint: false
    property bool menuFont: false
    // Inter hints are Medium (MacWhiteLabel's "sub" weight); everything else
    // SemiBold
    property string instance: hint && !menuFont ? "Medium" : "SemiBold"
    property real pt: 11
    // a Gaussian-ish blur in px, for animations; needs the effect layer, so it
    // only applies to vibrant labels (hints and `vibrant` entries)
    property real blurPx: 0
    readonly property real px: pt * 4 / 3
    // MacWhiteLabel's "main" vibrancy: Inter entries (account names) by
    // default; the title sets it in the menu font too
    property bool vibrant: !hint && !menuFont
    readonly property bool vibrantMain: vibrant && !hint

    textFormat: Text.PlainText
    color: hint ? "#08FFFFFF" : (vibrantMain ? Qt.rgba(1, 1, 1, 0.88) : "#CCFFFFFF")
    opacity: vibrantMain ? 0.48 : 1
    font.family: menuFont ? "GitLab Sans" : "Inter"
    font.pointSize: pt
    font.styleName: instance
    font.letterSpacing: menuFont ? 0 : px * (-0.0223 + 0.185 * Math.exp(-0.1745 * px))

    layer.enabled: (hint || vibrantMain) && visible
    layer.smooth: true
    layer.textureSize: Qt.size(width * 2.2, height * 2.2)
    layer.effect: MultiEffect {
        brightness: label.hint ? 8.8 : 0.88
        contrast: label.hint ? 7.0 : 0.1
        saturation: label.hint ? 0.0 : 1.0
        // for animations (SwapText); off at rest
        blurEnabled: label.blurPx > 0.05
        blurMax: 16
        blur: Math.min(1, label.blurPx / 16)
    }
}
