import QtQuick
import QtQuick.Shapes

// One activity ring: a faint full track and a gradient arc clockwise from
// 12 o'clock. `shown` eases toward `value` (0-100); setting `live` false
// parks it at 0 so it sweeps in again on the next open.
Item {
    id: ring
    property real value: 0
    property bool live: true
    property color c1: theme.coral
    property color c2: theme.coralHi
    property real thickness: 10
    property real trackStrength: 0.16
    property color trackColor: Qt.alpha(c1, trackStrength)
    property int delay: 0
    property real shown: 0
    readonly property real target: live ? Math.max(0, Math.min(100, value)) : 0
    readonly property real radius: (Math.min(width, height) - thickness) / 2

    onTargetChanged: if (delay > 0 && live) settle.restart(); else shown = target
    Component.onCompleted: settle.start()
    Timer { id: settle; interval: ring.delay; onTriggered: ring.shown = ring.target }
    Behavior on shown { NumberAnimation { duration: 1100; easing.type: Easing.OutQuart } }

    Shape {
        anchors.fill: parent
        preferredRendererType: Shape.CurveRenderer
        ShapePath {
            strokeColor: ring.trackColor
            strokeWidth: ring.thickness
            fillColor: "transparent"
            PathAngleArc {
                centerX: ring.width / 2; centerY: ring.height / 2
                radiusX: ring.radius; radiusY: ring.radius
                startAngle: 0; sweepAngle: 360
            }
        }
        ShapePath {
            strokeWidth: ring.shown > 0.4 ? ring.thickness : 0
            strokeColor: ring.c1
            fillColor: "transparent"
            capStyle: ShapePath.RoundCap
            strokeGradient: ConicalGradient {
                centerX: ring.width / 2; centerY: ring.height / 2
                angle: 90
                GradientStop { position: 0.0; color: ring.c2 }
                GradientStop { position: 1.0; color: ring.c1 }
            }
            PathAngleArc {
                centerX: ring.width / 2; centerY: ring.height / 2
                radiusX: ring.radius; radiusY: ring.radius
                startAngle: -90; sweepAngle: Math.max(0.1, 359.9 * ring.shown / 100)
            }
        }
    }
}
