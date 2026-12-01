const WS_URL = "ws://127.0.0.1:8788";

const CTRL_TOUCH_DOWN = 1;
const CTRL_TOUCH_MOVE = 2;
const CTRL_TOUCH_UP = 3;
const CTRL_SCROLL = 4;
const CTRL_KEY_EVENT = 5;

const FLAG_KEYFRAME = 1 << 0;
const FLAG_CONFIG = 1 << 1;

const deviceListEl = document.getElementById("deviceList");
const refreshBtn = document.getElementById("refreshBtn");
const disconnectBtn = document.getElementById("disconnectBtn");
const fpsSelect = document.getElementById("fpsSelect");
const bitrateSelect = document.getElementById("bitrateSelect");
const canvas = document.getElementById("screenCanvas");
const ctx = canvas.getContext("2d");
const placeholderEl = document.getElementById("stagePlaceholder");

const hudStatus = document.getElementById("hudStatus");
const hudRes = document.getElementById("hudRes");
const hudFps = document.getElementById("hudFps");
const hudCodec = document.getElementById("hudCodec");

let ws = null;
let decoder = null;
let codecConfigBytes = null;
let isDragging = false;
let framesThisSecond = 0;
let lastFpsTick = performance.now();

function connectWebSocket() {
  ws = new WebSocket(WS_URL);
  ws.binaryType = "arraybuffer";

  ws.onopen = () => {
    hudStatus.textContent = "Ready";
    ws.send(JSON.stringify({ type: "list_devices" }));
  };

  ws.onmessage = async (event) => {
    if (typeof event.data === "string") {
      const msg = JSON.parse(event.data);
      handleJsonMessage(msg);
    } else {
      handleBinaryFrame(new Uint8Array(event.data));
    }
  };

  ws.onclose = () => {
    hudStatus.textContent = "Disconnected";
    setTimeout(connectWebSocket, 1500);
  };
}

function handleJsonMessage(msg) {
  if (msg.type === "devices") {
    renderDevices(msg.android || [], msg.airplay);
  } else if (msg.type === "handshake") {
    setupDecoder(msg.width, msg.height, msg.fps, msg.codec);
  } else if (msg.type === "error") {
    hudStatus.textContent = "Error";
    alert(msg.message);
  }
}

function renderDevices(androidDevices, airplay) {
  deviceListEl.innerHTML = "";

  if (androidDevices.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = "No Android ADB devices detected.";
    deviceListEl.appendChild(empty);
  } else {
    for (const dev of androidDevices) {
      const item = document.createElement("div");
      item.className = "device-item";

      const meta = document.createElement("div");
      meta.className = "device-meta";
      meta.innerHTML = `<strong>${dev.model || dev.serial}</strong><span class="device-sub">Android • ${dev.state}</span>`;

      const btn = document.createElement("button");
      btn.className = "btn-primary";
      btn.textContent = "Mirror";
      btn.disabled = dev.state !== "device";
      btn.onclick = () => startAndroidMirror(dev.serial);

      item.appendChild(meta);
      item.appendChild(btn);
      deviceListEl.appendChild(item);
    }
  }

  if (airplay) {
    const item = document.createElement("div");
    item.className = "device-item";
    item.innerHTML = `<div class="device-meta"><strong>${airplay.device_name}</strong><span class="device-sub">iOS AirPlay Receiver (Port ${airplay.airplay_port})</span></div>`;
    deviceListEl.appendChild(item);
  }
}

function startAndroidMirror(serial) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  hudStatus.textContent = "Connecting…";
  disconnectBtn.disabled = false;
  ws.send(
    JSON.stringify({
      type: "connect_android",
      serial,
      bitrate: Number(bitrateSelect.value),
      fps: Number(fpsSelect.value),
    })
  );
}

