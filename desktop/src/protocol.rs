use anyhow::{bail, ensure, Result};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAGIC_V1: u32 = 0x4D52_5631; // "MRV1"
pub const MAGIC_V2: u32 = 0x4D52_5632; // "MRV2"

pub const CODEC_H264: u8 = 1;
#[allow(dead_code)]
pub const CODEC_H265: u8 = 2;

pub const AUDIO_NONE: u8 = 0;
#[allow(dead_code)]
pub const AUDIO_AAC: u8 = 1;

pub const PACKET_VIDEO: u8 = 1;
pub const PACKET_AUDIO: u8 = 2;
pub const PACKET_DISPLAY_CONFIG: u8 = 3;
pub const PACKET_CLIPBOARD: u8 = 4;

pub const FLAG_KEYFRAME: u8 = 1 << 0;
pub const FLAG_CONFIG: u8 = 1 << 1;

pub const CTRL_TOUCH_DOWN: u8 = 1;
pub const CTRL_TOUCH_MOVE: u8 = 2;
pub const CTRL_TOUCH_UP: u8 = 3;
pub const CTRL_SCROLL: u8 = 4;
pub const CTRL_KEY_EVENT: u8 = 5;
pub const CTRL_REQUEST_IDR: u8 = 6;
pub const CTRL_INJECT_TEXT: u8 = 7;
pub const CTRL_SET_CLIPBOARD: u8 = 8;
pub const CTRL_SET_SCREEN_POWER: u8 = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoHandshake {
    pub version: u8,
    pub width: u16,
    pub height: u16,
    pub fps: u16,
    pub video_codec: u8,
    pub rotation: u8,
    pub audio_codec: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamPacket {
    Video {
        pts_us: i64,
        flags: u8,
        payload: Vec<u8>,
    },
    Audio {
        pts_us: i64,
        flags: u8,
        payload: Vec<u8>,
    },
    DisplayConfig {
        width: u16,
        height: u16,
        fps: u16,
        rotation: u8,
    },
    Clipboard {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlMessage {
    TouchDown {
        pointer_id: u8,
        norm_x: f32,
        norm_y: f32,
        pressure: f32,
    },
    TouchMove {
        pointer_id: u8,
        norm_x: f32,
        norm_y: f32,
        pressure: f32,
    },
    TouchUp {
        pointer_id: u8,
        norm_x: f32,
        norm_y: f32,
        pressure: f32,
    },
    Scroll {
        norm_x: f32,
        norm_y: f32,
        scroll_x: f32,
        scroll_y: f32,
    },
    KeyEvent {
        action: u8,
        key_code: i32,
        meta_state: i32,
    },
    RequestIdr,
    InjectText {
        text: String,
    },
    SetClipboard {
        paste: bool,
        text: String,
    },
    SetScreenPower {
        mode: u8,
    },
}

impl VideoHandshake {
    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self> {
        let mut buf = [0u8; 16];
        reader.read_exact(&mut buf).await?;
        Self::decode(&buf)
    }

    pub fn decode(buf: &[u8; 16]) -> Result<Self> {
        let magic = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
        let version = match magic {
            MAGIC_V2 => 2,
            MAGIC_V1 => 1,
            _ => bail!("Invalid video stream magic: 0x{magic:08X}"),
        };
        Ok(Self {
            version,
            width: u16::from_be_bytes([buf[4], buf[5]]),
            height: u16::from_be_bytes([buf[6], buf[7]]),
            fps: u16::from_be_bytes([buf[8], buf[9]]),
            video_codec: buf[10],
            rotation: buf[11],
            audio_codec: if version >= 2 { buf[12] } else { AUDIO_NONE },
        })
    }

    #[allow(dead_code)]
    pub fn encode(&self) -> [u8; 16] {
        let mut buf = [0u8; 16];
        let magic = if self.version >= 2 { MAGIC_V2 } else { MAGIC_V1 };
        buf[0..4].copy_from_slice(&magic.to_be_bytes());
        buf[4..6].copy_from_slice(&self.width.to_be_bytes());
        buf[6..8].copy_from_slice(&self.height.to_be_bytes());
        buf[8..10].copy_from_slice(&self.fps.to_be_bytes());
        buf[10] = self.video_codec;
        buf[11] = self.rotation;
        buf[12] = self.audio_codec;
        buf
    }
}

impl StreamPacket {
    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R, protocol_version: u8) -> Result<Self> {
        if protocol_version == 1 {
            let mut hdr = [0u8; 13];
            reader.read_exact(&mut hdr).await?;
            let pts_us = i64::from_be_bytes(hdr[0..8].try_into().unwrap());
            let flags = hdr[8];
            let size = u32::from_be_bytes(hdr[9..13].try_into().unwrap()) as usize;
            ensure!(size <= 16 * 1024 * 1024, "Video frame too large: {size}");
            let mut payload = vec![0u8; size];
            reader.read_exact(&mut payload).await?;
            return Ok(StreamPacket::Video {
                pts_us,
                flags,
                payload,
            });
        }

        let mut hdr = [0u8; 14];
        reader.read_exact(&mut hdr).await?;
        let kind = hdr[0];
        let pts_us = i64::from_be_bytes(hdr[1..9].try_into().unwrap());
        let flags = hdr[9];
        let size = u32::from_be_bytes(hdr[10..14].try_into().unwrap()) as usize;
        ensure!(size <= 16 * 1024 * 1024, "Stream packet too large: {size}");
        let mut payload = vec![0u8; size];
        if size > 0 {
            reader.read_exact(&mut payload).await?;
        }

        match kind {
            PACKET_VIDEO => Ok(StreamPacket::Video {
                pts_us,
                flags,
                payload,
            }),
            PACKET_AUDIO => Ok(StreamPacket::Audio {
                pts_us,
                flags,
                payload,
            }),
            PACKET_DISPLAY_CONFIG => {
                ensure!(payload.len() >= 6, "DisplayConfig payload too short");
                let width = u16::from_be_bytes([payload[0], payload[1]]);
                let height = u16::from_be_bytes([payload[2], payload[3]]);
                let fps = u16::from_be_bytes([payload[4], payload[5]]);
                Ok(StreamPacket::DisplayConfig {
                    width,
                    height,
                    fps,
                    rotation: flags,
                })
            }
            PACKET_CLIPBOARD => {
                let text = String::from_utf8_lossy(&payload).into_owned();
                Ok(StreamPacket::Clipboard { text })
            }
            _ => bail!("Unknown MRV2 packet kind: {kind}"),
        }
    }

    /// Encodes a stream packet for WebSocket binary delivery to the UI:
    /// `[kind: u8, pts_us: i64 BE, flags: u8, payload...]` (10-byte header + payload).
    pub fn encode_ws_binary(&self) -> Option<Vec<u8>> {
        match self {
            StreamPacket::Video {
                pts_us,
                flags,
                payload,
            } => {
                let mut buf = Vec::with_capacity(10 + payload.len());
                buf.push(PACKET_VIDEO);
                buf.extend_from_slice(&pts_us.to_be_bytes());
                buf.push(*flags);
                buf.extend_from_slice(payload);
                Some(buf)
            }
            StreamPacket::Audio {
                pts_us,
                flags,
                payload,
            } => {
                let mut buf = Vec::with_capacity(10 + payload.len());
                buf.push(PACKET_AUDIO);
                buf.extend_from_slice(&pts_us.to_be_bytes());
                buf.push(*flags);
                buf.extend_from_slice(payload);
                Some(buf)
            }
            _ => None,
        }
    }
}

impl ControlMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(20);
        match self {
            ControlMessage::TouchDown {
                pointer_id,
                norm_x,
                norm_y,
                pressure,
            } => {
                out.push(CTRL_TOUCH_DOWN);
                out.push(*pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
                out.extend_from_slice(&pressure.to_be_bytes());
            }
            ControlMessage::TouchMove {
                pointer_id,
                norm_x,
                norm_y,
                pressure,
            } => {
                out.push(CTRL_TOUCH_MOVE);
                out.push(*pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
                out.extend_from_slice(&pressure.to_be_bytes());
            }
            ControlMessage::TouchUp {
                pointer_id,
                norm_x,
                norm_y,
                pressure,
            } => {
                out.push(CTRL_TOUCH_UP);
                out.push(*pointer_id);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
                out.extend_from_slice(&pressure.to_be_bytes());
            }
            ControlMessage::Scroll {
                norm_x,
                norm_y,
                scroll_x,
                scroll_y,
            } => {
                out.push(CTRL_SCROLL);
                out.extend_from_slice(&norm_x.to_be_bytes());
                out.extend_from_slice(&norm_y.to_be_bytes());
                out.extend_from_slice(&scroll_x.to_be_bytes());
                out.extend_from_slice(&scroll_y.to_be_bytes());
            }
            ControlMessage::KeyEvent {
                action,
                key_code,
                meta_state,
            } => {
                out.push(CTRL_KEY_EVENT);
                out.push(*action);
                out.extend_from_slice(&key_code.to_be_bytes());
                out.extend_from_slice(&meta_state.to_be_bytes());
            }
            ControlMessage::RequestIdr => {
                out.push(CTRL_REQUEST_IDR);
            }
            ControlMessage::InjectText { text } => {
                let bytes = text.as_bytes();
                let len = bytes.len().min(u16::MAX as usize);
                out.push(CTRL_INJECT_TEXT);
                out.extend_from_slice(&(len as u16).to_be_bytes());
                out.extend_from_slice(&bytes[..len]);
            }
            ControlMessage::SetClipboard { paste, text } => {
                let bytes = text.as_bytes();
                out.push(CTRL_SET_CLIPBOARD);
                out.push(u8::from(*paste));
                out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                out.extend_from_slice(bytes);
            }
            ControlMessage::SetScreenPower { mode } => {
                out.push(CTRL_SET_SCREEN_POWER);
                out.push(*mode);
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(!bytes.is_empty(), "Empty control message");
        match bytes[0] {
            t @ (CTRL_TOUCH_DOWN | CTRL_TOUCH_MOVE | CTRL_TOUCH_UP) => {
                ensure!(bytes.len() >= 10, "Touch packet too short");
                let pointer_id = bytes[1];
                let norm_x = f32::from_be_bytes(bytes[2..6].try_into().unwrap());
                let norm_y = f32::from_be_bytes(bytes[6..10].try_into().unwrap());
                let pressure = if bytes.len() >= 14 {
                    f32::from_be_bytes(bytes[10..14].try_into().unwrap())
                } else if t == CTRL_TOUCH_UP {
                    0.0
                } else {
                    1.0
                };
                Ok(match t {
                    CTRL_TOUCH_DOWN => Self::TouchDown {
                        pointer_id,
                        norm_x,
                        norm_y,
                        pressure,
                    },
                    CTRL_TOUCH_MOVE => Self::TouchMove {
                        pointer_id,
                        norm_x,
                        norm_y,
                        pressure,
                    },
                    _ => Self::TouchUp {
                        pointer_id,
                        norm_x,
                        norm_y,
                        pressure,
                    },
                })
            }
            CTRL_SCROLL => {
                ensure!(bytes.len() >= 17, "Scroll packet too short");
                Ok(Self::Scroll {
                    norm_x: f32::from_be_bytes(bytes[1..5].try_into().unwrap()),
                    norm_y: f32::from_be_bytes(bytes[5..9].try_into().unwrap()),
                    scroll_x: f32::from_be_bytes(bytes[9..13].try_into().unwrap()),
                    scroll_y: f32::from_be_bytes(bytes[13..17].try_into().unwrap()),
                })
            }
            CTRL_KEY_EVENT => {
                ensure!(bytes.len() >= 6, "Key packet too short");
                let action = bytes[1];
                let key_code = i32::from_be_bytes(bytes[2..6].try_into().unwrap());
                let meta_state = if bytes.len() >= 10 {
                    i32::from_be_bytes(bytes[6..10].try_into().unwrap())
                } else {
                    0
                };
                Ok(Self::KeyEvent {
                    action,
                    key_code,
                    meta_state,
                })
            }
            CTRL_REQUEST_IDR => Ok(Self::RequestIdr),
            CTRL_INJECT_TEXT => {
                ensure!(bytes.len() >= 3, "InjectText packet too short");
                let len = u16::from_be_bytes([bytes[1], bytes[2]]) as usize;
                ensure!(bytes.len() >= 3 + len, "InjectText payload truncated");
                Ok(Self::InjectText {
                    text: String::from_utf8_lossy(&bytes[3..3 + len]).into_owned(),
                })
            }
            CTRL_SET_CLIPBOARD => {
                ensure!(bytes.len() >= 6, "SetClipboard packet too short");
                let paste = bytes[1] != 0;
                let len = u32::from_be_bytes(bytes[2..6].try_into().unwrap()) as usize;
                ensure!(bytes.len() >= 6 + len, "SetClipboard payload truncated");
                Ok(Self::SetClipboard {
                    paste,
                    text: String::from_utf8_lossy(&bytes[6..6 + len]).into_owned(),
                })
            }
            CTRL_SET_SCREEN_POWER => {
                ensure!(bytes.len() >= 2, "SetScreenPower packet too short");
                Ok(Self::SetScreenPower { mode: bytes[1] })
            }
            other => bail!("Unknown control packet type: {other}"),
        }
    }
}

/// Parses an Annex-B byte stream for an H.264 SPS NAL unit (`nal_unit_type == 7`)
/// and extracts the RFC-6381 WebCodecs string `avc1.PPCCLL` (e.g. `avc1.640034`).
pub fn parse_avc_codec_string(annexb: &[u8]) -> Option<String> {
    let mut i = 0;
    while i + 6 < annexb.len() {
        let start_len = if annexb[i..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if annexb[i..].starts_with(&[0, 0, 1]) {
            3
        } else {
            i += 1;
            continue;
        };
        let nal_idx = i + start_len;
        if nal_idx + 3 < annexb.len() && (annexb[nal_idx] & 0x1F) == 7 {
            let profile_idc = annexb[nal_idx + 1];
            let constraints = annexb[nal_idx + 2];
            let level_idc = annexb[nal_idx + 3];
            return Some(format!("avc1.{profile_idc:02X}{constraints:02X}{level_idc:02X}"));
        }
        i = nal_idx + 1;
    }
    None
}

/// Converts an `AVCDecoderConfigurationRecord` (AirPlay / MP4 extradata) into Annex-B SPS + PPS.
pub fn avcc_config_to_annexb(avcc_cfg: &[u8]) -> Result<Vec<u8>> {
    ensure!(avcc_cfg.len() >= 7 && avcc_cfg[0] == 1, "Invalid AVCDecoderConfigurationRecord");
    let mut out = Vec::with_capacity(avcc_cfg.len() + 16);
    let num_sps = (avcc_cfg[5] & 0x1F) as usize;
    let mut pos = 6;
    for _ in 0..num_sps {
        ensure!(pos + 2 <= avcc_cfg.len(), "Truncated SPS length");
        let len = u16::from_be_bytes([avcc_cfg[pos], avcc_cfg[pos + 1]]) as usize;
        pos += 2;
        ensure!(pos + len <= avcc_cfg.len(), "Truncated SPS NAL");
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc_cfg[pos..pos + len]);
        pos += len;
    }
    ensure!(pos < avcc_cfg.len(), "Missing PPS count");
    let num_pps = avcc_cfg[pos] as usize;
    pos += 1;
    for _ in 0..num_pps {
        ensure!(pos + 2 <= avcc_cfg.len(), "Truncated PPS length");
        let len = u16::from_be_bytes([avcc_cfg[pos], avcc_cfg[pos + 1]]) as usize;
        pos += 2;
        ensure!(pos + len <= avcc_cfg.len(), "Truncated PPS NAL");
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc_cfg[pos..pos + len]);
        pos += len;
    }
    Ok(out)
}

/// Converts 4-byte big-endian length-prefixed AVCC NAL units into Annex-B (`00 00 00 01`),
/// returning `(annexb_bytes, contains_idr_keyframe)`.
pub fn avcc_to_annexb(avcc: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(avcc.len() + 16);
    let mut pos = 0;
    let mut is_key = false;
    while pos + 4 <= avcc.len() {
        let len = u32::from_be_bytes(avcc[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if len == 0 || pos + len > avcc.len() {
            break;
        }
        let nal_type = avcc[pos] & 0x1F;
        if nal_type == 5 {
            is_key = true;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc[pos..pos + len]);
        pos += len;
    }
    (out, is_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_v2_roundtrips_native_resolution_fps_and_audio() {
        let hs = VideoHandshake {
            version: 2,
            width: 1440,
            height: 3120,
            fps: 120,
            video_codec: CODEC_H264,
            rotation: 1,
            audio_codec: AUDIO_AAC,
        };
        let encoded = hs.encode();
        let decoded = VideoHandshake::decode(&encoded).unwrap();
        assert_eq!(decoded, hs);
    }

    #[test]
    fn control_messages_roundtrip_encode_decode() {
        let msgs = vec![
            ControlMessage::TouchDown {
                pointer_id: 0,
                norm_x: 0.5,
                norm_y: 0.25,
                pressure: 1.0,
            },
            ControlMessage::InjectText {
                text: "Hello 120Hz!".into(),
            },
            ControlMessage::SetClipboard {
                paste: true,
                text: "Synced clipboard".into(),
            },
            ControlMessage::SetScreenPower { mode: 0 },
        ];
        for m in msgs {
            let bytes = m.encode();
            let parsed = ControlMessage::decode(&bytes).unwrap();
            assert_eq!(parsed, m);
        }
    }

    #[test]
    fn parses_rfc6381_avc_codec_string_from_annexb_sps() {
        let annexb = [0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x34, 0xAC, 0x00, 0x00, 0x00, 0x01, 0x68, 0xEE];
        assert_eq!(parse_avc_codec_string(&annexb).as_deref(), Some("avc1.640034"));
    }

    #[test]
    fn converts_avcc_config_and_frame_to_annexb() {
        let cfg = [
            0x01, 0x42, 0x00, 0x1F, 0xFF, 0xE1, // 1 SPS
            0x00, 0x04, 0x67, 0x42, 0x00, 0x1F,
            0x01, // 1 PPS
            0x00, 0x02, 0x68, 0xCE,
        ];
        let annexb_cfg = avcc_config_to_annexb(&cfg).unwrap();
        assert_eq!(
            annexb_cfg,
            vec![0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, 0, 0, 0, 1, 0x68, 0xCE]
        );

        let avcc_idr = [0x00, 0x00, 0x00, 0x03, 0x65, 0x88, 0x84];
        let (annexb_idr, is_key) = avcc_to_annexb(&avcc_idr);
        assert!(is_key);
        assert_eq!(annexb_idr, vec![0, 0, 0, 1, 0x65, 0x88, 0x84]);
    }
}
