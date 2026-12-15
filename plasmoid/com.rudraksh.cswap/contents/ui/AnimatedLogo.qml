import QtQuick
import QtQuick.Shapes

// The Claude amoeba, alive: a rotating spiral mask subtracts the outer part
// of each shard, so the shards shrink and regrow one after another like
// breathing, then all come back with a slight overshoot.
//   breathing / spinning: loop cycles while true
//   pulse(): play one cycle
//   animated: false keeps the still amoeba (the "Animate the Claude logo"
//             setting); turning it off mid-cycle snaps back to rest
//   cycleMs: one subtract-turn-give-back cycle, overshoot included (the
//            original was 420 + 1050 + 690 = 2160 ms);
//            every phase and the spin scale with it
// A cycle that has started always plays to its end.
Item {
    id: logo
    property color color: "#D97757"
    property bool breathing: false
    property bool spinning: false
    property bool animated: true
    property int cycleMs: 1000
    readonly property real speed: 2160 / Math.max(1, cycleMs)
    readonly property bool active: animated && (breathing || spinning)

    // shader inputs (animated)
    property real breath: 1.0
    property real mask: 0.0
    property real spin: 0.0

    // a round hole through the logo (a status badge sits in it), in this
    // item's pixels; cutR 0 = none
    property real cutX: 0
    property real cutY: 0
    property real cutR: 0

    implicitWidth: 24
    implicitHeight: 24

    function pulse() {
        if (animated && !cycle.running) cycle.start()
    }
    onActiveChanged: if (active) pulse()
    onAnimatedChanged: {
        if (animated) return
        cycle.stop()
        mask = 0
        breath = 1
        spin = 0
    }

    // ---- source texture: the exact amoeba, hub centred, 76% of the box ----
    Item {
        id: src
        width: logo.width
        height: logo.height
        Shape {
            id: amoeba
            readonly property real s: logo.width * 0.76
            width: s; height: s
            x: logo.width / 2 - 64 / 125 * s
            y: logo.height / 2 - 63 / 125 * s
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                fillColor: "white"
                strokeWidth: -1
                scale: Qt.size(amoeba.s / 125, amoeba.s / 125)
                PathSvg {
                    path: "M54.375 118.75L56.125 111L58.125 101L59.75 93L61.25 83.125L62.125 79.875L62 79.625L61.375 79.75L53.875 90L42.5 105.375L33.5 114.875L31.375 115.75L27.625 113.875L28 110.375L30.125 107.375L42.5 91.5L50 81.625L54.875 76L54.75 75.25H54.5L21.5 96.75L15.625 97.5L13 95.125L13.375 91.25L14.625 90L24.5 83.125L49.125 69.375L49.5 68.125L49.125 67.5H47.875L43.75 67.25L29.75 66.875L17.625 66.375L5.75 65.75L2.75 65.125L0 61.375L0.25 59.5L2.75 57.875L6.375 58.125L14.25 58.75L26.125 59.5L34.75 60L47.5 61.375H49.5L49.75 60.5L49.125 60L48.625 59.5L36.25 51.25L23 42.5L16 37.375L12.25 34.75L10.375 32.375L9.625 27.125L13 23.375L17.625 23.75L18.75 24L23.375 27.625L33.25 35.25L46.25 44.875L48.125 46.375L49 45.875V45.5L48.125 44.125L41.125 31.375L33.625 18.375L30.25 13L29.375 9.75C29.0417 8.625 28.875 7.375 28.875 6L32.75 0.750006L34.875 0L40.125 0.750006L42.25 2.625L45.5 10L50.625 21.625L58.75 37.375L61.125 42.125L62.375 46.375L62.875 47.75H63.75V47L64.375 38L65.625 27.125L66.875 13.125L67.25 9.125L69.25 4.375L73.125 1.87501L76.125 3.25L78.625 6.875L78.25 9.125L76.875 18.75L73.875 33.875L72 44.125H73.125L74.375 42.75L79.5 36L88.125 25.25L91.875 21L96.375 16.25L99.25 14H104.625L108.5 19.875L106.75 26L101.25 33L96.625 38.875L90 47.75L86 54.875L86.375 55.375H87.25L102.125 52.125L110.25 50.75L119.75 49.125L124.125 51.125L124.625 53.125L122.875 57.375L112.625 59.875L100.625 62.25L82.75 66.5L82.5 66.625L82.75 67L90.75 67.75L94.25 68H102.75L118.5 69.125L122.625 71.875L125 75.125L124.625 77.75L118.25 80.875L109.75 78.875L89.75 74.125L83 72.5H82V73L87.75 78.625L98.125 88L111.25 100.125L111.875 103.125L110.25 105.625L108.5 105.375L97 96.625L92.5 92.75L82.5 84.375H81.875V85.25L84.125 88.625L96.375 107L97 112.625L96.125 114.375L92.875 115.5L89.5 114.875L82.25 104.875L74.875 93.5L68.875 83.375L68.25 83.875L64.625 121.625L63 123.5L59.25 125L56.125 122.625L54.375 118.75Z"
                }
            }
        }
    }
    ShaderEffectSource {
        id: tex
        sourceItem: src
        hideSource: true
        smooth: true
        textureSize: Qt.size(Math.ceil(logo.width * 3), Math.ceil(logo.height * 3))
    }
    ShaderEffect {
        anchors.fill: parent
        property var source: tex
        property color tint: logo.color
        property real breath: logo.breath
        property real wobble: 0
        property real phase: 0
        property real hub: 0.76 * 18 / 125
        property real mask: logo.mask
        property real spin: logo.spin
        property real rot: 0
        property real aa: 1.2 / Math.max(8, logo.width)
        property real minLen: 0.12
        // each shard's axis in this item's uv space (logo drawn at 76% of the
        // box, hub at (64, 63)): base = midpoint of its two notches, then tip
        property vector4d l0: Qt.vector4d(0.4658, 0.5878, 0.2788, 0.8093)
        property vector4d l1: Qt.vector4d(0.4278, 0.5528, 0.1899, 0.6953)
        property vector4d l2: Qt.vector4d(0.4126, 0.508, 0.1109, 0.4901)
        property vector4d l3: Qt.vector4d(0.4111, 0.4403, 0.1694, 0.2819)
        property vector4d l4: Qt.vector4d(0.4536, 0.4016, 0.31, 0.1215)
        property vector4d l5: Qt.vector4d(0.5236, 0.3963, 0.5555, 0.1284)
        property vector4d l6: Qt.vector4d(0.5912, 0.4179, 0.747, 0.2021)
        property vector4d l7: Qt.vector4d(0.6231, 0.4863, 0.8686, 0.44)
        property vector4d l8: Qt.vector4d(0.611, 0.5399, 0.8686, 0.5897)
        property vector4d l9: Qt.vector4d(0.6091, 0.5939, 0.7812, 0.7592)
        property vector4d l10: Qt.vector4d(0.5692, 0.6269, 0.6953, 0.8124)
        property vector4d l11: Qt.vector4d(0.5087, 0.6125, 0.4711, 0.877)
        property vector4d cut: logo.cutR > 0
            ? Qt.vector4d(logo.cutX / logo.width, logo.cutY / logo.height, logo.cutR / logo.width, 0.9 / logo.width)
            : Qt.vector4d(0, 0, 0, 0)
        fragmentShader: Qt.resolvedUrl("shaders/amoeba.frag.qsb")
    }

    // ---- cycle: subtract, turn, give back -----------------------------------------
    SequentialAnimation {
        id: cycle
        onFinished: if (logo.active) cycle.start()
        NumberAnimation { target: logo; property: "mask"; from: 0; to: 1; duration: 420 / logo.speed; easing.type: Easing.OutCubic }
        PauseAnimation { duration: 1050 / logo.speed }
        ParallelAnimation {
            NumberAnimation { target: logo; property: "mask"; to: 0; duration: 520 / logo.speed; easing.type: Easing.InOutSine }
            SequentialAnimation {
                PauseAnimation { duration: 260 / logo.speed }
                NumberAnimation { target: logo; property: "breath"; to: 1.07; duration: 170 / logo.speed; easing.type: Easing.OutQuad }
                NumberAnimation { target: logo; property: "breath"; to: 1.0; duration: 260 / logo.speed; easing.type: Easing.InOutSine }
            }
        }
    }
    NumberAnimation on spin {
        running: cycle.running
        from: 0; to: 1; duration: 1500 / logo.speed; loops: Animation.Infinite
    }
}
