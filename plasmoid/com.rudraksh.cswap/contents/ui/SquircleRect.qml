import QtQuick
import QtQuick.Shapes

// A filled squircle: straight sides joined by cubic corners whose handle is
// `handle` x the radius (0.5523 draws a circle; 0.757 is the k of the glass
// surface and of the Kvantum menu, `menu_squircle_k`). Fill only: Shape
// strokes don't render inside plasmashell.
Shape {
    id: shape
    property real radius: 9.8
    property real handle: 0.757
    property color color: Qt.rgba(1, 1, 1, 0.1)

    // clamped so the cubic never self-intersects on a short item
    readonly property real r: Math.max(0, Math.min(radius, width / 2, height / 2))
    readonly property real k: handle * r

    preferredRendererType: Shape.CurveRenderer

    ShapePath {
        fillColor: shape.color
        strokeWidth: -1
        strokeColor: "transparent"

        startX: shape.r; startY: 0
        PathLine { x: shape.width - shape.r; y: 0 }
        PathCubic {
            control1X: shape.width - shape.r + shape.k; control1Y: 0
            control2X: shape.width; control2Y: shape.r - shape.k
            x: shape.width; y: shape.r
        }
        PathLine { x: shape.width; y: shape.height - shape.r }
        PathCubic {
            control1X: shape.width; control1Y: shape.height - shape.r + shape.k
            control2X: shape.width - shape.r + shape.k; control2Y: shape.height
            x: shape.width - shape.r; y: shape.height
        }
        PathLine { x: shape.r; y: shape.height }
        PathCubic {
            control1X: shape.r - shape.k; control1Y: shape.height
            control2X: 0; control2Y: shape.height - shape.r + shape.k
            x: 0; y: shape.height - shape.r
        }
        PathLine { x: 0; y: shape.r }
        PathCubic {
            control1X: 0; control1Y: shape.r - shape.k
            control2X: shape.r - shape.k; control2Y: 0
            x: shape.r; y: 0
        }
    }
}
