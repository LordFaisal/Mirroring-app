package com.mirroring.server;

import android.content.ClipData;
import android.os.Build;
import android.os.IBinder;

import java.lang.reflect.Method;

/**
 * Bidirectional Android clipboard access via IClipboard binder service,
 * compatible across Android 10 through Android 15 (shell UID 2000).
 */
public final class ClipboardBridge {
    private static final String SHELL_PACKAGE = "com.android.shell";
    private static final int USER_CURRENT = 0;

    private Object clipboardService;

    public ClipboardBridge() {
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            Method getService = smClass.getDeclaredMethod("getService", String.class);
            IBinder binder = (IBinder) getService.invoke(null, "clipboard");
            if (binder != null) {
                Class<?> stubClass = Class.forName("android.content.IClipboard$Stub");
                Method asInterface = stubClass.getDeclaredMethod("asInterface", IBinder.class);
                this.clipboardService = asInterface.invoke(null, binder);
            }
        } catch (Throwable t) {
            System.err.println("Clipboard service init warning: " + t.getMessage());
        }
    }

    public synchronized boolean setText(String text) {
        if (clipboardService == null || text == null) return false;
        ClipData clip = ClipData.newPlainText("mirroring", text);
        Class<?> cls = clipboardService.getClass();

        // Try Android 14-15 signature: (ClipData, String, String, int, int, boolean)
        for (Method m : cls.getMethods()) {
            if (!"setPrimaryClip".equals(m.getName())) continue;
            Class<?>[] params = m.getParameterTypes();
            try {
                if (params.length == 6) {
                    m.invoke(clipboardService, clip, SHELL_PACKAGE, null, USER_CURRENT, 0, true);
                    return true;
                } else if (params.length == 5) {
                    m.invoke(clipboardService, clip, SHELL_PACKAGE, null, USER_CURRENT, 0);
                    return true;
                } else if (params.length == 4) {
                    if (params[2] == String.class) {
                        m.invoke(clipboardService, clip, SHELL_PACKAGE, null, USER_CURRENT);
                    } else {
                        m.invoke(clipboardService, clip, SHELL_PACKAGE, USER_CURRENT, 0);
                    }
                    return true;
                } else if (params.length == 3) {
                    m.invoke(clipboardService, clip, SHELL_PACKAGE, USER_CURRENT);
                    return true;
                } else if (params.length == 2) {
                    m.invoke(clipboardService, clip, SHELL_PACKAGE);
                    return true;
                }
            } catch (Throwable ignored) {
            }
        }
        return false;
    }

    public synchronized String getText() {
        if (clipboardService == null) return null;
        Class<?> cls = clipboardService.getClass();
        for (Method m : cls.getMethods()) {
            if (!"getPrimaryClip".equals(m.getName())) continue;
            Class<?>[] params = m.getParameterTypes();
            try {
                Object result = null;
                if (params.length == 5) {
                    result = m.invoke(clipboardService, SHELL_PACKAGE, null, USER_CURRENT, 0, true);
                } else if (params.length == 4) {
                    if (params[1] == String.class) {
                        result = m.invoke(clipboardService, SHELL_PACKAGE, null, USER_CURRENT, 0);
                    }
                } else if (params.length == 3) {
                    if (params[1] == String.class) {
                        result = m.invoke(clipboardService, SHELL_PACKAGE, null, USER_CURRENT);
                    } else {
                        result = m.invoke(clipboardService, SHELL_PACKAGE, USER_CURRENT, Build.VERSION.SDK_INT);
                    }
                } else if (params.length == 2) {
                    result = m.invoke(clipboardService, SHELL_PACKAGE, USER_CURRENT);
                } else if (params.length == 1) {
                    result = m.invoke(clipboardService, SHELL_PACKAGE);
                }
                if (result instanceof ClipData) {
                    ClipData clip = (ClipData) result;
                    if (clip.getItemCount() > 0 && clip.getItemAt(0).getText() != null) {
                        return clip.getItemAt(0).getText().toString();
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        return null;
    }
}
