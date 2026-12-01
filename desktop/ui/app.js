const WS_PROTO = window.location.protocol === "https:" ? "wss:" : "ws:";
const WS_URL = `${WS_PROTO}//${window.location.host || "127.0.0.1:8787"}/ws`;

const PACKET_VIDEO = 1;
const PACKET_AUDIO = 2;

const CTRL_TOUCH_DOWN = 1;
const CTRL_TOUCH_MOVE = 2;
const CTRL_TOUCH_UP = 3;
const CTRL_SCROLL = 4;
const CTRL_KEY_EVENT = 5;

const FLAG_KEYFRAME = 1 << 0;
const FLAG_CONFIG = 1 << 1;

// DOM Elements
const statusLed = document.getElementById("statusLed");
const statusLabel = document.getElementById("statusLabel");
const toggleHudBtn = document.getElementById("toggleHudBtn");
const telemetryBar = document.getElementById("telemetryBar");
const toastBanner = document.getElementById("toastBanner");

const androidDeviceList = document.getElementById("androidDeviceList");
const refreshDevicesBtn = document.getElementById("refreshDevicesBtn");
const wirelessIpInput = document.getElementById("wirelessIpInput");
const connectWirelessBtn = document.getElementById("connectWirelessBtn");

const connectIosBtn = document.getElementById("connectIosBtn");
const iosStatusInfo = document.getElementById("iosStatusInfo");
const iosControlMode = document.getElementById("iosControlMode");
const hidPortGroup = document.getElementById("hidPortGroup");
const serialPortSelect = document.getElementById("serialPortSelect");
const wdaEndpointGroup = document.getElementById("wdaEndpointGroup");
const wdaEndpointInput = document.getElementById("wdaEndpointInput");

const presetSelect = document.getElementById("presetSelect");
const fpsSelect = document.getElementById("fpsSelect");
const codecSelect = document.getElementById("codecSelect");
const bitrateSelect = document.getElementById("bitrateSelect");
const audioToggle = document.getElementById("audioToggle");
const screenOffToggle = document.getElementById("screenOffToggle");

const clipboardInput = document.getElementById("clipboardInput");
const sendClipboardBtn = document.getElementById("sendClipboardBtn");
const phoneClipboardBox = document.getElementById("phoneClipboardBox");

const onboardingCard = document.getElementById("onboardingCard");
const launchSimBtn = document.getElementById("launchSimBtn");
const viewportStage = document.getElementById("viewportStage");
const canvasWrapper = document.getElementById("canvasWrapper");
const canvas = document.getElementById("screenCanvas");
const pinchMirrorDot = document.getElementById("pinchMirrorDot");
const stageToolbar = document.getElementById("stageToolbar");

const rotateViewBtn = document.getElementById("rotateViewBtn");
const muteAudioBtn = document.getElementById("muteAudioBtn");
const requestKeyframeBtn = document.getElementById("requestKeyframeBtn");
const fullscreenBtn = document.getElementById("fullscreenBtn");
const disconnectStreamBtn = document.getElementById("disconnectStreamBtn");

const hudRes = document.getElementById("hudRes");
const hudFps = document.getElementById("hudFps");
const hudBitrate = document.getElementById("hudBitrate");
const hudCodec = document.getElementById("hudCodec");
const hudDropped = document.getElementById("hudDropped");

// Low-latency direct scanout 2D context
const ctx = canvas.getContext("2d", { alpha: false, desynchronized: true });

// Runtime State
let ws = null;
let videoDecoder = null;
let audioDecoder = null;
let audioCtx = null;
let nextAudioPlayTime = 0;
let isAudioMuted = false;

let currentPlatform = null; // "android" | "ios" | "simulator"
let activeCodecId = 1;
let activeCodecString = "avc1.640034";
let codecConfigBytes = null;

// Single-frame-buffer / drop-stale-frame state
let pendingFrame = null;
let rafScheduled = false;
let droppedFrames = 0;

// Telemetry counters
let renderedFramesInWindow = 0;
let bytesInWindow = 0;
let lastTelemetryTime = performance.now();
let toastTimer = null;

