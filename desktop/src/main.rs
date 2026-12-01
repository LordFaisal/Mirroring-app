mod adb;
mod airplay;
mod hid_bridge;
mod input;
mod protocol;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use protocol::{ControlMessage, VideoFrame, VideoHandshake};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::Message;

const HTTP_ADDR: &str = "127.0.0.1:8787";
const WS_ADDR: &str = "127.0.0.1:8788";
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
    },
    Disconnect,
    RequestIdr,
}

fn default_bitrate() -> u32 {
    16_000_000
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

    println!("Mirroring App Desktop Server");
    println!("  UI:        http://{HTTP_ADDR}");
    println!("  WebSocket: ws://{WS_ADDR}");
    println!("  DEX path:  {}", dex_path.display());

    let http_ui = ui_dir.clone();
    tokio::spawn(async move {
        if let Err(e) = run_http_server(http_ui).await {
            eprintln!("HTTP server error: {e:#}");
        }
    });

    run_ws_server(dex_path).await
}

async fn run_http_server(ui_dir: Arc<PathBuf>) -> Result<()> {
    let listener = TcpListener::bind(HTTP_ADDR).await?;
    loop {
        let (mut socket, _) = listener.accept().await?;
        let dir = ui_dir.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let Ok(n) = socket.read(&mut buf).await else { return };
            if n == 0 {
                return;
            }
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");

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

async fn run_ws_server(dex_path: Arc<PathBuf>) -> Result<()> {
    let listener = TcpListener::bind(WS_ADDR).await?;
    loop {
        let (stream, addr) = listener.accept().await?;
        let dex = dex_path.clone();
        tokio::spawn(async move {
            println!("Viewer connected from {addr}");
            if let Err(e) = handle_ws_client(stream, dex).await {
                eprintln!("WebSocket client error ({addr}): {e:#}");
            }
            println!("Viewer disconnected ({addr})");
        });
    }
}

async fn handle_ws_client(stream: TcpStream, dex_path: Arc<PathBuf>) -> Result<()> {
    let ws = tokio_tungstenite::accept_async(stream).await?;
    let (mut ws_tx, mut ws_rx) = ws.split();

    let (out_tx, mut out_rx) = mpsc::channel::<Message>(64);
    let writer_task = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    let control_tx: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>> = Arc::new(Mutex::new(None));
    let session_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));

    while let Some(msg) = ws_rx.next().await {
        let msg = msg?;
        match msg {
            Message::Text(txt) => {
                let Ok(cmd) = serde_json::from_str::<ClientCommand>(&txt) else {
                    continue;
                };
                match cmd {
                    ClientCommand::ListDevices => {
                        let devices = adb::list_devices().await.unwrap_or_default();
                        let airplay = airplay::AirPlayConfig::default();
                        let payload = serde_json::json!({
                            "type": "devices",
                            "android": devices,
                            "airplay": airplay,
                        });
                        let _ = out_tx.send(Message::Text(payload.to_string().into())).await;
                    }
                    ClientCommand::ConnectAndroid { serial, bitrate, fps } => {
                        if let Some(handle) = session_task.lock().await.take() {
                            handle.abort();
                        }
                        let (ctrl_in, ctrl_out) = mpsc::channel::<Vec<u8>>(128);
                        *control_tx.lock().await = Some(ctrl_in);

                        let tx = out_tx.clone();
                        let dex = dex_path.clone();
                        let handle = tokio::spawn(async move {
                            if let Err(e) =
                                run_android_session(&serial, &dex, bitrate, fps, tx.clone(), ctrl_out)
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
                    ClientCommand::RequestIdr => {
                        if let Some(tx) = control_tx.lock().await.as_ref() {
                            let _ = tx.send(ControlMessage::RequestIdr.encode()).await;
                        }
                    }
                    ClientCommand::Disconnect => {
                        if let Some(handle) = session_task.lock().await.take() {
                            handle.abort();
                        }
                        *control_tx.lock().await = None;
                        let _ = adb::remove_forward(&"any", ADB_LOCAL_PORT).await;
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

    if let Some(handle) = session_task.lock().await.take() {
        handle.abort();
    }
    writer_task.abort();
    Ok(())
}

async fn run_android_session(
    serial: &str,
    dex_path: &PathBuf,
    bitrate: u32,
    fps_override: u16,
    ws_out: mpsc::Sender<Message>,
    mut ctrl_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    adb::push_server(serial, dex_path).await?;
    adb::forward_port(serial, ADB_LOCAL_PORT).await?;

    let mut child = adb::spawn_device_server(serial, bitrate, protocol::CODEC_H264, fps_override)?;
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;

    let mut video_stream = TcpStream::connect(("127.0.0.1", ADB_LOCAL_PORT)).await?;
    let mut ctrl_stream = TcpStream::connect(("127.0.0.1", ADB_LOCAL_PORT)).await?;

    let handshake = VideoHandshake::read_from(&mut video_stream).await?;
    let hs_json = serde_json::json!({
        "type": "handshake",
        "width": handshake.width,
        "height": handshake.height,
        "fps": handshake.fps,
        "codec": handshake.codec,
        "rotation": handshake.rotation,
    });
    ws_out.send(Message::Text(hs_json.to_string().into())).await?;

    let ctrl_writer = tokio::spawn(async move {
        while let Some(pkt) = ctrl_rx.recv().await {
            if ctrl_stream.write_all(&pkt).await.is_err() {
                break;
            }
        }
    });

    loop {
        let frame: VideoFrame = VideoFrame::read_from(&mut video_stream).await?;
        let mut ws_buf = Vec::with_capacity(9 + frame.payload.len());
        ws_buf.extend_from_slice(&frame.pts_us.to_be_bytes());
        ws_buf.push(frame.flags);
        ws_buf.extend_from_slice(&frame.payload);
        if ws_out.send(Message::Binary(ws_buf.into())).await.is_err() {
            break;
        }
    }

    ctrl_writer.abort();
    let _ = child.kill().await;
    adb::remove_forward(serial, ADB_LOCAL_PORT).await?;
    Ok(())
}
