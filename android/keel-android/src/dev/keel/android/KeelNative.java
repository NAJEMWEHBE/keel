package dev.keel.android;

import android.view.Surface;

public final class KeelNative {
    static { System.loadLibrary("keel_android"); }

    public static native long nativeCreate(int width, int height, String skinJson);
    public static native void nativeSetSurface(long handle, Surface surface, int width, int height);
    public static native void nativeClearSurface(long handle);
    public static native void nativeTickAndRender(long handle, long nowMs);
    public static native void nativeOnCscPacket(long handle, int flags, int cumulativeCrankRevs,
                                                int lastCrankEventTime1024, long nowMs);
    public static native void nativeOnButton(long handle, int buttonCode, boolean pressed, long nowMs);
    public static native void nativeOnSensorState(long handle, int stateCode, String sensorName);
    public static native void nativeDestroy(long handle);
}