// Input state
let isDragging = false;
let isPinching = false;
let hidButtonsMask = 0;

const PRESETS = {
  native: { fps: "0", codec: "1", bitrate: "16000000" },
  esports: { fps: "120", codec: "1", bitrate: "24000000" },
  cinema: { fps: "0", codec: "2", bitrate: "32000000" },
  wifi: { fps: "60", codec: "1", bitrate: "8000000" },
};

// Map browser KeyboardEvent.code -> Android KeyEvent keyCode
const BROWSER_TO_ANDROID_KEY = {
  Backspace: 67,
  Enter: 66,
  Tab: 61,
  Escape: 111,
  ArrowUp: 19,
  ArrowDown: 20,
  ArrowLeft: 21,
  ArrowRight: 22,
  Delete: 112,
  Home: 122,
  End: 123,
  PageUp: 92,
  PageDown: 93,
};

function showToast(message) {
  toastBanner.textContent = message;
  toastBanner.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toastBanner.classList.add("hidden");
  }, 4200);
}

function setEngineStatus(state, label) {
  statusLed.className = `status-led ${state}`;
  statusLabel.textContent = label;
}

function connectWebSocket() {
  ws = new WebSocket(WS_URL);
  ws.binaryType = "arraybuffer";

  ws.onopen = () => {
    setEngineStatus("ready", "Engine Ready");
    ws.send(JSON.stringify({ type: "list_devices" }));
  };

  ws.onmessage = (event) => {
    if (typeof event.data === "string") {
      handleJsonMessage(JSON.parse(event.data));
    } else {
      handleBinaryPacket(new Uint8Array(event.data));
    }
  };

  ws.onclose = () => {
    setEngineStatus("", "Reconnecting…");
    setTimeout(connectWebSocket, 1500);
  };
}

function handleJsonMessage(msg) {
  switch (msg.type) {
    case "devices":
      renderDeviceLists(msg.android || [], msg.airplay, msg.serial_ports || []);
      break;
    case "handshake":
      currentPlatform = msg.platform || "android";
      activeCodecId = msg.codec || 1;
      setupVideoPipeline(msg.width, msg.height, msg.fps, activeCodecId);
      if (msg.audio_codec === 1) {
        setupAudioPipeline();
      }
      canvas.focus();
      break;
    case "codec_profile":
      if (msg.codec_string && msg.codec_string !== activeCodecString && activeCodecId === 1) {
        activeCodecString = msg.codec_string;
        hudCodec.textContent = activeCodecString;
        configureVideoDecoder();
      }
      break;
    case "display_config":
      handleDynamicResize(msg.width, msg.height, msg.fps);
      break;
    case "clipboard":
      if (msg.text) {
        phoneClipboardBox.textContent = `Phone clipboard: ${msg.text}`;
        phoneClipboardBox.classList.remove("hidden");
        navigator.clipboard?.writeText(msg.text).catch(() => {});
      }
      break;
    case "toast":
      showToast(msg.message);
      break;
    case "error":
      showToast(`Error: ${msg.message}`);
      break;
  }
}

