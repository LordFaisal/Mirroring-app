# Mirroring Studio

Low-latency cross-platform mobile screen mirroring & remote control at **native phone resolution** and **60–144 FPS** (matching the phone's active refresh rate).

## Features Across All Phases

### 1. Low-Latency Desktop Core & Studio UI (`desktop/`)
- **Single-Frame-Buffer / Drop-Stale-Frame Renderer**: Uses `desynchronized: true` direct canvas scanout + WebCodecs hardware decoding (`optimizeForLatency: true`) so stale frames are immediately discarded rather than queued.
- **Dynamic RFC-6381 Codec Profile & Rotation Resize**: Parses live H.264 SPS (`avc1.PPCCLL`) and HEVC (`hev1`) streams and resizes seamlessly when the phone rotates between portrait and landscape.
- **Live Telemetry HUD**: Real-time FPS, native resolution, live bitrate (Mbps), active codec profile, and stale-frame drop count.
- **Built-in 120Hz Interactive Test Phone**: Pure-Rust ITU-T H.264 Baseline `I_PCM` stream generator (`desktop/src/simulator.rs`) lets you test 120 FPS hardware decoding, mouse click/swipe ripples, scroll wheel, live rotation, and clipboard sync before plugging in a phone.

### 2. Android Engine — Native Res, 60–144 FPS, Audio & Full Control (`android-server/`)
- **Android 8–15 Display Capture**: Multi-strategy capture (`DisplayManager` virtual display, Android 14+ `DisplayControl`, and `SurfaceControl`) at exact physical resolution and active `Display.Mode` refresh rate (`60 / 90 / 120 / 144 Hz`) with zero B-frames (`KEY_MAX_B_FRAMES = 0`, `low-latency = 1`).
- **Mouse, Multi-Touch Pinch & Keyboard Injection**:
  - **Left-click / drag** → Touchscreen tap & swipe (`InputManager.injectInputEvent`)
  - **Alt + drag** → Symmetric two-finger pinch-to-zoom
  - **Right-click** → `Back` | **Middle-click** → `Home` | **Mouse wheel** → Smooth vertical/horizontal scroll
  - **PC Keyboard** → Direct typing, special keys, and `Ctrl+V` instant clipboard paste
- **Android 11+ Audio Streaming**: Multiplexed 48 kHz stereo AAC-LC (`AudioEncoder.java`) decoded via WebCodecs `AudioDecoder` + low-latency WebAudio.
- **Bidirectional Clipboard & OLED Screen-Off Mode**: Syncs clipboard changes between phone and PC (`ClipboardBridge.java`) and supports turning the physical phone OLED screen off while mirroring (`DisplayInfo.setDisplayPowerMode`).
- **One-Click Wireless ADB**: Pair by IP or switch a USB-connected phone to Wi-Fi (`adb tcpip 5555`) directly from the sidebar.

### 3. iOS Mirroring & Dual-Tier Control (`desktop/src/airplay.rs`, `ios-companion/`, `hid-bridge/`)
- **Wireless AirPlay Receiver**: Pure-Rust mDNS (`_airplay._tcp.local.`) advertiser + RTSP session listener (`port 7000`) + H.264 mirror stream receiver (`port 7100`).
- **Wired USB 60 FPS Companion (`ios-companion/`)**: SwiftUI host app + ReplayKit Broadcast Upload Extension (`SampleHandler.swift`) encoding zero-B-frame hardware H.264 via `VideoToolbox` over `usbmuxd` (`port 27184`) or LAN.
- **Tier 1 Control — ESP32-S3 BLE HID Bridge (`hid-bridge/esp32_ble_hid_bridge.ino`)**: Streams relative mouse movements (via Desktop Pointer Lock), clicks, and scroll wheel at 115200 baud to an ESP32-S3 paired as a Bluetooth Mouse on any stock iPhone (AssistiveTouch enabled).
- **Tier 2 Control — WebDriverAgent (`desktop/src/wda.rs`)**: Software-only tap, swipe, Home button, and text input over `usbmuxd` / Wi-Fi HTTP (`127.0.0.1:8100`).

---

## Repository Structure

```text
Mirroring-app/
├── android-server/           # Java DEX server (MRV2 video, AAC audio, touch/pinch/key, clipboard)
├── desktop/                  # Rust backend + WebCodecs/WebAudio Studio UI (desktop/ui/)
├── ios-companion/            # SwiftUI app + ReplayKit Broadcast Upload Extension (VideoToolbox)
├── hid-bridge/               # ESP32-S3 USB-Serial to BLE HID Mouse/Keyboard firmware
├── docs/ARCHITECTURE_PLAN.md # System architecture & protocol design
└── .github/workflows/        # Automated Linux, Windows & macOS CI builds
```

---

## Build & Run

### 1. Run Desktop Studio
```bash
cd desktop
cargo run --release
```
Open `http://127.0.0.1:8787` in Chrome, Edge, Safari, or a Tauri WebView.

### 2. Rebuild Android DEX Agent (Optional — prebuilt DEX included)
```bash
cd android-server
./build.sh
```

### 3. Connect a Device
- **Quick Hardware-Free Verification**: Click **Launch 120Hz Interactive Test Phone** in the main stage.
- **Android**: Enable **USB Debugging**, plug in via USB (or pair via Wireless IP in the sidebar), and click **Mirror**.
- **iOS USB ReplayKit**: Build `ios-companion/` in Xcode, run `iproxy 27184 27184` (or set your PC's LAN IP in the app), click **Open Receiver**, and start the broadcast.
- **iOS Mouse Control**: Flash `hid-bridge/esp32_ble_hid_bridge.ino` to an ESP32-S3, pair in iOS **Settings → Bluetooth**, enable **AssistiveTouch**, and select **BLE HID Bridge** in the sidebar.
