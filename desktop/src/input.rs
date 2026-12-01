/// Maps normalized viewport coordinates `[0.0, 1.0]` to device-normalized coordinates
/// accounting for display rotation (0, 90, 180, 270 degrees).
pub fn map_rotated_coords(norm_x: f32, norm_y: f32, rotation: u8) -> (f32, f32) {
    let x = norm_x.clamp(0.0, 1.0);
    let y = norm_y.clamp(0.0, 1.0);
    match rotation % 4 {
        0 => (x, y),
        1 => (y, 1.0 - x),
        2 => (1.0 - x, 1.0 - y),
        3 => (1.0 - y, x),
        _ => (x, y),
    }
}

/// Converts a normalized desktop pointer delta into signed 8-bit relative HID mouse deltas.
pub fn to_hid_delta(dx_pixels: f32, dy_pixels: f32, sensitivity: f32) -> (i8, i8) {
    let sx = (dx_pixels * sensitivity).round().clamp(-127.0, 127.0) as i8;
    let sy = (dy_pixels * sensitivity).round().clamp(-127.0, 127.0) as i8;
    (sx, sy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_mapping_preserves_bounds() {
        assert_eq!(map_rotated_coords(0.25, 0.75, 0), (0.25, 0.75));
        assert_eq!(map_rotated_coords(0.25, 0.75, 1), (0.75, 0.75));
        assert_eq!(map_rotated_coords(0.25, 0.75, 2), (0.75, 0.25));
        assert_eq!(map_rotated_coords(0.25, 0.75, 3), (0.25, 0.25));
    }

    #[test]
    fn hid_delta_clamps_to_i8_range() {
        assert_eq!(to_hid_delta(300.0, -300.0, 1.0), (127, -127));
        assert_eq!(to_hid_delta(10.0, -5.0, 1.5), (15, -8));
    }
}
