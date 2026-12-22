import Quickshell
import Quickshell.Io
import QtQuick

// Native DarkShadow card. Sensors run only while the control center is open.
Rectangle {
    id: zen
    property var tones
    property bool active: false
    property string helper: "/usr/local/bin/zenflow-shell"
    property var telemetry: ({})
    readonly property bool available: telemetry.available === true
    readonly property bool busy: telemetry.busy === true
    readonly property bool turboAvailable: telemetry.turbo_available === true
    signal actionRequested()
    visible: available
    height: body.implicitHeight + 28
    radius: Look.sq ? 0 : 28
    color: tones.card

    function label(mode) {
        return ({ chill: "Chill", active: "Active", turbo: "Turbo", auto: "Auto" })[mode] || "—"
    }
    function number(value, unit) {
        return value === null || value === undefined || !isFinite(value) ? "—" : Math.round(value) + unit
    }
    function refresh() { if (active && !sensors.running) sensors.running = true }
    function launch(action, mode) {
        if (busy) return
        actionRequested()
        Quickshell.execDetached(mode ? [helper, action, mode] : [helper, action])
    }
    onActiveChanged: if (active) refresh()
    Component.onCompleted: refresh()
    Timer { interval: 3000; running: zen.active; repeat: true; onTriggered: zen.refresh() }
    Process {
        id: sensors
        command: [zen.helper, "state"]
        stdout: StdioCollector {
            onStreamFinished: {
                try { zen.telemetry = JSON.parse(text) }
                catch (error) { zen.telemetry = Object.assign({}, zen.telemetry, { error: "Не удалось обновить датчики" }) }
            }
        }
    }

    Column {
        id: body
        x: 14; y: 14; width: parent.width - 28
        spacing: 10
        Row {
            width: parent.width; height: 30
            spacing: 9
            MIcon { name: "speed"; glyph: "󰓅"; size: 23; color: zen.tones.primary; anchors.verticalCenter: parent.verticalCenter }
            Text { text: "Zenflow"; color: zen.tones.fg; font.family: Fonts.main; font.pixelSize: 16; font.weight: Font.DemiBold; anchors.verticalCenter: parent.verticalCenter }
            Item { width: Math.max(0, parent.width - 23 - 64 - modeBadge.width - 32 - 4 * parent.spacing); height: 1 }
            Rectangle {
                id: modeBadge
                width: modeName.implicitWidth + 18; height: 26; radius: Look.sq ? 0 : 13
                color: zen.tones.container
                anchors.verticalCenter: parent.verticalCenter
                Text { id: modeName; anchors.centerIn: parent
                    text: zen.busy ? "Применение…" : zen.label(zen.telemetry.observed_mode)
                    color: zen.tones.inkContainer; font.family: Fonts.main; font.pixelSize: 11; font.weight: Font.Medium }
            }
            Rectangle {
                width: 30; height: 30; radius: Look.sq ? 0 : 15
                color: panelMouse.containsMouse ? zen.tones.cardHi : "transparent"
                MIcon { anchors.centerIn: parent; name: "open_in_new"; glyph: "↗"; size: 17; color: zen.tones.dim }
                MouseArea { id: panelMouse; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; enabled: !zen.busy; onClicked: zen.launch("panel", "") }
            }
        }
        Row {
            width: parent.width; spacing: 8
            Repeater {
                model: [
                    { title: "CPU", value: zen.number(zen.telemetry.cpu_temp_c, "°"), icon: "memory", glyph: "" },
                    { title: "GPU", value: zen.number(zen.telemetry.gpu_temp_c, "°"), icon: "videogame_asset", glyph: "󰢮" },
                    { title: "Питание GPU", value: zen.number(zen.telemetry.gpu_power_w, "") + " / " + zen.number(zen.telemetry.gpu_limit_w, " Вт"), icon: "bolt", glyph: "" }
                ]
                delegate: Rectangle {
                    required property var modelData
                    width: (body.width - 16) / 3; height: 46; radius: Look.sq ? 0 : 14; color: zen.tones.cardHi
                    Column { anchors.centerIn: parent; spacing: 2
                        Text { text: modelData.title; color: zen.tones.dim; font.family: Fonts.main; font.pixelSize: 10; anchors.horizontalCenter: parent.horizontalCenter }
                        Text { text: modelData.value; color: zen.tones.fg; font.family: Fonts.numbers; font.pixelSize: 13; font.weight: Font.Medium; anchors.horizontalCenter: parent.horizontalCenter }
                    }
                }
            }
        }
        Row {
            width: parent.width; spacing: 6
            Repeater {
                model: [{ key: "chill", name: "Chill", icon: "eco", glyph: "󰌪" },
                        { key: "active", name: "Active", icon: "balance", glyph: "" },
                        { key: "turbo", name: "Turbo", icon: "bolt", glyph: "" },
                        { key: "auto", name: "Auto ↗", icon: "auto_awesome", glyph: "󰁨" }]
                delegate: Rectangle {
                    required property var modelData
                    readonly property bool selectable: modelData.key !== "turbo" || zen.turboAvailable
                    readonly property bool selected: selectable && zen.telemetry.configured_mode === modelData.key
                    width: (body.width - 18) / 4; height: 40
                    radius: Look.sq ? 0 : (modeMouse.pressed ? 12 : 20)
                    color: selected ? zen.tones.primary : (modeMouse.containsMouse ? zen.tones.cardHi : zen.tones.surface)
                    opacity: zen.busy || !selectable ? 0.55 : 1
                    Behavior on color { ColorAnimation { duration: 160 } }
                    Behavior on radius { NumberAnimation { duration: 160 } }
                    Text { anchors.centerIn: parent; text: modelData.name; color: parent.selected ? zen.tones.inkPrimary : zen.tones.fg
                        font.family: Fonts.main; font.pixelSize: 12; font.weight: Font.Medium }
                    MouseArea { id: modeMouse; anchors.fill: parent; hoverEnabled: true; enabled: !zen.busy && parent.selectable; cursorShape: Qt.PointingHandCursor
                        onClicked: { Sfx.play("click"); zen.launch("apply", modelData.key) } }
                }
            }
        }
        Text {
            width: parent.width
            text: zen.busy ? "Ожидание системного подтверждения…" : (zen.telemetry.configured_mode === "auto"
                ? (zen.telemetry.auto_running ? "Auto работает · " + zen.label(zen.telemetry.observed_mode) : "Auto на паузе · открой панель ↗")
                : (zen.telemetry.observed_mode === zen.telemetry.configured_mode && zen.telemetry.observed_mode
                    ? "CPU и GPU · профиль подтверждён"
                    : (zen.telemetry.observed_mode ? "Фактически " + zen.label(zen.telemetry.observed_mode) + " · выбран " + zen.label(zen.telemetry.configured_mode) : "Настройки отличаются от выбранного профиля")))
            color: zen.tones.dim; font.family: Fonts.main; font.pixelSize: 11; elide: Text.ElideRight
            MouseArea { anchors.fill: parent; enabled: !zen.busy; cursorShape: Qt.PointingHandCursor; onClicked: zen.launch("panel", "") }
        }
        Text {
            width: parent.width; visible: !zen.turboAvailable
            text: "Turbo недоступен · " + (zen.telemetry.turbo_reason || "Допуск не подтверждён") + " · Нажми 3 в системной панели"
            color: zen.tones.dim; font.family: Fonts.main; font.pixelSize: 11
            wrapMode: Text.Wrap
        }
        Text {
            width: parent.width; visible: text !== ""
            text: zen.telemetry.error || ""; color: zen.tones.fg; font.family: Fonts.main; font.pixelSize: 11
            wrapMode: Text.Wrap; maximumLineCount: 3; elide: Text.ElideRight
        }
    }
}
