package com.kingconfig.pusunweb;

import android.annotation.SuppressLint;
import android.app.AlertDialog;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanFilter;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import android.widget.ArrayAdapter;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

/**
 * Native Bluetooth for pusun-web, exposed to the page as {@code PusunNative}.
 *
 * It connects the way Pusun's own app (FastBle) does, which the machine's Bluetooth
 * module handles reliably: no MTU request (the machine asks for 247 itself), and a
 * 500 ms pause after the link comes up before service discovery. Chrome requests an
 * MTU of 517 and discovers at once, after which the module often ignores requests
 * (measured on a Pixel 8, 2026-12-01: about 1 in 10 Chrome links worked, 7 of 7 of
 * Pusun's). GATT operations run one at a time from a queue.
 *
 * All state lives on the main thread; JavaScript calls and Bluetooth callbacks post to it.
 * Results go back as {@code window.__pusunNativeEvent({...})}.
 */
@SuppressLint("MissingPermission") // every entry point checks the permissions first
public class BleBridge {
    private static final String TAG = "PusunBle";
    private static final UUID CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    private static final long DISCOVER_DELAY_MS = 500;
    private static final long OP_TIMEOUT_MS = 5_000;
    private static final long CHOOSER_SCAN_MS = 15_000;
    private static final String PREFS = "ble";

    private final MainActivity activity;
    private final WebView web;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final BluetoothAdapter adapter;
    private final SharedPreferences prefs;
    private volatile String pageUrl = "";

    // Connection state (main thread only).
    private BluetoothGatt gatt;
    private String gattId;
    private final ArrayDeque<Op> ops = new ArrayDeque<>();
    private Op current;

    // Scan state (main thread only).
    private ScanCallback scan;
    private Runnable scanStop;

