package dev.keel.android;

import android.Manifest;
import android.bluetooth.*;
import android.bluetooth.le.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.os.*;
import java.util.Collections;
import java.util.UUID;

// All state, including GATT callbacks, is serialized on the main looper.
public final class BleCadenceClient {
    public interface Listener {
        void state(int code, String name);
        void packet(CscPacketParser.Packet packet);
    }

    public static final int OFF = 0, SEARCHING = 1, CONNECTING = 2, CONNECTED = 3, SLEEPING = 4;
    private static UUID uuid(String id) {
        return UUID.fromString("0000" + id + "-0000-1000-8000-00805f9b34fb");
    }
    private static final UUID CSC = uuid("1816"), FEATURE = uuid("2a5c"),
            MEASUREMENT = uuid("2a5b"), CCCD = uuid("2902");
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Context context;
    private final SharedPreferences prefs;
    private final Listener listener;
    private BluetoothLeScanner scanner;
    private ScanCallback scan;
    private BluetoothGatt gatt;
    private boolean active, subscribed;
    private String address, name;
    private final Runnable retry = this::search;
    private final Runnable timeout = this::lost;
    private final Runnable monitor = new Runnable() {
        public void run() {
            if (!active) return;
            if (adapter() == null) reset(OFF);
            else main.postDelayed(this, 2000);
        }
    };

    public BleCadenceClient(Context context, Listener listener) {
        this.context = context.getApplicationContext();
        this.listener = listener;
        prefs = this.context.getSharedPreferences("cadence", Context.MODE_PRIVATE);
    }

    public static String[] permissions() {
        return Build.VERSION.SDK_INT >= 31
                ? new String[]{Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT}
                : new String[]{Manifest.permission.ACCESS_FINE_LOCATION};
    }

    private BluetoothAdapter adapter() {
        try {
            for (String p : permissions()) {
                if (context.checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) return null;
            }
            BluetoothManager manager = context.getSystemService(BluetoothManager.class);
            BluetoothAdapter a = manager == null ? null : manager.getAdapter();
            return a != null && a.isEnabled() ? a : null;
        } catch (RuntimeException unavailable) {
            return null;
        }
    }

    public void start() {
        if (!active) {
            active = true;
            search();
        }
    }

    public void stop() {
        active = false;
        close();
    }

    public void forgetPairedSensor() {
        close();
        prefs.edit().clear().apply();
        if (active) search();
    }

    private void stopScan() {
        ScanCallback old = scan;
        scan = null;
        try {
            if (old != null) scanner.stopScan(old);
        } catch (RuntimeException ignored) { /* Adapter may have turned off. */ }
    }

    private void close() {
        main.removeCallbacksAndMessages(null);
        stopScan();
        subscribed = false;
        BluetoothGatt old = gatt;
        gatt = null;
        try {
            if (old != null) old.close();
        } catch (RuntimeException ignored) { /* Permission may have been revoked. */ }
    }

    private void reset(int state) {
        close();
        if (!active) return;
        listener.state(state, prefs.getString("name", ""));
        main.postDelayed(retry, 5000);
    }

    private void lost() {
        reset(adapter() == null ? OFF : SLEEPING);
    }

    private void search() {
        if (!active) return;
        try {
            BluetoothAdapter a = adapter();
            scanner = a == null ? null : a.getBluetoothLeScanner();
            if (scanner == null) {
                reset(OFF);
                return;
            }
            String pinned = prefs.getString("mac", null);
            ScanFilter.Builder filter = new ScanFilter.Builder().setServiceUuid(new ParcelUuid(CSC));
            if (pinned != null) filter.setDeviceAddress(pinned);
            scan = new ScanCallback() {
                public void onScanFailed(int error) {
                    if (scan == this) lost();
                }

                public void onScanResult(int type, ScanResult result) {
                    if (scan != this) return;
                    try {
                        BluetoothDevice device = result.getDevice();
                        address = device.getAddress();
                        if (pinned != null && !pinned.equals(address)) return;
                        name = device.getName();
                        if (name == null) name = prefs.getString("name", "");
                        stopScan();
                        listener.state(CONNECTING, name);
                        gatt = device.connectGatt(context, false, callbacks, BluetoothDevice.TRANSPORT_LE,
                                BluetoothDevice.PHY_LE_1M_MASK, main);
                        if (gatt == null) lost();
                        else main.postDelayed(timeout, 15000);
                    } catch (RuntimeException failure) {
                        lost();
                    }
                }
            };
            listener.state(SEARCHING, prefs.getString("name", ""));
            scanner.startScan(Collections.singletonList(filter.build()),
                    new ScanSettings.Builder().build(), scan);
            main.postDelayed(monitor, 2000);
        } catch (RuntimeException failure) {
            reset(OFF);
        }
    }

    private final BluetoothGattCallback callbacks = new BluetoothGattCallback() {
        @Override public void onConnectionStateChange(BluetoothGatt g, int status, int state) {
            if (g != gatt) return;
            try {
                if (status != 0 || state != BluetoothProfile.STATE_CONNECTED || !g.discoverServices()) lost();
            } catch (RuntimeException failure) {
                lost();
            }
        }

        @Override public void onServicesDiscovered(BluetoothGatt g, int status) {
            if (g != gatt) return;
            try {
                BluetoothGattService service = g.getService(CSC);
                BluetoothGattCharacteristic feature = service == null ? null : service.getCharacteristic(FEATURE);
                if (status != 0 || feature == null || !g.readCharacteristic(feature)) lost();
            } catch (RuntimeException failure) {
                lost();
            }
        }

        // Android 13+ delegates to this overload by default, preserving API 26 support.
        @Override public void onCharacteristicRead(BluetoothGatt g, BluetoothGattCharacteristic c, int status) {
            if (g != gatt) return;
            try {
                if (status != 0 || !FEATURE.equals(c.getUuid()) || !CscPacketParser.hasCadence(c.getValue())) {
                    lost();
                    return;
                }
                BluetoothGattCharacteristic m = c.getService().getCharacteristic(MEASUREMENT);
                BluetoothGattDescriptor d = m == null ? null : m.getDescriptor(CCCD);
                if (d == null || !g.setCharacteristicNotification(m, true)
                        || !d.setValue(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
                        || !g.writeDescriptor(d)) lost();
            } catch (RuntimeException failure) {
                lost();
            }
        }

        @Override public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int status) {
            if (g != gatt) return;
            if (status != 0 || !CCCD.equals(d.getUuid())) {
                lost();
                return;
            }
            main.removeCallbacks(timeout);
            prefs.edit().putString("mac", address).putString("name", name).apply();
            subscribed = true;
            listener.state(CONNECTED, name);
        }

        @Override public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c) {
            onCharacteristicChanged(g, c, c.getValue());
        }

        @Override public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] value) {
            if (g != gatt || !subscribed || !MEASUREMENT.equals(c.getUuid())) return;
            CscPacketParser.Packet p = CscPacketParser.parse(value);
            if (p != null) listener.packet(p);
        }
    };
}
