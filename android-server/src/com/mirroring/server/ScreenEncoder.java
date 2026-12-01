package com.mirroring.server;

import android.graphics.Rect;
import android.hardware.display.VirtualDisplay;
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
 * (60 / 90 / 120 / 144Hz) using DisplayManager / DisplayControl / SurfaceControl
 * backed by hardware MediaCodec (H.264 / H.265), with automatic seamless
 * reconfiguration when the phone rotates between portrait and landscape.
 */
public final class ScreenEncoder {
    // DisplayManager flags for mirroring via shell UID on Android 13-15
    private static final int VIRTUAL_DISPLAY_FLAG_PUBLIC = 1 << 0;
    private static final int VIRTUAL_DISPLAY_FLAG_PRESENTATION = 1 << 1;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY = 1 << 3;
    private static final int VIRTUAL_DISPLAY_FLAG_SUPPORTS_TOUCH = 1 << 6;
    private static final int VIRTUAL_DISPLAY_FLAG_ROTATES_WITH_CONTENT = 1 << 7;
    private static final int VIRTUAL_DISPLAY_FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 << 8;
    private static final int VIRTUAL_DISPLAY_FLAG_SHOULD_SHOW_SYSTEM_DECORATIONS = 1 << 9;
    private static final int VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 << 10;
    private static final int VIRTUAL_DISPLAY_FLAG_OWN_DISPLAY_GROUP = 1 << 11;
    private static final int VIRTUAL_DISPLAY_FLAG_ALWAYS_UNLOCKED = 1 << 12;

    private final int bitrate;
    private final int codecType;
    private final int maxFpsOverride; // 0 = use phone's current native refresh rate
    private final InputInjector inputInjector;
    private final AtomicBoolean running = new AtomicBoolean(true);
    private volatile MediaCodec activeCodec;

