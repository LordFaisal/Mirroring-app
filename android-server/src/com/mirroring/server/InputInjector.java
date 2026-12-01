package com.mirroring.server;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.lang.reflect.Method;

/**
 * Injects touch, scroll, and key events into the Android system via InputManager.
 */
public final class InputInjector {
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;

    private final Object inputManager;
    private final Method injectMethod;
    private final DisplayInfo display;
    private long downTimeMs = 0;

    public InputInjector(DisplayInfo display) throws Exception {
        this.display = display;

        Object im;
        Class<?> imClass;
        try {
            // Android 14+ moved getInstance()/injectInputEvent() to InputManagerGlobal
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

    public void handleControl(Protocol.ControlMessage msg) {
        switch (msg.type) {
            case Protocol.CTRL_TOUCH_DOWN:
                injectTouch(MotionEvent.ACTION_DOWN, msg.normX, msg.normY);
                break;
            case Protocol.CTRL_TOUCH_MOVE:
                injectTouch(MotionEvent.ACTION_MOVE, msg.normX, msg.normY);
                break;
            case Protocol.CTRL_TOUCH_UP:
                injectTouch(MotionEvent.ACTION_UP, msg.normX, msg.normY);
                break;
            case Protocol.CTRL_SCROLL:
                injectScroll(msg.normX, msg.normY, msg.scrollX, msg.scrollY);
                break;
            case Protocol.CTRL_KEY_EVENT:
                injectKey(msg.keyAction == 0 ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, msg.keyCode);
                break;
            default:
                break;
        }
    }

    private void injectTouch(int action, float normX, float normY) {
        long now = SystemClock.uptimeMillis();
        if (action == MotionEvent.ACTION_DOWN) {
            downTimeMs = now;
        }

        float x = clamp(normX, 0f, 1f) * display.width;
        float y = clamp(normY, 0f, 1f) * display.height;

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = (action == MotionEvent.ACTION_UP) ? 0.0f : 1.0f;
        coords[0].size = 1.0f;

        MotionEvent event = MotionEvent.obtain(
                downTimeMs,
                now,
                action,
                1,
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
    }

    private void injectScroll(float normX, float normY, float hScroll, float vScroll) {
        long now = SystemClock.uptimeMillis();
        float x = clamp(normX, 0f, 1f) * display.width;
        float y = clamp(normY, 0f, 1f) * display.height;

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

    private void injectKey(int action, int keyCode) {
        long now = SystemClock.uptimeMillis();
        KeyEvent event = new KeyEvent(
                now,
                now,
                action,
                keyCode,
                0,
                0,
                -1,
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
