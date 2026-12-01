/**
 * ESP32-S3 USB-Serial to BLE HID Mouse/Keyboard Bridge for iOS Control
 *
 * Enables low-latency mouse click, drag/swipe, and scroll control on a stock
 * (non-jailbroken) iPhone/iPad (iOS 13+ with AssistiveTouch enabled).
 *
 * Wiring: Plug ESP32-S3 into PC via USB. Pair "MirroringApp HID" in iOS Settings -> Bluetooth.
 * Protocol (6 bytes @ 115200 baud):
 *   [0] 0xAA (magic)
 *   [1] cmd: 1 = MOUSE, 2 = KEY
 *   [2] buttons bitmask (bit 0 = left, bit 1 = right) | key modifier
 *   [3] dx (int8) | HID keycode
 *   [4] dy (int8)
 *   [5] wheel (int8)
 */

#include <BleCombo.h> // ESP32-BLE-Combo library

void setup() {
  Serial.begin(115200);
  Keyboard.begin();
  Mouse.begin();
}

void loop() {
  if (Serial.available() >= 6) {
    if (Serial.read() != 0xAA) {
      return;
    }

    uint8_t cmd = Serial.read();
    uint8_t arg1 = Serial.read();
    int8_t arg2 = (int8_t)Serial.read();
    int8_t arg3 = (int8_t)Serial.read();
    int8_t arg4 = (int8_t)Serial.read();

    if (!Mouse.isConnected()) {
      return;
    }

    if (cmd == 1) {
      if (arg1 & 0x01) {
        if (!Mouse.isPressed(MOUSE_LEFT)) Mouse.press(MOUSE_LEFT);
      } else {
        if (Mouse.isPressed(MOUSE_LEFT)) Mouse.release(MOUSE_LEFT);
      }

      if (arg1 & 0x02) {
        if (!Mouse.isPressed(MOUSE_RIGHT)) Mouse.press(MOUSE_RIGHT);
      } else {
        if (Mouse.isPressed(MOUSE_RIGHT)) Mouse.release(MOUSE_RIGHT);
      }

      if (arg2 != 0 || arg3 != 0 || arg4 != 0) {
        Mouse.move(arg2, arg3, arg4);
      }
    } else if (cmd == 2) {
      Keyboard.write((uint8_t)arg2);
    }
  }
}