function renderDeviceLists(androidDevices, airplay, serialPorts) {
  androidDeviceList.innerHTML = "";
  if (androidDevices.length === 0) {
    const empty = document.createElement("div");
    empty.className = "device-tag";
    empty.textContent = "No Android ADB devices connected.";
    androidDeviceList.appendChild(empty);
  } else {
    for (const dev of androidDevices) {
      const row = document.createElement("div");
      row.className = "device-row";

      const info = document.createElement("div");
      info.className = "device-info";
      const badge = dev.transport === "wifi" ? "Wi-Fi" : "USB";
      info.innerHTML = `<strong>${escapeHtml(dev.model || dev.serial)}</strong><span class="device-tag">${badge} • ${escapeHtml(dev.state)}</span>`;

      const actions = document.createElement("div");
      actions.className = "device-actions";

      if (dev.transport === "usb" && dev.state === "device") {
        const wifiBtn = document.createElement("button");
        wifiBtn.className = "btn-subtle";
        wifiBtn.textContent = "Wi-Fi";
        wifiBtn.title = "Switch USB device to Wireless ADB (port 5555)";
        wifiBtn.onclick = () => {
          ws?.send(JSON.stringify({ type: "switch_usb_to_wifi", serial: dev.serial }));
        };
        actions.appendChild(wifiBtn);
      }

      const mirrorBtn = document.createElement("button");
      mirrorBtn.className = "btn-accent";
      mirrorBtn.textContent = "Mirror";
      mirrorBtn.disabled = dev.state !== "device";
      mirrorBtn.onclick = () => startAndroidSession(dev.serial);
      actions.appendChild(mirrorBtn);

      row.appendChild(info);
      row.appendChild(actions);
      androidDeviceList.appendChild(row);
    }
  }

  if (airplay) {
    const active = airplay.active_ios_source
      ? `Active: ${airplay.active_ios_source}`
      : `AirPlay: ${airplay.device_name} (:${airplay.airplay_port}) • USB :${airplay.ios_usb_port}`;
    iosStatusInfo.textContent = active;
  }

  const prevPort = serialPortSelect.value;
  serialPortSelect.innerHTML = "";
  if (serialPorts.length === 0) {
    const opt = document.createElement("option");
    opt.value = "";
    opt.textContent = "No ESP32 USB serial dongle detected";
    serialPortSelect.appendChild(opt);
  } else {
    for (const p of serialPorts) {
      const opt = document.createElement("option");
      opt.value = p.path;
      opt.textContent = p.label;
      serialPortSelect.appendChild(opt);
    }
    if (prevPort) serialPortSelect.value = prevPort;
  }
}

function startAndroidSession(serial) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  setEngineStatus("ready", `Connecting to ${serial}…`);
  ws.send(
    JSON.stringify({
      type: "connect_android",
      serial,
      bitrate: Number(bitrateSelect.value),
      fps: Number(fpsSelect.value),
      codec: Number(codecSelect.value),
      audio: audioToggle.checked,
    })
  );
}

function setupVideoPipeline(width, height, fps, codecId) {
  closeDecoders();
  codecConfigBytes = null;
  droppedFrames = 0;
  renderedFramesInWindow = 0;
  bytesInWindow = 0;
  lastTelemetryTime = performance.now();

  canvas.width = width;
  canvas.height = height;
  onboardingCard.classList.add("hidden");
  canvasWrapper.classList.remove("hidden");
  stageToolbar.classList.remove("hidden");

  activeCodecString = codecId === 2 ? "hev1.1.6.L153.B0" : "avc1.640034";
  setEngineStatus("streaming", `Streaming (${currentPlatform.toUpperCase()})`);
  hudRes.textContent = `${width}×${height}`;
  hudFps.textContent = `${fps} Hz`;
  hudCodec.textContent = codecId === 2 ? "HEVC" : "H.264";
  hudDropped.textContent = "0";

  if (!("VideoDecoder" in window)) {
    showToast("WebCodecs API requires Chrome, Edge, Safari, or Tauri WebView.");
    return;
  }

  videoDecoder = new VideoDecoder({
    output: onDecodedVideoFrame,
    error: (err) => {
      console.warn("VideoDecoder error, requesting IDR sync:", err);
      ws?.send(JSON.stringify({ type: "request_idr" }));
    },
  });
  configureVideoDecoder();
}

function configureVideoDecoder() {
  if (!videoDecoder || videoDecoder.state === "closed") return;
  try {
    videoDecoder.configure({
      codec: activeCodecString,
      optimizeForLatency: true,
    });
  } catch (err) {
    // Fallback to universal High Profile Level 5.1 if browser rejects specific profile string
    if (activeCodecId === 1 && activeCodecString !== "avc1.640033") {
      activeCodecString = "avc1.640033";
      videoDecoder.configure({
        codec: activeCodecString,
        optimizeForLatency: true,
      });
    }
  }
}

