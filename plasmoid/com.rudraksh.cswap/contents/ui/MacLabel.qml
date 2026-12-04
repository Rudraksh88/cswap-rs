/*
    SPDX-FileCopyrightText: 2026 Rudraksh Tripathi

    SPDX-License-Identifier: GPL-2.0-only OR GPL-3.0-only OR LicenseRef-KDE-Accepted-GPL
*/

import QtQuick
import QtQuick.Effects

// "Mac white": translucent text lifted with brightness and contrast so it
// retains a hint of the surface below instead of reading as a hard white fill.
// This is an appearance match, not destination-aware plus-lighter: MultiEffect
// transforms the label texture, then Qt composites it normally.
//
//   variant: "main" -> prominent, semibold title style
//   variant: "sub"  -> subdued secondary style
//
// Keep the root as QtQuick.Text. PlasmaComponents3.Label was tested with the
// same font and effect layer and its glyphs stayed visibly soft; replacing only
// that wrapper with Text restored crisp output.
Text {
    id: control

    property string variant: "main"
    readonly property bool __sub: variant === "sub"
    property int __fontWeight: __sub ? Font.Medium : Font.Bold

    textFormat: Text.PlainText
    color: __sub ? "#08FFFFFF" : Qt.rgba(1, 1, 1, 0.88)
    opacity: __sub ? 1.0 : 0.48
    font.weight: __fontWeight
    font.letterSpacing: __sub ? 0 : 0.2
    font.features: ({ "cpsp": 1, "ss04": 1, "cv03": 1, "cv04": 1 })
    // Use the live VARIABLE Inter face (inter-font's InterVariable.ttf), not the static
    // "Inter" .ttc whose named instances make font.weight snap to the nearest step. Keeping
    // the wght axis on the same explicit value makes intermediate weights (e.g. 632, 650) render.
    font.family: "Inter Variable"
    font.variableAxes: ({ "wght": __fontWeight })

    layer.enabled: visible
    // Smooth sampling keeps the effect texture clean while the parent card
    // scales on entry and exit.
    layer.smooth: true
    layer.textureSize: Qt.size(width * 2.2, height * 2.2)
    layer.effect: MultiEffect {
        brightness: control.__sub ? 10.0 : 0.88
        contrast: control.__sub ? 8.8 : 0.1
        saturation: control.__sub ? 0.0 : 1.0
    }
}
