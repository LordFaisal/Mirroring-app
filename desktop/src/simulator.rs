use crate::protocol::{
    ControlMessage, StreamPacket, VideoHandshake, AUDIO_NONE, CODEC_H264, FLAG_CONFIG,
    FLAG_KEYFRAME,
};
use anyhow::Result;
use tokio::sync::mpsc;

/// Built-in interactive 60/90/120Hz virtual phone stream generator producing spec-compliant
/// ITU-T H.264 Baseline Annex-B video (`SPS` + `PPS` + `I_PCM` IDR slices).
///
/// Renders interactive touch ripples, swipe trails, scroll offset, key feedback,
/// and supports live portrait <-> landscape rotation (`DisplayConfig` MRV2 packets)
/// so the entire video + control + HUD pipeline can be verified end-to-end without hardware.
pub struct VirtualPhoneState {
    pub width: u16,
    pub height: u16,
    pub rotation: u8,
    pub fps: u16,
    pub touch_x: f32,
    pub touch_y: f32,
    pub touching: bool,
    pub ripple_frames: u8,
    pub scroll_offset: i32,
    pub last_key: i32,
    pub clipboard: String,
}

impl VirtualPhoneState {
    pub fn new(fps: u16) -> Self {
        Self {
            width: 368,  // 23 macroblocks wide (9.2:20 phone aspect ratio)
            height: 800, // 50 macroblocks tall
            rotation: 0,
            fps: if fps == 0 { 120 } else { fps.clamp(30, 144) },
            touch_x: 0.5,
            touch_y: 0.5,
            touching: false,
            ripple_frames: 0,
            scroll_offset: 0,
            last_key: 0,
            clipboard: String::new(),
        }
    }

    pub fn rotate(&mut self) {
        std::mem::swap(&mut self.width, &mut self.height);
        self.rotation = (self.rotation + 1) % 4;
    }

    pub fn apply_control(&mut self, msg: ControlMessage) -> Option<StreamPacket> {
        match msg {
            ControlMessage::TouchDown { norm_x, norm_y, .. } => {
                self.touch_x = norm_x.clamp(0.0, 1.0);
                self.touch_y = norm_y.clamp(0.0, 1.0);
                self.touching = true;
                self.ripple_frames = 24;
            }
            ControlMessage::TouchMove { norm_x, norm_y, .. } => {
                self.touch_x = norm_x.clamp(0.0, 1.0);
                self.touch_y = norm_y.clamp(0.0, 1.0);
                self.touching = true;
                self.ripple_frames = 18;
            }
            ControlMessage::TouchUp { norm_x, norm_y, .. } => {
                self.touch_x = norm_x.clamp(0.0, 1.0);
                self.touch_y = norm_y.clamp(0.0, 1.0);
                self.touching = false;
            }
            ControlMessage::Scroll { scroll_y, .. } => {
                self.scroll_offset = self.scroll_offset.wrapping_add((scroll_y * 18.0) as i32);
            }
            ControlMessage::KeyEvent { action, key_code, .. } => {
                if action == 0 {
                    self.last_key = key_code;
                    // Keycode 288 = Rotate trigger from UI or R key
                    if key_code == 288 {
                        self.rotate();
                        return Some(StreamPacket::DisplayConfig {
                            width: self.width,
                            height: self.height,
                            fps: self.fps,
                            rotation: self.rotation,
                        });
                    }
                }
            }
            ControlMessage::SetClipboard { text, .. } | ControlMessage::InjectText { text } => {
                self.clipboard = text.clone();
                return Some(StreamPacket::Clipboard {
                    text: format!("Phone received: {text}"),
                });
            }
            _ => {}
        }
        None
    }
}