    public ScreenEncoder(int bitrate, int codecType, int maxFpsOverride, InputInjector inputInjector) {
        this.bitrate = bitrate;
        this.codecType = codecType;
        this.maxFpsOverride = maxFpsOverride;
        this.inputInjector = inputInjector;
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

    public void stream(DataOutputStream out, DisplayInfo initialDisplay, int audioCodec) throws Exception {
        DisplayInfo display = initialDisplay;
        boolean firstSession = true;

        while (running.get()) {
            int targetFps = maxFpsOverride > 0 ? maxFpsOverride : Math.max(60, display.refreshRate);
            inputInjector.updateDisplay(display);

            if (firstSession) {
                Protocol.writeHandshake(
                        out,
                        display.width,
                        display.height,
                        targetFps,
                        codecType,
                        display.rotation,
                        audioCodec
                );
                firstSession = false;
            } else {
                Protocol.writeDisplayConfig(
                        out,
                        display.width,
                        display.height,
                        targetFps,
                        display.rotation
                );
            }

            DisplayInfo nextDisplay = encodeUntilRotationOrStop(out, display, targetFps);
            if (nextDisplay != null) {
                display = nextDisplay;
            }
        }
    }

    private DisplayInfo encodeUntilRotationOrStop(
            DataOutputStream out,
            DisplayInfo display,
            int targetFps
    ) throws Exception {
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
        format.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L);
        format.setInteger(MediaFormat.KEY_PRIORITY, 0); // Realtime priority
        format.setFloat(MediaFormat.KEY_OPERATING_RATE, (float) targetFps);

        if (Build.VERSION.SDK_INT >= 29) {
            format.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            format.setInteger("low-latency", 1);
        }

        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
        Surface inputSurface = codec.createInputSurface();
        CaptureSession capture = createDisplayCapture(display, inputSurface);

        codec.start();
        MediaCodec.BufferInfo bufferInfo = new MediaCodec.BufferInfo();
        long lastDisplayCheckMs = System.currentTimeMillis();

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

                        Protocol.writePacket(
                                out,
                                Protocol.PACKET_VIDEO,
                                bufferInfo.presentationTimeUs,
                                flags,
                                data,
                                0,
                                data.length
                        );
                    }
                    codec.releaseOutputBuffer(outputIndex, false);
                }

                long now = System.currentTimeMillis();
                if (now - lastDisplayCheckMs >= 250) {
                    lastDisplayCheckMs = now;
                    try {
                        DisplayInfo latest = DisplayInfo.queryPrimaryDisplay();
                        if (!latest.sameGeometryAs(display)) {
                            return latest;
                        }
                    } catch (Throwable ignored) {
                    }
                }
            }
            return null;
        } finally {
            activeCodec = null;
            try {
                codec.stop();
            } catch (Throwable ignored) {
            }
            codec.release();
            inputSurface.release();
            capture.release();
        }
    }

    private static final class CaptureSession {
        final VirtualDisplay virtualDisplay;
        final IBinder displayToken;
        final boolean viaDisplayControl;

        CaptureSession(VirtualDisplay vd, IBinder token, boolean viaDc) {
            this.virtualDisplay = vd;
            this.displayToken = token;
            this.viaDisplayControl = viaDc;
        }

        void release() {
            if (virtualDisplay != null) {
                try {
                    virtualDisplay.release();
                } catch (Throwable ignored) {
                }
            }
            if (displayToken != null) {
                try {
                    if (viaDisplayControl) {
                        Class<?> dc = DisplayInfo.getDisplayControlClass();
                        if (dc != null) {
                            Method destroy = dc.getDeclaredMethod("destroyDisplay", IBinder.class);
                            destroy.invoke(null, displayToken);
                        }
                    } else {
                        Class<?> sc = Class.forName("android.view.SurfaceControl");
                        Method destroy = sc.getDeclaredMethod("destroyDisplay", IBinder.class);
                        destroy.invoke(null, displayToken);
                    }
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private static CaptureSession createDisplayCapture(DisplayInfo info, Surface surface) throws Exception {
        // Strategy 1: DisplayManager.createVirtualDisplay (Android 13-15 compatible without root)
        if (Build.VERSION.SDK_INT >= 33) {
            try {
                Class<?> dmClass = Class.forName("android.hardware.display.DisplayManager");
                Method createVd = dmClass.getDeclaredMethod(
                        "createVirtualDisplay",
                        String.class,
                        int.class,
                        int.class,
                        int.class,
                        Surface.class
                );
                VirtualDisplay vd = (VirtualDisplay) createVd.invoke(
                        null,
                        "mirroring-display",
                        info.width,
                        info.height,
                        0,
                        surface
                );
                if (vd != null) {
                    return new CaptureSession(vd, null, false);
                }
            } catch (Throwable ignored) {
            }
        }

        // Strategy 2: Android 14+ DisplayControl from services.jar
        Class<?> dcClass = DisplayInfo.getDisplayControlClass();
        if (dcClass != null) {
            try {
                Method create = dcClass.getDeclaredMethod("createDisplay", String.class, boolean.class);
                IBinder token = (IBinder) create.invoke(null, "mirroring-display", false);
                if (token != null) {
                    configureSurfaceControlProjection(token, info, surface);
                    return new CaptureSession(null, token, true);
                }
            } catch (Throwable ignored) {
            }
        }

        // Strategy 3: SurfaceControl.createDisplay (secure only on Android < 12)
        Class<?> scClass = Class.forName("android.view.SurfaceControl");
        Method createDisplay = scClass.getDeclaredMethod("createDisplay", String.class, boolean.class);
        boolean secure = Build.VERSION.SDK_INT < 30
                || (Build.VERSION.SDK_INT == 30 && !"S".equals(Build.VERSION.CODENAME));
        IBinder token = (IBinder) createDisplay.invoke(null, "mirroring-display", secure);
        configureSurfaceControlProjection(token, info, surface);
        return new CaptureSession(null, token, false);
    }

    private static void configureSurfaceControlProjection(
            IBinder display,
            DisplayInfo info,
            Surface surface
    ) throws Exception {
        Class<?> scClass = Class.forName("android.view.SurfaceControl");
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
    }
}
