package com.mirroring.server;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.lang.reflect.Method;

/**
 * Injects single/multi-touch, smooth scroll, keyboard events, Unicode text,
 * clipboard paste, and screen power toggles into Android via InputManager.
 */
public final class InputInjector {
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;
    private static final int KEYCODE_PASTE = 279;
    private static final int MAX_POINTERS = 2;

    private final Object inputManager;
    private final Method injectMethod;
    private final ClipboardBridge clipboard;
    private volatile DisplayInfo display;

    private long downTimeMs = 0;
    private final boolean[] activePointers = new boolean[MAX_POINTERS];
    private final float[] pointerX = new float[MAX_POINTERS];
    private final float[] pointerY = new float[MAX_POINTERS];
    private final float[] pointerPressure = new float[MAX_POINTERS];

    public InputInjector(DisplayInfo initialDisplay, ClipboardBridge clipboard) throws Exception {
        this.display = initialDisplay;
        this.clipboard = clipboard;

        Object im;
        Class<?> imClass;
        try {
            imClass = Class.forName("android.hardware.input.InputManagerGlobal");
            Method getInstance = imClass.getDeclaredMethod("getInstance");
            im = getInstance.invoke(null);
        } catch (ClassNotFoundException e) {
            imClass = Class.forName("android.hardware.input.InputManager");
            Method getInstance = imClass.getDeclaredMethod("getInstance");
            im = getInstance.invoke(null);
        }

        this.inputManager = im;
        this.injectMethod = imClass.getDeclaredMethod(
                "injectInputEvent", InputEvent.class, int.class);
    }

    public void updateDisplay(DisplayInfo newDisplay) {
        if (newDisplay != null) {
            this.display = newDisplay;
        }
    }

    public synchronized void handleControl(Protocol.ControlMessage msg) {
        switch (msg.type) {
            case Protocol.CTRL_TOUCH_DOWN:
                injectTouch(MotionEvent.ACTION_DOWN, msg.pointerId, msg.normX, msg.normY, msg.pressure);
                break;
            case Protocol.CTRL_TOUCH_MOVE:
                injectTouch(MotionEvent.ACTION_MOVE, msg.pointerId, msg.normX, msg.normY, msg.pressure);
                break;
            case Protocol.CTRL_TOUCH_UP:
                injectTouch(MotionEvent.ACTION_UP, msg.pointerId, msg.normX, msg.normY, msg.pressure);
                break;
            case Protocol.CTRL_SCROLL:
                injectScroll(msg.normX, msg.normY, msg.scrollX, msg.scrollY);
                break;
            case Protocol.CTRL_KEY_EVENT:
                injectKey(
                        msg.keyAction == 0 ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP,
                        msg.keyCode,
                        msg.metaState
                );
                break;
            case Protocol.CTRL_INJECT_TEXT:
                injectText(msg.text);
                break;
            case Protocol.CTRL_SET_CLIPBOARD:
                if (clipboard != null && msg.text != null) {
                    clipboard.setText(msg.text);
                    if (msg.pasteAfterSet) {
                        tapKey(KEYCODE_PASTE, 0);
                    }
                }
                break;
            case Protocol.CTRL_SET_SCREEN_POWER:
                DisplayInfo.setDisplayPowerMode(msg.powerMode);
                break;
            default:
                break;
        }
    }

