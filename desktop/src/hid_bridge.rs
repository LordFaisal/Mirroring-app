/// Compact 6-byte binary packet sent over USB Serial (115200 baud) to the ESP32-S3 BLE HID Bridge
/// so a stock (non-jailbroken) iPhone with AssistiveTouch enabled can be controlled by the PC mouse.
///
/// Packet layout:
///   [0] magic: 0xAA
///   [1] cmd:   1 = MOUSE_MOVE_CLICK, 2 = KEY_PRESS
///   [2] arg1:  buttons bitmask (bit 0 = left, bit 1 = right) OR modifier
///   [3] arg2:  dx (i8) OR HID keycode
///   [4] arg3:  dy (i8)
///   [5] arg4:  wheel (i8)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidBridgePacket {
    pub cmd: u8,
    pub arg1: u8,
    pub arg2: i8,
    pub arg3: i8,
    pub arg4: i8,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_mouse_packet() {
        let pkt = HidBridgePacket::mouse(1, -12, 34, -1);
        assert_eq!(pkt.encode(), [0xAA, 1, 1, (-12i8) as u8, 34, (-1i8) as u8]);
    }
}