function setupDecoder(width, height, fps, codecId) {
  if (decoder) {
    decoder.close();
  }
  codecConfigBytes = null;
  canvas.width = width;
  canvas.height = height;
  canvas.classList.remove("hidden");
  placeholderEl.classList.add("hidden");

  hudStatus.textContent = "Streaming";
  hudRes.textContent = `${width}×${height}`;
  hudCodec.textContent = codecId === 2 ? "H.265 (HEVC)" : "H.264 (AVC)";
  hudFps.textContent = `${fps} Hz target`;

  if (!("VideoDecoder" in window)) {
    hudStatus.textContent = "WebCodecs unsupported";
    return;
  }

  decoder = new VideoDecoder({
    output: (frame) => {
      ctx.drawImage(frame, 0, 0, canvas.width, canvas.height);
      frame.close();
      framesThisSecond++;
      const now = performance.now();
      if (now - lastFpsTick >= 1000) {
        hudFps.textContent = `${framesThisSecond} FPS`;
        framesThisSecond = 0;
        lastFpsTick = now;
      }
    },
    error: (err) => {
      console.error("VideoDecoder error:", err);
      ws?.send(JSON.stringify({ type: "request_idr" }));
    },
  });

  decoder.configure({
    codec: codecId === 2 ? "hvc1.1.6.L93.B0" : "avc1.64002A",
    optimizeForLatency: true,
  });
}

function handleBinaryFrame(bytes) {
  if (!decoder || bytes.byteLength < 10) return;

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const ptsUs = Number(view.getBigInt64(0, false));
  const flags = bytes[8];
  const payload = bytes.subarray(9);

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
    decoder.decode(
      new EncodedVideoChunk({
        type: isKey ? "key" : "delta",
        timestamp: ptsUs,
        data: chunkData,
      })
    );
  } catch (e) {
    console.warn("Decode chunk failed:", e);
  }
}

function getNormalizedPos(evt) {
  const rect = canvas.getBoundingClientRect();
  const x = Math.max(0, Math.min(1, (evt.clientX - rect.left) / rect.width));
  const y = Math.max(0, Math.min(1, (evt.clientY - rect.top) / rect.height));
  return [x, y];
}

function sendTouch(type, normX, normY) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const buf = new ArrayBuffer(10);
  const view = new DataView(buf);
  view.setUint8(0, type);
  view.setUint8(1, 0); // pointerId
  view.setFloat32(2, normX, false);
  view.setFloat32(6, normY, false);
  ws.send(buf);
}

function sendKey(keyCode) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  for (const action of [0, 1]) {
    const buf = new ArrayBuffer(6);
    const view = new DataView(buf);
    view.setUint8(0, CTRL_KEY_EVENT);
    view.setUint8(1, action);
    view.setInt32(2, keyCode, false);
    ws.send(buf);
  }
}

canvas.addEventListener("pointerdown", (e) => {
  if (e.button === 2) {
    sendKey(4); // Android KEYCODE_BACK
    return;
  }
  canvas.setPointerCapture(e.pointerId);
  isDragging = true;
  const [nx, ny] = getNormalizedPos(e);
  sendTouch(CTRL_TOUCH_DOWN, nx, ny);
});

canvas.addEventListener("pointermove", (e) => {
  if (!isDragging) return;
  const [nx, ny] = getNormalizedPos(e);
  sendTouch(CTRL_TOUCH_MOVE, nx, ny);
});

canvas.addEventListener("pointerup", (e) => {
  if (!isDragging) return;
  isDragging = false;
  const [nx, ny] = getNormalizedPos(e);
  sendTouch(CTRL_TOUCH_UP, nx, ny);
});

canvas.addEventListener("contextmenu", (e) => e.preventDefault());

canvas.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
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

document.querySelectorAll("[data-key]").forEach((btn) => {
  btn.addEventListener("click", () => sendKey(Number(btn.dataset.key)));
});

refreshBtn.addEventListener("click", () => {
  ws?.send(JSON.stringify({ type: "list_devices" }));
});

disconnectBtn.addEventListener("click", () => {
  ws?.send(JSON.stringify({ type: "disconnect" }));
  if (decoder) {
    decoder.close();
    decoder = null;
  }
  canvas.classList.add("hidden");
  placeholderEl.classList.remove("hidden");
  disconnectBtn.disabled = true;
  hudStatus.textContent = "Ready";
  hudRes.textContent = "—";
  hudFps.textContent = "—";
  hudCodec.textContent = "—";
});

connectWebSocket();
