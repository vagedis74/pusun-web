// Web Bluetooth on top of the pusun-web Android app's native bridge.
//
// In a normal browser this file does nothing. Inside the Android app (android/), the
// page runs in a WebView, which has no Web Bluetooth; the app exposes `PusunNative`
// instead. This shim provides the part of `navigator.bluetooth` that src/ble.rs uses,
// so the Rust code runs unchanged.
//
// Why the app exists: Chrome on Android opens a link to the machine in a way that the
// machine's Bluetooth module often does not survive (it ignores the first request, and
// the link is useless). The app connects the way Pusun's own app does: no MTU request
// and a pause before service discovery. See README "Android app".
(() => {
  "use strict";
  const N = window.PusunNative;
  if (!N || navigator.bluetooth) return;

  // ---- events from the app: window.__pusunNativeEvent({type, ...}) ----
  const listeners = new Set();
  window.__pusunNativeEvent = (e) => {
    for (const f of [...listeners]) {
      try { f(e); } catch (err) { console.error("native-ble listener", err); }
    }
  };
  const on = (f) => { listeners.add(f); return () => listeners.delete(f); };

  // One request id per bridge call that finishes later with {type: "result", req, ok, error}.
  let seq = 0;
  const pending = new Map();
  on((e) => {
    if (e.type !== "result" || !pending.has(e.req)) return;
    const p = pending.get(e.req);
    pending.delete(e.req);
    e.ok ? p.resolve(e) : p.reject(new DOMException(e.error || "GATT operation failed.", "NetworkError"));
  });
  const call = (fn) => new Promise((resolve, reject) => {
    const req = ++seq;
    pending.set(req, { resolve, reject });
    fn(req);
  });

  const hex = (v) => {
    const u8 = v instanceof Uint8Array ? v : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : new Uint8Array(v);
    return Array.from(u8, (b) => b.toString(16).padStart(2, "0")).join("");
  };
  const unhex = (s) => new Uint8Array((s.match(/../g) || []).map((h) => parseInt(h, 16)));
  const uuid = (u) => typeof u === "number"
    ? `0000${u.toString(16).padStart(4, "0")}-0000-1000-8000-00805f9b34fb`
    : String(u).toLowerCase();
  const notFound = (what) => Promise.reject(new DOMException(`No ${what} matching UUID found on the device.`, "NotFoundError"));
  const disconnectedError = () => new DOMException("GATT Server is disconnected. Cannot perform GATT operations. (Re)connect first with `device.gatt.connect`.", "NetworkError");

  // `oncharacteristicvaluechanged`-style handler properties on top of EventTarget.
  const fire = (target, ev) => {
    target.dispatchEvent(ev);
    const h = target["on" + ev.type];
    if (typeof h === "function") h.call(target, ev);
  };

  class BluetoothRemoteGATTCharacteristic extends EventTarget {
    constructor(service, id, props) {
      super();
      this.service = service;
      this.uuid = id;
      this.value = null;
      this.oncharacteristicvaluechanged = null;
      this.properties = {
        broadcast: !!(props & 0x01), read: !!(props & 0x02), writeWithoutResponse: !!(props & 0x04),
        write: !!(props & 0x08), notify: !!(props & 0x10), indicate: !!(props & 0x20),
        authenticatedSignedWrites: !!(props & 0x40), reliableWrite: false, writableAuxiliaries: false,
      };
    }
    get _dev() { return this.service.device; }
    _check() { if (!this._dev.gatt.connected) throw disconnectedError(); }
    startNotifications() {
      try { this._check(); } catch (e) { return Promise.reject(e); }
      return call((req) => N.enableNotify(this._dev.id, this.service.uuid, this.uuid, true, req)).then(() => this);
    }
    stopNotifications() {
      if (!this._dev.gatt.connected) return Promise.resolve(this);
      return call((req) => N.enableNotify(this._dev.id, this.service.uuid, this.uuid, false, req)).then(() => this);
    }
    _write(v, withResponse) {
      try { this._check(); } catch (e) { return Promise.reject(e); }
      return call((req) => N.write(this._dev.id, this.service.uuid, this.uuid, hex(v), withResponse, req)).then(() => undefined);
    }
    writeValueWithoutResponse(v) { return this._write(v, false); }
    writeValueWithResponse(v) { return this._write(v, true); }
    writeValue(v) { return this._write(v, true); }
    readValue() { return Promise.reject(new DOMException("readValue is not supported by the app.", "NotSupportedError")); }
  }

  class BluetoothRemoteGATTService {
    constructor(device, id, chars) {
      this.device = device;
      this.uuid = id;
      this.isPrimary = true;
      this._chars = new Map(chars.map((c) => [c.uuid, new BluetoothRemoteGATTCharacteristic(this, c.uuid, c.props)]));
    }
    getCharacteristic(u) {
      const c = this._chars.get(uuid(u));
      return c ? Promise.resolve(c) : notFound("Characteristic");
    }
    getCharacteristics() { return Promise.resolve([...this._chars.values()]); }
  }

  class BluetoothRemoteGATTServer {
    constructor(device) {
      this.device = device;
      this.connected = false;
      this._services = new Map();
      this._connecting = null;
    }
    connect() {
      if (this.connected) return Promise.resolve(this);
      if (this._connecting) return this._connecting;
      const id = this.device.id;
      this._connecting = new Promise((resolve, reject) => {
        const off = on((e) => {
          if (e.id !== id) return;
          if (e.type === "ready") {
            off();
            this._services = new Map(e.services.map((s) => [s.uuid, new BluetoothRemoteGATTService(this.device, s.uuid, s.chars)]));
            this.connected = true;
            this._connecting = null;
            resolve(this);
          } else if (e.type === "disconnected" || e.type === "connectfailed") {
            off();
            this._connecting = null;
            reject(new DOMException(e.error || "Connection Error: Connection attempt failed.", "NetworkError"));
          }
        });
        N.connect(id);
      });
      return this._connecting;
    }
    disconnect() {
      N.disconnect(this.device.id);
    }
    getPrimaryService(u) {
      if (!this.connected) return Promise.reject(disconnectedError());
      const s = this._services.get(uuid(u));
      return s ? Promise.resolve(s) : notFound("Service");
    }
    getPrimaryServices() { return Promise.resolve([...this._services.values()]); }
  }

  // Scans are shared: one scan for the chooser or one device's advertisement watch.
  let scanOwner = null;

  class BluetoothDevice extends EventTarget {
    constructor(id, name) {
      super();
      this.id = id;
      this.name = name;
      this.gatt = new BluetoothRemoteGATTServer(this);
      this.ongattserverdisconnected = null;
      this.onadvertisementreceived = null;
      this.watchingAdvertisements = false;
    }
    watchAdvertisements(options = {}) {
      const signal = options.signal;
      if (signal && signal.aborted) return Promise.reject(new DOMException("aborted", "AbortError"));
      const owner = {};
      scanOwner = owner;
      this.watchingAdvertisements = true;
      const off = on((e) => {
        if (e.type !== "adv" || e.id !== this.id || scanOwner !== owner) return;
        const ev = new Event("advertisementreceived");
        ev.device = this;
        ev.rssi = e.rssi;
        ev.name = e.name;
        fire(this, ev);
      });
      const stop = () => {
        off();
        this.watchingAdvertisements = false;
        if (scanOwner === owner) {
          scanOwner = null;
          N.stopScan();
        }
      };
      if (signal) signal.addEventListener("abort", stop, { once: true });
      N.scan("", this.id);
      return Promise.resolve();
    }
    forget() { N.forget(this.id); return Promise.resolve(); }
  }

  const devices = new Map();
  const device = (id, name) => {
    let d = devices.get(id);
    if (!d) { d = new BluetoothDevice(id, name); devices.set(id, d); }
    if (name) d.name = name;
    return d;
  };

  // The link to a machine dropped (or was closed on purpose).
  on((e) => {
    if (e.type !== "disconnected") return;
    const d = devices.get(e.id);
    if (!d || !d.gatt.connected) return;
    d.gatt.connected = false;
    fire(d, new Event("gattserverdisconnected"));
  });
  // Notifications from the machine.
  on((e) => {
    if (e.type !== "notify") return;
    const d = devices.get(e.id);
    const s = d && d.gatt._services.get(e.service);
    const c = s && s._chars.get(e.char);
    if (!c) return;
    const bytes = unhex(e.value);
    c.value = new DataView(bytes.buffer);
    fire(c, new Event("characteristicvaluechanged"));
  });

  class Bluetooth extends EventTarget {
    constructor() { super(); this.onavailabilitychanged = null; }
    getAvailability() { return Promise.resolve(N.available()); }
    getDevices() {
      return Promise.resolve(JSON.parse(N.remembered()).map((r) => device(r.id, r.name)));
    }
    requestDevice(options = {}) {
      const f = (options.filters || []).find((x) => x && x.namePrefix);
      const prefix = f ? f.namePrefix : "";
      scanOwner = null; // the chooser takes over any scan
      return call((req) => N.choose(prefix, req)).then((e) => device(e.id, e.name),
        () => { throw new DOMException("User cancelled the requestDevice() chooser.", "NotFoundError"); });
    }
  }
  const bluetooth = new Bluetooth();
  on((e) => {
    if (e.type !== "availability") return;
    const ev = new Event("availabilitychanged");
    ev.value = e.value;
    fire(bluetooth, ev);
  });

  Object.defineProperty(Navigator.prototype, "bluetooth", { configurable: true, get: () => bluetooth });
  // The WebView's clipboard API is unreliable (Copy log in the BLE log); copy natively.
  if (typeof N.copyText === "function") {
    const clipboard = {
      writeText: (t) => (N.copyText(String(t)) ? Promise.resolve() : Promise.reject(new DOMException("Copy refused", "NotAllowedError"))),
    };
    Object.defineProperty(Navigator.prototype, "clipboard", { configurable: true, get: () => clipboard });
  }
  // src/ble.rs checks notification events with `instanceof BluetoothRemoteGATTCharacteristic`.
  Object.assign(window, { BluetoothDevice, BluetoothRemoteGATTServer, BluetoothRemoteGATTService, BluetoothRemoteGATTCharacteristic });
  N.ready();
  console.log("native-ble: using the pusun-web app's Bluetooth bridge");
})();