pub async fn run_virtual_phone_session(
    fps_override: u16,
    pkt_tx: mpsc::Sender<StreamPacket>,
    hs_tx: tokio::sync::oneshot::Sender<VideoHandshake>,
    mut ctrl_rx: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    let mut state = VirtualPhoneState::new(fps_override);
    let hs = VideoHandshake {
        version: 2,
        width: state.width,
        height: state.height,
        fps: state.fps,
        video_codec: CODEC_H264,
        rotation: state.rotation,
        audio_codec: AUDIO_NONE,
    };
    let _ = hs_tx.send(hs);

    let mut sps_pps = build_h264_sps_pps(state.width, state.height);
    pkt_tx
        .send(StreamPacket::Video {
            pts_us: 0,
            flags: FLAG_CONFIG,
            payload: sps_pps.clone(),
        })
        .await
        .ok();

    let frame_interval = std::time::Duration::from_micros(1_000_000 / u64::from(state.fps));
    let mut ticker = tokio::time::interval(frame_interval);
    let start = std::time::Instant::now();
    let mut frame_idx: u32 = 0;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let pts_us = start.elapsed().as_micros() as i64;
                let idr = encode_virtual_frame(&mut state, frame_idx);
                frame_idx = frame_idx.wrapping_add(1);
                if pkt_tx.send(StreamPacket::Video {
                    pts_us,
                    flags: FLAG_KEYFRAME,
                    payload: idr,
                }).await.is_err() {
                    break;
                }
            }
            maybe_ctrl = ctrl_rx.recv() => {
                let Some(raw) = maybe_ctrl else { break };
                if let Ok(ctrl) = ControlMessage::decode(&raw) {
                    if matches!(ctrl, ControlMessage::RequestIdr) {
                        let _ = pkt_tx.send(StreamPacket::Video {
                            pts_us: start.elapsed().as_micros() as i64,
                            flags: FLAG_CONFIG,
                            payload: sps_pps.clone(),
                        }).await;
                    } else if let Some(out_pkt) = state.apply_control(ctrl) {
                        let is_resize = matches!(out_pkt, StreamPacket::DisplayConfig { .. });
                        let _ = pkt_tx.send(out_pkt).await;
                        if is_resize {
                            sps_pps = build_h264_sps_pps(state.width, state.height);
                            let _ = pkt_tx.send(StreamPacket::Video {
                                pts_us: start.elapsed().as_micros() as i64,
                                flags: FLAG_CONFIG,
                                payload: sps_pps.clone(),
                            }).await;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits_used: u8,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(cap),
            cur: 0,
            bits_used: 0,
        }
    }

    fn write_bit(&mut self, bit: u8) {
        self.cur = (self.cur << 1) | (bit & 1);
        self.bits_used += 1;
        if self.bits_used == 8 {
            self.bytes.push(self.cur);
            self.cur = 0;
            self.bits_used = 0;
        }
    }

    fn write_bits(&mut self, val: u32, count: u8) {
        for i in (0..count).rev() {
            self.write_bit(((val >> i) & 1) as u8);
        }
    }

    fn write_ue(&mut self, val: u32) {
        let code = val + 1;
        let bit_len = 32 - code.leading_zeros() as u8;
        let leading_zeros = bit_len - 1;
        for _ in 0..leading_zeros {
            self.write_bit(0);
        }
        self.write_bits(code, bit_len);
    }

    fn align_zero(&mut self) {
        while self.bits_used != 0 {
            self.write_bit(0);
        }
    }

    fn write_rbsp_trailing(&mut self) {
        self.write_bit(1);
        self.align_zero();
    }
}

fn pack_annexb_nal(nal_header: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + rbsp.len() + rbsp.len() / 64);
    out.extend_from_slice(&[0, 0, 0, 1, nal_header]);
    let mut zero_run = 0usize;
    for &b in rbsp {
        if zero_run == 2 && b <= 0x03 {
            out.push(0x03);
            zero_run = 0;
        }
        out.push(b);
        if b == 0 {
            zero_run += 1;
        } else {
            zero_run = 0;
        }
    }
    out
}

pub fn build_h264_sps_pps(width: u16, height: u16) -> Vec<u8> {
    let mb_w = (u32::from(width) / 16).max(1);
    let mb_h = (u32::from(height) / 16).max(1);

    // SPS (Baseline profile_idc = 66, level 4.2 = 42)
    let mut sps = BitWriter::new(32);
    sps.write_bits(66, 8); // profile_idc = Baseline
    sps.write_bits(0x80, 8); // constraint_set0_flag = 1
    sps.write_bits(42, 8); // level_idc = 4.2
    sps.write_ue(0); // seq_parameter_set_id
    sps.write_ue(0); // log2_max_frame_num_minus4 -> 4-bit frame_num
    sps.write_ue(2); // pic_order_cnt_type = 2
    sps.write_ue(1); // max_num_ref_frames = 1
    sps.write_bit(0); // gaps_in_frame_num_value_allowed_flag
    sps.write_ue(mb_w - 1);
    sps.write_ue(mb_h - 1);
    sps.write_bit(1); // frame_mbs_only_flag = 1
    sps.write_bit(1); // direct_8x8_inference_flag = 1
    sps.write_bit(0); // frame_cropping_flag = 0
    sps.write_bit(0); // vui_parameters_present_flag = 0
    sps.write_rbsp_trailing();

    // PPS
    let mut pps = BitWriter::new(16);
    pps.write_ue(0); // pic_parameter_set_id
    pps.write_ue(0); // seq_parameter_set_id
    pps.write_bit(0); // entropy_coding_mode_flag = CAVLC
    pps.write_bit(0); // bottom_field_pic_order_in_frame_present_flag
    pps.write_ue(0); // num_slice_groups_minus1
    pps.write_ue(0); // num_ref_idx_l0_default_active_minus1
    pps.write_ue(0); // num_ref_idx_l1_default_active_minus1
    pps.write_bit(0); // weighted_pred_flag
    pps.write_bits(0, 2); // weighted_bipred_idc
    pps.write_ue(0); // pic_init_qp_minus26 = 0
    pps.write_ue(0); // pic_init_qs_minus26 = 0
    pps.write_ue(0); // chroma_qp_index_offset = 0
    pps.write_bit(0); // deblocking_filter_control_present_flag = 0
    pps.write_bit(0); // constrained_intra_pred_flag = 0
    pps.write_bit(0); // redundant_pic_cnt_present_flag = 0
    pps.write_rbsp_trailing();

    let mut combined = pack_annexb_nal(0x67, &sps.bytes);
    combined.extend_from_slice(&pack_annexb_nal(0x68, &pps.bytes));
    combined
}

