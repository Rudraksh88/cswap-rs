import QtQuick

// A white outline icon from icons/, rasterised at 3x so it stays crisp at
// fractional scales. `tint` is its opacity: 1 for white, ~0.6 for grey.
Image {
    id: glyph
    property string name
    property real tint: 1
    source: name !== "" ? Qt.resolvedUrl("icons/" + name + ".svg") : ""
    sourceSize: Qt.size(Math.ceil(width * 3), Math.ceil(height * 3))
    fillMode: Image.PreserveAspectFit
    smooth: true
    mipmap: true
    opacity: tint
}
