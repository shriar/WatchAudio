#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/watchaudio"

systemctl --user disable --now watchaudio.service >/dev/null 2>&1 || true

rm -f "$BIN" \
  "$PREFIX/share/applications/watchaudio.desktop" \
  "$PREFIX/share/icons/hicolor/scalable/apps/watchaudio.svg" \
  "$HOME/.config/systemd/user/watchaudio.service" \
  "$HOME/.config/systemd/user/default.target.wants/watchaudio.service"
rm -rf "$HOME/.config/omarchy/plugins/shriar.watchaudio"
systemctl --user daemon-reload >/dev/null 2>&1 || true
systemctl --user reset-failed watchaudio.service >/dev/null 2>&1 || true

echo "WatchAudio uninstalled. Config kept at ${XDG_CONFIG_HOME:-$HOME/.config}/watchaudio"
echo "Remove the 'shriar.watchaudio' entry from ~/.config/omarchy/shell.json if it is still listed."