    private final BroadcastReceiver stateReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            int s = i.getIntExtra(BluetoothAdapter.EXTRA_STATE, -1);
            if (s == BluetoothAdapter.STATE_TURNING_OFF || s == BluetoothAdapter.STATE_OFF) {
                // The link dies with Bluetooth, usually without a callback: tell the page now,
                // not when its next write fails.
                main.post(() -> {
                    stopScanNow();
                    if (gatt != null) {
                        Log.i(TAG, "Bluetooth turned off; dropping the link");
                        closeGatt(true);
                    }
                });
            }
            if (s == BluetoothAdapter.STATE_ON || s == BluetoothAdapter.STATE_OFF) {
                emit(obj("type", "availability", "value", s == BluetoothAdapter.STATE_ON));
            }
        }
    };

    BleBridge(MainActivity activity, WebView web) {
        this.activity = activity;
        this.web = web;
        BluetoothManager bm = activity.getSystemService(BluetoothManager.class);
        this.adapter = bm == null ? null : bm.getAdapter();
        this.prefs = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        activity.registerReceiver(stateReceiver, new IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED));
    }

    void setPageUrl(String url) {
        pageUrl = url == null ? "" : url;
    }

    /** Only pusun-web itself may use the bridge, not the login page or anything else. */
    private boolean allowed() {
        String u = pageUrl;
        boolean ok = u.equals(MainActivity.ORIGIN) || u.startsWith(MainActivity.ORIGIN + "/");
        if (!ok) Log.w(TAG, "bridge call refused for " + u);
        return ok;
    }

    private boolean bleReady() {
        return adapter != null && activity.hasBluetoothPermissions();
    }

    void onPermissionsChanged() {
        emit(obj("type", "availability", "value", bleReady() && adapter.isEnabled()));
    }

    void shutdown() {
        try { activity.unregisterReceiver(stateReceiver); } catch (Exception ignored) { }
        main.post(() -> {
            stopScanNow();
            closeGatt(false);
        });
    }

    // ---------------------------------------------------------------- JS API

    /** The page (re)loaded: a link or scan left from the previous page has no owner any more. */
    @JavascriptInterface
    public void ready() {
        if (!allowed()) return;
        Log.i(TAG, "page shim loaded");
        main.post(() -> {
            stopScanNow();
            if (gatt != null) {
                Log.i(TAG, "closing the link left by the previous page");
                closeGatt(false);
            }
        });
    }

    @JavascriptInterface
    public boolean available() {
        return allowed() && bleReady() && adapter.isEnabled();
    }

    /** Copies text to the phone's clipboard; the WebView's own clipboard API is unreliable. */
    @JavascriptInterface
    public boolean copyText(String text) {
        if (!allowed()) return false;
        main.post(() -> {
            ClipboardManager cm = activity.getSystemService(ClipboardManager.class);
            if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("pusun-web", text));
        });
        return true;
    }

    /** Machines picked before, newest first: [{id, name}]. */
    @JavascriptInterface
    public String remembered() {
        if (!allowed()) return "[]";
        String s = prefs.getString("devices", "[]");
        return s == null ? "[]" : s;
    }

    @JavascriptInterface
    public void forget(String id) {
        if (!allowed()) return;
        main.post(() -> {
            try {
                JSONArray old = new JSONArray(remembered()), out = new JSONArray();
                for (int i = 0; i < old.length(); i++) {
                    if (!id.equals(old.getJSONObject(i).optString("id"))) out.put(old.get(i));
                }
                prefs.edit().putString("devices", out.toString()).apply();
            } catch (Exception ignored) { }
        });
    }

    /** Scans and reports advertisements as {type: "adv", id, name, rssi}; `address` limits it to one machine. */
    @JavascriptInterface
    public void scan(String namePrefix, String address) {
        if (!allowed()) return;
        main.post(() -> startScan(namePrefix, address, 0, null));
    }

    @JavascriptInterface
    public void stopScan() {
        if (!allowed()) return;
        main.post(this::stopScanNow);
    }

    /** Opens a link; answers {type: "ready", id, services} or {type: "connectfailed", id, error}. */
    @JavascriptInterface
    public void connect(String id) {
        if (!allowed()) return;
        main.post(() -> doConnect(id));
    }

    @JavascriptInterface
    public void disconnect(String id) {
        if (!allowed()) return;
        main.post(() -> {
            if (gatt != null && id.equals(gattId)) closeGatt(true);
        });
    }

    @JavascriptInterface
    public void enableNotify(String id, String service, String chr, boolean enable, int req) {
        if (!allowed()) return;
        main.post(() -> enqueue(new Op(req, "notify") {
            @Override
            boolean start(BluetoothGatt g) {
                BluetoothGattCharacteristic c = find(g, service, chr);
                if (c == null) return fail("characteristic not found");
                if (!g.setCharacteristicNotification(c, enable)) return fail("setCharacteristicNotification failed");
                BluetoothGattDescriptor d = c.getDescriptor(CCCD);
                if (d == null) return fail("no notification descriptor");
                byte[] v = enable ? BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE : BluetoothGattDescriptor.DISABLE_NOTIFICATION_VALUE;
                int r = g.writeDescriptor(d, v);
                return r == BluetoothGatt.GATT_SUCCESS || fail("writeDescriptor returned " + r);
            }
        }, id));
    }

    @JavascriptInterface
    public void write(String id, String service, String chr, String hex, boolean withResponse, int req) {
        if (!allowed()) return;
        byte[] data = unhex(hex);
        main.post(() -> enqueue(new Op(req, "write") {
            @Override
            boolean start(BluetoothGatt g) {
                BluetoothGattCharacteristic c = find(g, service, chr);
                if (c == null) return fail("characteristic not found");
                int type = withResponse ? BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT : BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE;
                int r = g.writeCharacteristic(c, data, type);
                return r == BluetoothGatt.GATT_SUCCESS || fail("writeCharacteristic returned " + r);
            }
        }, id));
    }

    /** The device chooser: scans for `namePrefix` and lets the user pick; answers via `req`. */
    @JavascriptInterface
    public void choose(String namePrefix, int req) {
        if (!allowed()) return;
        main.post(() -> showChooser(namePrefix, req));
    }

    // ---------------------------------------------------------------- scanning

    private void startScan(String namePrefix, String address, long stopAfterMs, ScanCallback cb) {
        stopScanNow();
        if (!bleReady() || !adapter.isEnabled()) return;
        BluetoothLeScanner sc = adapter.getBluetoothLeScanner();
        if (sc == null) return;
        String prefix = namePrefix == null ? "" : namePrefix;
        scan = cb != null ? cb : new ScanCallback() {
            @Override
            public void onScanResult(int type, ScanResult r) {
                String name = r.getScanRecord() != null && r.getScanRecord().getDeviceName() != null
                    ? r.getScanRecord().getDeviceName() : r.getDevice().getName();
                if (name == null) name = "";
                if (!prefix.isEmpty() && !name.startsWith(prefix)) return;
                emit(obj("type", "adv", "id", r.getDevice().getAddress(), "name", name, "rssi", r.getRssi()));
            }
        };
        List<ScanFilter> filters = new ArrayList<>();
        if (address != null && !address.isEmpty()) {
            filters.add(new ScanFilter.Builder().setDeviceAddress(address).build());
        }
        ScanSettings settings = new ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build();
        try {
            sc.startScan(filters.isEmpty() ? null : filters, settings, scan);
        } catch (Exception e) {
            Log.w(TAG, "startScan", e);
            scan = null;
            return;
        }
        if (stopAfterMs > 0) {
            scanStop = this::stopScanNow;
            main.postDelayed(scanStop, stopAfterMs);
        }
    }

    private void stopScanNow() {
        if (scanStop != null) {
            main.removeCallbacks(scanStop);
            scanStop = null;
        }
        if (scan != null) {
            try {
                BluetoothLeScanner sc = adapter.getBluetoothLeScanner();
                if (sc != null) sc.stopScan(scan);
            } catch (Exception ignored) { }
            scan = null;
        }
    }

    private void showChooser(String namePrefix, int req) {
        if (!bleReady()) {
            activity.requestBluetoothPermissions();
            result(req, false, "Bluetooth permission not granted");
            return;
        }
        if (!adapter.isEnabled()) {
            result(req, false, "Bluetooth is off");
            return;
        }
        List<String> ids = new ArrayList<>();
        List<String> names = new ArrayList<>();
        ArrayAdapter<String> list = new ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, new ArrayList<>());
        boolean[] done = {false};
        AlertDialog dialog = new AlertDialog.Builder(activity)
            .setTitle("Searching for the machine…")
            .setAdapter(list, (d, which) -> {
                done[0] = true;
                stopScanNow();
                String id = ids.get(which), name = names.get(which);
                rememberDevice(id, name);
                emit(obj("type", "result", "req", req, "ok", true, "id", id, "name", name));
            })
            .setNegativeButton("Cancel", null)
            .create();
        dialog.setOnDismissListener(d -> {
            stopScanNow();
            if (!done[0]) {
                done[0] = true;
                result(req, false, "cancelled");
            }
        });
        String prefix = namePrefix == null ? "" : namePrefix;
        startScan(prefix, null, CHOOSER_SCAN_MS, new ScanCallback() {
            @Override
            public void onScanResult(int type, ScanResult r) {
                String name = r.getScanRecord() != null ? r.getScanRecord().getDeviceName() : null;
                if (name == null) name = r.getDevice().getName();
                if (name == null || !name.startsWith(prefix)) return;
                String id = r.getDevice().getAddress();
                String label = name + "   (" + r.getRssi() + " dBm)";
                String fname = name;
                main.post(() -> {
                    int i = ids.indexOf(id);
                    if (i < 0) {
                        ids.add(id);
                        names.add(fname);
                        list.add(label);
                    } else {
                        list.remove(list.getItem(i));
                        list.insert(label, i);
                    }
                    dialog.setTitle("Choose the machine");
                });
            }
        });
        dialog.show();
    }

    private void rememberDevice(String id, String name) {
        try {
            JSONArray old = new JSONArray(prefs.getString("devices", "[]")), out = new JSONArray();
            out.put(obj("id", id, "name", name));
            for (int i = 0; i < old.length() && out.length() < 5; i++) {
                if (!id.equals(old.getJSONObject(i).optString("id"))) out.put(old.get(i));
            }
            prefs.edit().putString("devices", out.toString()).apply();
        } catch (Exception ignored) { }
    }

    // ---------------------------------------------------------------- connection

    private void doConnect(String id) {
        if (!bleReady()) {
            emit(obj("type", "connectfailed", "id", id, "error", "Bluetooth permission not granted"));
            return;
        }
        if (!adapter.isEnabled()) {
            emit(obj("type", "connectfailed", "id", id, "error", "Bluetooth is off"));
            return;
        }
        stopScanNow(); // scanning while connecting slows the connection down
        if (gatt != null) closeGatt(false);
        BluetoothDevice dev;
        try {
            dev = adapter.getRemoteDevice(id);
        } catch (IllegalArgumentException e) {
            emit(obj("type", "connectfailed", "id", id, "error", "bad address"));
            return;
        }
        Log.i(TAG, "connect " + id);
        gattId = id;
        gatt = dev.connectGatt(activity, false, new Callback(id), BluetoothDevice.TRANSPORT_LE);
        if (gatt == null) {
            gattId = null;
            emit(obj("type", "connectfailed", "id", id, "error", "connectGatt failed"));
        }
    }

    /** Closes the link; `report` sends the "disconnected" event (a close on request). */
    private void closeGatt(boolean report) {
        BluetoothGatt g = gatt;
        String id = gattId;
        gatt = null;
        gattId = null;
        failAllOps("disconnected");
        if (g != null) {
            try { g.disconnect(); } catch (Exception ignored) { }
            try { g.close(); } catch (Exception ignored) { }
            if (report) emit(obj("type", "disconnected", "id", id, "status", 0));
        }
    }

    private class Callback extends BluetoothGattCallback {
        private final String id;
        private boolean discovered;

        Callback(String id) { this.id = id; }

        private boolean mine(BluetoothGatt g) { return g == gatt; }

        @Override
        public void onConnectionStateChange(BluetoothGatt g, int status, int state) {
            main.post(() -> {
                if (!mine(g)) {
                    g.close();
                    return;
                }
                Log.i(TAG, "state " + state + " status " + status);
                if (state == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                    // Like FastBle: let the machine finish its own MTU exchange first.
                    main.postDelayed(() -> {
                        if (mine(g) && !discovered && !g.discoverServices()) {
                            emit(obj("type", "connectfailed", "id", id, "error", "discoverServices failed"));
                            closeGatt(false);
                        }
                    }, DISCOVER_DELAY_MS);
                } else if (state == BluetoothProfile.STATE_DISCONNECTED) {
                    boolean wasUp = discovered;
                    gatt = null;
                    gattId = null;
                    failAllOps("disconnected");
                    g.close();
                    if (wasUp) {
                        emit(obj("type", "disconnected", "id", id, "status", status));
                    } else {
                        emit(obj("type", "connectfailed", "id", id, "error", "Connection Error: Connection attempt failed (status " + status + ")."));
                    }
                }
            });
        }

        @Override
        public void onServicesDiscovered(BluetoothGatt g, int status) {
            main.post(() -> {
                if (!mine(g) || discovered) return;
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    emit(obj("type", "connectfailed", "id", id, "error", "service discovery failed (" + status + ")"));
                    closeGatt(false);
                    return;
                }
                discovered = true;
                JSONArray services = new JSONArray();
                for (BluetoothGattService s : g.getServices()) {
                    JSONArray chars = new JSONArray();
                    for (BluetoothGattCharacteristic c : s.getCharacteristics()) {
                        chars.put(obj("uuid", c.getUuid().toString(), "props", c.getProperties()));
                    }
                    services.put(obj("uuid", s.getUuid().toString(), "chars", chars));
                }
                emit(obj("type", "ready", "id", id, "services", services));
            });
        }

        @Override
        public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int status) {
            main.post(() -> { if (mine(g)) finishOp("notify", status); });
        }

        @Override
        public void onCharacteristicWrite(BluetoothGatt g, BluetoothGattCharacteristic c, int status) {
            main.post(() -> { if (mine(g)) finishOp("write", status); });
        }

        @Override
        public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] value) {
            String svc = c.getService().getUuid().toString(), chr = c.getUuid().toString(), v = hex(value);
            main.post(() -> {
                if (mine(g)) emit(obj("type", "notify", "id", id, "service", svc, "char", chr, "value", v));
            });
        }
    }

    // ---------------------------------------------------------------- GATT operation queue

    private abstract class Op {
        final int req;
        final String kind;
        String error;
        Runnable timeout;

        Op(int req, String kind) {
            this.req = req;
            this.kind = kind;
        }

        /** Starts the operation; false (with `error` set) when it could not start. */
        abstract boolean start(BluetoothGatt g);

        boolean fail(String why) {
            error = why;
            return false;
        }
    }

    private void enqueue(Op op, String id) {
        if (gatt == null || !id.equals(gattId)) {
            result(op.req, false, "GATT Server is disconnected. Cannot perform GATT operations.");
            return;
        }
        ops.add(op);
        if (current == null) next();
    }

    private void next() {
        while (current == null && !ops.isEmpty()) {
            Op op = ops.poll();
            if (gatt == null) {
                result(op.req, false, "disconnected");
                continue;
            }
            boolean started;
            try {
                started = op.start(gatt);
            } catch (Exception e) {
                started = op.fail(e.toString());
            }
            if (!started) {
                result(op.req, false, op.error);
                continue;
            }
            current = op;
            op.timeout = () -> {
                if (current == op) {
                    current = null;
                    result(op.req, false, "no reply from the machine within " + (OP_TIMEOUT_MS / 1000) + " s");
                    next();
                }
            };
            main.postDelayed(op.timeout, OP_TIMEOUT_MS);
        }
    }

    private void finishOp(String kind, int status) {
        Op op = current;
        if (op == null || !op.kind.equals(kind)) return;
        main.removeCallbacks(op.timeout);
        current = null;
        result(op.req, status == BluetoothGatt.GATT_SUCCESS, "GATT error " + status);
        next();
    }

    private void failAllOps(String why) {
        if (current != null) {
            main.removeCallbacks(current.timeout);
            result(current.req, false, why);
            current = null;
        }
        while (!ops.isEmpty()) result(ops.poll().req, false, why);
    }

    // ---------------------------------------------------------------- helpers

    private static BluetoothGattCharacteristic find(BluetoothGatt g, String service, String chr) {
        BluetoothGattService s = g.getService(UUID.fromString(service));
        return s == null ? null : s.getCharacteristic(UUID.fromString(chr));
    }

    private void result(int req, boolean ok, String error) {
        emit(ok ? obj("type", "result", "req", req, "ok", true) : obj("type", "result", "req", req, "ok", false, "error", error));
    }

    private void emit(JSONObject e) {
        String js = "window.__pusunNativeEvent&&window.__pusunNativeEvent(" + e + ")";
        main.post(() -> web.evaluateJavascript(js, null));
    }

    private static JSONObject obj(Object... kv) {
        JSONObject o = new JSONObject();
        try {
            for (int i = 0; i + 1 < kv.length; i += 2) o.put((String) kv[i], kv[i + 1]);
        } catch (Exception ignored) { }
        return o;
    }

    private static String hex(byte[] b) {
        StringBuilder s = new StringBuilder(b.length * 2);
        for (byte x : b) s.append(String.format("%02x", x & 0xff));
        return s.toString();
    }

    private static byte[] unhex(String s) {
        int n = s.length() / 2;
        byte[] b = new byte[n];
        for (int i = 0; i < n; i++) b[i] = (byte) Integer.parseInt(s.substring(2 * i, 2 * i + 2), 16);
        return b;
    }
}
