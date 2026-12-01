# Mirroring App

Low-latency mobile screen mirroring & remote control at **native phone resolution** and **60–120+ FPS** (matching the phone's active refresh rate).

## Capabilities

- **Android (USB & Wi-Fi via ADB):**
  - Captures at full native resolution (`DisplayInfo`) and active refresh rate (`60 / 90 / 120 Hz`) using `SurfaceControl` + hardware `MediaCodec` (`H.264` / `H.265`) with `low-latency` mode.
  - Full mouse click, drag/swipe, scroll wheel, right-click (Back), and Home/Recents/Power controls via `InputManager.injectInputEvent()`.
- **iOS (AirPlay + BLE HID Bridge):**
  - Wireless Screen Mirroring receiver configuration (`_airplay._tcp` / `_raop._tcp`) for native-aspect-ratio 60 FPS streaming.
  - Stock (non-jailbroken) iPhone mouse/keyboard control via an **ESP32-S3 BLE HID Bridge** (`hid-bridge/esp32_ble_hid_bridge.ino`) paired with AssistiveTouch.

## Project Structure

- `android-server/` — Java DEX agent (`mirroring-server.dex`) pushed to `/data/local/tmp` over ADB.
- `desktop/` — Rust backend (ADB manager, binary protocol, WebSocket video/control bridge, AirPlay & HID modules) + WebCodecs hardware-accelerated viewer UI (`desktop/ui/`).
- `hid-bridge/` — ESP32-S3 USB-Serial-to-BLE-HID firmware for iOS mouse control.
- `docs/ARCHITECTURE_PLAN.md` — Full system architecture, feasibility breakdown, and phased roadmap.

## Build & Run

### 1. Build the Android Device Server (`mirroring-server.dex`)
```bash
cd android-server
./build.sh
```
Requires Android SDK `platform-35` and `build-tools/35.0.0` (`d8`).

### 2. Build & Run the Desktop Server + Viewer
```bash
cd desktop
cargo run --release
```
Then open `http://127.0.0.1:8787` in a WebCodecs-capable browser (Chrome, Edge, Safari, or Tauri WebView).

### 3. Connect Your Phone
- **Android:** Enable **USB Debugging**, connect via USB (or `adb connect <ip>:5555`), click **Refresh** in the UI, and click **Mirror**.
- **iOS Control (Optional Hardware):** Flash `hid-bridge/esp32_ble_hid_bridge.ino` to an ESP32-S3, pair it in iOS **Settings → Bluetooth**, and enable **Settings → Accessibility → Touch → AssistiveTouch**.
