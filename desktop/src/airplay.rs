use serde::Serialize;

/// AirPlay Mirroring receiver configuration for iOS Screen Mirroring (Control Center -> Screen Mirroring).
///
/// Full AirPlay Mirroring uses:
///   1. mDNS/Bonjour TXT advertisement for `_airplay._tcp` (port 7000) and `_raop._tcp` (port 5000).
///   2. HTTP/RTSP session negotiation (`/info`, `/pair-setup`, `/pair-verify`, `/fp-setup`, `SETUP`, `RECORD`).
///   3. H.264/HEVC NAL unit stream over the negotiated data TCP port (up to 60fps native aspect ratio).
#[derive(Debug, Clone, Serialize)]
pub struct AirPlayConfig {
    pub device_name: String,
    pub airplay_port: u16,
    pub raop_port: u16,
    pub max_fps: u16,
    pub features_hex: String,
}

impl Default for AirPlayConfig {
    fn default() -> Self {
        Self {
            device_name: "MirroringApp-PC".to_string(),
            airplay_port: 7000,
            raop_port: 5000,
            max_fps: 60,
            // Standard AirPlay video + audio + screen mirroring feature bitmask
            features_hex: "0x5A7FFFF7,0x1E".to_string(),
        }
    }
}

impl AirPlayConfig {
    /// Generates the mDNS TXT record key-value pairs required for iOS devices to discover
    /// this desktop as an AirPlay Screen Mirroring receiver.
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
