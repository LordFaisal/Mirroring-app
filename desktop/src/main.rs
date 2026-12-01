mod adb;
mod airplay;
mod hid_bridge;
mod input;
mod protocol;
mod simulator;
mod wda;

use airplay::{IosReceiverHub, IosStreamEvent};
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use hid_bridge::{HidBridgePacket, HidSerialWriter};
use input::{map_rotated_coords, to_hid_delta};
use protocol::{
    parse_avc_codec_string, ControlMessage, StreamPacket, VideoHandshake, CODEC_H264, FLAG_CONFIG,
};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::Message;
use wda::WdaClient;

const HTTP_ADDR: &str = "0.0.0.0:8787";
const WS_ADDR: &str = "0.0.0.0:8788";
const ADB_LOCAL_PORT: u16 = 27183;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientCommand {
    ListDevices,
    ConnectAndroid {
        serial: String,
        #[serde(default = "default_bitrate")]
        bitrate: u32,
        #[serde(default)]
        fps: u16,
        #[serde(default = "default_codec")]
        codec: u8,
        #[serde(default = "default_true")]
        audio: bool,
    },
    ConnectWirelessAdb {
        address: String,
    },
    SwitchUsbToWifi {
        serial: String,
    },
    ConnectIos {
        #[serde(default)]
        control_mode: String, // "hid" | "wda" | "none"
        #[serde(default)]
        serial_port: Option<String>,
        #[serde(default)]
        wda_endpoint: Option<String>,
    },
    ConnectSimulator {
        #[serde(default)]
        fps: u16,
    },
    HidMouse {
        buttons: u8,
        dx: f32,
        dy: f32,
        #[serde(default)]
        wheel: i8,
        #[serde(default = "default_sensitivity")]
        sensitivity: f32,
    },
    InjectText {
        text: String,
    },
    SetClipboard {
        text: String,
        #[serde(default)]
        paste: bool,
    },
    SetScreenPower {
        off: bool,
    },
    RequestIdr,
    Disconnect,
}

fn default_bitrate() -> u32 {
    16_000_000
}
fn default_codec() -> u8 {
    CODEC_H264
}
fn default_true() -> bool {
    true
}
fn default_sensitivity() -> f32 {
    1.0
}

fn find_ui_dir() -> PathBuf {
    let candidates = [
        PathBuf::from("ui"),
        PathBuf::from("desktop/ui"),
        PathBuf::from("../ui"),
    ];
    for c in candidates {
        if c.join("index.html").exists() {
            return c;
        }
    }
    PathBuf::from("ui")
}

fn find_dex_path() -> PathBuf {
    let candidates = [
        PathBuf::from("../android-server/build/mirroring-server.dex"),
        PathBuf::from("android-server/build/mirroring-server.dex"),
        PathBuf::from("mirroring-server.dex"),
    ];
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from("../android-server/build/mirroring-server.dex")
}

#[tokio::main]
async fn main() -> Result<()> {
    let ui_dir = Arc::new(find_ui_dir());
    let dex_path = Arc::new(find_dex_path());
    let ios_hub = IosReceiverHub::new();
    ios_hub.spawn_services();

    println!("Mirroring App Desktop Studio v0.2.0");
    println!("  Viewer UI:        http://127.0.0.1:8787");
    println!("  Stream WebSocket: ws://127.0.0.1:8787/ws (and :8788)");
    println!("  Android DEX:      {}", dex_path.display());

    let http_ui = ui_dir.clone();
    let http_dex = dex_path.clone();
    let http_hub = ios_hub.clone();
    tokio::spawn(async move {
        if let Err(e) = run_http_server(http_ui, http_dex, http_hub).await {
            eprintln!("HTTP server error: {e:#}");
        }
    });

    run_ws_server(dex_path, ios_hub).await
}