function handleDynamicResize(width, height, fps) {
  canvas.width = width;
  canvas.height = height;
  codecConfigBytes = null;
  hudRes.textContent = `${width}×${height}`;
  showToast(`Display rotated to ${width}×${height} @ ${fps}Hz`);
}

// Single-frame-buffer / drop-stale-frame policy for minimum glass-to-glass latency
function onDecodedVideoFrame(frame) {
  if (pendingFrame !== null) {
    pendingFrame.close();
    droppedFrames++;
    hudDropped.textContent = String(droppedFrames);
  }
  pendingFrame = frame;

  if (!rafScheduled) {
    rafScheduled = true;
    requestAnimationFrame(renderLatestFrame);
  }
}

function renderLatestFrame() {
  rafScheduled = false;
  if (!pendingFrame) return;

  const frame = pendingFrame;
  pendingFrame = null;

  if (canvas.width !== frame.displayWidth && frame.displayWidth > 0) {
    canvas.width = frame.displayWidth;
    canvas.height = frame.displayHeight;
    hudRes.textContent = `${canvas.width}×${canvas.height}`;
  }

  ctx.drawImage(frame, 0, 0, canvas.width, canvas.height);
  frame.close();

  renderedFramesInWindow++;
  const now = performance.now();
  const elapsedSec = (now - lastTelemetryTime) / 1000;
  if (elapsedSec >= 0.5) {
    const fps = Math.round(renderedFramesInWindow / elapsedSec);
    const mbps = ((bytesInWindow * 8) / elapsedSec / 1_000_000).toFixed(1);
    hudFps.textContent = `${fps}`;
    hudBitrate.textContent = `${mbps} Mbps`;
    renderedFramesInWindow = 0;
    bytesInWindow = 0;
    lastTelemetryTime = now;
  }
}

function setupAudioPipeline() {
  if (!("AudioDecoder" in window)) return;
  try {
    audioCtx = new (window.AudioContext || window.webkitAudioContext)({
      latencyHint: "interactive",
      sampleRate: 48000,
    });
    nextAudioPlayTime = 0;

    audioDecoder = new AudioDecoder({
      output: (audioData) => {
        if (isAudioMuted || !audioCtx) {
          audioData.close();
          return;
        }
        const channels = audioData.numberOfChannels;
        const frames = audioData.numberOfFrames;
        const audioBuffer = audioCtx.createBuffer(channels, frames, audioData.sampleRate);
        for (let ch = 0; ch < channels; ch++) {
          const channelData = new Float32Array(frames);
          audioData.copyTo(channelData, { planeIndex: ch, format: "f32-planar" });
          audioBuffer.copyToChannel(channelData, ch);
        }
        audioData.close();

        const src = audioCtx.createBufferSource();
        src.buffer = audioBuffer;
        src.connect(audioCtx.destination);
        const now = audioCtx.currentTime;
        if (nextAudioPlayTime < now || nextAudioPlayTime > now + 0.12) {
          nextAudioPlayTime = now + 0.02; // Cap audio latency at 20ms
        }
        src.start(nextAudioPlayTime);
        nextAudioPlayTime += audioBuffer.duration;
      },
      error: (e) => console.warn("AudioDecoder warning:", e),
    });
  } catch (e) {
    console.warn("WebAudio init skipped:", e);
  }
}

