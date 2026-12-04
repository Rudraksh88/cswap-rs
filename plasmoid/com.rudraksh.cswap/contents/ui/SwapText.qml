import QtQuick
import QtQuick.Window

// A hint line (MenuLabel, hint) that changes its text with animate-text's
// "blur-out-up" (~/.claude/skills/animate-text, assets/effects/blur-out-up.json,
// at the site's runtime: durations x0.72, travel x0.58):
//   per word, exit before enter;
//   exit:  opacity 1 -> 0, y 0 -> -8.1 px, blur 0 -> 8 px, 346 ms,
//          17 ms stagger, cubic-bezier(0.64, 0, 0.78, 0);
//   then a 35 ms micro delay and the new words;
//   enter: opacity 0 -> 1, y 5.8 -> 0 px, blur 6 -> 0 px, 403 ms,
//          20 ms stagger, cubic-bezier(0.22, 1, 0.36, 1).
// Only the words after the leading words the two texts share animate
// ("2 accounts · updated 3m ago" -> "… 4m ago" moves "3m ago"); a text with
// nothing in common ("Now using Rinku") swaps the whole line.
// A change that lands mid-swap waits for the swap to finish, then the line
// swaps to the latest text. Text wider than `maxWidth` swaps as one elided
// unit instead of word by word.
// Qt Quick animations only advance while their window renders; the popup
// starts hidden, so a swap started then froze its words at opacity 0 (the
// Timers ran on). While the window is hidden the line changes at once, and
// every show or hide settles it on its final text.
Item {
    id: swap
    property string text
    property real pt: 10
    property real maxWidth: 1e6

    // on screen, and what it should become
    property string shown: ""
    property string pending: ""
    // 0 idle, 1 exiting, 2 entering
    property int phase: 0
    // leading words shared by the old and new text: they stay still
    property int keep: 0
    readonly property bool live: Window.window !== null && Window.window.visible
    // every word to rest: fully shown, not moved, not blurred
    signal reset()
    // every word on the line plays the enter
    signal entering()

    readonly property bool whole: measure.implicitWidth > maxWidth
    readonly property var units: {
        if (whole) return [shown]
        const w = shown.split(/\s+/).filter(x => x !== "")
        return w.map((x, i) => i < w.length - 1 ? x + " " : x)
    }

    readonly property int exitDuration: 346
    readonly property int exitStagger: 17
    readonly property int enterDuration: 403
    readonly property int enterStagger: 20
    readonly property int microDelay: 35

    implicitWidth: Math.min(row.implicitWidth, maxWidth)
    implicitHeight: measure.implicitHeight
    baselineOffset: measure.baselineOffset

    function settle() {
        exitTimer.stop()
        enterTimer.stop()
        phase = 0
        shown = pending
        reset()
    }
    onLiveChanged: settle()

    function words(t) { return t.split(/\s+/).filter(x => x !== "") }
    function shared(a, b) {
        const x = words(a), y = words(b)
        let k = 0
        while (k < x.length && k < y.length && x[k] === y[k]) k++
        return k
    }

    function advance() {
        if (pending === shown) { phase = 0; return }
        if (!live) { settle(); return }
        // a whole (elided) line has no words to keep
        keep = whole || pendingMeasure.implicitWidth > maxWidth ? 0 : shared(shown, pending)
        phase = 1
        exitTimer.interval = exitDuration + Math.max(0, units.length - keep - 1) * exitStagger + microDelay
        exitTimer.restart()
    }
    onTextChanged: {
        pending = text
        if (phase === 0) advance()
    }
    Component.onCompleted: { shown = text; pending = text }

    Timer {
        id: exitTimer
        onTriggered: {
            swap.phase = 2
            // New text rebuilds the words; text that came back to what was
            // shown (a quick "Updating…" and back) keeps the faded-out words,
            // so the enter is started on whatever words the line now has.
            swap.shown = swap.pending
            swap.entering()
            enterTimer.interval = swap.enterDuration + Math.max(0, swap.units.length - swap.keep - 1) * swap.enterStagger
            enterTimer.restart()
        }
    }
    Timer {
        id: enterTimer
        onTriggered: { swap.phase = 0; swap.advance() }
    }

    // measures the whole line (font, tracking, baseline), now and next
    MenuLabel {
        id: measure
        visible: false
        hint: true
        pt: swap.pt
        text: swap.shown
    }
    MenuLabel {
        id: pendingMeasure
        visible: false
        hint: true
        pt: swap.pt
        text: swap.pending
    }

    Row {
        id: row
        Repeater {
            model: swap.units
            MenuLabel {
                id: word
                required property string modelData
                required property int index
                property real outP: 0      // exit progress
                property real inP: 1       // enter progress
                hint: true
                pt: swap.pt
                text: modelData
                width: swap.whole ? swap.maxWidth : implicitWidth
                elide: swap.whole ? Text.ElideRight : Text.ElideNone
                opacity: (1 - outP) * inP
                blurPx: 8 * outP + 6 * (1 - inP)
                transform: Translate { y: -8.12 * word.outP + 5.8 * (1 - word.inP) }

                SequentialAnimation {
                    id: exitAnim
                    PauseAnimation { duration: Math.max(0, word.index - swap.keep) * swap.exitStagger }
                    NumberAnimation {
                        target: word; property: "outP"; to: 1
                        duration: swap.exitDuration
                        easing.type: Easing.BezierSpline
                        easing.bezierCurve: [0.64, 0, 0.78, 0, 1, 1]
                    }
                }
                SequentialAnimation {
                    id: enterAnim
                    PauseAnimation { duration: Math.max(0, word.index - swap.keep) * swap.enterStagger }
                    NumberAnimation {
                        target: word; property: "inP"; from: 0; to: 1
                        duration: swap.enterDuration
                        easing.type: Easing.BezierSpline
                        easing.bezierCurve: [0.22, 1, 0.36, 1, 1, 1]
                    }
                }
                Connections {
                    target: swap
                    function onPhaseChanged() {
                        if (swap.phase === 1 && word.index >= swap.keep) exitAnim.start()
                    }
                    function onReset() {
                        exitAnim.stop()
                        enterAnim.stop()
                        word.outP = 0
                        word.inP = 1
                    }
                    function onEntering() {
                        exitAnim.stop()
                        word.outP = 0
                        if (word.index < swap.keep) { word.inP = 1; return }
                        word.inP = 0
                        enterAnim.restart()
                    }
                }
            }
        }
    }
}
