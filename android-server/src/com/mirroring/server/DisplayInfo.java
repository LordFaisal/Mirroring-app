package com.mirroring.server;

import android.os.IBinder;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;

import dalvik.system.PathClassLoader;

/**
 * Queries the primary Android display's native physical resolution, rotation,
 * and active refresh rate (60Hz, 90Hz, 120Hz, 144Hz, etc.), and controls physical
 * display power state (e.g., turning OLED screen off while mirroring).
 */
public final class DisplayInfo {
    public final int width;
    public final int height;
    public final int rotation; // Surface.ROTATION_0..3
    public final int refreshRate;
    public final int layerStack;
    public final int dpi;

    private static Class<?> cachedDisplayControlClass;
    private static boolean displayControlChecked = false;

    public DisplayInfo(int width, int height, int rotation, int refreshRate, int layerStack, int dpi) {
        // Hardware video encoders require even dimensions
        this.width = width & ~1;
        this.height = height & ~1;
        this.rotation = rotation;
        this.refreshRate = refreshRate;
        this.layerStack = layerStack;
        this.dpi = dpi;
    }

    public boolean sameGeometryAs(DisplayInfo other) {
        if (other == null) return false;
        return this.width == other.width
                && this.height == other.height
                && this.rotation == other.rotation;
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
        int dpi = getOptionalIntField(infoClass, info, "logicalDensityDpi", 420);

        int fps = detectRefreshRate(infoClass, info);
        return new DisplayInfo(logicalWidth, logicalHeight, rotation, fps, layerStack, dpi);
    }

    private static int detectRefreshRate(Class<?> infoClass, Object info) {
        try {
            Method getRefreshRate = infoClass.getDeclaredMethod("getRefreshRate");
            float rate = (Float) getRefreshRate.invoke(info);
            if (rate > 10.0f) {
                return Math.round(rate);
            }
        } catch (Throwable ignored) {
        }

        try {
            Field renderRate = infoClass.getDeclaredField("renderFrameRate");
            renderRate.setAccessible(true);
            float rate = renderRate.getFloat(info);
            if (rate > 10.0f) {
                return Math.round(rate);
            }
        } catch (Throwable ignored) {
        }

        // Fallback: inspect active Display.Mode in supportedModes
        try {
            int modeId = getOptionalIntField(infoClass, info, "modeId", -1);
            Field modesField = infoClass.getDeclaredField("supportedModes");
            modesField.setAccessible(true);
            Object[] modes = (Object[]) modesField.get(info);
            if (modes != null) {
                float maxRate = 60.0f;
                for (Object m : modes) {
                    Method getModeId = m.getClass().getDeclaredMethod("getModeId");
                    Method getRate = m.getClass().getDeclaredMethod("getRefreshRate");
                    int id = (Integer) getModeId.invoke(m);
                    float r = (Float) getRate.invoke(m);
                    if (id == modeId && r > 10.0f) {
                        return Math.round(r);
                    }
                    if (r > maxRate) {
                        maxRate = r;
                    }
                }
                return Math.round(maxRate);
            }
        } catch (Throwable ignored) {
        }

        return 60;
    }

    /**
     * Loads Android 14+ com.android.server.display.DisplayControl from services.jar if present.
     */
    public static synchronized Class<?> getDisplayControlClass() {
        if (displayControlChecked) {
            return cachedDisplayControlClass;
        }
        displayControlChecked = true;
        try {
            File servicesJar = new File("/system/framework/services.jar");
            if (servicesJar.exists()) {
                ClassLoader loader = new PathClassLoader(
                        servicesJar.getAbsolutePath(),
                        ClassLoader.getSystemClassLoader()
                );
                cachedDisplayControlClass = loader.loadClass("com.android.server.display.DisplayControl");
            }
        } catch (Throwable ignored) {
        }
        return cachedDisplayControlClass;
    }

    /**
     * Sets physical display power mode (0 = POWER_MODE_OFF, 2 = POWER_MODE_NORMAL).
     */
    public static void setDisplayPowerMode(int mode) {
        try {
            IBinder token = getPhysicalDisplayToken();
            if (token == null) return;
            Class<?> scClass = Class.forName("android.view.SurfaceControl");
            Method setPower = scClass.getDeclaredMethod("setDisplayPowerMode", IBinder.class, int.class);
            setPower.invoke(null, token, mode);
        } catch (Throwable t) {
            System.err.println("setDisplayPowerMode failed: " + t.getMessage());
        }
    }

    private static IBinder getPhysicalDisplayToken() {
        // 1. Try Android 14+ DisplayControl
        Class<?> dc = getDisplayControlClass();
        if (dc != null) {
            try {
                Method getIds = dc.getDeclaredMethod("getPhysicalDisplayIds");
                long[] ids = (long[]) getIds.invoke(null);
                if (ids != null && ids.length > 0) {
                    Method getToken = dc.getDeclaredMethod("getPhysicalDisplayToken", long.class);
                    return (IBinder) getToken.invoke(null, ids[0]);
                }
            } catch (Throwable ignored) {
            }
        }

        // 2. Try SurfaceControl.getPhysicalDisplayIds / getInternalDisplayToken
        try {
            Class<?> sc = Class.forName("android.view.SurfaceControl");
            try {
                Method getInternal = sc.getDeclaredMethod("getInternalDisplayToken");
                return (IBinder) getInternal.invoke(null);
            } catch (NoSuchMethodException e) {
                Method getIds = sc.getDeclaredMethod("getPhysicalDisplayIds");
                long[] ids = (long[]) getIds.invoke(null);
                if (ids != null && ids.length > 0) {
                    Method getToken = sc.getDeclaredMethod("getPhysicalDisplayToken", long.class);
                    return (IBinder) getToken.invoke(null, ids[0]);
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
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
