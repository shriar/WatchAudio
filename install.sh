#!/usr/bin/env bash
set -euo pipefail

APP_NAME="WatchAudio"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/scalable/apps"

if [[ "$PREFIX" == "/usr" || "$PREFIX" == "/usr/local" ]]; then
  UNIT_DIR="$PREFIX/lib/systemd/user"
  SUDO="sudo"
else
  UNIT_DIR="$HOME/.config/systemd/user"
  SUDO=""
fi

say() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

PKG_MGR=""
if command -v pacman >/dev/null 2>&1; then PKG_MGR=pacman
elif command -v apt-get >/dev/null 2>&1; then PKG_MGR=apt
elif command -v dnf >/dev/null 2>&1; then PKG_MGR=dnf
fi

install_deps() {
  local need=0
  command -v pkg-config >/dev/null 2>&1 || need=1
  pkg-config --exists gtk4 2>/dev/null || need=1
  pkg-config --exists sbc 2>/dev/null || need=1
  command -v cc >/dev/null 2>&1 || need=1
  command -v ar >/dev/null 2>&1 || need=1
  [[ $need -eq 0 ]] && return 0

  say "Installing build/runtime dependencies…"
  case "$PKG_MGR" in
    pacman)
      if ! command -v cargo >/dev/null 2>&1; then
        sudo pacman -S --needed --noconfirm base-devel rust pkgconf sbc gtk4 bluez bluez-utils pipewire pipewire-pulse wireplumber
      else
        sudo pacman -S --needed --noconfirm base-devel pkgconf sbc gtk4 bluez bluez-utils pipewire pipewire-pulse wireplumber
      fi
      ;;
    apt)
      sudo apt-get update
      sudo apt-get install -y build-essential pkg-config libsbc-dev libgtk-4-dev libglib2.0-dev libcairo2-dev libpango1.0-dev libgdk-pixbuf-2.0-dev bluez pipewire pipewire-pulse wireplumber
      command -v cargo >/dev/null 2>&1 || die "Rust 1.92+ is required. Install cargo/rust via rustup (https://rustup.rs) and rerun."
      ;;
    dnf)
      sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config sbc-devel gtk4-devel bluez bluez-utils pipewire pipewire-pulseaudio wireplumber
      command -v cargo >/dev/null 2>&1 || die "Rust 1.92+ is required. Install cargo/rust via rustup (https://rustup.rs) and rerun."
      ;;
    *)
      echo "Unknown package manager. Please install: gtk4 dev, sbc dev, gcc, pkg-config, cargo/rust (1.92+), bluez, bluez-utils, pipewire, pipewire-pulse, wireplumber."
      ;;
  esac
}

ensure_rust() {
  if ! command -v cargo >/dev/null 2>&1; then
    if command -v rustup >/dev/null 2>&1; then
      :
    else
      say "Installing Rust toolchain via rustup…"
      curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    fi
    # shellcheck disable=SC1091
    [[ -f "$HOME/.cargo/env" ]] && source "$HOME/.cargo/env"
  fi
  command -v cargo >/dev/null 2>&1 || die "cargo not found. Install Rust 1.92+ and rerun."
}

ensure_cc() {
  command -v cc >/dev/null 2>&1 || die "C compiler not found. Install gcc/base-devel and rerun."
}

install_deps
ensure_rust
ensure_cc

say "Building WatchAudio (release)…"
cd "$SCRIPT_DIR"
cargo build --release

say "Installing binary and desktop assets into $PREFIX…"
if [[ -n "$SUDO" ]]; then
  $SUDO install -d "$BIN_DIR" "$APP_DIR" "$ICON_DIR" "$UNIT_DIR"
  $SUDO install -m755 target/release/watchaudio "$BIN_DIR/watchaudio"
  $SUDO install -m644 data/watchaudio.desktop "$APP_DIR/watchaudio.desktop"
  $SUDO install -m644 data/watchaudio.svg "$ICON_DIR/watchaudio.svg"
  sed "s|@BIN@|$BIN_DIR/watchaudio|g" data/watchaudio.service.in | $SUDO tee "$UNIT_DIR/watchaudio.service" >/dev/null
  $SUDO chmod 644 "$UNIT_DIR/watchaudio.service"
else
  install -d "$BIN_DIR" "$APP_DIR" "$ICON_DIR" "$UNIT_DIR"
  install -m755 target/release/watchaudio "$BIN_DIR/watchaudio"
  install -m644 data/watchaudio.desktop "$APP_DIR/watchaudio.desktop"
  install -m644 data/watchaudio.svg "$ICON_DIR/watchaudio.svg"
  sed "s|@BIN@|$BIN_DIR/watchaudio|g" data/watchaudio.service.in > "$UNIT_DIR/watchaudio.service"
  chmod 644 "$UNIT_DIR/watchaudio.service"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

systemctl --user daemon-reload >/dev/null 2>&1 || true

if [[ -d "$HOME/.config/omarchy" ]]; then
  say "Installing Omarchy bar icon…"
  "$BIN_DIR/watchaudio" setup-omarchy || true
fi

cat <<EOF

WatchAudio installed.

  App window : $BIN_DIR/watchaudio gui   (also in your app launcher)
  CLI        : $BIN_DIR/watchaudio on|off|toggle|status
  Service    : systemctl --user status watchaudio.service
  Logs       : journalctl --user -u watchaudio.service -f

Caller name and watch device are configured in the app window.
EOF
