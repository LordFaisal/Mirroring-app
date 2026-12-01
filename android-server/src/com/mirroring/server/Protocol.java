package com.mirroring.server;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/**
 * Binary wire protocol shared between the Android device server and the Desktop client.
 *
 * Video Stream Handshake (Server -> Client, 16 bytes):
 *   [0..4]   magic: "MRV1" (0x4D525631)
 *   [4..6]   width: uint16 (big-endian)
 *   [6..8]   height: uint16 (big-endian)
 *   [8..10]  fps: uint16 (big-endian)
 *   [10]     codec: uint8 (1 = H.264/AVC, 2 = H.265/HEVC)
 *   [11]     rotation: uint8 (0, 1, 2, 3 -> 0, 90, 180, 270 deg)
 *   [12..16] reserved: uint32
 *
 * Video Frame Packet (Server -> Client):
 *   [0..8]   pts_us: int64 (big-endian)
 *   [8]      flags: uint8 (bit 0 = keyframe/IDR, bit 1 = codec config SPS/PPS/VPS)
 *   [9..13]  payload_size: uint32 (big-endian)
 *   [13..]   payload: raw Annex-B NAL unit bytes
 *
 * Control Packet (Client -> Server):
 *   [0]      type: uint8
 *              1 = TOUCH_DOWN, 2 = TOUCH_MOVE, 3 = TOUCH_UP
 *              4 = SCROLL, 5 = KEY_EVENT, 6 = REQUEST_IDR
 *   [1..]   type-specific payload
 */
public final class Protocol {
    public static final int MAGIC = 0x4D525631; // "MRV1"

    public static final int CODEC_H264 = 1;
    public static final int CODEC_H265 = 2;

    public static final int FLAG_KEYFRAME = 1 << 0;
    public static final int FLAG_CONFIG = 1 << 1;

    public static final int CTRL_TOUCH_DOWN = 1;
    public static final int CTRL_TOUCH_MOVE = 2;
    public static final int CTRL_TOUCH_UP = 3;
    public static final int CTRL_SCROLL = 4;
    public static final int CTRL_KEY_EVENT = 5;
    public static final int CTRL_REQUEST_IDR = 6;

    private Protocol() {}

    public static void writeHandshake(
            DataOutputStream out,
            int width,
            int height,
            int fps,
            int codec,
            int rotation
    ) throws IOException {
        ByteBuffer buf = ByteBuffer.allocate(16).order(ByteOrder.BIG_ENDIAN);
        buf.putInt(MAGIC);
        buf.putShort((short) width);
        buf.putShort((short) height);
        buf.putShort((short) fps);
        buf.put((byte) codec);
        buf.put((byte) rotation);
        buf.putInt(0);
        out.write(buf.array());
        out.flush();
    }

    public static void writeFrame(
            DataOutputStream out,
            long ptsUs,
            int flags,
            byte[] payload,
            int offset,
            int length
    ) throws IOException {
        ByteBuffer header = ByteBuffer.allocate(13).order(ByteOrder.BIG_ENDIAN);
        header.putLong(ptsUs);
        header.put((byte) flags);
        header.putInt(length);
        out.write(header.array());
        out.write(payload, offset, length);
        out.flush();
    }

    public static final class ControlMessage {
        public final int type;
        public float normX;
        public float normY;
        public int pointerId;
        public float scrollX;
        public float scrollY;
        public int keyCode;
        public int keyAction; // 0 = DOWN, 1 = UP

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
                break;
            case CTRL_REQUEST_IDR:
                break;
            default:
                throw new IOException("Unknown control message type: " + type);
        }
        return msg;
    }
}
