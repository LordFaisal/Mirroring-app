use crate::protocol::{
    avcc_config_to_annexb, avcc_to_annexb, StreamPacket, VideoHandshake, AUDIO_NONE, CODEC_H264,
    FLAG_CONFIG, FLAG_KEYFRAME,
};
use anyhow::Result;
use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{broadcast, RwLock};

#[derive(Debug, Clone, Serialize)]
pub struct AirPlayConfig {
    pub device_name: String,
    pub airplay_port: u16,
    pub mirror_data_port: u16,
    pub ios_usb_port: u16,
    pub max_fps: u16,
    pub features_hex: String,
    pub active_ios_source: Option<String>,
}

impl Default for AirPlayConfig {
    fn default() -> Self {
        Self {
            device_name: "MirroringApp-PC".to_string(),
            airplay_port: 7000,
            mirror_data_port: 7100,
            ios_usb_port: 27184,
            max_fps: 60,
            features_hex: "0x5A7FFFF7,0x1E".to_string(),
            active_ios_source: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum IosStreamEvent {
    Handshake(VideoHandshake, String),
    Packet(StreamPacket),
    Disconnected,
}

pub struct IosReceiverHub {
    pub config: RwLock<AirPlayConfig>,
    pub tx: broadcast::Sender<IosStreamEvent>,
    pub latest_handshake: RwLock<Option<(VideoHandshake, String)>>,
    pub latest_sps_pps: RwLock<Option<Vec<u8>>>,
}

impl IosReceiverHub {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        Arc::new(Self {
            config: RwLock::new(AirPlayConfig::default()),
            tx,
            latest_handshake: RwLock::new(None),
            latest_sps_pps: RwLock::new(None),
        })
    }

    pub async fn snapshot_config(&self) -> AirPlayConfig {
        self.config.read().await.clone()
    }

    pub fn spawn_services(self: &Arc<Self>) {
        let hub_usb = self.clone();
        tokio::spawn(async move {
            if let Err(e) = run_ios_companion_listener(hub_usb).await {
                eprintln!("iOS USB/Companion listener note: {e:#}");
            }
        });

        let hub_mirror = self.clone();
        tokio::spawn(async move {
            if let Err(e) = run_airplay_mirror_data_listener(hub_mirror).await {
                eprintln!("AirPlay mirror data listener note: {e:#}");
            }
        });

        let hub_rtsp = self.clone();
        tokio::spawn(async move {
            if let Err(e) = run_airplay_rtsp_listener(hub_rtsp).await {
                eprintln!("AirPlay RTSP control listener note: {e:#}");
            }
        });

        let hub_mdns = self.clone();
        tokio::spawn(async move {
            let _ = run_mdns_advertiser(hub_mdns).await;
        });
    }
}

impl AirPlayConfig {
    pub fn txt_records(&self, mac_address: &str) -> Vec<(String, String)> {
        vec![
            ("deviceid".into(), mac_address.to_string()),
            ("features".into(), self.features_hex.clone()),
            ("flags".into(), "0x4".into()),
            ("model".into(), "AppleTV3,2".into()),
            ("pi".into(), "b08f5a79-db29-4384-b456-a4784d9e6055".into()),
            ("pk".into(), "2945015b5862c3a4c3f3d3e5b3a7f2a3e8c4b1a0".into()),
            ("srcvers".into(), "220.68".into()),
            ("vv".into(), "2".into()),
        ]
    }
}

/// Listens on TCP 27184 for incoming `MRV2` streams from `ios-companion`
/// (`SampleHandler.swift` ReplayKit Broadcast Extension over `usbmuxd` or Wi-Fi).
async fn run_ios_companion_listener(hub: Arc<IosReceiverHub>) -> Result<()> {
    let port = hub.config.read().await.ios_usb_port;
    let listener = TcpListener::bind(("0.0.0.0", port)).await?;
    loop {
        let (mut stream, peer) = listener.accept().await?;
        let hub_conn = hub.clone();
        tokio::spawn(async move {
            let label = format!("iOS ReplayKit ({peer})");
            if let Ok(hs) = VideoHandshake::read_from(&mut stream).await {
                hub_conn.config.write().await.active_ios_source = Some(label.clone());
                *hub_conn.latest_handshake.write().await = Some((hs.clone(), label.clone()));
                let _ = hub_conn.tx.send(IosStreamEvent::Handshake(hs.clone(), label));

                while let Ok(pkt) = StreamPacket::read_from(&mut stream, hs.version).await {
                    if let StreamPacket::Video { flags, payload, .. } = &pkt {
                        if (*flags & FLAG_CONFIG) != 0 {
                            *hub_conn.latest_sps_pps.write().await = Some(payload.clone());
                        }
                    }
                    let _ = hub_conn.tx.send(IosStreamEvent::Packet(pkt));
                }
            }
            hub_conn.config.write().await.active_ios_source = None;
            *hub_conn.latest_handshake.write().await = None;
            let _ = hub_conn.tx.send(IosStreamEvent::Disconnected);
        });
    }
}

/// Listens on TCP 7100 for AirPlay Mirroring H.264 stream packets:
/// 128-byte header:
///   `[0..4]`  payload_size (u32 LE)
///   `[4..6]`  payload_type (u16 LE: 0 = AVCC video bitstream, 1 = AVCDecoderConfigurationRecord)
///   `[8..16]` timestamp_ntp / pts (u64 LE)
///   `[16..20]` width (f32 LE) & `[20..24]` height (f32 LE) on type 1
async fn run_airplay_mirror_data_listener(hub: Arc<IosReceiverHub>) -> Result<()> {
    let port = hub.config.read().await.mirror_data_port;
    let listener = match TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("0.0.0.0", 0)).await?,
    };
    let actual_port = listener.local_addr()?.port();
    hub.config.write().await.mirror_data_port = actual_port;

