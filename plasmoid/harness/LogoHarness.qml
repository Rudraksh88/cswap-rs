// Static frames of AnimatedLogo: qml LogoHarness.qml -- --out=PNG
import QtQuick
import QtQuick.Window
import "../com.rudraksh.cswap/contents/ui"

Window {
    id: win
    width: 8 * 110; height: 3 * 130; visible: true; color: "#faf8f4"
    function arg(n, d) { for (const a of Qt.application.arguments) if (a.startsWith("--" + n + "=")) return a.slice(n.length + 3); return d }
    readonly property var frames: [
        // breath, wobble, phase, mask, spin, label
        [1.0, 0, 0, 0, 0, "rest"], [0.6, 0.3, 0.5, 0, 0, "gather"], [0.15, 0.32, 1, 0, 0, "blob"], [0.45, 0.32, 1.5, 0, 0, "regrow"],
        [1.13, 0.32, 2, 0, 0, "overshoot"], [1.0, 0.2, 2.6, 0, 0, "settle"], [1.0, 0, 0, 0.25, 0, "mask .25"], [1.0, 0, 0, 0.45, 0.2, "mask .45"],
        [1.0, 0, 0, 0.6, 0.4, "mask .6"], [1.0, 0, 0, 0.8, 0.6, "mask .8"], [1.0, 0, 0, 1.0, 0.8, "ring"], [1.0, 0, 0, 1.0, 0.3, "ring 2"],
        [0.3, 0.3, 4, 0, 0, "blob b"], [0.8, 0.32, 3, 0, 0, "mid b"], [1.13, 0.32, 5, 0, 0, "over b"], [1.0, 0, 0, 0.35, 0.7, "retreat"]
    ]
    Grid {
        x: 10; y: 10; columns: 8; spacing: 14
        Repeater {
            model: win.frames
            Column {
                required property var modelData
                spacing: 2
                AnimatedLogo {
                    width: 96; height: 96
                    breath: modelData[0]; wobble: modelData[1]; phase: modelData[2]; mask: modelData[3]; spin: modelData[4]
                }
                Text { text: modelData[5]; font.pixelSize: 11; color: "#666"; anchors.horizontalCenter: parent.horizontalCenter }
            }
        }
    }
    Timer { running: true; interval: 1200; onTriggered: win.contentItem.grabToImage(r => { r.saveToFile(win.arg("out", "/tmp/logo.png")); Qt.quit() }) }
}
