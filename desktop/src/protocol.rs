use anyhow::{bail, Result};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAGIC: u32 = 0x4D52_5631; // "MRV1"

pub const CODEC_H264: u8 = 1;
pub const CODEC_H265: u8 = 2;

pub const FLAG_KEYFRAME: u8 = 1 << 0;
pub const FLAG_CONFIG: u8 = 1 << 1;

pub const CTRL_TOUCH_DOWN: u8 = 1;
pub const CTRL_TOUCH_MOVE: u8 = 2;
pub const CTRL_TOUCH_UP: u8 = 3;
pub const CTRL_SCROLL: u8 = 4;
pub const CTRL_KEY_EVENT: u8 = 5;
pub const CTRL_REQUEST_IDR: u8 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoHandshake {
    pub width: u16,
    pub height: u16,
    pub fps: u16,
    pub codec: u8,
    pub rotation: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    pub pts_us: i64,
    pub flags: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlMessage {
    TouchDown { pointer_id: u8, norm_x: f32, norm_y: f32 },
    TouchMove { pointer_id: u8, norm_x: f32, norm_y: f32 },
    TouchUp { pointer_id: u8, norm_x: f32, norm_y: f32 },
    Scroll { norm_x: f32, norm_y: f32, scroll_x: f32, scroll_y: f32 },
    KeyEvent { action: u8, key_code: i32 },
    RequestIdr,
}

impl VideoHandshake {
    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self> {
        let mut buf = [0u8; 16];
        reader.read_exact(&mut buf).await?;
        Self::decode(&buf)
    }

    pub fn decode(buf: &[u8; 16]) -> Result<Self> {
        let magic = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != MAGIC {
            bail!("Invalid video stream magic: 0x{magic:08X}");
        }
        Ok(Self {
            width: u16::from_be_bytes([buf[4], buf[5]]),
            height: u16::from_be_bytes([buf[6], buf[7]]),
            fps: u16::from_be_bytes([buf[8], buf[9]]),
            codec: buf[10],
            rotation: buf[11],
        })
    }
}

impl VideoFrame {
    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self> {
        let mut hdr = [0u8; 13];
        reader.read_exact(&mut hdr).await?;
        let pts_us = i64::from_be_bytes(hdr[0..8].try_into().unwrap());
        let flags = hdr[8];
        let size = u32::from_be_bytes(hdr[9..13].try_into().unwrap()) as usize;
        if size > 16 * 1024 * 1024 {
            bail!("Video frame too large: {size} bytes");
        }
        let mut payload = vec![0u8; size];
        reader.read_exact(&mut payload).await?;
        Ok(Self { pts_us, flags, payload })
    }
}

impl ControlMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(17);
        match *self {
            ControlMessage::TouchDown { pointer_id, norm_x, norm_y } => {
                out.push(CTRL_TOUCH_DOWN);
                out.push(pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
            }
            ControlMessage::TouchMove { pointer_id, norm_x, norm_y } => {
                out.push(CTRL_TOUCH_MOVE);
                out.push(pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
            }
            ControlMessage::TouchUp { pointer_id, norm_x, norm_y } => {
                out.push(CTRL_TOUCH_UP);
                out.push(pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
            }
            ControlMessage::Scroll { norm_x, norm_y, scroll_x, scroll_y } => {
                out.push(CTRL_SCROLL);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
                out.extend_from_slice(&scroll_x.to_be_bytes());
                out.extend_from_slice(&scroll_y.to_be_bytes());
            }
            ControlMessage::KeyEvent { action, key_code } => {
                out.push(CTRL_KEY_EVENT);
                out.push(action);
                out.extend_from_slice(&key_code.to_be_bytes());
            }
            ControlMessage::RequestIdr => {
                out.push(CTRL_REQUEST_IDR);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_decodes_native_resolution_and_fps() {
        let mut buf = [0u8; 16];
        buf[0..4].copy_from_slice(&MAGIC.to_be_bytes());
        buf[4..6].copy_from_slice(&1440u16.to_be_bytes());
        buf[6..8].copy_from_slice(&3120u16.to_be_bytes());
        buf[8..10].copy_from_slice(&120u16.to_be_bytes());
        buf[10] = CODEC_H264;
        buf[11] = 0;

        let hs = VideoHandshake::decode(&buf).unwrap();
        assert_eq!(hs.width, 1440);
        assert_eq!(hs.height, 3120);
        assert_eq!(hs.fps, 120);
        assert_eq!(hs.codec, CODEC_H264);
        assert_eq!(hs.rotation, 0);
    }

    #[test]
    fn control_message_touch_down_encodes_expected_bytes() {
        let msg = ControlMessage::TouchDown {
            pointer_id: 0,
            norm_x: 0.5,
            norm_y: 0.25,
        };
        let bytes = msg.encode();
        assert_eq!(bytes.len(), 10);
        assert_eq!(bytes[0], CTRL_TOUCH_DOWN);
        assert_eq!(bytes[1], 0);
        assert_eq!(f32::from_be_bytes(bytes[2..6].try_into().unwrap()), 0.5);
        assert_eq!(f32::from_be_bytes(bytes[6..10].try_into().unwrap()), 0.25);
    }
}
