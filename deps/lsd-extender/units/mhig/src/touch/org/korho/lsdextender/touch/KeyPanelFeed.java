package org.korho.lsdextender.touch;

import org.korho.lsdextender.Config;
import org.korho.lsdextender.EventClock;
import org.korho.lsdextender.LsdExtender;

/**
 * Observes existing MHIG key-panel notifications and publishes their values.
 * It never suppresses stock input or changes the delivered arguments.
 * Continuous gesture samples use the existing feed unless touch.slog is true.
 */
public final class KeyPanelFeed {
    private static final int GESTURE_DRAG = 5;
    private static final int GESTURE_ROTATE = 7;
    private static final int GESTURE_DRAG2 = 9;
    private static final int GESTURE_RIGHTCLICK = 12;
    private static final int GESTURE_MOUSE_POSITION = 99;

    static {
        try {
            LsdExtender.registerFeature("touch [" + Build.BANNER + "]");
        } catch (Throwable ignored) {
            // without the registration the samples are still published
        }
    }

    private KeyPanelFeed() {
    }

    /** From KeyPanelHook at core start: runs the static registration above. */
    static void init() {
        // the class initializer does the work
    }

    private static boolean enabled() {
        return Config.getBool("lsdextender.touch.enabled", true);
    }

    /** @return true when the stock handler is to process this gesture */
    public static boolean gesture(int keyboard, int gesture, int x, int y, int par1, int par2, int par3) {
        if (!enabled()) {
            return true;
        }
        try {
            publishGesture(keyboard, gesture, x, y, par1, par2, par3);
        } catch (Throwable ignored) {
            // observation must not affect stock delivery
        }
        return true;
    }

    private static void publishGesture(int keyboard, int gesture, int x, int y, int par1, int par2, int par3) {
        int twoFinger = gesture >= GESTURE_ROTATE && gesture <= GESTURE_RIGHTCLICK ? 1 : 0;
        String line = " touch: g=" + gesture + " f=" + twoFinger + " x=" + x + " y=" + y
            + " p1=" + par1 + " p2=" + par2 + " t=" + EventClock.millis() + " kbd=" + keyboard
            + " (" + gestureName(gesture) + ")" + (par3 != 0 ? " p3=" + par3 : "");
        boolean continuous = gesture == GESTURE_DRAG || gesture == GESTURE_DRAG2
            || gesture == GESTURE_MOUSE_POSITION;
        if (continuous && !Config.getBool("lsdextender.touch.slog", false)) {
            LsdExtender.feed(line);
        } else {
            LsdExtender.trace(line);
        }
    }

    /** The names the MIB2 feed uses for the same codes. */
    private static String gestureName(int gesture) {
        switch (gesture) {
            case 1: return "tap";
            case 2: return "doubletap";
            case 3: return "release";
            case 4: return "press";
            case 5: return "drag";
            case 6: return "flick";
            case 7: return "rotate";
            case 8: return "press2";
            case 9: return "drag2";
            case 10: return "flick2";
            case 11: return "zoom";
            case 12: return "rightclick";
            case 13: return "coordinates";
            case 14: return "raw2";
            case 15: return "raw2plus";
            default: return "gesture" + gesture;
        }
    }

    /** @return true when the stock handler is to process this key event */
    public static boolean key(int keyboard, int key, int state) {
        if (!enabled()) {
            return true;
        }
        try {
            LsdExtender.trace(" keys: kbd=" + keyboard + " key=" + key + " state=" + state
                + " (" + stateName(state) + ")");
        } catch (Throwable ignored) {
            // observation must not affect stock delivery
        }
        return true;
    }

    /** The names the MIB2 feed uses for the same states. */
    private static String stateName(int state) {
        switch (state) {
            case 0: return "release";
            case 1: return "press";
            case 2: return "double";
            case 3: return "long";
            case 4: return "longer";
            case 5: return "ultralong";
            default: return "state" + state;
        }
    }

    /** @return true when the stock handler is to process these encoder steps */
    public static boolean encoder(int keyboard, int key, int increment) {
        if (!enabled()) {
            return true;
        }
        try {
            LsdExtender.trace(" keys: encoder kbd=" + keyboard + " key=" + key + " inc=" + increment);
        } catch (Throwable ignored) {
            // observation must not affect stock delivery
        }
        return true;
    }
}
