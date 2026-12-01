package com.mirroring.server;

import android.graphics.Rect;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.view.Surface;

import java.io.DataOutputStream;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Captures the Android display at native resolution and device refresh rate
 * using SurfaceControl + MediaCodec (hardware H.264/H.265) and streams frames
 * with minimal latency.
 */
public final class ScreenEncoder {
    private final int bitrate;
    private final int codecType;
    private final int maxFpsOverride; // 0 = use phone's current native refresh rate
    private final AtomicBoolean running = new AtomicBoolean(true);
    private volatile MediaCodec activeCodec;

    public ScreenEncoder(int bitrate, int codecType, int maxFpsOverride) {
        this.bitrate = bitrate;
        this.codecType = codecType;
        this.maxFpsOverride = maxFpsOverride;
    }

    public void stop() {
        running.set(false);
    }

    public void requestKeyFrame() {
        MediaCodec codec = activeCodec;
        if (codec != null) {
            try {
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
                codec.setParameters(params);
            } catch (Throwable ignored) {
            }
        }
    }

    public void stream(DataOutputStream out, DisplayInfo initialDisplay) throws Exception {
        DisplayInfo display = initialDisplay;
        int targetFps = maxFpsOverride > 0 ? maxFpsOverride : Math.max(60, display.refreshRate);

        String mime = (codecType == Protocol.CODEC_H265)
                ? MediaFormat.MIMETYPE_VIDEO_HEVC
                : MediaFormat.MIMETYPE_VIDEO_AVC;

        MediaCodec codec = MediaCodec.createEncoderByType(mime);
        activeCodec = codec;

        MediaFormat format = MediaFormat.createVideoFormat(mime, display.width, display.height);
        format.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
        format.setInteger(MediaFormat.KEY_FRAME_RATE, targetFps);
        format.setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface
        );
        format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2);
        format.setInteger(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000); // 100ms
        if (Build.VERSION.SDK_INT >= 30) {
            format.setInteger("low-latency", 1);
        }

        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
        Surface inputSurface = codec.createInputSurface();
        IBinder virtualDisplay = createVirtualDisplay(display, inputSurface);

        Protocol.writeHandshake(
                out,
                display.width,
                display.height,
                targetFps,
                codecType,
                display.rotation
        );

        codec.start();
        MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();

        try {
            while (running.get()) {
                int outputIndex = codec.dequeueOutputBuffer(bufferInfo, 10_000);
                if (outputIndex >= 0) {
                    ByteBuffer encoded = codec.getOutputBuffer(outputIndex);
                    if (encoded != null && bufferInfo.size > 0) {
                        encoded.position(bufferInfo.offset);
                        encoded.limit(bufferInfo.offset + bufferInfo.size);
                        byte[] data = new byte[bufferInfo.size];
                        encoded.get(data);

                        int flags = 0;
                        if ((bufferInfo.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0) {
                            flags |= Protocol.FLAG_KEYFRAME;
                        }
                        if ((bufferInfo.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            flags |= Protocol.FLAG_CONFIG;
                        }

                        Protocol.writeFrame(out, bufferInfo.presentationTimeUs, flags, data, 0, data.length);
                    }
                    codec.releaseOutputBuffer(outputIndex, false);
                }
            }
        } finally {
            activeCodec = null;
            try {
                codec.stop();
            } catch (Throwable ignored) {}
            codec.release();
            inputSurface.release();
            destroyVirtualDisplay(virtualDisplay);
        }
    }

    private static IBinder createVirtualDisplay(DisplayInfo info, Surface surface) throws Exception {
        Class<?> scClass = Class.forName("android.view.SurfaceControl");
        Method createDisplay = scClass.getDeclaredMethod("createDisplay", String.class, boolean.class);
        IBinder display = (IBinder) createDisplay.invoke(null, "mirroring-display", true);

        Rect layerStackRect = new Rect(0, 0, info.width, info.height);
        Rect displayRect = new Rect(0, 0, info.width, info.height);

        Method openTx = scClass.getDeclaredMethod("openTransaction");
        Method closeTx = scClass.getDeclaredMethod("closeTransaction");
        Method setDisplaySurface = scClass.getDeclaredMethod("setDisplaySurface", IBinder.class, Surface.class);
        Method setDisplayProjection = scClass.getDeclaredMethod(
                "setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class);
        Method setDisplayLayerStack = scClass.getDeclaredMethod(
                "setDisplayLayerStack", IBinder.class, int.class);

        openTx.invoke(null);
        try {
            setDisplaySurface.invoke(null, display, surface);
            setDisplayProjection.invoke(null, display, 0, layerStackRect, displayRect);
            setDisplayLayerStack.invoke(null, display, info.layerStack);
        } finally {
            closeTx.invoke(null);
        }

        return display;
    }

    private static void destroyVirtualDisplay(IBinder display) {
        if (display == null) return;
        try {
            Class<?> scClass = Class.forName("android.view.SurfaceControl");
            Method destroyDisplay = scClass.getDeclaredMethod("destroyDisplay", IBinder.class);
            destroyDisplay.invoke(null, display);
        } catch (Throwable ignored) {
        }
    }
}
