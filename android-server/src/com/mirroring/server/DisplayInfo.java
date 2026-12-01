package com.mirroring.server;

import java.lang.reflect.Field;
import java.lang.reflect.Method;

/**
 * Queries the primary Android display's native physical resolution, rotation,
 * and active refresh rate (60Hz, 90Hz, 120Hz, etc.) using DisplayManagerGlobal.
 */
public final class DisplayInfo {
    public final int width;
    public final int height;
    public final int rotation; // Surface.ROTATION_0..3
    public final int refreshRate;
    public final int layerStack;

    public DisplayInfo(int width, int height, int rotation, int refreshRate, int layerStack) {
        this.width = width;
        this.height = height;
        this.rotation = rotation;
        this.refreshRate = refreshRate;
        this.layerStack = layerStack;
    }

    public static DisplayInfo queryPrimaryDisplay() throws Exception {
        Class<?> dmgClass = Class.forName("android.hardware.display.DisplayManagerGlobal");
        Method getInstance = dmgClass.getDeclaredMethod("getInstance");
        Object dmg = getInstance.invoke(null);

        Method getDisplayInfo = dmgClass.getDeclaredMethod("getDisplayInfo", int.class);
        Object info = getDisplayInfo.invoke(dmg, 0);
        if (info == null) {
            throw new IllegalStateException("DisplayManagerGlobal.getDisplayInfo(0) returned null");
        }

        Class<?> infoClass = info.getClass();
        int logicalWidth = getIntField(infoClass, info, "logicalWidth");
        int logicalHeight = getIntField(infoClass, info, "logicalHeight");
        int rotation = getIntField(infoClass, info, "rotation");
        int layerStack = getOptionalIntField(infoClass, info, "layerStack", 0);

        int fps = 60;
        try {
            Method getRefreshRate = infoClass.getDeclaredMethod("getRefreshRate");
            float rate = (Float) getRefreshRate.invoke(info);
            if (rate > 1.0f) {
                fps = Math.round(rate);
            }
        } catch (NoSuchMethodException ignored) {
            // Fallback: try supportedModes / modeId
            try {
                Field renderFrameRateField = infoClass.getDeclaredField("renderFrameRate");
                float rate = renderFrameRateField.getFloat(info);
                if (rate > 1.0f) {
                    fps = Math.round(rate);
                }
            } catch (Throwable ignored2) {
                fps = 60;
            }
        }

        return new DisplayInfo(logicalWidth, logicalHeight, rotation, fps, layerStack);
    }

    private static int getIntField(Class<?> cls, Object obj, String name) throws Exception {
        Field f = cls.getDeclaredField(name);
        f.setAccessible(true);
        return f.getInt(obj);
    }

    private static int getOptionalIntField(Class<?> cls, Object obj, String name, int fallback) {
        try {
            Field f = cls.getDeclaredField(name);
            f.setAccessible(true);
            return f.getInt(obj);
        } catch (Throwable t) {
            return fallback;
        }
    }
}
