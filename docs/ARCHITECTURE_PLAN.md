# Implementation Plan: Cross-Platform Mobile Screen Mirroring & Control App

## 1. Feasibility Overview

| Feature | Android | iOS (Stock / Non-Jailbroken) |
| :--- | :--- | :--- |
| **Native Resolution Mirroring** | **Yes** — Full native resolution via `SurfaceControl` + `MediaCodec` | **Yes** — Via AirPlay Mirroring (wireless) or QuickTime/ReplayKit (USB) |
| **60 FPS / Phone's Current FPS** | **Yes** — Supports 60, 90, 120+ FPS dynamically matching `Display.Mode` | **60 FPS** (AirPlay / ReplayKit standard cap; 120 FPS ProMotion is restricted in public APIs) |
| **Mouse Click & Swipe Control** | **Yes** — True touchscreen injection via `InputManager` over ADB (near-zero latency) | **Restricted** — Apple blocks software touch injection on stock iOS. Requires **Bluetooth HID bridge** (ESP32 dongle / BlueZ) or **WebDriverAgent** (higher latency) |
| **USB & Wi-Fi Support** | **Yes** — ADB over USB or Wireless Debugging | **Yes** — AirPlay (Wi-Fi) / `usbmuxd` (USB) |

---

## 2. Recommended Tech Stack

To achieve **60–120+ FPS** with **< 30ms glass-to-glass latency**, avoid heavy browser-based video pipelines where possible and use native hardware decoding:

- **Desktop App Shell & UI**: **Tauri v2** (Rust backend + lightweight TypeScript/React UI for device manager, settings, and HUD) **OR** **Rust + `wgpu` / `SDL2`** for a pure native window.
  - *Recommendation*: **Rust** core for networking, protocol parsing, FFmpeg hardware decoding, and input capture, paired with **Tauri v2** (or `egui` + `wgpu`) for cross-platform Windows/macOS/Linux support.
- **Video Decoding**: **FFmpeg** (`libavcodec`) with hardware acceleration:
  - **Windows**: `D3D11VA` / `NVDEC`
  - **macOS**: `VideoToolbox`
  - **Linux**: `VAAPI` / `NVDEC` / `VDPAU`
- **Android Device Agent**: Lightweight **Java/Kotlin** DEX binary (no full app install required; pushed to `/data/local/tmp` via ADB, similar to `scrcpy`).
- **iOS Mirroring**:
  - **Wireless**: Embedded **AirPlay Mirroring Receiver** (RAOP + FairPlay + H.264/HEVC stream).
  - **Wired (USB)**: `usbmuxd` (`libimobiledevice`) + QuickTime USB video stream or a companion **ReplayKit Broadcast Upload Extension** iOS app.

---

## 3. System Architecture

```mermaid
flowchart LR
    subgraph Mobile["Mobile Device (Android / iOS)"]
        A_Cap["Android: SurfaceControl + MediaCodec"]
        I_Cap["iOS: AirPlay / ReplayKit"]
        A_In["Android: InputManager Injection"]
        I_In["iOS: BLE HID / WDA"]
    end

    subgraph Transport["Transport Layer"]
        ADB["ADB Socket (USB / Wi-Fi)"]
        NET["AirPlay (Wi-Fi) / usbmuxd (USB)"]
        BLE["BLE HID / Serial Dongle"]
    end

    subgraph Desktop["Desktop App (Rust Core)"]
        Demux["Stream Demuxer"]
        Dec["FFmpeg HW Decoder"]
        Ren["wgpu / SDL2 Renderer (60-120Hz)"]
        Ctrl["Mouse & Keyboard Mapper"]
    end

    A_Cap --> ADB --> Demux
    I_Cap --> NET --> Demux
    Demux --> Dec --> Ren
    Ctrl --> ADB --> A_In
    Ctrl --> BLE --> I_In
```

---

## 4. Detailed Component Design

### Phase 1: Desktop Core & Low-Latency Renderer
1. **Window & Renderer**:
   - Create a borderless/resizable native window that locks to the phone's current aspect ratio and auto-rotates when the phone switches between portrait and landscape.
   - Use a **single-frame-buffer / drop-stale-frame** policy: if a new decoded frame arrives before the previous one is rendered, discard the older frame to prevent latency buildup.
2. **Hardware Video Decoder**:
   - Configure FFmpeg with `AV_CODEC_FLAG_LOW_DELAY` and zero B-frame buffering.
   - Upload decoded YUV/NV12 frames directly to GPU textures (`wgpu` / OpenGL / Metal) for color-space conversion in a fragment shader.
3. **Performance HUD (Optional Toggle)**:
   - Track real-time FPS, current stream resolution, codec, bitrate, and decode latency.

### Phase 2: Android Engine (Native Res, 60–120+ FPS, Full Control)
1. **Device Discovery & Setup**:
   - Bundle or detect `adb`. Watch for USB/Wi-Fi devices via `adb track-devices`.
   - Push the compiled `server.dex` to `/data/local/tmp/` and launch it via `app_process`.