    loop {
        let (mut stream, peer) = listener.accept().await?;
        let hub_conn = hub.clone();
        tokio::spawn(async move {
            let label = format!("iOS AirPlay ({})", peer.ip());
            let mut sent_hs = false;
            let mut hdr = [0u8; 128];

            while stream.read_exact(&mut hdr).await.is_ok() {
                let payload_size = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
                let payload_type = u16::from_le_bytes(hdr[4..6].try_into().unwrap());
                let pts_us = (u64::from_le_bytes(hdr[8..16].try_into().unwrap()) / 1000) as i64;

                if payload_size > 16 * 1024 * 1024 {
                    break;
                }
                let mut payload = vec![0u8; payload_size];
                if payload_size > 0 && stream.read_exact(&mut payload).await.is_err() {
                    break;
                }

                match payload_type {
                    1 => {
                        let w_f = f32::from_le_bytes(hdr[40..44].try_into().unwrap_or([0; 4]));
                        let h_f = f32::from_le_bytes(hdr[44..48].try_into().unwrap_or([0; 4]));
                        let width = if w_f > 64.0 { w_f as u16 } else { 1179 };
                        let height = if h_f > 64.0 { h_f as u16 } else { 2556 };

                        if !sent_hs {
                            let hs = VideoHandshake {
                                version: 2,
                                width,
                                height,
                                fps: 60,
                                video_codec: CODEC_H264,
                                rotation: 0,
                                audio_codec: AUDIO_NONE,
                            };
                            hub_conn.config.write().await.active_ios_source = Some(label.clone());
                            *hub_conn.latest_handshake.write().await = Some((hs.clone(), label.clone()));
                            let _ = hub_conn.tx.send(IosStreamEvent::Handshake(hs, label.clone()));
                            sent_hs = true;
                        } else {
                            let _ = hub_conn.tx.send(IosStreamEvent::Packet(
                                StreamPacket::DisplayConfig {
                                    width,
                                    height,
                                    fps: 60,
                                    rotation: 0,
                                },
                            ));
                        }

                        if let Ok(annexb_cfg) = avcc_config_to_annexb(&payload) {
                            *hub_conn.latest_sps_pps.write().await = Some(annexb_cfg.clone());
                            let _ = hub_conn.tx.send(IosStreamEvent::Packet(StreamPacket::Video {
                                pts_us,
                                flags: FLAG_CONFIG,
                                payload: annexb_cfg,
                            }));
                        }
                    }
                    0 => {
                        let (annexb, is_key) = avcc_to_annexb(&payload);
                        if !annexb.is_empty() {
                            let flags = if is_key { FLAG_KEYFRAME } else { 0 };
                            let _ = hub_conn.tx.send(IosStreamEvent::Packet(StreamPacket::Video {
                                pts_us,
                                flags,
                                payload: annexb,
                            }));
                        }
                    }
                    _ => {}
                }
            }

            hub_conn.config.write().await.active_ios_source = None;
            *hub_conn.latest_handshake.write().await = None;
            let _ = hub_conn.tx.send(IosStreamEvent::Disconnected);
        });
    }
}

/// Minimal RTSP/HTTP control responder on TCP 7000 advertising screen mirroring stream port.
async fn run_airplay_rtsp_listener(hub: Arc<IosReceiverHub>) -> Result<()> {
    let preferred = hub.config.read().await.airplay_port;
    let listener = match TcpListener::bind(("0.0.0.0", preferred)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("0.0.0.0", 0)).await?,
    };
    hub.config.write().await.airplay_port = listener.local_addr()?.port();

    loop {
        let (stream, _) = listener.accept().await?;
        let hub_c = hub.clone();
        tokio::spawn(async move {
            let _ = handle_rtsp_connection(stream, hub_c).await;
        });
    }
}

