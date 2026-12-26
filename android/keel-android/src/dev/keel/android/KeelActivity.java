package dev.keel.android;

import android.app.Activity;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.os.*;
import android.view.*;
import java.io.*;
import java.util.HashSet;
import java.util.Set;

public final class KeelActivity extends Activity implements SurfaceHolder.Callback,
        Choreographer.FrameCallback, BleCadenceClient.Listener {
    /** Set on the UI thread once the background init hands it over; read by BLE callbacks. */
    private volatile long handle;
    private boolean resumed, attached, modelsReady;
    /** Written on the UI thread; the init thread reads it to skip work after onDestroy. */
    private volatile boolean destroyed;
    private File modelsDir;
    private SurfaceHolder pendingHolder;
    private int pendingWidth, pendingHeight;
    private String skin;
    private KeelOverlay overlay;
    private BleCadenceClient ble;
    private volatile RattleOracle oracle;
    private ButtonMapper buttons = new ButtonMapper();
    private final Set<Integer> pressed = new HashSet<>();

    private String asset(String path, String fallback) {
        try (InputStream in = getAssets().open(path)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] block = new byte[4096];
            int n;
            while ((n = in.read(block)) != -1) out.write(block, 0, n);
            return out.toString("UTF-8").trim();
        } catch (IOException missing) {
            return fallback;
        }
    }

    @Override protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        skin = asset("skin.json", null);
        modelsDir = new File(getFilesDir(), "models");
        startModelExtraction();
        ble = new BleCadenceClient(this, this);
        SurfaceView view = new SurfaceView(this);
        // Size the scene buffer only. Touch coordinates and the overlay
        // remain in the native window's coordinate space.
        android.util.DisplayMetrics screen = getResources().getDisplayMetrics();
        sizeScene(view, screen.widthPixels, screen.heightPixels);
        view.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            int w = r - l, h = b - t;
            if (w > 0 && h > 0 && (w != or - ol || h != ob - ot)) {
                sizeScene(view, w, h);
            }
        });
        view.getHolder().addCallback(this);
        view.setOnClickListener(v -> pulse(ButtonMapper.OK_BOOST));
        view.setOnTouchListener((v, event) -> {
            if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                float edge = 64 * getResources().getDisplayMetrics().density;
                if (event.getX() >= 0 && event.getY() >= 0 && event.getX() < edge && event.getY() < edge) {
                    if (buttons.cornerTap(now())) pulse(ButtonMapper.STAFF_MENU);
                } else v.performClick();
            }
            return true;
        });
        android.widget.FrameLayout root = new android.widget.FrameLayout(this);
        root.addView(view);
        overlay = new KeelOverlay(this);
        root.addView(overlay);
        setContentView(root);
        new Thread(() -> {
            RattleOracle candidate = new RattleOracle(new File(getApplicationInfo().nativeLibraryDir),
                    asset("qemu.sha256", ""), asset("oracle.sha256", ""));
            if (candidate.verify()) oracle = candidate;
        }, "oracle-init").start();
        for (String permission : BleCadenceClient.permissions()) {
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(BleCadenceClient.permissions(), 1);
                break;
            }
        }
    }

    private void sizeScene(SurfaceView view, int w, int h) {
        if (w < 1 || h < 1) return;
        // 972 x 1728 at 9:16 leaves room for four coverage samples per pixel.
        // "--ei scene_size 1920" tries another long side on a real panel.
        int longSide = Math.max(640, Math.min(3840, getIntent().getIntExtra("scene_size", 1728)));
        float scale = Math.min(1f, (float) longSide / Math.max(w, h));
        view.getHolder().setFixedSize(Math.max(1, Math.round(w * scale)),
                Math.max(1, Math.round(h * scale)));
    }

    @Override public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (!focus) {
            releaseKeys();
            return;
        }
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = getWindow().getInsetsController();
            if (bars != null) {
                bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                bars.hide(WindowInsets.Type.systemBars());
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
    }

    private static long now() { return SystemClock.elapsedRealtime(); }

    /** Stamp that changes with every APK install or update. */
    private String apkStamp() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            return "apk-" + info.lastUpdateTime;
        } catch (PackageManager.NameNotFoundException e) {
            return "apk-unknown";
        }
    }

    /**
     * Off the UI thread: copies the files of assets/models/ into filesDir/models, then
     * creates the native app (SQLite + zone GLB loading). The handle is handed
     * to the UI thread, which only attaches the surface. The size is a first
     * guess; nativeSetSurface sets the real one on attach.
     */
    private void startModelExtraction() {
        final String stamp = apkStamp();
        final ModelAssetExtractor.AssetSource source = new ModelAssetExtractor.AssetSource() {
            @Override public String[] list(String dir) throws IOException { return getAssets().list(dir); }
            @Override public InputStream open(String path) throws IOException { return getAssets().open(path); }
        };
        android.util.DisplayMetrics metrics = getResources().getDisplayMetrics();
        final int initW = metrics.widthPixels > 0 ? metrics.widthPixels : 2160;
        final int initH = metrics.heightPixels > 0 ? metrics.heightPixels : 3840;
        final String skinJson = skin;
        final String filesPath = getFilesDir().getAbsolutePath();
        final String modelsPath = modelsDir.getAbsolutePath();
        new Thread(() -> {
            try {
                ModelAssetExtractor.Result r = ModelAssetExtractor.extract(source, "models", modelsDir, stamp);
                if (r.listFailed || !r.failed.isEmpty()) {
                    android.util.Log.w("keel", "model extraction incomplete (list failed: " + r.listFailed
                            + ", failed: " + r.failed + "); using what is on disk");
                }
            } catch (IOException e) {
                android.util.Log.w("keel", "model extraction failed; using what is on disk", e);
            }
            if (destroyed) return;
            final long createdHandle = KeelNative.nativeCreateWithStorage(initW, initH, skinJson,
                    filesPath, modelsPath);
            runOnUiThread(() -> {
                if (destroyed) {
                    if (createdHandle != 0) KeelNative.nativeDestroy(createdHandle);
                    return;
                }
                handle = createdHandle;
                modelsReady = true;
                attachSurface();
            });
        }, "model-extract").start();
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {}

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (width <= 0 || height <= 0) return;
        pendingHolder = holder;
        pendingWidth = width;
        pendingHeight = height;
        attachSurface();
    }

    /** UI thread only. Binds the waiting surface; no disk, GLB or SQLite work here. */
    private void attachSurface() {
        if (pendingHolder == null || !modelsReady || handle == 0) return;
        if (attached) KeelNative.nativeClearSurface(handle);
        KeelNative.nativeSetSurface(handle, pendingHolder.getSurface(), pendingWidth, pendingHeight);
        attached = true;
        if (resumed) ble.start();
    }

    /** Staff export; returns the summary JSON path or null. */
    public String exportReports() {
        return handle == 0 ? null : KeelNative.nativeExportReports(handle);
    }

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        pendingHolder = null;
        if (attached) KeelNative.nativeClearSurface(handle);
        attached = false;
    }

    @Override protected void onResume() {
        super.onResume();
        resumed = true;
        if (attached) ble.start();
        Choreographer.getInstance().postFrameCallback(this);
    }

    @Override protected void onPause() {
        resumed = false;
        Choreographer.getInstance().removeFrameCallback(this);
        releaseKeys();
        ble.stop();
        super.onPause();
    }

    @Override protected void onDestroy() {
        destroyed = true;
        pendingHolder = null;
        ble.stop();
        if (attached) KeelNative.nativeClearSurface(handle);
        attached = false;
        if (handle != 0) KeelNative.nativeDestroy(handle);
        handle = 0;
        super.onDestroy();
    }

    @Override public void doFrame(long frameTimeNanos) {
        if (!resumed) return;
        if (attached) {
            if (buttons.poll(now())) pulse(ButtonMapper.STAFF_MENU);
            KeelNative.nativeTickAndRender(handle, now());
            overlay.refresh(handle, frameTimeNanos);
        }
        Choreographer.getInstance().postFrameCallback(this);
    }

    @Override public void packet(CscPacketParser.Packet p) {
        if (handle != 0) KeelNative.nativeOnCscPacket(handle, p.flags, p.revs, p.time, now());
    }

    @Override public void state(int code, String name) {
        if (handle != 0) KeelNative.nativeOnSensorState(handle, code, name);
    }

    public void forgetPairedSensor() { runOnUiThread(ble::forgetPairedSensor); }

    private void pulse(int code) {
        if (handle == 0 || pressed.contains(code)) return;
        KeelNative.nativeOnButton(handle, code, true, now());
        KeelNative.nativeOnButton(handle, code, false, now());
    }

    private void releaseKeys() {
        if (handle != 0) {
            for (int code : pressed) KeelNative.nativeOnButton(handle, code, false, now());
        }
        pressed.clear();
        buttons = new ButtonMapper();
    }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        int code = ButtonMapper.map(event.getKeyCode());
        if (code == 0 || handle == 0) return super.dispatchKeyEvent(event);
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        if (!down && event.getAction() != KeyEvent.ACTION_UP) return false;
        if (down ? pressed.add(code) : pressed.remove(code)) {
            long time = now();
            buttons.key(code, down, time);
            KeelNative.nativeOnButton(handle, code, down, time);
        }
        return true;
    }
}