function handleBinaryPacket(bytes) {
  if (bytes.byteLength < 10) return;
  bytesInWindow += bytes.byteLength;

  const kind = bytes[0];
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const ptsUs = Number(view.getBigInt64(1, false));
  const flags = bytes[9];
  const payload = bytes.subarray(10);

  if (kind === PACKET_VIDEO) {
    if (!videoDecoder || videoDecoder.state === "closed") return;

    if ((flags & FLAG_CONFIG) !== 0) {
      codecConfigBytes = payload.slice();
      return;
    }

    const isKey = (flags & FLAG_KEYFRAME) !== 0;
    let chunkData = payload;
    if (isKey && codecConfigBytes) {
      chunkData = new Uint8Array(codecConfigBytes.length + payload.length);
      chunkData.set(codecConfigBytes, 0);
      chunkData.set(payload, codecConfigBytes.length);
    }

    try {
      videoDecoder.decode(
        new EncodedVideoChunk({
          type: isKey ? "key" : "delta",
          timestamp: ptsUs,
          data: chunkData,
        })
      );
    } catch (e) {
      ws?.send(JSON.stringify({ type: "request_idr" }));
    }
  } else if (kind === PACKET_AUDIO && audioDecoder) {
    if ((flags & FLAG_CONFIG) !== 0) {
      try {
        audioDecoder.configure({
          codec: "mp4a.40.2",
          sampleRate: 48000,
          numberOfChannels: 2,
          description: payload.slice(),
        });
      } catch (e) {
        console.warn("AudioDecoder configure failed:", e);
      }
      return;
    }
    if (audioDecoder.state === "configured") {
      try {
        audioDecoder.decode(
          new EncodedAudioChunk({
            type: "key",
            timestamp: ptsUs,
            data: payload,
          })
        );
      } catch (_) {}
    }
  }
}

function closeDecoders() {
  if (pendingFrame) {
    pendingFrame.close();
    pendingFrame = null;
  }
  if (videoDecoder) {
    try {
      videoDecoder.close();
    } catch (_) {}
    videoDecoder = null;
  }
  if (audioDecoder) {
    try {
      audioDecoder.close();
    } catch (_) {}
    audioDecoder = null;
  }
  if (audioCtx) {
    audioCtx.close().catch(() => {});
    audioCtx = null;
  }
}

// Coordinate & Control Packet Senders
function getNormalizedPos(evt) {
  const rect = canvas.getBoundingClientRect();
  const x = Math.max(0, Math.min(1, (evt.clientX - rect.left) / rect.width));
  const y = Math.max(0, Math.min(1, (evt.clientY - rect.top) / rect.height));
  return [x, y];
}

function sendTouchPacket(type, pointerId, normX, normY, pressure = 1.0) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const buf = new ArrayBuffer(14);
  const view = new DataView(buf);
  view.setUint8(0, type);
  view.setUint8(1, pointerId);
  view.setFloat32(2, normX, false);
  view.setFloat32(6, normY, false);
  view.setFloat32(10, type === CTRL_TOUCH_UP ? 0.0 : pressure, false);
  ws.send(buf);
}

function sendKeyPacket(action, keyCode, metaState = 0) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const buf = new ArrayBuffer(10);
  const view = new DataView(buf);
  view.setUint8(0, CTRL_KEY_EVENT);
  view.setUint8(1, action);
  view.setInt32(2, keyCode, false);
  view.setInt32(6, metaState, false);
  ws.send(buf);
}

function tapAndroidKey(keyCode) {
  sendKeyPacket(0, keyCode, 0);
  sendKeyPacket(1, keyCode, 0);
}

function updatePinchMirrorVisual(normX, normY, show) {
  if (!show) {
    pinchMirrorDot.classList.add("hidden");
    return;
  }
  const mirrorX = 1.0 - normX;
  const mirrorY = 1.0 - normY;
  pinchMirrorDot.style.left = `${mirrorX * 100}%`;
  pinchMirrorDot.style.top = `${mirrorY * 100}%`;
  pinchMirrorDot.classList.remove("hidden");
}

// Pointer & Mouse Handling (Android Direct Touch, Simulator, iOS WDA, and iOS BLE HID Pointer Lock)
canvas.addEventListener("pointerdown", (e) => {
  canvas.focus();
  if (audioCtx && audioCtx.state === "suspended") {
    audioCtx.resume();
  }

  // iOS BLE HID relative mouse mode via Pointer Lock
  if (currentPlatform === "ios" && iosControlMode.value === "hid") {
    if (document.pointerLockElement !== canvas) {
      canvas.requestPointerLock?.();
      showToast("Pointer locked for iOS BLE HID mouse. Press Esc to release.");
      return;
    }
    if (e.button === 0) hidButtonsMask |= 1;
    if (e.button === 2) hidButtonsMask |= 2;
    ws?.send(JSON.stringify({ type: "hid_mouse", buttons: hidButtonsMask, dx: 0, dy: 0, wheel: 0 }));
    return;
  }

  if (e.button === 2) {
    tapAndroidKey(4); // Right-click -> Back
    return;
  }
  if (e.button === 1) {
    e.preventDefault();
    tapAndroidKey(3); // Middle-click -> Home
    return;
  }

  canvas.setPointerCapture(e.pointerId);
  isDragging = true;
  isPinching = e.altKey;
  const [nx, ny] = getNormalizedPos(e);
  sendTouchPacket(CTRL_TOUCH_DOWN, 0, nx, ny, e.pressure || 1.0);

  if (isPinching) {
    sendTouchPacket(CTRL_TOUCH_DOWN, 1, 1.0 - nx, 1.0 - ny, 1.0);
    updatePinchMirrorVisual(nx, ny, true);
  }
});