async fn handle_rtsp_connection(mut stream: TcpStream, hub: Arc<IosReceiverHub>) -> Result<()> {
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let cseq = req
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("cseq:"))
            .and_then(|l| l.split(':').nth(1))
            .map(|s| s.trim())
            .unwrap_or("1");

        let mirror_port = hub.config.read().await.mirror_data_port;

        let response = if first_line.contains("/server-info") || first_line.contains("/info") {
            let body = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>deviceid</key><string>AA:BB:CC:DD:EE:FF</string><key>features</key><integer>1518338039</integer><key>model</key><string>AppleTV3,2</string><key>srcvers</key><string>220.68</string></dict></plist>"
            );
            format!(
                "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Type: text/x-apple-plist+xml\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        } else if first_line.starts_with("SETUP") {
            let body = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>streams</key><array><dict><key>type</key><integer>110</integer><key>dataPort</key><integer>{mirror_port}</integer></dict></array></dict></plist>"
            );
            format!(
                "RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Type: text/x-apple-plist+xml\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        } else {
            format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\nContent-Length: 0\r\n\r\n")
        };

        stream.write_all(response.as_bytes()).await?;
    }
    Ok(())
}

/// Lightweight multicast DNS (mDNS) responder on 224.0.0.251:5353 advertising `_airplay._tcp.local.`
/// whenever `_airplay._tcp` queries arrive on the LAN.
async fn run_mdns_advertiser(hub: Arc<IosReceiverHub>) -> Result<()> {
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 5353);
    let sock = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };
    let _ = sock.join_multicast_v4(Ipv4Addr::new(224, 0, 0, 251), Ipv4Addr::UNSPECIFIED);

    let mut buf = [0u8; 1500];
    loop {
        let Ok((n, _)) = sock.recv_from(&mut buf).await else {
            break;
        };
        if n < 12 {
            continue;
        }
        // Check if query mentions "_airplay"
        if buf[..n].windows(8).any(|w| w.eq_ignore_ascii_case(b"_airplay")) {
            let cfg = hub.snapshot_config().await;
            let pkt = build_mdns_ptr_announcement(&cfg.device_name, cfg.airplay_port, &cfg.txt_records("AA:BB:CC:DD:EE:FF"));
            let mcast = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
            let _ = sock.send_to(&pkt, mcast).await;
        }
    }
    Ok(())
}

fn encode_dns_labels(name: &str, out: &mut Vec<u8>) {
    for part in name.trim_end_matches('.').split('.') {
        let b = part.as_bytes();
        out.push(b.len() as u8);
        out.extend_from_slice(b);
    }
    out.push(0);
}

pub fn build_mdns_ptr_announcement(
    instance_name: &str,
    port: u16,
    txt_kv: &[(String, String)],
) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(256);
    // DNS Header: QR=1, AA=1, ANCOUNT=2 (PTR + TXT)
    pkt.extend_from_slice(&[0x00, 0x00, 0x84, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00]);

    let service = "_airplay._tcp.local.";
    let full_instance = format!("{instance_name}._airplay._tcp.local.");

    // Answer 1: PTR _airplay._tcp.local. -> MirroringApp-PC._airplay._tcp.local.
    encode_dns_labels(service, &mut pkt);
    pkt.extend_from_slice(&12u16.to_be_bytes()); // TYPE PTR
    pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
    pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL 120s
    let mut rdata_ptr = Vec::new();
    encode_dns_labels(&full_instance, &mut rdata_ptr);
    pkt.extend_from_slice(&(rdata_ptr.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&rdata_ptr);

    // Answer 2: TXT record (includes port & AirPlay metadata)
    encode_dns_labels(&full_instance, &mut pkt);
    pkt.extend_from_slice(&16u16.to_be_bytes()); // TYPE TXT
    pkt.extend_from_slice(&0x8001u16.to_be_bytes()); // Cache-flush IN
    pkt.extend_from_slice(&120u32.to_be_bytes());
    let mut rdata_txt = Vec::new();
    for (k, v) in txt_kv {
        let s = format!("{k}={v}");
        let b = s.as_bytes();
        if b.len() <= 255 {
            rdata_txt.push(b.len() as u8);
            rdata_txt.extend_from_slice(b);
        }
    }
    let port_kv = format!("port={port}");
    rdata_txt.push(port_kv.len() as u8);
    rdata_txt.extend_from_slice(port_kv.as_bytes());
    pkt.extend_from_slice(&(rdata_txt.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&rdata_txt);

    pkt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_mdns_airplay_announcement() {
        let cfg = AirPlayConfig::default();
        let pkt = build_mdns_ptr_announcement(
            &cfg.device_name,
            cfg.airplay_port,
            &cfg.txt_records("AA:BB:CC:DD:EE:FF"),
        );
        assert!(pkt.len() > 64);
        assert_eq!(&pkt[2..4], &[0x84, 0x00]); // Standard authoritative response
        assert!(pkt.windows(15).any(|w| w == b"MirroringApp-PC"));
    }
}