async fn run_http_server(
    ui_dir: Arc<PathBuf>,
    dex_path: Arc<PathBuf>,
    ios_hub: Arc<IosReceiverHub>,
) -> Result<()> {
    let listener = TcpListener::bind(HTTP_ADDR).await?;
    loop {
        let (mut socket, addr) = listener.accept().await?;
        let dir = ui_dir.clone();
        let dex = dex_path.clone();
        let hub = ios_hub.clone();
        tokio::spawn(async move {
            let mut peek_buf = [0u8; 1024];
            if let Ok(pn) = socket.peek(&mut peek_buf).await {
                let header_preview = String::from_utf8_lossy(&peek_buf[..pn]).to_ascii_lowercase();
                if header_preview.contains("upgrade: websocket") {
                    if let Err(e) = handle_ws_client(socket, dex, hub).await {
                        eprintln!("WebSocket client error ({addr}): {e:#}");
                    }
                    return;
                }
            }

            let mut buf = [0u8; 2048];
            let Ok(n) = socket.read(&mut buf).await else { return };
            if n == 0 {
                return;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let raw_path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let path = raw_path.split('?').next().unwrap_or("/");

            if path == "/health" {
                let body = r#"{"status":"ok","version":"0.2.0"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                return;
            }

            let rel = match path {
                "/" | "/index.html" => "index.html",
                "/styles.css" => "styles.css",
                "/app.js" => "app.js",
                _ => {
                    let _ = socket
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
                        .await;
                    return;
                }
            };

            let file_path = dir.join(rel);
            match tokio::fs::read(&file_path).await {
                Ok(body) => {
                    let content_type = if rel.ends_with(".html") {
                        "text/html; charset=utf-8"
                    } else if rel.ends_with(".css") {
                        "text/css; charset=utf-8"
                    } else {
                        "application/javascript; charset=utf-8"
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                }
                Err(_) => {
                    let _ = socket
                        .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\n\r\nError")
                        .await;
                }
            }
        });
    }
}

async fn run_ws_server(dex_path: Arc<PathBuf>, ios_hub: Arc<IosReceiverHub>) -> Result<()> {
    let listener = TcpListener::bind(WS_ADDR).await?;
    loop {
        let (stream, addr) = listener.accept().await?;
        let dex = dex_path.clone();
        let hub = ios_hub.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_ws_client(stream, dex, hub).await {
                eprintln!("WebSocket client error ({addr}): {e:#}");
            }
        });
    }
}

async fn send_device_snapshot(out_tx: &mpsc::Sender<Message>, ios_hub: &IosReceiverHub) {
    let devices = adb::list_devices().await.unwrap_or_default();
    let airplay = ios_hub.snapshot_config().await;
    let serial_ports = hid_bridge::list_serial_ports();
    let payload = serde_json::json!({
        "type": "devices",
        "android": devices,
        "airplay": airplay,
        "serial_ports": serial_ports,
    });
    let _ = out_tx.send(Message::Text(payload.to_string().into())).await;
}

