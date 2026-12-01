package com.mirroring.server;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;

/**
 * Multiplexed binary wire protocol ("MRV2") shared between the Android/iOS agents
 * and the Desktop server.
 *
 * Initial Handshake (Server -> Client, 16 bytes):
 *   [0..4]   magic: "MRV2" (0x4D525632)
 *   [4..6]   width: uint16 (big-endian)
 *   [6..8]   height: uint16 (big-endian)
 *   [8..10]  fps: uint16 (big-endian)
 *   [10]     video_codec: uint8 (1 = H.264/AVC, 2 = H.265/HEVC)
 *   [11]     rotation: uint8 (0..3 -> 0, 90, 180, 270 deg)
 *   [12]     audio_codec: uint8 (0 = none, 1 = AAC-LC 48kHz stereo)
 *   [13]     stream_flags: uint8
 *   [14..16] reserved: uint16
 *
 * Multiplexed Stream Packet (Server -> Client, 14-byte header + payload):
 *   [0]      kind: uint8
 *              1 = PACKET_VIDEO
 *              2 = PACKET_AUDIO
 *              3 = PACKET_DISPLAY_CONFIG (6-byte payload: width u16, height u16, fps u16; flags = rotation)
 *              4 = PACKET_CLIPBOARD (UTF-8 text bytes)
 *   [1..9]   pts_us: int64 (big-endian)
 *   [9]      flags: uint8 (bit 0 = keyframe/IDR, bit 1 = codec config SPS/PPS/VPS/ASC)
 *   [10..14] payload_size: uint32 (big-endian)
 *   [14..]   payload
 */
public final class Protocol {
    public static final int MAGIC = 0x4D525632; // "MRV2"

    public static final int CODEC_H264 = 1;
    public static final int CODEC_H265 = 2;

    public static final int AUDIO_NONE = 0;
    public static final int AUDIO_AAC = 1;

    public static final int PACKET_VIDEO = 1;
    public static final int PACKET_AUDIO = 2;
    public static final int PACKET_DISPLAY_CONFIG = 3;
    public static final int PACKET_CLIPBOARD = 4;

    public static final int FLAG_KEYFRAME = 1 << 0;
    public static final int FLAG_CONFIG = 1 << 1;

    public static final int CTRL_TOUCH_DOWN = 1;
    public static final int CTRL_TOUCH_MOVE = 2;
    public static final int CTRL_TOUCH_UP = 3;
    public static final int CTRL_SCROLL = 4;
    public static final int CTRL_KEY_EVENT = 5;
    public static final int CTRL_REQUEST_IDR = 6;
    public static final int CTRL_INJECT_TEXT = 7;
    public static final int CTRL_SET_CLIPBOARD = 8;
    public static final int CTRL_SET_SCREEN_POWER = 9;

    private Protocol() {}

    public static void writeHandshake(
            DataOutputStream out,
            int width,
            int height,
            int fps,
            int videoCodec,
            int rotation,
            int audioCodec
    ) throws IOException {
        ByteBuffer buf = ByteBuffer.allocate(16).order(ByteOrder.BIG_ENDIAN);
        buf.putInt(MAGIC);
        buf.putShort((short) width);
        buf.putShort((short) height);
        buf.putShort((short) fps);
        buf.put((byte) videoCodec);
        buf.put((byte) rotation);
        buf.put((byte) audioCodec);
        buf.put((byte) 0);
        buf.putShort((short) 0);
        synchronized (out) {
            out.write(buf.array());
            out.flush();
        }
    }

    public static void writePacket(
            DataOutputStream out,
            int kind,
            long ptsUs,
            int flags,
            byte[] payload,
            int offset,
            int length
    ) throws IOException {
        ByteBuffer header = ByteBuffer.allocate(14).order(ByteOrder.BIG_ENDIAN);
        header.put((byte) kind);
        header.putLong(ptsUs);
        header.put((byte) flags);
        header.putInt(length);
        synchronized (out) {
            out.write(header.array());
            if (length > 0 && payload != null) {
                out.write(payload, offset, length);
            }
            out.flush();
        }
    }

    public static void writeDisplayConfig(
            DataOutputStream out,
            int width,
            int height,
            int fps,
            int rotation
    ) throws IOException {
        ByteBuffer payload = ByteBuffer.allocate(6).order(ByteOrder.BIG_ENDIAN);
        payload.putShort((short) width);
        payload.putShort((short) height);
        payload.putShort((short) fps);
        writePacket(out, PACKET_DISPLAY_CONFIG, 0L, rotation & 0xFF, payload.array(), 0, 6);
    }

    public static void writeClipboard(DataOutputStream out, String text) throws IOException {
        if (text == null || text.isEmpty()) return;
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        writePacket(out, PACKET_CLIPBOARD, 0L, 0, bytes, 0, bytes.length);
    }

    public static final class ControlMessage {
        public final int type;
        public int pointerId;
        public float normX;
        public float normY;
        public float pressure;
        public float scrollX;
        public float scrollY;
        public int keyAction; // 0 = DOWN, 1 = UP
        public int keyCode;
        public int metaState;
        public String text;
        public boolean pasteAfterSet;
        public int powerMode; // 0 = OFF, 2 = NORMAL

        public ControlMessage(int type) {
            this.type = type;
        }
    }

    public static ControlMessage readControlMessage(DataInputStream in) throws IOException {
        int type = in.readUnsignedByte();
        ControlMessage msg = new ControlMessage(type);
        switch (type) {
            case CTRL_TOUCH_DOWN:
            case CTRL_TOUCH_MOVE:
            case CTRL_TOUCH_UP:
                msg.pointerId = in.readUnsignedByte();
                msg.normX = in.readFloat();
                msg.normY = in.readFloat();
                msg.pressure = in.readFloat();
                break;
            case CTRL_SCROLL:
                msg.normX = in.readFloat();
                msg.normY = in.readFloat();
                msg.scrollX = in.readFloat();
                msg.scrollY = in.readFloat();
                break;
            case CTRL_KEY_EVENT:
                msg.keyAction = in.readUnsignedByte();
                msg.keyCode = in.readInt();
                msg.metaState = in.readInt();
                break;
            case CTRL_REQUEST_IDR:
                break;
            case CTRL_INJECT_TEXT: {
                int len = in.readUnsignedShort();
                byte[] buf = new byte[len];
                in.readFully(buf);
                msg.text = new String(buf, StandardCharsets.UTF_8);
                break;
            }
            case CTRL_SET_CLIPBOARD: {
                msg.pasteAfterSet = in.readUnsignedByte() != 0;
                int len = in.readInt();
                if (len < 0 || len > 1024 * 1024) {
                    throw new IOException("Invalid clipboard length: " + len);
                }
                byte[] buf = new byte[len];
                in.readFully(buf);
                msg.text = new String(buf, StandardCharsets.UTF_8);
                break;
            }
            case CTRL_SET_SCREEN_POWER:
                msg.powerMode = in.readUnsignedByte();
                break;
            default:
                throw new IOException("Unknown control message type: " + type);
        }
        return msg;
    }
}
