import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Ui

BarWidget {
  id: root
  moduleName: "shriar.watchaudio"

  property string micState: "off"
  readonly property bool watchActive: root.micState !== "off"

  readonly property string statePath: (Quickshell.env("XDG_STATE_HOME")
    || ((Quickshell.env("HOME") || "/home/shriar") + "/.local/state"))
    + "/watchaudio/state.json"

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  function applyState() {
    var parsed = null
    try {
      parsed = JSON.parse(stateFile.text())
    } catch (e) {
      parsed = null
    }
    root.micState = parsed && typeof parsed.state === "string" ? parsed.state : "off"
  }

  function toggleWatchAudio() {
    if (root.bar)
      root.bar.run((Quickshell.env("HOME") || "/home/shriar") + "/.local/bin/watchaudio toggle")
  }

  FileView {
    id: stateFile
    path: root.statePath
    watchChanges: true
    atomicWrites: true
    printErrors: false
    onLoaded: root.applyState()
    onLoadFailed: root.micState = "off"
    onFileChanged: reload()
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.micState === "off" ? "󰍭" : "󰍬"
    active: root.watchActive
    slotSize: Style.bar.statusSlot
    tooltipText: root.micState === "active"
      ? strings.t("tooltip.active")
      : (root.micState === "ringing" ? strings.t("tooltip.ringing") : strings.t("tooltip.off"))
    onPressed: root.toggleWatchAudio()
  }
}
