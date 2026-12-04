import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kcmutils as KCM
import org.kde.plasma.plasma5support as P5Support
import org.kde.kquickcontrols as KQC
import "logic.js" as L

KCM.SimpleKCM {
    id: page
    property alias cfg_cswapCommand: command.text
    property alias cfg_refreshSeconds: refresh.value
    property alias cfg_showRing: showRing.checked
    property alias cfg_showPercent: showPercent.checked
    property alias cfg_panelWindow: panelWindow.currentIndex
    property alias cfg_panelIconStyle: iconStyle.currentIndex
    property alias cfg_animateLogo: animateLogo.checked
    property alias cfg_barAccent: barAccent.checked
    property alias cfg_barColor: barColor.color
    property var cfg_hiddenAccounts: []
    property var cfg_hiddenAccountsDefault: []
    property alias cfg_showEmails: showEmails.checked
    property var cfg_accountLabels: []
    property var cfg_accountLabelsDefault: []

    // The accounts cswap knows, read once when the page opens.
    property var accounts: []
    property string loadError: ""

    function setShown(email, shown) {
        const list = (cfg_hiddenAccounts || []).filter(e => e !== email)
        if (!shown) list.push(email)
        cfg_hiddenAccounts = list
    }
    // accountLabels holds "email=label"; an empty label removes the entry
    function labelOf(email) {
        for (const e of (cfg_accountLabels || []))
            if (e.startsWith(email + "=")) return e.slice(email.length + 1)
        return ""
    }
    function setLabel(email, label) {
        const list = (cfg_accountLabels || []).filter(e => !e.startsWith(email + "="))
        if (label.trim() !== "") list.push(email + "=" + label)
        cfg_accountLabels = list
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
        QQC2.CheckBox { id: animateLogo; text: i18n("Animate the Claude logo") }
        QQC2.CheckBox { id: showRing; text: i18n("Usage ring around the icon") }
        QQC2.CheckBox { id: showPercent; text: i18n("Show usage percentage") }
        QQC2.ComboBox {
            id: panelWindow
            Kirigami.FormData.label: i18n("Panel shows:")
            model: [i18n("Highest of 5-hour and weekly"), i18n("5-hour window"), i18n("Weekly window")]
        }

        Item { Kirigami.FormData.isSection: true }

        QQC2.CheckBox {
            id: showEmails
            Kirigami.FormData.label: i18n("Popup:")
            text: i18n("Show account emails")
        }
        RowLayout {
            spacing: Kirigami.Units.smallSpacing
            QQC2.CheckBox {
                id: barAccent
                text: i18n("Colour the usage bars")
            }
            KQC.ColorButton {
                id: barColor
                enabled: barAccent.checked
                showAlphaChannel: false
                dialogTitle: i18n("Usage bar colour")
            }
        }
        QQC2.Label {
            text: i18n("Off: the bars fill vibrant, like the account names.")
            opacity: 0.7
            font: Kirigami.Theme.smallFont
        }

        ColumnLayout {
            Kirigami.FormData.label: i18n("Accounts:")
            Kirigami.FormData.labelAlignment: Qt.AlignTop
            spacing: Kirigami.Units.smallSpacing

            // per account: shown in the popup, and the label it goes by there
            // (empty = its name; for screen sharing)
            Repeater {
                model: page.accounts
                RowLayout {
                    required property var modelData
                    readonly property string email: modelData.email
                    spacing: Kirigami.Units.smallSpacing
                    QQC2.CheckBox {
                        checked: (page.cfg_hiddenAccounts || []).indexOf(parent.email) < 0
                        onToggled: page.setShown(parent.email, checked)
                        QQC2.ToolTip.text: i18n("Show in the popup")
                        QQC2.ToolTip.visible: hovered
                    }
                    QQC2.TextField {
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 9
                        placeholderText: L.displayName(parent.modelData, page.accounts)
                        // set once: a binding would rewrite the field while typing
                        Component.onCompleted: text = page.labelOf(parent.email)
                        onTextEdited: page.setLabel(parent.email, text)
                    }
                    QQC2.Label {
                        text: parent.email + (parent.modelData.active ? i18n("  (in use)") : "")
                        opacity: 0.7
                        elide: Text.ElideMiddle
                        Layout.maximumWidth: Kirigami.Units.gridUnit * 14
                    }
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
                text: i18n("Unticked accounts are left out of the popup; they stay signed in and switchable from cswap. The account in use always shows, and Switch to… only picks shown accounts. A label replaces the account's name in the popup, its tooltip and notices.")
                opacity: 0.7
                font: Kirigami.Theme.smallFont
            }
        }
    }
}
