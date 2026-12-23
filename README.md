# WatchAudio

Turn a Bluetooth watch into your Linux PC's **microphone and speaker**.

WatchAudio is a small native Rust + GTK4 app that acts as a Bluetooth HFP Audio Gateway for your watch: it rings the watch, opens a 16 kHz mSBC audio link when you answer, and exposes two virtual audio devices on your PC:

- **Watch Mic** — microphone source
- **Watch Speaker** — playback sink

Built and tested with the **CMF Watch Pro 2** on Arch/Omarchy (BlueZ 5.88 + PipeWire), with a generic Linux installer for other distributions.

![WatchAudio window](docs/screenshot.png)

## Features

- Small, clean desktop window with live status (Off / Ringing / Active)
- One-click **Start / Stop** link (rings the watch; answer on the watch to start)
- **Watch Speaker** routing switch
- **Watch selector** — chooses from paired Bluetooth devices exposing HFP
- **Editable caller name** shown on the watch when ringing
  - defaults to your computer's hostname (e.g. `asusOmarchy`)
- Silent operation — **no desktop notifications**, **no keyboard shortcut**
- Optional **Omarchy/Quickshell bar icon** — click to link/unlink, shows off/ringing/active state
- systemd user service + CLI
- Rust single binary; no Python runtime required

## Requirements

- Linux with BlueZ (`bluetoothd`, `bluetoothctl`, `busctl`)
- PipeWire (or PulseAudio) with `pactl`
- systemd user session
- GTK4, `libsbc`
- A paired HFP-capable watch (tested with CMF Watch Pro 2)

Build dependencies: Rust 1.92+, C compiler, `ar`, `pkg-config`, GTK4 and libsbc headers.

### Arch / Omarchy

```sh
sudo pacman -S --needed base-devel rust pkgconf sbc gtk4 bluez bluez-utils pipewire pipewire-pulse wireplumber
```

An Arch `PKGBUILD` is included in [`packaging/PKGBUILD`](packaging/PKGBUILD).

### Debian / Ubuntu

```sh
sudo apt install build-essential pkg-config libsbc-dev libgtk-4-dev libglib2.0-dev \
  libcairo2-dev libpango1.0-dev libgdk-pixbuf-2.0-dev bluez \
  pipewire pipewire-pulse wireplumber
# plus Rust 1.92+ from rustup.rs
```

### Fedora

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config sbc-devel gtk4-devel \
  bluez bluez-utils pipewire pipewire-pulseaudio wireplumber
# plus Rust 1.92+ from rustup.rs
```

## Install

```sh
git clone https://github.com/shriar/WatchAudio.git
cd WatchAudio
./install.sh
```

The installer:

1. installs missing build/runtime dependencies (pacman/apt/dnf),
2. builds the release binary,
3. installs `watchaudio`, the `.desktop` entry, icon, and systemd user unit,
4. installs the Omarchy bar icon if `~/.config/omarchy` exists.

Installed user files:

- `~/.local/bin/watchaudio`
- `~/.local/share/applications/watchaudio.desktop`
- `~/.local/share/icons/hicolor/scalable/apps/watchaudio.svg`
- `~/.config/systemd/user/watchaudio.service`
- `~/.config/omarchy/plugins/shriar.watchaudio/` and an entry in `~/.config/omarchy/shell.json`

Uninstall with `./uninstall.sh`.

## Usage

- Open **WatchAudio** from your app launcher, or run `watchaudio`.
- Make sure your watch is paired with the PC over Bluetooth.
- Click **Start WatchAudio** (or the top-bar microphone icon on Omarchy).
- Answer the incoming call on your watch.
- The watch microphone becomes the `Watch Mic` source; toggle **Watch Speaker** to route output to the watch.
- Click **Stop WatchAudio** (or the bar icon again) to stop; your previous default source/sink is restored.

### CLI

```sh
watchaudio on | off | toggle
watchaudio status
watchaudio gui
watchaudio setup-omarchy   # reinstall/refresh the bar icon
```

### Configuration

`~/.config/watchaudio/config.json`:

```json
{
  "watch_addr": "3C:B0:ED:44:35:A2",
  "caller_name": "asusOmarchy"
}
```

Both fields can be edited in the app. The caller name is what appears on the watch as the incoming caller.

## How it works

1. WatchAudio creates a FIFO-backed PipeWire/PulseAudio source `watch_mic` and sink `watch_speaker`.
2. It asks BlueZ to release the watch's HFP profile from WirePlumber and connects to the watch's RFCOMM HFP channel.
3. It performs the HFP Audio Gateway handshake, negotiates mSBC, and rings the watch with `RING` / `+CLIP: "<caller name>",129`.
4. When answered on the watch, it opens an eSCO link, decodes the watch microphone with mSBC into `Watch Mic`, and encodes audio written to `Watch Speaker` back to the watch.
5. On stop/hang-up, it unloads the virtual devices, restores the previous default audio devices, and returns the HFP profile to WirePlumber.

## Status

Early release `v0.1.0`, focused on **Watch Mic + Watch Speaker**. Tested with CMF Watch Pro 2 / BlueZ 5.88 / PipeWire on Arch/Omarchy. Other HFP + mSBC watches may work, but are not guaranteed.

## License

MIT — see [LICENSE](LICENSE).