async fn handle_ws_client(
    stream: TcpStream,
    dex_path: Arc<PathBuf>,
    ios_hub: Arc<IosReceiverHub>,
) -> Result<()> {
    let ws = tokio_tungstenite::accept_async(stream).await?;
    let (mut ws_tx, mut ws_rx) = ws.split();

    let (out_tx, mut out_rx) = mpsc::channel::<Message>(128);
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    // Live device watcher task
    let poll_tx = out_tx.clone();
    let poll_hub = ios_hub.clone();
    let watcher_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(2500));
        loop {
            interval.tick().await;
            send_device_snapshot(&poll_tx, &poll_hub).await;
        }
    });

    let control_tx: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>> = Arc::new(Mutex::new(None));
    let session_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let hid_writer: Arc<Mutex<Option<HidSerialWriter>>> = Arc::new(Mutex::new(None));

    while let Some(msg) = ws_rx.next().await {
        let msg = msg?;
        match msg {
            Message::Text(txt) => {
                let Ok(cmd) = serde_json::from_str::<ClientCommand>(&txt) else {
                    continue;
                };
                match cmd {
                    ClientCommand::ListDevices => {
                        send_device_snapshot(&out_tx, &ios_hub).await;
                    }
                    ClientCommand::ConnectWirelessAdb { address } => {
                        let res = adb::connect_wireless(&address).await;
                        let resp = match res {
                            Ok(info) => serde_json::json!({ "type": "toast", "level": "ok", "message": info }),
                            Err(e) => serde_json::json!({ "type": "error", "message": format!("{e:#}") }),
                        };
                        let _ = out_tx.send(Message::Text(resp.to_string().into())).await;
                        send_device_snapshot(&out_tx, &ios_hub).await;
                    }
                    ClientCommand::SwitchUsbToWifi { serial } => {
                        let res = adb::switch_to_wireless(&serial, 5555).await;
                        let resp = match res {
                            Ok(ep) => serde_json::json!({
                                "type": "toast",
                                "level": "ok",
                                "message": format!("Switched to Wireless ADB at {ep}. You can unplug USB.")
                            }),
                            Err(e) => serde_json::json!({ "type": "error", "message": format!("{e:#}") }),
                        };
                        let _ = out_tx.send(Message::Text(resp.to_string().into())).await;
                        send_device_snapshot(&out_tx, &ios_hub).await;
                    }
                    ClientCommand::ConnectAndroid {
                        serial,
                        bitrate,
                        fps,
                        codec,
                        audio,
                    } => {
                        abort_current_session(&session_task, &control_tx).await;
                        let (ctrl_in, ctrl_out) = mpsc::channel::<Vec<u8>>(256);
                        *control_tx.lock().await = Some(ctrl_in);

                        let tx = out_tx.clone();
                        let dex = dex_path.clone();
                        let handle = tokio::spawn(async move {
                            if let Err(e) = run_android_session(
                                &serial, &dex, bitrate, codec, fps, audio, tx.clone(), ctrl_out,
                            )
                            .await
                            {
                                let err_msg = serde_json::json!({
                                    "type": "error",
                                    "message": format!("{e:#}"),
                                });
                                let _ = tx.send(Message::Text(err_msg.to_string().into())).await;
                            }
                        });
                        *session_task.lock().await = Some(handle);
                    }
                    ClientCommand::ConnectIos {
                        control_mode,
                        serial_port,
                        wda_endpoint,
                    } => {
                        abort_current_session(&session_task, &control_tx).await;
                        if control_mode == "hid" {
                            if let Some(port) = serial_port.as_deref() {
                                match HidSerialWriter::open(port) {
                                    Ok(w) => *hid_writer.lock().await = Some(w),
                                    Err(e) => {
                                        let err_msg = serde_json::json!({
                                            "type": "error",
                                            "message": format!("{e:#}"),
                                        });
                                        let _ = out_tx.send(Message::Text(err_msg.to_string().into())).await;
                                    }
                                }
                            }
                        }

                        let (ctrl_in, ctrl_out) = mpsc::channel::<Vec<u8>>(256);
                        *control_tx.lock().await = Some(ctrl_in);

                        let tx = out_tx.clone();
                        let hub = ios_hub.clone();
                        let handle = tokio::spawn(async move {
                            if let Err(e) =
                                run_ios_session(hub, control_mode, wda_endpoint, tx.clone(), ctrl_out)
                                    .await
                            {
                                let err_msg = serde_json::json!({
                                    "type": "error",
                                    "message": format!("{e:#}"),
                                });
                                let _ = tx.send(Message::Text(err_msg.to_string().into())).await;
                            }
                        });
                        *session_task.lock().await = Some(handle);
                    }
                    ClientCommand::ConnectSimulator { fps } => {
                        abort_current_session(&session_task, &control_tx).await;
                        let (ctrl_in, ctrl_out) = mpsc::channel::<Vec<u8>>(256);
                        *control_tx.lock().await = Some(ctrl_in);

                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            if let Err(e) = run_simulator_bridge(fps, tx.clone(), ctrl_out).await {
                                let err_msg = serde_json::json!({
                                    "type": "error",
                                    "message": format!("{e:#}"),
                                });
                                let _ = tx.send(Message::Text(err_msg.to_string().into())).await;
                            }
                        });
                        *session_task.lock().await = Some(handle);
                    }
                    ClientCommand::HidMouse {
                        buttons,
                        dx,
                        dy,
                        wheel,
                        sensitivity,
                    } => {
                        if let Some(writer) = hid_writer.lock().await.as_mut() {
                            let (ix, iy) = to_hid_delta(dx, dy, sensitivity);
                            let _ = writer.send(HidBridgePacket::mouse(buttons, ix, iy, wheel));
                        }
                    }
                    ClientCommand::InjectText { text } => {
                        send_ctrl(&control_tx, ControlMessage::InjectText { text }).await;
                    }
                    ClientCommand::SetClipboard { text, paste } => {
                        send_ctrl(&control_tx, ControlMessage::SetClipboard { paste, text }).await;
                    }
                    ClientCommand::SetScreenPower { off } => {
                        let mode = if off { 0 } else { 2 };
                        send_ctrl(&control_tx, ControlMessage::SetScreenPower { mode }).await;
                    }
                    ClientCommand::RequestIdr => {
                        send_ctrl(&control_tx, ControlMessage::RequestIdr).await;
                    }
                    ClientCommand::Disconnect => {
                        abort_current_session(&session_task, &control_tx).await;
                        *hid_writer.lock().await = None;
                        let _ = adb::remove_forward("any", ADB_LOCAL_PORT).await;
                    }
                }
            }
            Message::Binary(bytes) => {
                if let Some(tx) = control_tx.lock().await.as_ref() {
                    let _ = tx.try_send(bytes.to_vec());
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    abort_current_session(&session_task, &control_tx).await;
    watcher_task.abort();
    writer_task.abort();
    Ok(())
}

async fn abort_current_session(
    session_task: &Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    control_tx: &Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
) {
    if let Some(handle) = session_task.lock().await.take() {
        handle.abort();
    }
    *control_tx.lock().await = None;
}

async fn send_ctrl(
    control_tx: &Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
    msg: ControlMessage,
) {
    if let Some(tx) = control_tx.lock().await.as_ref() {
        let _ = tx.send(msg.encode()).await;
    }
}

async fn forward_stream_packet(ws_out: &mpsc::Sender<Message>, pkt: &StreamPacket) -> bool {
    match pkt {
        StreamPacket::Video { flags, payload, .. } => {
            if (*flags & FLAG_CONFIG) != 0 {
                if let Some(codec_str) = parse_avc_codec_string(payload) {
                    let meta = serde_json::json!({
                        "type": "codec_profile",
                        "codec_string": codec_str,
                    });
                    let _ = ws_out.send(Message::Text(meta.to_string().into())).await;
                }
            }
            if let Some(bin) = pkt.encode_ws_binary() {
                return ws_out.send(Message::Binary(bin.into())).await.is_ok();
            }
            true
        }
        StreamPacket::Audio { .. } => {
            if let Some(bin) = pkt.encode_ws_binary() {
                return ws_out.send(Message::Binary(bin.into())).await.is_ok();
            }
            true
        }
        StreamPacket::DisplayConfig {
            width,
            height,
            fps,
            rotation,
        } => {
            let cfg = serde_json::json!({
                "type": "display_config",
                "width": width,
                "height": height,
                "fps": fps,
                "rotation": rotation,
            });
            ws_out.send(Message::Text(cfg.to_string().into())).await.is_ok()
        }
        StreamPacket::Clipboard { text } => {
            let clip = serde_json::json!({
                "type": "clipboard",
                "text": text,
            });
            ws_out.send(Message::Text(clip.to_string().into())).await.is_ok()
        }
    }
}

async fn emit_handshake(ws_out: &mpsc::Sender<Message>, hs: &VideoHandshake, platform: &str) -> Result<()> {
    let hs_json = serde_json::json!({
        "type": "handshake",
        "platform": platform,
        "width": hs.width,
        "height": hs.height,
        "fps": hs.fps,
        "codec": hs.video_codec,
        "rotation": hs.rotation,
        "audio_codec": hs.audio_codec,
    });
    ws_out.send(Message::Text(hs_json.to_string().into())).await?;
    Ok(())
}

async fn run_android_session(
    serial: &str,
    dex_path: &PathBuf,
    bitrate: u32,
    codec: u8,
    fps_override: u16,
    enable_audio: bool,
    ws_out: mpsc::Sender<Message>,
    mut ctrl_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    adb::push_server(serial, dex_path).await?;
    adb::forward_port(serial, ADB_LOCAL_PORT).await?;

    let mut child = adb::spawn_device_server(serial, bitrate, codec, fps_override, enable_audio)?;
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;

    let mut video_stream = TcpStream::connect(("127.0.0.1", ADB_LOCAL_PORT)).await?;
    let mut ctrl_stream = TcpStream::connect(("127.0.0.1", ADB_LOCAL_PORT)).await?;

    let handshake = VideoHandshake::read_from(&mut video_stream).await?;
    emit_handshake(&ws_out, &handshake, "android").await?;

    let ctrl_writer = tokio::spawn(async move {
        while let Some(pkt) = ctrl_rx.recv().await {
            if ctrl_stream.write_all(&pkt).await.is_err() {
                break;
            }
        }
    });

    while let Ok(pkt) = StreamPacket::read_from(&mut video_stream, handshake.version).await {
        if !forward_stream_packet(&ws_out, &pkt).await {
            break;
        }
    }

    ctrl_writer.abort();
    let _ = child.kill().await;
    adb::remove_forward(serial, ADB_LOCAL_PORT).await?;
    Ok(())
}

async fn run_ios_session(
    hub: Arc<IosReceiverHub>,
    control_mode: String,
    wda_endpoint: Option<String>,
    ws_out: mpsc::Sender<Message>,
    mut ctrl_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    let mut rx = hub.tx.subscribe();

    // Optional Tier 2 WebDriverAgent session
    let mut wda_client = if control_mode == "wda" {
        let ep = wda_endpoint.unwrap_or_else(|| "127.0.0.1:8100".to_string());
        let mut client = WdaClient::new(&ep);
        client.connect_and_init().await?;
        Some(client)
    } else {
        None
    };

    // If an iPhone is already streaming via AirPlay or ReplayKit USB, immediately emit handshake + cached SPS/PPS
    if let Some((hs, _)) = hub.latest_handshake.read().await.clone() {
        emit_handshake(&ws_out, &hs, "ios").await?;
        if let Some(cfg) = hub.latest_sps_pps.read().await.clone() {
            let _ = forward_stream_packet(
                &ws_out,
                &StreamPacket::Video {
                    pts_us: 0,
                    flags: FLAG_CONFIG,
                    payload: cfg,
                },
            )
            .await;
        }
    } else {
        let waiting = serde_json::json!({
            "type": "toast",
            "level": "info",
            "message": "Listening for iPhone AirPlay ('MirroringApp-PC') or USB ReplayKit broadcast on port 27184…"
        });
        let _ = ws_out.send(Message::Text(waiting.to_string().into())).await;
    }

    let mut drag_start: Option<(f32, f32, std::time::Instant)> = None;
    let mut current_rotation = 0u8;

    loop {
        tokio::select! {
            evt = rx.recv() => {
                match evt {
                    Ok(IosStreamEvent::Handshake(hs, source_label)) => {
                        current_rotation = hs.rotation;
                        let note = serde_json::json!({
                            "type": "toast",
                            "level": "ok",
                            "message": format!("Connected to {source_label}")
                        });
                        let _ = ws_out.send(Message::Text(note.to_string().into())).await;
                        emit_handshake(&ws_out, &hs, "ios").await?;
                    }
                    Ok(IosStreamEvent::Packet(pkt)) => {
                        if let StreamPacket::DisplayConfig { rotation, .. } = &pkt {
                            current_rotation = *rotation;
                        }
                        if !forward_stream_packet(&ws_out, &pkt).await {
                            break;
                        }
                    }
                    Ok(IosStreamEvent::Disconnected) => {
                        let note = serde_json::json!({
                            "type": "toast",
                            "level": "info",
                            "message": "iOS broadcast ended."
                        });
                        let _ = ws_out.send(Message::Text(note.to_string().into())).await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            maybe_ctrl = ctrl_rx.recv() => {
                let Some(raw) = maybe_ctrl else { break };
                if let (Some(wda), Ok(msg)) = (wda_client.as_mut(), ControlMessage::decode(&raw)) {
                    match msg {
                        ControlMessage::TouchDown { norm_x, norm_y, .. } => {
                            let (rx, ry) = map_rotated_coords(norm_x, norm_y, current_rotation);
                            drag_start = Some((rx, ry, std::time::Instant::now()));
                        }
                        ControlMessage::TouchUp { norm_x, norm_y, .. } => {
                            let (rx, ry) = map_rotated_coords(norm_x, norm_y, current_rotation);
                            if let Some((sx, sy, t0)) = drag_start.take() {
                                let dist = ((rx - sx).powi(2) + (ry - sy).powi(2)).sqrt();
                                if dist < 0.025 {
                                    let _ = wda.tap(rx, ry).await;
                                } else {
                                    let dur = t0.elapsed().as_millis() as u32;
                                    let _ = wda.swipe(sx, sy, rx, ry, dur).await;
                                }
                            }
                        }
                        ControlMessage::KeyEvent { action: 0, key_code: 3, .. } => {
                            let _ = wda.press_home().await;
                        }
                        ControlMessage::InjectText { text } => {
                            let _ = wda.send_keys(&text).await;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    Ok(())
}

async fn run_simulator_bridge(
    fps: u16,
    ws_out: mpsc::Sender<Message>,
    ctrl_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    let (pkt_tx, mut pkt_rx) = mpsc::channel::<StreamPacket>(64);
    let (hs_tx, hs_rx) = tokio::sync::oneshot::channel::<VideoHandshake>();

    let sim_task = tokio::spawn(async move {
        let _ = simulator::run_virtual_phone_session(fps, pkt_tx, hs_tx, ctrl_rx).await;
    });

    if let Ok(hs) = hs_rx.await {
        emit_handshake(&ws_out, &hs, "simulator").await?;
    }

    while let Some(pkt) = pkt_rx.recv().await {
        if !forward_stream_packet(&ws_out, &pkt).await {
            break;
        }
    }

    sim_task.abort();
    Ok(())
}