canvas.addEventListener("pointermove", (e) => {
  if (currentPlatform === "ios" && iosControlMode.value === "hid") {
    if (document.pointerLockElement === canvas) {
      ws?.send(
        JSON.stringify({
          type: "hid_mouse",
          buttons: hidButtonsMask,
          dx: e.movementX,
          dy: e.movementY,
          wheel: 0,
        })
      );
    }
    return;
  }

  if (!isDragging) return;
  const [nx, ny] = getNormalizedPos(e);
  sendTouchPacket(CTRL_TOUCH_MOVE, 0, nx, ny, e.pressure || 1.0);
  if (isPinching) {
    sendTouchPacket(CTRL_TOUCH_MOVE, 1, 1.0 - nx, 1.0 - ny, 1.0);
    updatePinchMirrorVisual(nx, ny, true);
  }
});

canvas.addEventListener("pointerup", (e) => {
  if (currentPlatform === "ios" && iosControlMode.value === "hid") {
    if (e.button === 0) hidButtonsMask &= ~1;
    if (e.button === 2) hidButtonsMask &= ~2;
    ws?.send(JSON.stringify({ type: "hid_mouse", buttons: hidButtonsMask, dx: 0, dy: 0, wheel: 0 }));
    return;
  }

  if (!isDragging) return;
  const [nx, ny] = getNormalizedPos(e);
  if (isPinching) {
    sendTouchPacket(CTRL_TOUCH_UP, 1, 1.0 - nx, 1.0 - ny, 0.0);
    updatePinchMirrorVisual(0, 0, false);
  }
  sendTouchPacket(CTRL_TOUCH_UP, 0, nx, ny, 0.0);
  isDragging = false;
  isPinching = false;
});

canvas.addEventListener("contextmenu", (e) => e.preventDefault());

canvas.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    if (!ws || ws.readyState !== WebSocket.OPEN) return;

    if (currentPlatform === "ios" && iosControlMode.value === "hid") {
      ws.send(
        JSON.stringify({
          type: "hid_mouse",
          buttons: hidButtonsMask,
          dx: 0,
          dy: 0,
          wheel: -Math.sign(e.deltaY),
        })
      );
      return;
    }

    const [nx, ny] = getNormalizedPos(e);
    const buf = new ArrayBuffer(17);
    const view = new DataView(buf);
    view.setUint8(0, CTRL_SCROLL);
    view.setFloat32(1, nx, false);
    view.setFloat32(5, ny, false);
    view.setFloat32(9, -Math.sign(e.deltaX), false);
    view.setFloat32(13, -Math.sign(e.deltaY), false);
    ws.send(buf);
  },
  { passive: false }
);

// Direct PC Keyboard Input on Canvas
canvas.addEventListener("keydown", async (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") {
    e.preventDefault();
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        ws?.send(JSON.stringify({ type: "set_clipboard", text, paste: true }));
        showToast("Pasted PC clipboard to phone");
      }
    } catch (_) {}
    return;
  }

  if (BROWSER_TO_ANDROID_KEY[e.code]) {
    e.preventDefault();
    tapAndroidKey(BROWSER_TO_ANDROID_KEY[e.code]);
    return;
  }

  if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
    e.preventDefault();
    ws?.send(JSON.stringify({ type: "inject_text", text: e.key }));
  }
});

