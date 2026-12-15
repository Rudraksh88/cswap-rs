// The panel icon's status badge (as CompactRepresentation builds it): the
// amoeba with a hole cut for the dot, at panel sizes, on dark and light.
//   qml BadgeHarness.qml -- --out=O
import QtQuick
import QtQuick.Window
import "../com.rudraksh.cswap/contents/ui"

Window {
    id: win
    function arg(name, fallback) {
        for (const a of Qt.application.arguments)
            if (a.startsWith("--" + name + "=")) return a.slice(name.length + 3)
        return fallback
    }
    width: 300; height: 140
    visible: true
    color: "black"
    Column {
        Repeater {
            model: [["#202124", "#f2f2f2"], ["#e9e6e1", "#1e1b17"]]
            Rectangle {
                id: band
                required property var modelData
                width: 300; height: 70
                color: modelData[0]
                Row {
                    anchors.centerIn: parent
                    spacing: 30
                    Repeater {
                        model: [22, 32, 44]
                        // the tray cell (a px smaller than the icon box) clips
                        Item {
                            required property int modelData
                            width: modelData - 1; height: modelData - 1
                            clip: true
                        Item {
                            id: box
                            width: parent.modelData; height: parent.modelData
                            AnimatedLogo {
                                id: logo
                                readonly property real visual: box.width * 0.84 - 1.5
                                anchors.centerIn: parent
                                anchors.alignWhenCentered: false
                                width: Math.round(visual / 0.76); height: width
                                color: band.modelData[1]
                                animated: false
                                cutR: badge.width / 2 + badge.gap
                                cutX: badge.x + badge.width / 2 - x
                                cutY: badge.y + badge.height / 2 - y
                            }
                            Rectangle {
                                id: badge
                                readonly property real gap: 1
                                readonly property real inset: 1
                                width: Math.round(box.width * 0.26); height: width; radius: width / 2
                                anchors.right: parent.right; anchors.bottom: parent.bottom
                                anchors.rightMargin: inset; anchors.bottomMargin: inset
                                color: "#EF5350"
                            }
                        }
                        }
                    }
                }
            }
        }
    }
    Timer {
        interval: 700; running: true
        onTriggered: win.contentItem.grabToImage(r => { r.saveToFile(win.arg("out", "/tmp/badge.png")); Qt.quit() })
    }
}
