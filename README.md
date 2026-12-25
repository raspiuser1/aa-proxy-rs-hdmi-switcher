# aa-proxy-rs HDMI Switcher (Video, Mixed/Solo Audio, Pointer Bridge & DHU Switch)

An extension for `aa-proxy-rs` running on a Raspberry Pi that lets you switch live between Android Auto (e.g., Google Maps and Spotify from your phone) and an HDMI source (such as the Raspberry Pi desktop or an external mini-PC) via a USB HDMI capture dongle. It includes **mixed audio**, **standalone (solo) audio with automatic `AUDIO_FOCUS` negotiation**, **touch-to-pointer control** toggled by GPIO, **networked raw touch streaming over TCP (`:5056`)**, a **dual-Wi-Fi setup**, a **DHU switch** for local PC testing over Wi-Fi, and a **clean restart script** (`restart-aaw.sh`).

🎬 Project Demo
Watch the project in action on YouTube

## 🎬 Project Demo

[![Android Auto to HDMI via USB-C – Raspberry Pi Project](https://img.youtube.com/vi/UZjmFpqs8Qw/0.jpg)](https://www.youtube.com/watch?v=UZjmFpqs8Qw)

▶️ **[Watch the full video on YouTube](https://youtu.be/UZjmFpqs8Qw)**


See how the Raspberry Pi switches between Android Auto and HDMI, including touchscreen control and live video switching.

## Wiring & Schematic

![Schematic](images/527859252_1796119315596571.jpg)
![Schematic](images/20261224_133953.jpg)

---

## Table of Contents

- [What It Can Do Now](#what-it-can-do-now)
- [Hardware, Power Supply & Network Architecture](#hardware-power-supply--network-architecture)
- [Switching Between Android Auto and HDMI (Touch Zones & Buttons)](#switching-between-android-auto-and-hdmi-touch-zones--buttons)
- [DHU Switch: Local PC Testing over Wi-Fi](#dhu-switch-local-pc-testing-over-wi-fi)
- [Wi-Fi Networks Configuration (`wifi_networks.ini`)](#wi-fi-networks-configuration-wifi_networksini)
- [Reading Touch Events over Ethernet (TCP Port 5056)](#reading-touch-events-over-ethernet-tcp-port-5056)
- [Services, Ports & Runtime Files](#services-ports--runtime-files)
- [Repository Layout](#repository-layout)
- [Installation, Build & Deployment](#installation-build--deployment)
- [Key Fixes Implemented](#key-fixes-implemented)
- [Testing Log & Root-Cause Evidence](#testing-log--root-cause-evidence)
- [Known Issues & Planned Optimizations](#known-issues--planned-optimizations)
- [Troubleshooting & Diagnostic Commands](#troubleshooting--diagnostic-commands)

---

## What It Can Do Now

- **Live Video Switching (Android Auto ↔ HDMI):** Toggle the head unit (or Google Desktop Head Unit) between Android Auto and a `1280x720` HDMI capture feed (`Guermok USB3 Video`). Plays a 7-second rotating loading spinner overlay (`hdmi_spinner.png`) when switching to HDMI and replays the cached phone `CODEC_CONFIG` when returning to Android Auto.
- **Mixed Audio (HDMI + Phone Media):** While phone media audio is active (observed on PCM channel `5`, e.g., Spotify), HDMI PCM audio arriving on TCP `:5057` is mixed directly into the phone stream in-place without pausing Spotify.
- **Standalone (Solo) HDMI Audio with Automatic `AUDIO_FOCUS`:** When no phone audio is playing and HDMI PCM audio exceeds the peak trigger threshold, `hdmi_switch` sends `MESSAGE_AUDIO_FOCUS_REQUEST` (`0x0012`, `AUDIO_FOCUS_GAIN`) on control channel `0x00` to the head unit, streams PCM audio on the media channel, and sends `STOP` + `AUDIO_FOCUS_RELEASE` when the feeder disconnects or goes silent.
- **Head Unit Touch → Raspberry Pi Pointer (`AA-Pi-Pointer`):** Forwards newline-delimited JSON touch events from `aa-proxy-rs` (TCP `:5056`) to a virtual Linux `/dev/uinput` pointer device (`AA-Pi-Pointer`), supporting clicks, drags, and double-clicks on the Raspberry Pi `labwc` desktop.
- **Raw Touch Telemetry over Ethernet / Wi-Fi:** `hdmi_switch.rs` binds its non-blocking TCP touch server on **`0.0.0.0:5056`**, so an external PC or in-car mini-PC connected via Ethernet (or Wi-Fi) can read touch events directly in real time while HDMI mode is active.
- **Dual-Wi-Fi Setup (`wlan0` + External BrosTrend Wi-Fi 6 on `wlan1`):** Reserves the Pi's onboard Wi-Fi (`wlan0`) for the wireless phone connection while an external **BrosTrend USB Wi-Fi 6 adapter (2 antennas)** on `wlan1` (`192.168.1.219`) handles SSH, updates, and local DHU testing.
- **DHU Switch for Desk Testing:** Switch between real car use and local testing against Google Desktop Head Unit (DHU) on a PC over Wi-Fi via **`dhu-gpio-switch.service`** (**BCM GPIO 17**).
- **Mini-PC Integration via Ethernet:** Connects the Pi's Ethernet port (`eth0`) to an Ubuntu mini-PC in the car running custom dashboard software such as **OpenMaps / map overlays and camera/radar data** *(covered in a separate project)*.
- **Clean Restart Helper & Automatic Recovery:** Systemd manages the proxy, feeders, touch bridge, Wi-Fi services, and GPIO switches, and `/usr/local/bin/restart-aaw.sh` clears stuck `:5277` queues and stale `ffmpeg`/`arecord` feeders in one command.

---

## Hardware, Power Supply & Network Architecture

### Important: Use a Strong, Stable Power Supply

> **Power Warning:** A reliable, stable power supply is essential. This setup powers the Raspberry Pi **plus** a **BrosTrend USB Wi-Fi 6 dual-antenna adapter** **plus** a **Guermok USB3 HDMI capture dongle** at the same time. Weak phone chargers, thin USB cables, or unstable automotive 12 V → 5 V adapters typically cause undervoltage, USB Wi-Fi/capture disconnects, garbled audio/ELD resets, or random service crashes.

- On the bench, use a high-quality, stable 5 V supply with headroom for the Pi and both USB devices (for example 5 V / 3 A+ on a Pi 4, or higher for a Pi 5 / extra USB loads).
- In the car, use a properly rated automotive buck converter (12 V → stable 5 V) with short, thick power wiring.
- Check for undervoltage or throttling on the Pi with:
  ```bash
  vcgencmd get_throttled   # Expected: throttled=0x0
  ```

### Hardware List

| Component | Details | Role |
| :--- | :--- | :--- |
| **SBC** | Raspberry Pi running Raspberry Pi OS (`labwc 0.20.2` / `wlroots-0.20.2`, `wf-panel-pi`, `pcmanfm --desktop`) | Runs `aa-proxy-rs`, media feeders, pointer bridge, and GPIO watchers. HDMI output on `card 0: vc4hdmi0` (`card1-HDMI-A-1`, `1280x720 @ 60 Hz`). |
| **External Wi-Fi Adapter** | **BrosTrend USB Wi-Fi 6 adapter (2 antennas)** (`wlan1`) | Connects to home/hotspot Wi-Fi (`192.168.1.219`) because the Pi's **onboard Wi-Fi (`wlan0`) is needed for the phone's wireless Android Auto link**. |
| **HDMI Capture Dongle** | `Guermok USB3 Video` (`345f:2130`, UVC 1.00) | Video: `/dev/video0` (`1280x720` MJPEG). Audio: ALSA `card 3`, `plughw:3,0` (`numid=2` `Digital In Capture Switch = on`). |
| **In-Car Mini-PC** | Ubuntu mini-PC connected to the Pi's **Ethernet (`eth0`)** port | Runs custom car software such as **OpenMaps / map views and camera/radar data** *(documented in a separate project)*. |
| **Desk Test PC** | Windows PC running Google Desktop Head Unit (DHU) | Connects over Wi-Fi (`wlan1`) via the DHU switch for local testing. |
| **Build Host (Optional)** | x86_64 Linux server | Cross-compiles `aarch64-unknown-linux-gnu` release binaries. |

### Network Interfaces & IP Addresses

| Interface | IP Address | Purpose |
| :--- | :--- | :--- |
| **`wlan0` (onboard Pi Wi-Fi)** | **`192.168.50.1`** | Managed by `aaw-network.service` as the wireless Access Point dedicated to the **phone** (Android Auto wireless link). |
| **`wlan1` (BrosTrend USB Wi-Fi 6)** | **`192.168.1.219`** | Connects to known Wi-Fi networks from `wifi_networks.ini` (SSH, updates, and local **DHU testing over Wi-Fi**). |
| **`eth0` (Pi Ethernet port)** | **`<PI_ETH0_IP>`** | Direct link to the **mini-PC** (OpenMaps / camera & radar software) or a laptop. Raw touch JSON stream is reachable here on port **`5056`**. |
| **`lo` (loopback)** | **`127.0.0.1`** | Internal IPC between `ffmpeg`, `aa-proxy-rs`, and `pi_touch_bridge.py` (`:5055`, `:5056`, `:5057`). |

### Audio, Video & Touch Data Flows

| Flow | Source | Transport | Destination | Role |
| :--- | :--- | :--- | :--- | :--- |
| **HDMI Video** | Guermok `/dev/video0` (`1280x720` MJPEG @ 30 fps) → `ffmpeg` (`libx264`) | `tcp://127.0.0.1:5055?tcp_nodelay=1` | `aa-proxy-rs` (`hdmi_switch.rs`) | Encodes H.264 (`1920x1080`, padded `1160x652`) and sends to the Head Unit via `sender_slot()`. |
| **HDMI Audio** | Guermok ALSA `plughw:3,0` → `ffmpeg` (`s16le`, 48 kHz stereo) | `tcp://127.0.0.1:5057?tcp_nodelay=1` | `aa-proxy-rs` (`hdmi_switch.rs`) | Mixes into phone PCM audio when active, or requests `AUDIO_FOCUS_GAIN` on `ch=0x00` and streams solo via `sender_slot()`. |
| **Touch Events** | Head Unit / DHU touch packets in `aa-proxy-rs` | **`0.0.0.0:5056`** (TCP, JSON lines) | `pi_touch_bridge.py` (`127.0.0.1:5056`) **and/or** mini-PC / PC (`<PI_ETH0_IP>:5056` or `192.168.1.219:5056`) | While `/tmp/hdmi_active` exists, drops touches from reaching Google Maps and broadcasts JSON lines to connected clients. |

### Sender Routing in `aa-proxy-rs`

Two global `mpsc::Sender<Packet>` slots inside `src/hdmi_switch.rs` separate packet direction:

1. `sender_slot()` (`HU_SENDER`), registered via `set_hu_sender(&tx)` in `src/mitm.rs:4378` (`ProxyType::MobileDevice` proxy task) — sends packets **to the Head Unit (`MD -> HU`)**. Used for **both** HDMI video injection and solo audio (`AUDIO_FOCUS_REQUEST`, `START`, `DATA`, `STOP`, `AUDIO_FOCUS_RELEASE`).
2. `md_sender_slot()` (`MD_SENDER`), registered via `set_md_sender(&tx)` in `src/mitm.rs:4376` (`ProxyType::HeadUnit` proxy task) — sends packets **to the phone (`HU -> MD`)**. Used for `VIDEO_FOCUS_NOTIFICATION` sent back to the phone.

---

## Switching Between Android Auto and HDMI (Touch Zones & Buttons)

### 1. Touchscreen Hotspot Zones (3-Second Long Press)

Hold (long-press) for ~3 seconds in either configured zone inside `src/hdmi_switch.rs` to toggle Android Auto ↔ HDMI:

| Zone Name | Center Coordinates (`x, y`) | Radius | Action |
| :--- | :--- | :--- | :--- |
| **`center`** | **`(760, 330)`** | **`150 px`** | Hold ~3 s to toggle Android Auto ↔ HDMI |
| **`bottom-right`** | **`(1270, 590)`** | **`200 px`** | Hold ~3 s to toggle Android Auto ↔ HDMI |

> **Calibration note:** These coordinates match the measured head unit space (`zone=Some("center")` / `zone=Some("bottom-right")` in `journalctl -u aaw-bridge.service`). Adjust `CENTER_X`, `CENTER_Y`, `CENTER_RADIUS_PX`, `CORNER_X`, `CORNER_Y`, and `CORNER_RADIUS_PX` in `src/hdmi_switch.rs` if your head unit uses a different resolution or layout.

### 2. Physical Pushbuttons (GPIO Wiring)

Connect each momentary pushbutton between the **BCM GPIO pin** and **GND** (e.g., physical pin 14):

| Function | Service & Script | BCM Pin | Physical Pin | Notes |
| :--- | :--- | :--- | :--- | :--- |
| **Switch Android Auto ↔ HDMI** | `infotainment-switcher.service` (`/home/pi/infotainment_switcher.py`) | **GPIO 26** | Pin 37 | Triggers `/tmp/aaw_toggle_trigger` (same mechanism as the 3-second touch zones). |
| **DHU Switch (Car ↔ Local PC Test)** | `dhu-gpio-switch.service` (`/usr/local/bin/dhu_gpio_switch.py`) | **GPIO 17** | Pin 11 | Switches `aa-proxy-rs` / routing for local testing with Google DHU over Wi-Fi (`wlan1`). |
| **Toggle Pi Pointer Control (`AA-Pi-Pointer`)** | `pi-touch-bridge.service` (`/usr/local/bin/pi_touch_bridge.py`) | **GPIO 22** | Pin 15 | Internal pull-up (`PUD_UP`): `hi` at rest, `lo` when pressed (50 ms debounce, 400 ms cooldown). Physical pin 22 is GPIO 25, **not** GPIO 22. |

### 3. Software Triggers (via SSH)

- Toggle Android Auto ↔ HDMI: `touch /tmp/aaw_toggle_trigger`
- Toggle Pi pointer forwarding: `touch /tmp/pi_touch_toggle` (requires `/tmp/hdmi_active` while interacting with the Pi screen)
- Clean reset if DHU fails to connect or `:5277` stalls: `/usr/local/bin/restart-aaw.sh`

---

## DHU Switch: Local PC Testing over Wi-Fi

To test video, audio mixing, solo audio, touch zones, and pointer control on your desk without going to the car, **`dhu-gpio-switch.service`** (`/usr/local/bin/dhu_gpio_switch.py`, **BCM GPIO 17**) switches the Pi into local DHU testing mode.

### How It Works

1. The Pi joins your home/local Wi-Fi network via the **BrosTrend USB Wi-Fi 6 adapter (`wlan1`)** at **`192.168.1.219`**, keeping **`wlan0` (`192.168.50.1`)** dedicated to the phone's wireless Android Auto link.
2. Pressing the **DHU switch button (GPIO 17)** runs `dhu_gpio_switch.py` to toggle between real head-unit/car mode and **local DHU mode** (see `scripts/dhu_gpio_switch.py` and `systemd/dhu-gpio-switch.service` for the exact behavior on this build).
3. On your Windows PC (same `192.168.1.x` Wi-Fi network), place `headunit.ini` in:
   ```text
   C:\Users\<YourUser>\AppData\Local\Android\Sdk\extras\google\auto\headunit.ini
   ```
   - Save `headunit.ini` as **ASCII** encoding to avoid parser errors.
   - Configure screen resolution and margins inside `headunit.ini`, because `aa-proxy-rs` adopts those settings from the DHU rather than overriding them in `config.toml`.
4. Start the DHU from PowerShell:
   ```powershell
   cd "$env:LOCALAPPDATA\Android\Sdk\extras\google\auto"
   .\desktop-head-unit.exe -c .\headunit.ini
   ```
   *(If you use ADB tunneling instead of direct Wi-Fi, run `adb forward tcp:5277 tcp:5277` first; if the DHU refuses to launch, test without `-c .\headunit.ini`.)*
5. Connect your phone wirelessly to `wlan0` (`192.168.50.1`) and test switching, audio mixing, solo audio, and pointer control directly on your PC.

---

## Wi-Fi Networks Configuration (`wifi_networks.ini`)

Three systemd services manage the dual-Wi-Fi layout:

| Service | Interface | Role |
| :--- | :--- | :--- |
| **`aaw-network.service`** | `wlan0` (onboard) | Configures the wireless AP at **`192.168.50.1`** for the phone. |
| **`aaw-wifi-ini.service`** | `wlan1` (BrosTrend Wi-Fi 6) | Loads preferred Wi-Fi networks (home router, hotspot, etc.) from **`wifi_networks.ini`** (Pi path: `/boot/firmware/wifi_networks.ini`). |
| **`aaw-wifi-scan.service`** | `wlan1` (BrosTrend Wi-Fi 6) | Monitors connection state and scans for networks listed in `wifi_networks.ini`. |

A redacted template is provided at **`config/wifi_networks.ini.example`** with passwords replaced by `YOUR_WIFI_PASSWORD`. Copy it to `/boot/firmware/wifi_networks.ini` on the Pi and fill in your real credentials locally.

> **Security note:** Never commit your real `wifi_networks.ini` or `/etc/aa-proxy-rs/config.toml` to a public repository.

---

## Reading Touch Events over Ethernet (TCP Port 5056)

Because `src/hdmi_switch.rs` binds its non-blocking TCP touch server on **`0.0.0.0:5056`**, any PC or in-car mini-PC on Ethernet (`eth0`) or Wi-Fi (`wlan1`) can read live touch events directly:

- **Ethernet (`eth0`, e.g., mini-PC running OpenMaps / camera & radar UI):** `<PI_ETH0_IP>:5056`
- **Wi-Fi (`wlan1`, e.g., laptop / desk PC):** `192.168.1.219:5056`
- **Localhost on the Pi (`pi_touch_bridge.py`):** `127.0.0.1:5056`

While `/tmp/hdmi_active` exists, `aa-proxy-rs` drops touches from reaching Google Maps and broadcasts each event as newline-delimited JSON (`action`, `x`, `y`).

### Quick Python Test Client (Run on Mini-PC or Laptop)

```python
import json, socket

HOST = "<PI_ETH0_IP>"   # or "192.168.1.219" over Wi-Fi (wlan1)
PORT = 5056

with socket.create_connection((HOST, PORT), timeout=5) as sock:
    sock.settimeout(None)
    print(f"Connected to {HOST}:{PORT} — tap the head unit screen while HDMI mode is active...")
    with sock.makefile("r", encoding="utf-8", errors="ignore") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            print(json.loads(line))
```

---

## Services, Ports & Runtime Files

### Systemd Services

| Service | Purpose |
| :--- | :--- |
| `aaw-bridge.service` | Runs `/usr/local/bin/aa-proxy-rs` with `/etc/aa-proxy-rs/config.toml`. |
| `hdmi-toggle.service` | Runs `/usr/local/bin/hdmi-toggle-watcher.sh`, watches `/tmp/aaw_toggle_trigger`, and manages the video and audio `ffmpeg` feeders. |
| `pi-touch-bridge.service` | Runs `/usr/bin/python3 /usr/local/bin/pi_touch_bridge.py`, bridges TCP `:5056` to `/dev/uinput` (`AA-Pi-Pointer`), and monitors BCM GPIO 22. |
| `dhu-gpio-switch.service` | Runs `/usr/local/bin/dhu_gpio_switch.py` on BCM GPIO 17 for local DHU testing over Wi-Fi. |
| `infotainment-switcher.service` | Runs `/home/pi/infotainment_switcher.py` on BCM GPIO 26 to trigger Android Auto ↔ HDMI switching. |
| `aaw-network.service` | Brings up `wlan0` AP (`192.168.50.1`) for wireless phone connectivity. |
| `aaw-wifi-ini.service` | Applies preferred Wi-Fi networks from `wifi_networks.ini` to `wlan1`. |
| `aaw-wifi-scan.service` | Monitors `wlan1` scans and connectivity status. |

### `/tmp` Trigger & State Files

| File | Role |
| :--- | :--- |
| `/tmp/aaw_toggle_trigger` | Create with `touch` to switch between Android Auto (Maps) and HDMI mode. |
| `/tmp/hdmi_active` | Exists while HDMI injection is active (gates touch forwarding on `:5056`). |
| `/tmp/hdmi_ffmpeg.pid` | PID file for the active HDMI video `ffmpeg` process. |
| `/tmp/hdmi_audio.pid` | PID file for the active HDMI audio `ffmpeg` process. |
| `/tmp/pi_touch_toggle` | Create with `touch` to toggle Pi pointer forwarding without pressing GPIO 22. |
| `/tmp/pi_touch_active` | Exists while `AA-Pi-Pointer` forwarding is enabled. |

---

## Repository Layout

| Path | Description |
| :--- | :--- |
| `images/527859252_1796119315596571.jpg` | Hardware schematic / wiring diagram (kept untouched across updates). |
| `src/hdmi_switch.rs` | HDMI video/audio injection, mixing, solo `AUDIO_FOCUS`, touch zone long-press logic, and TCP `:5055` / `:5056` / `:5057` servers (includes the `sender_slot()` fix). |
| `src/mitm.rs` | `aa-proxy-rs` MITM hooks calling `set_hu_sender`, `set_md_sender`, `update_audio_session`, `handle_phone_audio_packet`, and `filter_phone_video_packet`. |
| `patches/aa-proxy-rs-hdmi-switch.patch` | Optional diff against upstream `aa-proxy-rs`. |
| `patches/git-status.txt` | Snapshot of modified files in `/root/aa-proxy-rs`. |
| `scripts/hdmi-toggle-watcher.sh` | Handles Maps ↔ HDMI switching, `amixer` capture activation, and `ffmpeg` video/audio feeders. |
| `scripts/pi_touch_bridge.py` | Python `evdev`/`uinput` bridge (`AA-Pi-Pointer`) with GPIO 22 watcher and DHU coordinate mapping. |
| `scripts/dhu_gpio_switch.py` | GPIO 17 switch script for toggling local DHU testing over Wi-Fi. |
| `scripts/infotainment_switcher.py` | GPIO 26 switch script for Android Auto ↔ HDMI toggling. |
| `scripts/restart-aaw.sh` | Clean restart helper that stops feeders, removes stale `/tmp` flags, restarts `aaw-bridge` & `hdmi-toggle`, and checks ports. |
| `scripts/*` (network scripts) | Additional scripts referenced by `aaw-network`, `aaw-wifi-ini`, and `aaw-wifi-scan`. |
| `systemd/*.service` | Active unit definitions for the proxy, media feeders, touch bridge, GPIO switches, and Wi-Fi services. |
| `config/wifi_networks.ini.example` | Redacted template showing the `wifi_networks.ini` format for `wlan1`. |
| `config/labwc-rc.xml` | Reference `labwc` config snippet (legacy touchscreen mapping). |
| `assets/hdmi_spinner.png` | Rotating loading overlay displayed during the 7-second switch to HDMI. |

---

## Installation, Build & Deployment

### 1. Raspberry Pi Prerequisites

```bash
apt-get update
apt-get install -y ffmpeg alsa-utils v4l-utils python3-evdev python3-rpi.gpio libinput-tools

# Load uinput now and persist across reboots
modprobe uinput
grep -qx uinput /etc/modules || echo uinput >> /etc/modules
ls -l /dev/uinput

# Confirm capture hardware & power health
aplay -l
arecord -l
amixer -c 3 cget numid=2   # Expected: values=on ('Digital In Capture Switch')
vcgencmd get_throttled     # Expected: throttled=0x0
```

### 2. Cross-Compile `aa-proxy-rs` (on an x86_64 Build Host)

```bash
cd ~/aa-proxy-rs
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
cargo build --release --target aarch64-unknown-linux-gnu --no-default-features --features wasm-scripting
```

### 3. Deploy Binary, Scripts & Services to the Raspberry Pi

```bash
ssh root@192.168.1.219 "systemctl stop aaw-bridge.service"
scp target/aarch64-unknown-linux-gnu/release/aa-proxy-rs root@192.168.1.219:/usr/local/bin/aa-proxy-rs
ssh root@192.168.1.219 "chmod +x /usr/local/bin/aa-proxy-rs"

scp scripts/hdmi-toggle-watcher.sh scripts/pi_touch_bridge.py scripts/dhu_gpio_switch.py scripts/restart-aaw.sh root@192.168.1.219:/usr/local/bin/
scp scripts/infotainment_switcher.py root@192.168.1.219:/home/pi/
ssh root@192.168.1.219 "chmod +x /usr/local/bin/hdmi-toggle-watcher.sh /usr/local/bin/pi_touch_bridge.py /usr/local/bin/dhu_gpio_switch.py /usr/local/bin/restart-aaw.sh /home/pi/infotainment_switcher.py"
scp assets/hdmi_spinner.png root@192.168.1.219:/usr/local/share/hdmi_spinner.png

scp systemd/*.service root@192.168.1.219:/etc/systemd/system/
ssh root@192.168.1.219 "systemctl daemon-reload && rm -f /tmp/hdmi_active /tmp/aaw_toggle_trigger && systemctl enable --now aaw-bridge.service hdmi-toggle.service pi-touch-bridge.service dhu-gpio-switch.service infotainment-switcher.service"
```

### 4. Recommended `config.toml` Debug Settings

Keep packet debugging disabled during normal operation to avoid TLS framing (`message_id = 1703`) log spam:

```toml
pkt_debug = false
hexdump_level = "Disabled"
pkt_debug_filter_enabled = false
```

### 5. Pointer Calibration (`scripts/pi_touch_bridge.py`)

Default bounds measured on the Windows DHU:
- `MIN_X = 133`, `MAX_X = 1280`
- `MIN_Y = 0`, `MAX_Y = 645`
- Virtual output: `OUT_W = 1920`, `OUT_H = 1080` (`libinput` normalizes this to `1280x720` on `HDMI-A-1`).

In a real car head unit, re-measure top-left and bottom-right taps via `journalctl -u aaw-bridge.service`, adjust `MIN_X`/`MAX_X`/`MIN_Y`/`MAX_Y`, and restart `pi-touch-bridge.service`. Enabling **Edit → Preferences → General → Open files with single click** in Raspberry Pi OS File Manager can also make touchscreen navigation easier.

---

## Key Fixes Implemented

1. **Standalone Audio Focus Routing (`src/hdmi_switch.rs`):**
   - **Problem:** `AUDIO_HU_TX` was populated from `ctx.hu_tx` inside `mitm/MD` (which points **toward the phone**). `AUDIO_FOCUS_GAIN` (`0x0012`), `START`, `DATA`, `STOP`, and `AUDIO_FOCUS_RELEASE` never reached the head unit and never received `0x0013` replies.
   - **Fix:** Removed `static AUDIO_HU_TX`, redirected `audio_tx_slot()` directly to `sender_slot()` (the proven `MD -> HU` sender registered in `mitm.rs:4378`), and ignored `ctx.hu_tx` (`let _ = hu_tx;`) in `update_audio_session()`.
2. **`AA-Pi-Touchscreen` → `AA-Pi-Pointer` (`scripts/pi_touch_bridge.py`):**
   - **Problem:** Single-touch `BTN_TOUCH` + `INPUT_PROP_DIRECT` showed no cursor and failed to reliably open Terminal/folders on double-click under `labwc 0.20.2` / `pcmanfm` even with `mouseEmulation="yes"`.
   - **Fix:** Switched `uinput` to `AA-Pi-Pointer` (`BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE` + `ABS_X`/`ABS_Y`, syncing coordinates before button events). `libinput` now classifies it as `Capabilities: pointer`.
3. **DHU Active Area Calibration (`scripts/pi_touch_bridge.py`):**
   - Replaced `MIN_X=0, MAX_X=1520, MAX_Y=660` with measured DHU bounds (`MIN_X=133, MAX_X=1280, MIN_Y=0, MAX_Y=645`), eliminating the ~100 px rightward click offset caused by the ~133 px Android Auto sidebar.
4. **Clean Restart Helper (`scripts/restart-aaw.sh`):**
   - Added a one-command reset for `aaw-bridge.service` and `hdmi-toggle.service` that kills leftover `ffmpeg`/`arecord` feeders, cleans `/tmp` flags, and verifies `:5277`, `:5288`, and `:5055`–`:5057`.

---

## Testing Log & Root-Cause Evidence

### Summary Matrix

| Subsystem | Status | Key Evidence |
| :--- | :--- | :--- |
| HDMI Video Injection (Maps ↔ HDMI) | Working | `sent frame #3840` → `#4500` in ~26.4 s (~25 fps), `ok=true fail=0`, 7 s spinner overlay. |
| Mixed Audio (HDMI + Spotify) | Working | Confirmed audible mix without pausing Spotify. |
| Standalone Audio (`AUDIO_FOCUS_GAIN`/`RELEASE`) | Working (after fix) | Verified after switching `audio_tx_slot()` to `sender_slot()`, rebuilding, and deploying. |
| GPIO 22 Toggle Button (`PUD_UP`) | Working | `pinctrl get 22` toggled `hi` ↔ `lo`; logs confirmed `(GPIO 22) toggle -> AAN/UIT`. |
| Touch `:5056` → `AA-Pi-Pointer` (`/dev/uinput`) | Working | `libinput` reports `Capabilities: pointer`, `POINTER_MOTION_ABSOLUTE`, `BTN_LEFT (272)`; Terminal opened via click. |
| DHU Coordinate Calibration | Calibrated | Top-left `x=133, y=7`, bottom-right `x=1280, y=645` (`1147x638` ≈ 16:9). |
| DHU Stuck Queue Recovery (`:5277`) | Working | Cleared `LISTEN 8 128` backlog (`127.0.0.1:51796` session) and restored DHU connectivity with `restart-aaw.sh`. |
| Video Encoding CPU Usage | Pending optimization | Video `ffmpeg` runs at ~332% CPU with `More than 1000 frames duplicated`. |
| Idle Audio Noise Gate | Pending optimization | Continuous `SOLO` packets logged at `peak=1700` (above `256` threshold) with `volume=16dB`. |

### 1. Standalone Audio Investigation (`0x0012` / `0x0013`)

1. `aplay -D hdmi:CARD=vc4hdmi0,DEV=0` failed with `Unknown error 524`; `dmesg` and `/proc/asound/card0/eld*` showed `HDMI: Unknown ELD version 0`, `eld_version [0x0]`, `sad_count 0`.
2. Direct TCP `:5057` test required `-re` (without `-re`, 4 s of audio dumped in `22 ms` and disconnected):
   ```bash
   ffmpeg -nostdin -loglevel error -re -f lavfi -i "sine=frequency=440:duration=4" \
     -af "volume=0.8" -ar 48000 -ac 2 -f s16le "tcp://127.0.0.1:5057?tcp_nodelay=1"
   ```
3. Phone-initiated `0x0012` requests received `0x0013` replies within milliseconds (`10:30:39.083 -> .089` = 6 ms; `10:36:35.449 -> .472` = 23 ms), even after Spotify had run inside the same PID (`8949`).
4. With `hexdump_level = "All"` and `pkt_debug_filter_message_ids = "0x0012,0x0013"`, injected requests exited via **`mitm/MD`** (toward the phone) instead of `mitm/HU`:
   ```text
   mitm/MD: DecryptedOutput packet dump:
    channel: 00
    flags: 0B
    payload length: 4
    payload: [00, 12, 08, 01]   # AUDIO_FOCUS_GAIN ([00, 12, 08, 04] = RELEASE)
   ```
5. Redirecting `audio_tx_slot()` to `sender_slot()`, rebuilding for ARM64, deploying, and restoring `config.toml` resolved standalone audio.

### 2. GPIO 22 & `AA-Pi-Pointer` Verification

- Confirmed `/dev/uinput`, active `pi-touch-bridge.service`, `ESTAB` loopback on `:5056`, and `pinctrl get 22` transitioning `hi` ↔ `lo`.
- Measured extreme DHU taps: top-left `x=133 y=7`, bottom-right `x=1280 y=645 zone=Some("bottom-right")`.
- Verified double-tap timing (`148 ms` gap at `3.85/10.56%`) and, after switching to `AA-Pi-Pointer`, confirmed `labwc` (PID `1131`) opened `/dev/input/event4` and `libinput debug-events` emitted:
  ```text
  event4   POINTER_MOTION_ABSOLUTE  +0.000s    4.95/ 58.43
  event4   POINTER_BUTTON           +0.000s  BTN_LEFT (272) pressed, seat count: 1
  event4   POINTER_BUTTON           +0.116s  BTN_LEFT (272) released, seat count: 0
  ```

### 3. Screen Lag & CPU Profiling

- When the DHU clock appeared stuck at `11:15`, switching `Maps -> HDMI` revealed Terminal had opened.
- Video `ffmpeg` (PID `3278`) consumed **`332%` CPU** (`9:56` CPU time in ~3 min); audio `ffmpeg` (PID `3291`) used `1.5%`.
- Logged `Falling back to a default value of 25fps` and `More than 1000 frames duplicated`, while frames continued flowing (`#3840` → `#4500` in ~26.4 s, ~25 fps, `ok=true fail=0`).

### 4. DHU Connection Backlog (`:5277`)

- Observed `LISTEN 8 128 0.0.0.0:5277` (8 queued connections) after a lingering `127.0.0.1:51796` session and stale `/tmp/hdmi_*` PID files from an earlier run.
- Stopping `hdmi-toggle` & `aaw-bridge`, killing lingering `5055`/`5057`/`arecord` processes, removing `/tmp/hdmi_*` & `/tmp/aaw_toggle_trigger`, and restarting both services restored DHU connectivity (`restart-aaw.sh` automates this).

---

## Known Issues & Planned Optimizations

1. **High Video Encoding CPU Usage (~332% CPU on Pi):** Simplify `-filter_complex` to `-vf` (or drop the spinner), add `-fflags nobuffer -flags low_delay`, cap framerate (e.g., `-r 15`), and evaluate `h264_v4l2m2m` hardware encoding (`/dev/video31`).
2. **Solo Audio Noise Floor (`peak=1700`):** Lower capture gain (`volume=16dB`) or raise the solo peak threshold above `256` in `hdmi_switch.rs`.
3. **Intermittent HDMI Output ELD Reset (`aplay` error `524`):** Re-plug HDMI or power-cycle the Guermok if `cat /proc/asound/card0/eld*` reports `eld_version [0x0]` / `sad_count 0`.
4. **Harmless `tcp_bridge[SWUPDATE]` Warnings:** `127.0.0.1:8080` connection-refused log lines do not affect HDMI or touch.
5. **Double-Click Jitter / Pointer Tuning:** A small deadzone (~12–15 virtual px) and ~20 ms delay before `BTN_LEFT` can further stabilize double-clicks if needed.

---

## Troubleshooting & Diagnostic Commands

| Symptom | Likely Cause | Check / Fix |
| :--- | :--- | :--- |
| DHU refuses to connect / hangs | Stuck `:5277` session (`Recv-Q > 0`) or stale feeders | Run `/usr/local/bin/restart-aaw.sh` (from Windows: `ssh root@192.168.1.219 /usr/local/bin/restart-aaw.sh`), verify `LISTEN 0 128` on `:5277`. |
| Random disconnects, USB resets, crashes | Unstable 5 V power supply | Check `vcgencmd get_throttled` (expect `0x0`); upgrade PSU / buck converter & USB cable. |
| Solo audio logs `GAIN ok=true` but no sound | Old binary using `AUDIO_HU_TX` (`mitm/MD`) | Rebuild with `audio_tx_slot()` returning `sender_slot()`; confirm `mitm/HU` in `DecryptedOutput`. |
| `aplay` on `vc4hdmi0` returns error `524` | Lost HDMI ELD (`sad_count 0`) | Check `cat /proc/asound/card0/eld*`; re-plug HDMI / power-cycle Guermok, or test `:5057` directly with `ffmpeg -re`. |
| Pointer ignores touches | `/tmp/pi_touch_active` or `/tmp/hdmi_active` missing | Check `ls -l /tmp/hdmi_active /tmp/pi_touch_active`, press GPIO 22, or run `touch /tmp/pi_touch_toggle`. |
| GPIO 22 press does nothing | Wrong pin (physical pin 22 is GPIO 25) or loose wire | Wire **BCM GPIO 22 (physical pin 15)** to GND and check `pinctrl get 22`. |
| Clicks land offset | Wrong `MIN_X`/`MAX_X`/`MIN_Y`/`MAX_Y` | Re-measure corners in `journalctl -u aaw-bridge.service`, update `pi_touch_bridge.py`, restart `pi-touch-bridge.service`. |
| Desktop sluggish or clock appears frozen | Video `ffmpeg` saturating CPU (~332%) | Check `ps aux \| grep ffmpeg` and `sent frame #` progression in `journalctl -u aaw-bridge.service`. |

### Quick Checks

```bash
# Clean restart (fixes stuck :5277 backlog & stale feeders)
/usr/local/bin/restart-aaw.sh

# Power health & network interfaces
vcgencmd get_throttled
ip -4 -br addr

# Services, ports & flags
systemctl is-active aaw-bridge.service hdmi-toggle.service pi-touch-bridge.service dhu-gpio-switch.service infotainment-switcher.service
ss -tlnp | grep -E ':5277|:5288|:505[567]'
ls -l /tmp/hdmi_active /tmp/pi_touch_active 2>&1 || true

# Standalone 440 Hz PCM test (bypassing vc4hdmi0)
ffmpeg -nostdin -loglevel error -re -f lavfi -i "sine=frequency=440:duration=4" \
  -af "volume=0.8" -ar 48000 -ac 2 -f s16le "tcp://127.0.0.1:5057?tcp_nodelay=1"

# Live pointer events via libinput
DEV="$(awk '/AA-Pi-Pointer/{f=1} f && /Handlers=/{for(i=1;i<=NF;i++) if($i~/^event/){print "/dev/input/"$i; exit}}' /proc/bus/input/devices)"
libinput list-devices | grep -B 1 -A 10 "AA-Pi-Pointer"
timeout 6 libinput debug-events --device "$DEV"

# Video flow, CPU & HDMI ELD
ps aux | grep -E "ffmpeg.*(5055|5057)" | grep -v grep
journalctl -u aaw-bridge.service -n 20 --no-pager | grep "sent frame #"
cat /proc/asound/card0/eld* 2>&1 || true
```

## Acknowledgements

Built on top of [`aa-proxy-rs`](https://github.com/aa-proxy/aa-proxy-rs).
