// README media: the amoeba, large, breathing for a while, recorded to PNG
// frames named f<NNNN>_<ms>.png (<ms> is the time since launch, so a GIF can
// keep real timing). Quits when done.
//   qml HeroHarness.qml -- --dir=D [--size=180] [--pad=40] [--bg=#16171b]
//     [--color=#D97757] [--on=500] [--off=2600] [--cycle=1000] [--ms=4200] [--dt=33]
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
    readonly property int size: Number(arg("size", "180"))
    readonly property int pad: Number(arg("pad", "40"))
    width: size + pad * 2
    height: size + pad * 2
    visible: true
    color: arg("bg", "#16171b")
    // grabToImage leaves out the window's clear colour; paint it as an item
    Rectangle { anchors.fill: parent; color: win.color }

    AnimatedLogo {
        id: logo
        x: win.pad; y: win.pad
        width: win.size; height: win.size
        color: win.arg("color", "#D97757")
        cycleMs: Number(win.arg("cycle", "1000"))
    }

    readonly property double t0: Date.now()
    property int frame: 0
    Timer { interval: Number(win.arg("on", "500")); running: true; onTriggered: logo.breathing = true }
    Timer { interval: Number(win.arg("off", "2600")); running: true; onTriggered: logo.breathing = false }
    Timer {
        interval: Number(win.arg("dt", "33")); running: true; repeat: true
        onTriggered: {
            const ms = Date.now() - win.t0
            if (ms > Number(win.arg("ms", "4200"))) { Qt.quit(); return }
            const name = "/f" + String(win.frame++).padStart(4, "0") + "_" + ms + ".png"
            win.contentItem.grabToImage(r => r.saveToFile(win.arg("dir", "/tmp") + name))
        }
    }
}