pub fn encode_virtual_frame(state: &mut VirtualPhoneState, frame_idx: u32) -> Vec<u8> {
    let mb_w = (state.width / 16) as usize;
    let mb_h = (state.height / 16) as usize;

    let mut bw = BitWriter::new(mb_w * mb_h * 390 + 32);
    // IDR Slice Header
    bw.write_ue(0); // first_mb_in_slice = 0
    bw.write_ue(7); // slice_type = I_ALL (7)
    bw.write_ue(0); // pic_parameter_set_id = 0
    bw.write_bits(0, 4); // frame_num = 0
    bw.write_ue(frame_idx & 1); // idr_pic_id
    bw.write_bit(0); // no_output_of_prior_pics_flag
    bw.write_bit(0); // long_term_reference_flag
    bw.write_ue(0); // slice_qp_delta = 0

    let cx = (state.touch_x * f32::from(state.width)) as i32;
    let cy = (state.touch_y * f32::from(state.height)) as i32;
    let ripple_r = (26 - i32::from(state.ripple_frames)) * 4;
    if state.ripple_frames > 0 && !state.touching {
        state.ripple_frames -= 1;
    }

    let scan_y = ((frame_idx * 6) % u32::from(state.height)) as i32;

    for my in 0..mb_h {
        for mx in 0..mb_w {
            // mb_type = 25 (I_PCM)
            bw.write_ue(25);
            bw.align_zero();

            // 16x16 Luma Y
            for py in 0..16 {
                let y = (my * 16 + py) as i32;
                let scrolled_y = y.wrapping_sub(state.scroll_offset);
                let card_band = ((scrolled_y.rem_euclid(96)) < 76) && mx >= 2 && mx + 2 < mb_w;
                for px in 0..16 {
                    let x = (mx * 16 + px) as i32;
                    let dx = x - cx;
                    let dy = y - cy;
                    let dist2 = dx * dx + dy * dy;

                    let mut luma: u8 = if y < 32 {
                        34 // Status bar
                    } else if card_band {
                        44
                    } else {
                        22
                    };

                    // Smooth 120Hz motion reference bar
                    if (y - scan_y).abs() <= 2 {
                        luma = 175;
                    }

                    // Touch cursor & expanding ripple ring
                    if (state.touching || state.ripple_frames > 0)
                        && (dist2 <= 196
                            || ((dist2 - ripple_r * ripple_r).abs() < 260 && state.ripple_frames > 0))
                    {
                        luma = 235;
                    }

                    bw.bytes.push(luma);
                }
            }

            // 8x8 Cb & 8x8 Cr
            let near_touch = {
                let bx = (mx * 16 + 8) as i32 - cx;
                let by = (my * 16 + 8) as i32 - cy;
                (state.touching || state.ripple_frames > 0) && (bx * bx + by * by <= 1600)
            };
            let cb_val = if near_touch { 188u8 } else { 134u8 };
            let cr_val = if near_touch { 96u8 } else { 122u8 };

            bw.bytes.extend_from_slice(&[cb_val; 64]);
            bw.bytes.extend_from_slice(&[cr_val; 64]);
        }
    }

    bw.write_rbsp_trailing();
    pack_annexb_nal(0x65, &bw.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_avc_codec_string;

    #[test]
    fn generates_valid_sps_pps_and_idr_frame() {
        let mut state = VirtualPhoneState::new(120);
        let cfg = build_h264_sps_pps(state.width, state.height);
        assert_eq!(parse_avc_codec_string(&cfg).as_deref(), Some("avc1.42802A"));

        let idr = encode_virtual_frame(&mut state, 0);
        assert!(idr.starts_with(&[0, 0, 0, 1, 0x65]));
        // 23 * 50 = 1150 macroblocks * 384 PCM bytes ~= 441.6 KB
        assert!(idr.len() > 440_000);
    }
}
