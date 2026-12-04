import QtQuick

// Design tokens. Warm Claude palette tuned for dark blurred glass; a light
// variant keeps it legible on light Plasma themes.
QtObject {
    property bool dark: true

    readonly property color ink: dark ? "#F6F2EA" : "#1E1B17"
    readonly property color ink2: dark ? Qt.rgba(0.965, 0.95, 0.918, 0.66) : Qt.rgba(0.12, 0.106, 0.09, 0.66)
    readonly property color ink3: dark ? Qt.rgba(0.965, 0.95, 0.918, 0.42) : Qt.rgba(0.12, 0.106, 0.09, 0.45)
    readonly property color hair: dark ? Qt.rgba(1, 1, 1, 0.075) : Qt.rgba(0, 0, 0, 0.08)
    readonly property color glass: dark ? Qt.rgba(1, 1, 1, 0.05) : Qt.rgba(1, 1, 1, 0.55)
    readonly property color glassHover: dark ? Qt.rgba(1, 1, 1, 0.085) : Qt.rgba(1, 1, 1, 0.75)
    readonly property color edge: dark ? Qt.rgba(1, 1, 1, 0.09) : Qt.rgba(0, 0, 0, 0.07)
    readonly property color sheen: dark ? Qt.rgba(1, 1, 1, 0.16) : Qt.rgba(1, 1, 1, 0.9)

    // ring hues: 5-hour, weekly, per-model
    readonly property color coral: "#E2714A"
    readonly property color coralHi: dark ? "#F7B08C" : "#E2714A"
    readonly property color sand: dark ? "#CDB48C" : "#B39468"
    readonly property color sandHi: dark ? "#F4E8D2" : "#D9C2A0"
    readonly property color lilac: "#8F7CF0"
    readonly property color lilacHi: "#CABFFF"

    readonly property color mint: dark ? "#6FCF9B" : "#23915A"
    readonly property color amber: dark ? "#F0B157" : "#A8640F"
    readonly property color red: dark ? "#FF6A5C" : "#D2382A"

    readonly property string sans: "Inter Variable"

    function ringColors(key) {
        if (key === "5h") return [coral, coralHi]
        if (key === "7d") return [sand, sandHi]
        return [lilac, lilacHi]
    }
}