// UI Controls & Event Listeners
iosControlMode.addEventListener("change", () => {
  const mode = iosControlMode.value;
  hidPortGroup.classList.toggle("hidden", mode !== "hid");
  wdaEndpointGroup.classList.toggle("hidden", mode !== "wda");
});

presetSelect.addEventListener("change", () => {
  const p = PRESETS[presetSelect.value];
  if (p) {
    fpsSelect.value = p.fps;
    codecSelect.value = p.codec;
    bitrateSelect.value = p.bitrate;
    localStorage.setItem("mirroring_preset", presetSelect.value);
  }
});

const savedPreset = localStorage.getItem("mirroring_preset");
if (savedPreset && PRESETS[savedPreset]) {
  presetSelect.value = savedPreset;
  fpsSelect.value = PRESETS[savedPreset].fps;
  codecSelect.value = PRESETS[savedPreset].codec;
  bitrateSelect.value = PRESETS[savedPreset].bitrate;
}

refreshDevicesBtn.addEventListener("click", () => {
  ws?.send(JSON.stringify({ type: "list_devices" }));
});

connectWirelessBtn.addEventListener("click", () => {
  const address = wirelessIpInput.value.trim();
  if (!address) return;
  ws?.send(JSON.stringify({ type: "connect_wireless_adb", address }));
});

connectIosBtn.addEventListener("click", () => {
  ws?.send(
    JSON.stringify({
      type: "connect_ios",
      control_mode: iosControlMode.value,
      serial_port: serialPortSelect.value || null,
      wda_endpoint: wdaEndpointInput.value.trim() || null,
    })
  );
});

launchSimBtn.addEventListener("click", () => {
  ws?.send(
    JSON.stringify({
      type: "connect_simulator",
      fps: Number(fpsSelect.value) || 120,
    })
  );
});

screenOffToggle.addEventListener("change", () => {
  ws?.send(JSON.stringify({ type: "set_screen_power", off: screenOffToggle.checked }));
});

sendClipboardBtn.addEventListener("click", () => {
  const text = clipboardInput.value;
  if (!text) return;
  ws?.send(JSON.stringify({ type: "set_clipboard", text, paste: true }));
  clipboardInput.value = "";
  showToast("Sent & pasted text on phone");
});

clipboardInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    sendClipboardBtn.click();
  }
});

document.querySelectorAll(".hw-key-btn").forEach((btn) => {
  btn.addEventListener("click", () => tapAndroidKey(Number(btn.dataset.key)));
});

toggleHudBtn.addEventListener("click", () => {
  telemetryBar.classList.toggle("hidden");
});

rotateViewBtn.addEventListener("click", () => {
  if (currentPlatform === "simulator") {
    tapAndroidKey(288); // Triggers live DisplayConfig rotation on virtual phone
  } else {
    tapAndroidKey(288);
  }
});

muteAudioBtn.addEventListener("click", () => {
  isAudioMuted = !isAudioMuted;
  muteAudioBtn.textContent = isAudioMuted ? "Unmute Audio" : "Mute Audio";
});

requestKeyframeBtn.addEventListener("click", () => {
  ws?.send(JSON.stringify({ type: "request_idr" }));
});

fullscreenBtn.addEventListener("click", () => {
  if (!document.fullscreenElement) {
    viewportStage.requestFullscreen?.();
  } else {
    document.exitFullscreen?.();
  }
});

disconnectStreamBtn.addEventListener("click", () => {
  ws?.send(JSON.stringify({ type: "disconnect" }));
  if (document.pointerLockElement === canvas) {
    document.exitPointerLock?.();
  }
  closeDecoders();
  currentPlatform = null;
  canvasWrapper.classList.add("hidden");
  stageToolbar.classList.add("hidden");
  onboardingCard.classList.remove("hidden");
  setEngineStatus("ready", "Engine Ready");
  hudRes.textContent = "—";
  hudFps.textContent = "—";
  hudBitrate.textContent = "—";
  hudCodec.textContent = "—";
});

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

connectWebSocket();
