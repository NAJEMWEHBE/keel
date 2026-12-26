# Keel Android host

Use PowerShell with a JDK 11+ on PATH. Run `./build-apk.ps1 -TestOnly` for the
standalone JVM suite. For an APK, install Android platform 34 and Build Tools
35.0.0 or newer. D8 in 34.0.0 can crash on JDK 21 and 25. The script picks the
newest installed stable Build Tools version and warns if only older versions
are available. Pass `-BuildTools 35.0.0` to select a specific version.

Set ANDROID_HOME or pass -Sdk, and supply the matching Rust JNI library
at `jniLibs/arm64-v8a/libkeel_android.so`. Run `./build-apk.ps1` to build
`build/keel.apk`. Each invocation uses a fresh local test signing key. Uninstall
a previous test build before installing a differently signed APK.

Override branding with -AppId, -LabelEn and -LabelAr. The JNI class stays in
`dev.keel.android`. Pass -JniLibsDir for the parent of arm64-v8a, -AssetsDir
for a directory containing optional skin.json, and -OutApk for the output.

To enable oracle verification, include an arm64 libqemu_x86_64.so and the
static PIE guest librattle_oracle.so alongside the JNI library. Supply their
trusted SHA-256 hex digests in assets/qemu.sha256 and assets/oracle.sha256
respectively. Missing or mismatched files disable the oracle. The runner
accepts one script per process and returns null on failure.

Pair in isolation on first launch. The first cadence-capable sensor to complete
notification setup is remembered. Staff can call KeelActivity.forgetPairedSensor()
to clear that selection. Hold both direction keys for five seconds or tap the
upper-left 64 dp square five times in three seconds to send the staff menu action.

A `scene.json` and the models it names go in `assets/models/`, next to any
`.bin`, `.png`, `.jpg` or `.jpeg` file those models ask for. Without a scene
file, sculpted zone models go in `assets/models/*.glb` (for example `sub.glb`,
`rotors.glb` and the five zone files). On start-up KeelActivity copies them to
`<filesDir>/models` on a background thread (skipping files already copied by the
same APK) and then opens the kiosk with `nativeCreateWithStorage`, which keeps
rides, the leaderboard and the prize journal in `<filesDir>/keel.db`. In the
staff menu OK writes reports to `<filesDir>/reports`, LEFT restocks prizes and
RIGHT starts a new event. `nativeCreate` still works for an in-memory kiosk.

The JNI library links SQLite (`rusqlite` bundled), so cross-compiling
`keel-android` for `aarch64-linux-android` needs the Android NDK clang on
PATH (or `CC_aarch64_linux_android`), not only the Rust target.
