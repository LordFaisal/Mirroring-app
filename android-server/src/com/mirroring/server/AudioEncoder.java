package com.mirroring.server;

import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.media.MediaRecorder;
import android.os.Build;
import android.os.SystemClock;

import java.io.DataOutputStream;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Captures Android device audio (Android 11+) and encodes low-latency AAC-LC (48kHz stereo)
 * multiplexed onto the MRV2 stream. Degrades gracefully if audio capture is unavailable.
 */
public final class AudioEncoder {
    private static final int SAMPLE_RATE = 48_000;
    private static final int CHANNEL_COUNT = 2;
    private static final int BIT_RATE = 128_000;
    private static final int AUDIO_SOURCE_REMOTE_SUBMIX = 8;

    private final AtomicBoolean running = new AtomicBoolean(true);

    public void stop() {
        running.set(false);
    }

    public static boolean isSupported() {
        return Build.VERSION.SDK_INT >= 30;
    }

    public void stream(DataOutputStream out) {
        if (!isSupported()) {
            return;
        }

        AudioRecord recorder = null;
        MediaCodec codec = null;
        try {
            int channelConfig = AudioFormat.CHANNEL_IN_STEREO;
            int encoding = AudioFormat.ENCODING_PCM_16BIT;
            int minBuf = AudioRecord.getMinBufferSize(SAMPLE_RATE, channelConfig, encoding);
            if (minBuf <= 0) {
                minBuf = 4096;
            }

            recorder = createAudioRecord(minBuf * 2);
            if (recorder == null || recorder.getState() != AudioRecord.STATE_INITIALIZED) {
                if (recorder != null) recorder.release();
                return;
            }

            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC);
            MediaFormat format = MediaFormat.createAudioFormat(
                    MediaFormat.MIMETYPE_AUDIO_AAC,
                    SAMPLE_RATE,
                    CHANNEL_COUNT
            );
            format.setInteger(MediaFormat.KEY_BIT_RATE, BIT_RATE);
            format.setInteger(
                    MediaFormat.KEY_AAC_PROFILE,
                    MediaCodecInfo.CodecProfileLevel.AACObjectLC
            );
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 16384);
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            codec.start();
            recorder.startRecording();

            MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
            byte[] pcmBuf = new byte[4096];

            while (running.get()) {
                int inIdx = codec.dequeueInputBuffer(5_000);
                if (inIdx >= 0) {
                    ByteBuffer inBuf = codec.getInputBuffer(inIdx);
                    int read = recorder.read(pcmBuf, 0, Math.min(pcmBuf.length, inBuf.remaining()));
                    if (read > 0) {
                        inBuf.clear();
                        inBuf.put(pcmBuf, 0, read);
                        long ptsUs = SystemClock.uptimeMillis() * 1000L;
                        codec.queueInputBuffer(inIdx, 0, read, ptsUs, 0);
                    } else {
                        codec.queueInputBuffer(inIdx, 0, 0, 0, 0);
                    }
                }

                int outIdx;
                while ((outIdx = codec.dequeueOutputBuffer(bufferInfo, 0)) >= 0) {
                    ByteBuffer outBuf = codec.getOutputBuffer(outIdx);
                    if (outBuf != null && bufferInfo.size > 0) {
                        outBuf.position(bufferInfo.offset);
                        outBuf.limit(bufferInfo.offset + bufferInfo.size);
                        byte[] encoded = new byte[bufferInfo.size];
                        outBuf.get(encoded);

                        int flags = 0;
                        if ((bufferInfo.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            flags |= Protocol.FLAG_CONFIG;
                        }
                        Protocol.writePacket(
                                out,
                                Protocol.PACKET_AUDIO,
                                bufferInfo.presentationTimeUs,
                                flags,
                                encoded,
                                0,
                                encoded.length
                        );
                    }
                    codec.releaseOutputBuffer(outIdx, false);
                }
            }
        } catch (Throwable t) {
            System.err.println("Audio capture unavailable (continuing video-only): " + t.getMessage());
        } finally {
            if (recorder != null) {
                try {
                    recorder.stop();
                } catch (Throwable ignored) {
                }
                recorder.release();
            }
            if (codec != null) {
                try {
                    codec.stop();
                } catch (Throwable ignored) {
                }
                codec.release();
            }
        }
    }

    private static AudioRecord createAudioRecord(int bufferSize) {
        try {
            AudioRecord r = new AudioRecord(
                    AUDIO_SOURCE_REMOTE_SUBMIX,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_STEREO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferSize
            );
            if (r.getState() == AudioRecord.STATE_INITIALIZED) {
                return r;
            }
            r.release();
        } catch (Throwable ignored) {
        }

        try {
            AudioRecord r = new AudioRecord(
                    MediaRecorder.AudioSource.DEFAULT,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_STEREO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferSize
            );
            if (r.getState() == AudioRecord.STATE_INITIALIZED) {
                return r;
            }
            r.release();
        } catch (Throwable ignored) {
        }
        return null;
    }
}
