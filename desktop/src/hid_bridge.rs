use anyhow::{Context, Result};
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Compact 6-byte binary packet sent over USB Serial (115200 baud) to the ESP32-S3 BLE HID Bridge
/// so a stock (non-jailbroken) iPhone with AssistiveTouch enabled can be controlled by the PC mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidBridgePacket {
    pub cmd: u8,
    pub arg1: u8,
    pub arg2: i8,
    pub arg3: i8,
    pub arg4: i8,
}

#[derive(Debug, Clone, Serialize)]
pub struct SerialPortInfo {
    pub path: String,
    pub label: String,
}

impl HidBridgePacket {
    pub fn mouse(buttons: u8, dx: i8, dy: i8, wheel: i8) -> Self {
        Self {
            cmd: 1,
            arg1: buttons,
            arg2: dx,
            arg3: dy,
            arg4: wheel,
        }
    }

    #[allow(dead_code)]
    pub fn key(modifier: u8, keycode: u8) -> Self {
        Self {
            cmd: 2,
            arg1: modifier,
            arg2: keycode as i8,
            arg3: 0,
            arg4: 0,
        }
    }

    pub fn encode(&self) -> [u8; 6] {
        [
            0xAA,
            self.cmd,
            self.arg1,
            self.arg2 as u8,
            self.arg3 as u8,
            self.arg4 as u8,
        ]
    }
}

/// Scans common OS device nodes for connected ESP32-S3 / USB-CDC serial bridges.
pub fn list_serial_ports() -> Vec<SerialPortInfo> {
    let mut ports = Vec::new();
    #[cfg(unix)]
    {
        if let Ok(entries) = std::fs::read_dir("/dev") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("ttyACM")
                    || name.starts_with("ttyUSB")
                    || name.starts_with("cu.usbmodem")
                    || name.starts_with("cu.usbserial")
                {
                    ports.push(SerialPortInfo {
                        path: format!("/dev/{name}"),
                        label: format!("ESP32 BLE HID ({name})"),
                    });
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for i in 1..=16 {
            let com = format!("\\\\.\\COM{i}");
            if OpenOptions::new().write(true).open(&com).is_ok() {
                ports.push(SerialPortInfo {
                    path: com,
                    label: format!("ESP32 BLE HID (COM{i})"),
                });
            }
        }
    }
    ports.sort_by(|a, b| a.path.cmp(&b.path));
    ports
}

pub struct HidSerialWriter {
    file: File,
}

impl HidSerialWriter {
    pub fn open(port_path: &str) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(Path::new(port_path))
            .with_context(|| format!("Failed to open HID serial port {port_path}"))?;

        #[cfg(unix)]
        configure_unix_termios(&file)?;

        Ok(Self { file })
    }

    pub fn send(&mut self, pkt: HidBridgePacket) -> Result<()> {
        let buf = pkt.encode();
        self.file.write_all(&buf)?;
        self.file.flush()?;
        Ok(())
    }
}

#[cfg(unix)]
fn configure_unix_termios(file: &File) -> Result<()> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    unsafe {
        let mut tio: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut tio) != 0 {
            // Non-TTY file (e.g. unit test pipe/file); skip termios
            return Ok(());
        }
        libc::cfmakeraw(&mut tio);
        libc::cfsetispeed(&mut tio, libc::B115200);
        libc::cfsetospeed(&mut tio, libc::B115200);
        tio.c_cflag |= libc::CLOCAL | libc::CREAD | libc::CS8;
        tio.c_cflag &= !(libc::PARENB | libc::CSTOPB);
        libc::tcsetattr(fd, libc::TCSANOW, &tio);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_mouse_and_key_packets() {
        let m = HidBridgePacket::mouse(1, -12, 34, -1);
        assert_eq!(m.encode(), [0xAA, 1, 1, (-12i8) as u8, 34, (-1i8) as u8]);

        let k = HidBridgePacket::key(0, 0x28); // Enter
        assert_eq!(k.encode(), [0xAA, 2, 0, 0x28, 0, 0]);
    }
}
