use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use tokio::process::{Child, Command};

const REMOTE_DEX_PATH: &str = "/data/local/tmp/mirroring-server.dex";
const ABSTRACT_SOCKET: &str = "localabstract:mirroring_app";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub transport: String, // "usb" or "wifi"
}

pub fn adb_binary() -> String {
    if let Ok(path) = std::env::var("ADB_PATH") {
        return path;
    }
    let mut candidates = vec![
        std::path::PathBuf::from("platform-tools/adb.exe"),
        std::path::PathBuf::from("platform-tools/adb"),
        std::path::PathBuf::from("/opt/android-sdk/platform-tools/adb"),
    ];
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            Path::new(&local_app_data)
                .join("Android")
                .join("Sdk")
                .join("platform-tools")
                .join("adb.exe"),
        );
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(Path::new(&home).join("Library/Android/sdk/platform-tools/adb"));
        candidates.push(Path::new(&home).join("Android/Sdk/platform-tools/adb"));
    }
    for c in candidates {
        if c.exists() {
            return c.to_string_lossy().into_owned();
        }
    }
    if cfg!(windows) {
        "adb.exe".to_string()
    } else {
        "adb".to_string()
    }
}

pub async fn list_devices() -> Result<Vec<AdbDevice>> {
    let output = Command::new(adb_binary())
        .args(["devices", "-l"])
        .output()
        .await
        .context("Failed to execute adb devices")?;

    if !output.status.success() {
        bail!(
            "adb devices failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut devices = Vec::new();
    for line in stdout.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let model = parts
            .find(|p| p.starts_with("model:"))
            .map(|p| p.trim_start_matches("model:").replace('_', " "));
        let transport = if serial.contains(':') { "wifi" } else { "usb" }.to_string();

        devices.push(AdbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
            transport,
        });
    }
    Ok(devices)
}

pub async fn connect_wireless(address: &str) -> Result<String> {
    let target = if address.contains(':') {
        address.trim().to_string()
    } else {
        format!("{}:5555", address.trim())
    };
    let output = Command::new(adb_binary())
        .args(["connect", &target])
        .output()
        .await
        .context("Failed to execute adb connect")?;

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() || combined.to_lowercase().contains("failed") || combined.to_lowercase().contains("unable") {
        bail!("ADB wireless connect failed: {}", combined.trim());
    }
    Ok(combined.trim().to_string())
}

pub async fn switch_to_wireless(serial: &str, port: u16) -> Result<String> {
    // Query device Wi-Fi IP before switching adbd to TCP mode
    let ip_out = Command::new(adb_binary())
        .args(["-s", serial, "shell", "ip", "-f", "inet", "addr", "show", "wlan0"])
        .output()
        .await
        .ok();

    let detected_ip = ip_out.and_then(|o| {
        let txt = String::from_utf8_lossy(&o.stdout);
        txt.lines()
            .find_map(|l| {
                let trimmed = l.trim();
                if trimmed.starts_with("inet ") {
                    trimmed
                        .split_whitespace()
                        .nth(1)
                        .and_then(|cidr| cidr.split('/').next())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            })
    });

    let status = Command::new(adb_binary())
        .args(["-s", serial, "tcpip", &port.to_string()])
        .status()
        .await
        .context("Failed to run adb tcpip")?;

    if !status.success() {
        bail!("adb tcpip {port} failed");
    }

    if let Some(ip) = detected_ip {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        let endpoint = format!("{ip}:{port}");
        let _ = connect_wireless(&endpoint).await;
        Ok(endpoint)
    } else {
        Ok(format!("<phone-ip>:{port}"))
    }
}

pub async fn push_server(serial: &str, dex_path: &Path) -> Result<()> {
    if !dex_path.exists() {
        bail!("mirroring-server.dex not found at {}", dex_path.display());
    }
    let status = Command::new(adb_binary())
        .args(["-s", serial, "push"])
        .arg(dex_path)
        .arg(REMOTE_DEX_PATH)
        .status()
        .await
        .context("Failed to push server DEX")?;

    if !status.success() {
        bail!("adb push failed with status {status}");
    }
    Ok(())
}

pub async fn forward_port(serial: &str, local_port: u16) -> Result<()> {
    let status = Command::new(adb_binary())
        .args([
            "-s",
            serial,
            "forward",
            &format!("tcp:{local_port}"),
            ABSTRACT_SOCKET,
        ])
        .status()
        .await
        .context("Failed to run adb forward")?;

    if !status.success() {
        bail!("adb forward failed with status {status}");
    }
    Ok(())
}

pub async fn remove_forward(serial: &str, local_port: u16) -> Result<()> {
    let mut cmd = Command::new(adb_binary());
    if !serial.is_empty() && serial != "any" {
        cmd.args(["-s", serial]);
    }
    let _ = cmd
        .args(["forward", "--remove", &format!("tcp:{local_port}")])
        .status()
        .await;
    Ok(())
}

pub fn spawn_device_server(
    serial: &str,
    bitrate: u32,
    codec: u8,
    fps_override: u16,
    enable_audio: bool,
) -> Result<Child> {
    let audio_arg = if enable_audio { 1 } else { 0 };
    let cmd = format!(
        "CLASSPATH={REMOTE_DEX_PATH} app_process / com.mirroring.server.Server {bitrate} {codec} {fps_override} {audio_arg}"
    );
    let child = Command::new(adb_binary())
        .args(["-s", serial, "shell", &cmd])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Failed to spawn Android mirroring server via app_process")?;

    Ok(child)
}
