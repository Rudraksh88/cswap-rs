import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kcmutils as KCM
import org.kde.plasma.plasma5support as P5Support
import "logic.js" as L

KCM.SimpleKCM {
    id: page
    property alias cfg_cswapCommand: command.text
    property alias cfg_refreshSeconds: refresh.value
    property alias cfg_showRing: showRing.checked
    property alias cfg_showPercent: showPercent.checked
    property alias cfg_panelWindow: panelWindow.currentIndex
    property alias cfg_panelIconStyle: iconStyle.currentIndex
    property var cfg_hiddenAccounts: []
    property var cfg_hiddenAccountsDefault: []

    // The accounts cswap knows, read once when the page opens.
    property var accounts: []
    property string loadError: ""

    function setShown(email, shown) {
        const list = (cfg_hiddenAccounts || []).filter(e => e !== email)
        if (!shown) list.push(email)
        cfg_hiddenAccounts = list
    }

    P5Support.DataSource {
        id: exec
        engine: "executable"
        connectedSources: []
        onNewData: (source, data) => {
            disconnectSource(source)
            try {
                const parsed = JSON.parse(data["stdout"] || "")
                if (parsed.error) page.loadError = parsed.error.message
                else page.accounts = parsed.accounts || []
            } catch (e) {
                page.loadError = ((data["stderr"] || "").trim().split("\n").pop()) || "cswap gave no account list"
            }
        }
    }
    Component.onCompleted: exec.connectSource((cfg_cswapCommand || "cswap") + " list --json --no-fetch #config")

    Kirigami.FormLayout {
        QQC2.TextField {
            id: command
            Kirigami.FormData.label: i18n("cswap command:")
            placeholderText: "cswap"
        }
        RowLayout {
            Kirigami.FormData.label: i18n("Check every:")
            QQC2.SpinBox { id: refresh; from: 15; to: 3600; stepSize: 15 }
            QQC2.Label { text: i18n("seconds (cswap's poll plan decides when usage is fetched)"); opacity: 0.7 }
        }

        Item { Kirigami.FormData.isSection: true }

        QQC2.ComboBox {
            id: iconStyle
            Kirigami.FormData.label: i18n("Panel icon:")
            model: [i18n("Panel text colour"), i18n("Claude coral")]
        }
        QQC2.CheckBox { id: showRing; text: i18n("Usage ring around the icon") }
        QQC2.CheckBox { id: showPercent; text: i18n("Show usage percentage") }
        QQC2.ComboBox {
            id: panelWindow
            Kirigami.FormData.label: i18n("Panel shows:")
            model: [i18n("Highest of 5-hour and weekly"), i18n("5-hour window"), i18n("Weekly window")]
        }

        Item { Kirigami.FormData.isSection: true }

        ColumnLayout {
            Kirigami.FormData.label: i18n("Show in popup:")
            Kirigami.FormData.labelAlignment: Qt.AlignTop
            spacing: Kirigami.Units.smallSpacing

            Repeater {
                model: page.accounts
                QQC2.CheckBox {
                    required property var modelData
                    readonly property string email: modelData.email
                    text: L.displayName(modelData, page.accounts) + "  (" + email + ")"
                        + (modelData.active ? i18n(", in use") : "")
                    checked: (page.cfg_hiddenAccounts || []).indexOf(email) < 0
                    onToggled: page.setShown(email, checked)
                }
            }
            QQC2.Label {
                visible: page.accounts.length === 0
                text: page.loadError !== "" ? page.loadError : i18n("Reading accounts…")
                opacity: 0.7
            }
            QQC2.Label {
                visible: page.accounts.length > 0
                Layout.maximumWidth: Kirigami.Units.gridUnit * 22
                wrapMode: Text.WordWrap
                text: i18n("Hidden accounts stay signed in and switchable from cswap. The account in use always shows, and Switch to… only picks shown accounts.")
                opacity: 0.7
                font: Kirigami.Theme.smallFont
            }
        }
    }
}
