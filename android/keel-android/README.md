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
