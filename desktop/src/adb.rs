use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use tokio::process::{Child, Command};

const REMOTE_DEX_PATH: &str = "/data/local/tmp/mirroring-server.dex";
const ABSTRACT_SOCKET: &str = "localabstract:mirroring_app";

#[derive(Debug, Clone, Serialize)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
}

pub fn adb_binary() -> String {
    if let Ok(path) = std::env::var("ADB_PATH") {
        return path;
    }
    let sdk_adb = "/opt/android-sdk/platform-tools/adb";
    if Path::new(sdk_adb).exists() {
        return sdk_adb.to_string();
    }
    "adb".to_string()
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
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let model = parts
            .find(|p| p.starts_with("model:"))
            .map(|p| p.trim_start_matches("model:").to_string());

        devices.push(AdbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
        });
    }
    Ok(devices)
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
    let _ = Command::new(adb_binary())
        .args(["-s", serial, "forward", "--remove", &format!("tcp:{local_port}")])
        .status()
        .await;
    Ok(())
}

pub fn spawn_device_server(
    serial: &str,
    bitrate: u32,
    codec: u8,
    fps_override: u16,
) -> Result<Child> {
    let cmd = format!(
        "CLASSPATH={REMOTE_DEX_PATH} app_process / com.mirroring.server.Server {bitrate} {codec} {fps_override}"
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
