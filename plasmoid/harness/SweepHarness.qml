// Sweep frames of AnimatedLogo at large size: qml SweepHarness.qml -- --out=PNG
import QtQuick
import QtQuick.Window
import "../com.rudraksh.cswap/contents/ui"

Window {
    id: win
    width: 6 * 250; height: 2 * 250 * 2; visible: true; color: "#111"
    function arg(n, d) { for (const a of Qt.application.arguments) if (a.startsWith("--" + n + "=")) return a.slice(n.length + 3); return d }
    readonly property var masks: [[0.2,0],[0.5,0],[1,0],[1,0.1],[1,0.2],[1,0.3],[1,0.45],[1,0.6],[1,0.75],[1,0.9],[0.5,0.95],[0.15,1.0]]
    Column {
        Repeater {
            model: 2
            Rectangle {
                required property int index
                width: win.width; height: 500
                color: index === 0 ? "#111111" : "#faf8f4"
                Grid {
                    columns: 6; spacing: 10; x: 5; y: 5
                    Repeater {
                        model: win.masks
                        AnimatedLogo {
                            required property var modelData
                            width: 240; height: 240
                            mask: modelData[0]; spin: modelData[1]
                            color: index === 0 ? "#ffffff" : "#D97757"
                        }
                    }
                }
            }
        }
    }
    Timer { running: true; interval: 1500; onTriggered: win.contentItem.grabToImage(r => { r.saveToFile(win.arg("out", "/tmp/sweep.png")); Qt.quit() }) }
}