2. **Dynamic Resolution & Refresh Rate Capture**:
   - Query `DisplayManager` / `DisplayInfo` for exact physical resolution (`width × height`), current rotation, and active refresh rate (`Display.getMode().getRefreshRate()` — e.g., 60, 90, 120 Hz).
   - Create a `VirtualDisplay` via `SurfaceControl.createDisplay()` backed by `MediaCodec` (`video/avc` or `video/hevc`).
   - Configure `MediaFormat` with:
     - `KEY_FRAME_RATE` = device's current refresh rate (or user-selected cap).
     - `KEY_LOW_LATENCY = 1` (Android 11+).
     - `KEY_I_FRAME_INTERVAL = 1` (or on-demand keyframe requests).
   - Listen for `DisplayListener` rotation/resolution changes and dynamically recreate the encoder surface, sending a `CONFIG_CHANGE` header to the desktop so the window resizes seamlessly.
3. **Mouse-to-Touch Control**:
   - Capture desktop mouse events (`MouseDown`, `MouseMove`, `MouseUp`, `Scroll`).
   - Normalize coordinates `[0.0 .. 1.0]` relative to the video viewport, then scale to the Android display's exact pixel dimensions.
   - Send compact binary control packets (e.g., 14 bytes per touch event) over the ADB control socket.
   - Device server constructs Android `MotionEvent` (`ACTION_DOWN`, `ACTION_MOVE`, `ACTION_UP`, `SOURCE_TOUCHSCREEN`) and injects it via `InputManager.injectInputEvent()`.
   - Map right-click to `Back`, middle-click to `Home`, and scroll wheel to vertical/horizontal scroll gestures.

### Phase 3: iOS Mirroring Engine
1. **AirPlay Receiver (Wireless, No App Required)**:
   - Implement mDNS/Bonjour service advertisement (`_airplay._tcp` and `_raop._tcp`) so the iPhone sees the computer in **Control Center → Screen Mirroring**.
   - Handle AirPlay pairing/FairPlay handshake, RTSP session setup, and receive the H.264/HEVC elementary stream over TCP/UDP.
   - Feed frames directly into the same desktop FFmpeg hardware decoder.
2. **USB Wired Fallback (`usbmuxd` + ReplayKit Companion App)**:
   - For lower latency over USB, build a minimal iOS companion app with a **ReplayKit Broadcast Upload Extension** (`RPBroadcastSampleHandler`).
   - Stream `CMSampleBuffer` video frames encoded with `VTCompressionSession` (H.264/HEVC) over a local socket forwarded via `usbmuxd`.

### Phase 4: iOS Mouse & Touch Control
Because iOS sandboxing blocks software-only touch injection on non-jailbroken devices, implement a tiered control strategy:
1. **Tier 1 (Recommended): Bluetooth HID Bridge**:
   - Use an inexpensive **ESP32-S3** USB dongle (or Linux BlueZ HID profile) that pairs with the iPhone as a standard **Bluetooth Mouse**.
   - Enable **AssistiveTouch** on the iPhone.
   - The desktop app captures mouse movements/clicks/drags and forwards relative/absolute HID reports over USB-Serial to the ESP32-S3, which transmits them to the iPhone over BLE HID.
   - *Pros*: Works on any stock iPhone (iOS 13+), low latency, no jailbreak or developer account needed.
2. **Tier 2 (Software-Only Fallback): WebDriverAgent (WDA)**:
   - Communicate with a signed WDA runner on the iPhone over `usbmuxd`.
   - Translate desktop clicks/swipes into WDA `/actions` HTTP calls.
   - *Cons*: Higher latency (~100–300ms per gesture), requires Xcode/Apple Developer signing and Developer Mode.

### Phase 5: Polish & Quality-of-Life Features
- **Audio Streaming**: Android 11+ `AudioPlaybackCapture` / `AudioRecord` (Opus/AAC) and iOS AirPlay RAOP audio.
- **Clipboard Sync**: Bidirectional copy-paste between PC and Android.
- **Profiles & Presets**: Per-device settings (max bitrate, codec H.264 vs H.265, FPS cap, always-on-top, keep screen off while mirroring on Android).
- **Packaging**: Automated builds for Windows (`.msi`/`.exe`), macOS (`.dmg`), and Linux (`.AppImage`/`.deb`).

---

## 5. Proposed Repository Structure

```text
Mirroring-app/
├── desktop/                  # Rust + Tauri v2 (or wgpu/SDL2) desktop app
│   ├── src-tauri/            # Core: ADB/usbmuxd, AirPlay, FFmpeg decoder, input mapper
│   └── src/                  # Frontend UI (device list, settings, HUD)
├── android-server/           # Java/Gradle project compiled to DEX for /data/local/tmp
├── ios-companion/            # Optional Swift ReplayKit Broadcast Extension for USB mode
├── hid-bridge/               # Optional ESP32-S3 firmware for iOS BLE HID mouse control
└── docs/                     # Protocol specs & setup guides
```

---

## 6. Verification Plan
- **Android**: Test on physical Android devices (60Hz and 120Hz) over USB and Wi-Fi; measure glass-to-glass latency with a stopwatch/camera test, verify dynamic rotation resizing, and test tap/drag/scroll accuracy.
- **iOS**: Test AirPlay mirroring from a physical iPhone (verify native aspect ratio & 60fps), and test mouse control via BLE HID bridge and/or WDA.