    private void injectTouch(int baseAction, int rawPointerId, float normX, float normY, float pressure) {
        DisplayInfo disp = this.display;
        int slot = Math.max(0, Math.min(MAX_POINTERS - 1, rawPointerId));
        long now = SystemClock.uptimeMillis();

        pointerX[slot] = clamp(normX, 0f, 1f) * disp.width;
        pointerY[slot] = clamp(normY, 0f, 1f) * disp.height;
        pointerPressure[slot] = baseAction == MotionEvent.ACTION_UP ? 0f : clamp(pressure, 0.1f, 1f);

        if (baseAction == MotionEvent.ACTION_DOWN) {
            boolean anyActive = false;
            for (boolean b : activePointers) {
                if (b) {
                    anyActive = true;
                    break;
                }
            }
            activePointers[slot] = true;
            if (!anyActive) {
                downTimeMs = now;
            }
        } else if (baseAction == MotionEvent.ACTION_MOVE) {
            activePointers[slot] = true;
        }

        int count = 0;
        int actionIndex = 0;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (activePointers[i]) {
                if (i == slot) {
                    actionIndex = count;
                }
                count++;
            }
        }
        if (count == 0) {
            return;
        }

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
        int idx = 0;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (!activePointers[i]) continue;
            props[idx] = new MotionEvent.PointerProperties();
            props[idx].id = i;
            props[idx].toolType = MotionEvent.TOOL_TYPE_FINGER;

            coords[idx] = new MotionEvent.PointerCoords();
            coords[idx].x = pointerX[i];
            coords[idx].y = pointerY[i];
            coords[idx].pressure = pointerPressure[i];
            coords[idx].size = 1.0f;
            idx++;
        }

        int fullAction = baseAction;
        if (baseAction == MotionEvent.ACTION_DOWN && count > 1) {
            fullAction = MotionEvent.ACTION_POINTER_DOWN
                    | (actionIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
        } else if (baseAction == MotionEvent.ACTION_UP && count > 1) {
            fullAction = MotionEvent.ACTION_POINTER_UP
                    | (actionIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
        }

        MotionEvent event = MotionEvent.obtain(
                downTimeMs,
                now,
                fullAction,
                count,
                props,
                coords,
                0,
                0,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_TOUCHSCREEN,
                0
        );
        inject(event);
        event.recycle();

        if (baseAction == MotionEvent.ACTION_UP) {
            activePointers[slot] = false;
        }
    }

    private void injectScroll(float normX, float normY, float hScroll, float vScroll) {
        DisplayInfo disp = this.display;
        long now = SystemClock.uptimeMillis();
        float x = clamp(normX, 0f, 1f) * disp.width;
        float y = clamp(normY, 0f, 1f) * disp.height;

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, hScroll);
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vScroll);

        MotionEvent event = MotionEvent.obtain(
                now,
                now,
                MotionEvent.ACTION_SCROLL,
                1,
                props,
                coords,
                0,
                0,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_MOUSE,
                0
        );
        inject(event);
        event.recycle();
    }

    private void injectText(String text) {
        if (text == null || text.isEmpty()) return;
        KeyCharacterMap kcm = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);
        KeyEvent[] events = kcm.getEvents(text.toCharArray());
        if (events != null) {
            for (KeyEvent ev : events) {
                inject(ev);
            }
        } else if (clipboard != null && clipboard.setText(text)) {
            tapKey(KEYCODE_PASTE, 0);
        }
    }

    private void tapKey(int keyCode, int metaState) {
        injectKey(KeyEvent.ACTION_DOWN, keyCode, metaState);
        injectKey(KeyEvent.ACTION_UP, keyCode, metaState);
    }

    private void injectKey(int action, int keyCode, int metaState) {
        long now = SystemClock.uptimeMillis();
        KeyEvent event = new KeyEvent(
                now,
                now,
                action,
                keyCode,
                0,
                metaState,
                KeyCharacterMap.VIRTUAL_KEYBOARD,
                0,
                0,
                InputDevice.SOURCE_KEYBOARD
        );
        inject(event);
    }

    private void inject(InputEvent event) {
        try {
            injectMethod.invoke(inputManager, event, INJECT_INPUT_EVENT_MODE_ASYNC);
        } catch (Throwable t) {
            System.err.println("injectInputEvent failed: " + t.getMessage());
        }
    }

    private static float clamp(float v, float min, float max) {
        return Math.max(min, Math.min(max, v));
    }
}
