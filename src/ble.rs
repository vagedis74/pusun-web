//! Web Bluetooth transport. Requires Chrome/Edge (desktop or Android) over
//! HTTPS or http://localhost. Safari and iOS browsers do not implement it.

use std::cell::Cell;
use std::rc::Rc;

use futures::FutureExt;
use futures::lock::Mutex;
use gloo_timers::future::TimeoutFuture;
use js_sys::{DataView, JsString, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    BluetoothDevice, BluetoothLeScanFilterInit, BluetoothRemoteGattCharacteristic, RequestDeviceOptions,
};

use crate::protocol::{self, Frame};

fn uuid16(short: u16) -> String {
    format!("0000{short:04x}-0000-1000-8000-00805f9b34fb")
}

struct Uuids {
    write_service: u16,
    write_char: u16,
    notify_service: u16,
    notify_char: u16,
}

const MAIN: Uuids = Uuids { write_service: 0xFFF0, write_char: 0xFFF2, notify_service: 0xFFF0, notify_char: 0xFFF1 };
const ALT: Uuids = Uuids { write_service: 0xFFE5, write_char: 0xFFE9, notify_service: 0xFFE0, notify_char: 0xFFE4 };

fn js_err(e: JsValue) -> String {
    e.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"))
}

/// Connect attempts when the user connects; automatic reconnects use fewer, because
/// their own loop tries again anyway and a long round delays noticing the machine.
pub const CONNECT_ATTEMPTS: u32 = 3;
pub const RECONNECT_ATTEMPTS: u32 = 8;
/// Pause between connect attempts.
const RETRY_GAP_MS: u32 = 1_500;
const CONNECT_TIMEOUT_MS: u32 = 15_000;
/// Signal strength (dBm) below which the log warns that the phone is far from the machine.
pub const WEAK_RSSI: i32 = -85;
/// Below this (dBm) a reconnect does not connect at all: such a link tends to drop again
/// within seconds, so connecting only makes it flap. The PC measured −97 dBm at the edge.
pub const MIN_CONNECT_RSSI: i32 = -88;
/// Starting notifications takes well under a second on a healthy link.
const NOTIFY_TIMEOUT_MS: u32 = 3_000;
/// A write that has not settled by then is reported as failed instead of blocking
/// every later write (they are serialized).
const WRITE_TIMEOUT_MS: u32 = 3_000;
/// How long a write keeps retrying while another GATT operation is in progress,
/// starting with short waits.
const BUSY_WAIT_MS: u32 = 5_000;
const BUSY_STEP_MS: u32 = 25;
/// Least time between two writes. Writes without response are only queued by the
/// phone, so two tasks writing at once could overrun its small queue and lose a frame
/// without any error. The app's own gaps are 10 ms or more, so this changes no timing.
const MIN_WRITE_GAP_MS: f64 = 10.0;

/// Chrome's error when a characteristic is asked to start an operation while
/// the previous one has not finished ("GATT operation already in progress.").
fn is_busy(e: &str) -> bool {
    e.contains("already in progress")
}

/// Connects GATT and looks up the write and notify characteristics.
async fn open_gatt(
    device: &BluetoothDevice,
    uuids: &Uuids,
    log: &impl Fn(String),
) -> Result<(BluetoothRemoteGattCharacteristic, BluetoothRemoteGattCharacteristic), String> {
    let server = device.gatt().ok_or("device has no GATT server")?;
    let server: web_sys::BluetoothRemoteGattServer =
        server.connect().await.map_err(|e| format!("GATT connect: {}", js_err(e)))?;
    log("GATT connected; looking up services".into());
    let step = |what: &str, e: JsValue| format!("{what}: {}", js_err(e));
    let wsvc: web_sys::BluetoothRemoteGattService = server
        .get_primary_service_with_str(&uuid16(uuids.write_service))
        .await
        .map_err(|e| step(&format!("service {:04X}", uuids.write_service), e))?;
    let write: BluetoothRemoteGattCharacteristic = wsvc
        .get_characteristic_with_str(&uuid16(uuids.write_char))
        .await
        .map_err(|e| step(&format!("characteristic {:04X}", uuids.write_char), e))?;
    let nsvc: web_sys::BluetoothRemoteGattService = server
        .get_primary_service_with_str(&uuid16(uuids.notify_service))
        .await
        .map_err(|e| step(&format!("service {:04X}", uuids.notify_service), e))?;
    let notify: BluetoothRemoteGattCharacteristic = nsvc
        .get_characteristic_with_str(&uuid16(uuids.notify_char))
        .await
        .map_err(|e| step(&format!("characteristic {:04X}", uuids.notify_char), e))?;
    Ok((write, notify))
}

/// Awaits a write, giving up after [`WRITE_TIMEOUT_MS`].
async fn with_timeout<T>(p: impl std::future::IntoFuture<Output = Result<T, JsValue>>) -> Result<(), String> {
    let write = p.into_future().map(|r| r.map(|_| ()).map_err(js_err));
    let timeout = TimeoutFuture::new(WRITE_TIMEOUT_MS)
        .map(|_| Err(format!("no reply from the machine within {} s", WRITE_TIMEOUT_MS / 1000)));
    futures::select! {
        r = write.fuse() => r,
        r = timeout.fuse() => r,
    }
}

pub struct Machine {
    pub name: String,
    /// Whether the machine's notifications are on. Only then can the app tell from its
    /// replies that it still hears commands.
    pub notifications: bool,
    last_write: Cell<f64>,
    device: BluetoothDevice,
    write: BluetoothRemoteGattCharacteristic,
    notify: BluetoothRemoteGattCharacteristic,
    lock: Mutex<()>,
    with_response: Cell<bool>,
    can_write_without_response: bool,
    _on_notify: Closure<dyn FnMut(web_sys::Event)>,
    _on_disconnect: Closure<dyn FnMut(web_sys::Event)>,
}

impl Machine {
    /// Connects to a machine: to `device` when given (a reboot of the link to the same
    /// machine), otherwise to the one picked in the browser's device chooser.
    /// `log` receives each step, so a failure on the phone shows where it stopped.
    pub async fn connect(
        device: Option<BluetoothDevice>,
        attempts: u32,
        on_notify: impl Fn(Vec<u8>) + 'static,
        on_disconnect: impl Fn() + 'static,
        log: impl Fn(String),
    ) -> Result<Rc<Machine>, String> {
        let device = match device {
            Some(d) => d,
            None => {
                let bluetooth = web_sys::window()
                    .and_then(|w| w.navigator().bluetooth())
                    .ok_or("This browser has no Web Bluetooth. Use Chrome or Edge on desktop or Android.")?;

                let filter = BluetoothLeScanFilterInit::new();
                filter.set_name_prefix("PT");
                let options = RequestDeviceOptions::new();
                options.set_filters(&[filter]);
                let services: Vec<JsString> =
                    [0xFFF0, 0xFFE0, 0xFFE5].iter().map(|s| JsString::from(uuid16(*s))).collect();
                options.set_optional_services(&services);

                log("Opening device chooser".into());
                bluetooth.request_device(&options).await.map_err(js_err)?
            }
        };
        let name = device.name().unwrap_or_default();
        let uuids = if protocol::uses_alt_services(&name) { ALT } else { MAIN };
        log(format!(
            "Selected {name}; using services {:04X}/{:04X}",
            uuids.write_service, uuids.notify_service
        ));

        let on_notify = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let Some(c) = e.target().and_then(|t| t.dyn_into::<BluetoothRemoteGattCharacteristic>().ok()) else {
                return;
            };
            if let Some(v) = c.value() {
                let v: DataView = v;
                on_notify(Uint8Array::new_with_byte_offset_and_length(&v.buffer(), v.byte_offset() as u32, v.byte_length() as u32).to_vec());
            }
        });

        // Android often fails the first GATT connection right after the chooser closes
        // (status 133), and a connect can hang without ever settling, so retry with a timeout.
        // The machine's Bluetooth module also often ignores the first request after a
        // connect (seen on a Pixel 8, 2026-12-01): starting notifications then never
        // settles, and every later operation on that link, writes included, hangs too.
        // A healthy link starts notifications in well under a second, so a hang there
        // fails the attempt: disconnect and connect again, which usually gets a good link.
        // Only the last attempt keeps a link without notifications.
        let mut last_err = String::new();
        let mut link = None;
        let attempts = attempts.max(1);
        for attempt in 1..=attempts {
            log(format!("Connecting (attempt {attempt}/{attempts})"));
            let timeout = TimeoutFuture::new(CONNECT_TIMEOUT_MS).map(|_| Err(format!("timed out after {} s", CONNECT_TIMEOUT_MS / 1000)));
            let result = futures::select! {
                r = open_gatt(&device, &uuids, &log).fuse() => r,
                r = timeout.fuse() => r,
            };
            let err = match result {
                Ok((write, notify)) => {
                    notify.set_oncharacteristicvaluechanged(Some(on_notify.as_ref().unchecked_ref()));
                    log("Starting notifications".into());
                    let started = JsFuture::from(notify.start_notifications()).map(|r| r.map(|_| ()).map_err(js_err));
                    let timeout = TimeoutFuture::new(NOTIFY_TIMEOUT_MS)
                        .map(|_| Err(format!("no reply after {} s", NOTIFY_TIMEOUT_MS / 1000)));
                    let r = futures::select! {
                        r = started.fuse() => r,
                        r = timeout.fuse() => r,
                    };
                    match r {
                        Ok(()) => {
                            log("Notifications on".into());
                            link = Some((write, notify, true));
                            break;
                        }
                        Err(e) if attempt == attempts => {
                            log(format!("Notifications failed ({e}); continuing without battery and fault reports"));
                            link = Some((write, notify, false));
                            break;
                        }
                        Err(e) => {
                            notify.set_oncharacteristicvaluechanged(None);
                            format!("notifications did not start ({e}), so this link would not work")
                        }
                    }
                }
                Err(e) => e,
            };
            log(format!("Attempt {attempt} failed: {err}"));
            last_err = err;
            if let Some(s) = device.gatt() {
                s.disconnect();
            }
            if attempt < attempts {
                TimeoutFuture::new(RETRY_GAP_MS).await;
            }
        }
        let (write, notify, notifications) = link.ok_or_else(|| format!("Could not connect to {name}: {last_err}"))?;

        // Prefer writes without response: some machines never confirm a write with
        // response on Android, which used to leave every later command waiting.
        let props = write.properties();
        let (with, without) = (props.write(), props.write_without_response());
        log(format!(
            "Write supports: with response {}, without response {}",
            if with { "yes" } else { "no" },
            if without { "yes" } else { "no" }
        ));

        let on_disconnect = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| on_disconnect());
        device.set_ongattserverdisconnected(Some(on_disconnect.as_ref().unchecked_ref()));

        Ok(Rc::new(Machine {
            name,
            notifications,
            last_write: Cell::new(0.0),
            device,
            write,
            notify,
            lock: Mutex::new(()),
            with_response: Cell::new(!without),
            can_write_without_response: without,
            _on_notify: on_notify,
            _on_disconnect: on_disconnect,
        }))
    }

    /// Writes one frame. Writes are serialized; GATT rejects overlapping operations.
    pub async fn send(&self, f: &Frame) -> Result<(), String> {
        let _guard = self.lock.lock().await;
        let gap = js_sys::Date::now() - self.last_write.get();
        if gap < MIN_WRITE_GAP_MS {
            TimeoutFuture::new((MIN_WRITE_GAP_MS - gap).ceil() as u32).await;
        }
        let r = self.send_locked(f).await;
        self.last_write.set(js_sys::Date::now());
        r
    }

    async fn send_locked(&self, f: &Frame) -> Result<(), String> {
        if self.with_response.get() {
            match self.write_retrying(f, true).await {
                Ok(()) => return Ok(()),
                Err(e) if self.can_write_without_response => {
                    // Retry this frame without response and keep using that from now on.
                    self.with_response.set(false);
                    return self.write_retrying(f, false).await.map_err(|e2| format!("{e}; without response: {e2}"));
                }
                Err(e) => return Err(e),
            }
        }
        self.write_retrying(f, false).await
    }

    /// Writes a frame, waiting and trying again while the browser reports that another
    /// GATT operation is still running. That happens when an earlier operation outlived
    /// its timeout here (a write, or the notification start on Android) but has not
    /// settled in the browser yet, or while Android is still busy with the connection.
    async fn write_retrying(&self, f: &Frame, with_response: bool) -> Result<(), String> {
        let mut waited = 0;
        loop {
            let p = if with_response {
                self.write.write_value_with_response_with_u8_slice(f)
            } else {
                self.write.write_value_without_response_with_u8_slice(f)
            };
            let result = match p {
                Ok(p) => with_timeout(p).await,
                Err(e) => Err(js_err(e)),
            };
            match result {
                Err(e) if is_busy(&e) && waited < BUSY_WAIT_MS => {
                    let step = (BUSY_STEP_MS * (1 + waited / 500)).min(250);
                    TimeoutFuture::new(step).await;
                    waited += step;
                }
                r => return r,
            }
        }
    }

    /// Drops the link for a reboot: without the disconnect handler, so the app does not
    /// treat it as the machine going away, and hands back the device to connect again.
    pub fn close_for_reboot(&self) -> BluetoothDevice {
        self.device.set_ongattserverdisconnected(None);
        self.disconnect();
        self.device.clone()
    }

    pub fn disconnect(&self) {
        if let Some(s) = self.device.gatt() {
            s.disconnect();
        }
    }

    /// The Bluetooth device, to connect to it again without the chooser.
    pub fn device(&self) -> BluetoothDevice {
        self.device.clone()
    }

    /// Whether the browser still has the GATT link. A missed disconnect event (for
    /// example while the phone slept) leaves a `Machine` whose link is already gone.
    pub fn is_connected(&self) -> bool {
        self.device.gatt().is_some_and(|g| g.connected())
    }
}

impl Drop for Machine {
    /// Unhooks the event handlers, so the browser never calls a closure that is gone.
    fn drop(&mut self) {
        self.device.set_ongattserverdisconnected(None);
        self.notify.set_oncharacteristicvaluechanged(None);
    }
}

/// Machines this site was allowed to use before, found without the device chooser,
/// so a reload can connect again on its own. Uses `navigator.bluetooth.getDevices()`;
/// on a Chrome without it (it may need chrome://flags/#enable-web-bluetooth-new-permissions-backend)
/// this returns nothing and the chooser is needed once after each reload.
pub async fn known_devices() -> Vec<BluetoothDevice> {
    let Some(bt) = web_sys::window().and_then(|w| w.navigator().bluetooth()) else { return Vec::new() };
    let Ok(f) = js_sys::Reflect::get(&bt, &"getDevices".into()) else { return Vec::new() };
    let Some(f) = f.dyn_ref::<js_sys::Function>() else { return Vec::new() };
    let Ok(p) = f.call0(&bt) else { return Vec::new() };
    let Ok(list) = JsFuture::from(js_sys::Promise::from(p)).await else { return Vec::new() };
    js_sys::Array::from(&list).iter().map(|d| d.unchecked_into::<BluetoothDevice>()).collect()
}

/// What [`wait_for_advertisement`] found out.
pub enum Advert {
    /// The machine advertised (it is on, in range and not connected elsewhere), with
    /// the signal strength in dBm when the browser reported it.
    Seen(Option<i32>),
    /// Nothing heard before the time ran out or `stop` said to give up.
    NotSeen,
    /// This browser cannot watch advertisements; connect blindly instead.
    Unsupported,
}

/// Waits up to `ms` for `device` to advertise, checking `stop` every 100 ms. Uses
/// `BluetoothDevice.watchAdvertisements()`, which Chrome offers only on some versions
/// and flags; without it this returns [`Advert::Unsupported`] at once.
/// Connecting only once the machine is heard avoids blind GATT connects, which on
/// Android can each hang for many seconds while the machine is off or out of range.
pub async fn wait_for_advertisement(device: &BluetoothDevice, ms: u32, stop: impl Fn() -> bool) -> Advert {
    let Ok(watch) = js_sys::Reflect::get(device, &"watchAdvertisements".into()) else { return Advert::Unsupported };
    let Some(watch) = watch.dyn_ref::<js_sys::Function>() else { return Advert::Unsupported };
    let Ok(ctor) = js_sys::Reflect::get(&js_sys::global(), &"AbortController".into()) else { return Advert::Unsupported };
    let Some(ctor) = ctor.dyn_ref::<js_sys::Function>() else { return Advert::Unsupported };
    let Ok(abort) = js_sys::Reflect::construct(ctor, &js_sys::Array::new()) else { return Advert::Unsupported };
    let Ok(signal) = js_sys::Reflect::get(&abort, &"signal".into()) else { return Advert::Unsupported };

    let heard: Rc<Cell<Option<Option<i32>>>> = Rc::new(Cell::new(None));
    let on_adv = {
        let heard = heard.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let rssi = js_sys::Reflect::get(&e, &"rssi".into()).ok().and_then(|v| v.as_f64()).map(|v| v as i32);
            heard.set(Some(rssi));
        })
    };
    if device.add_event_listener_with_callback("advertisementreceived", on_adv.as_ref().unchecked_ref()).is_err() {
        return Advert::Unsupported;
    }
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opts, &"signal".into(), &signal);
    let started = match watch.call1(device, &opts) {
        Ok(p) => JsFuture::from(js_sys::Promise::from(p)).await.is_ok(),
        Err(_) => false,
    };

    let mut result = Advert::Unsupported;
    if started {
        result = Advert::NotSeen;
        let mut left = ms;
        loop {
            if let Some(rssi) = heard.get() {
                result = Advert::Seen(rssi);
                break;
            }
            if left == 0 || stop() {
                break;
            }
            let step = left.min(100);
            TimeoutFuture::new(step).await;
            left -= step;
        }
    }
    // Stop watching: scanning costs battery, and Chrome allows only one watch per device.
    if let Ok(f) = js_sys::Reflect::get(&abort, &"abort".into()) {
        if let Some(f) = f.dyn_ref::<js_sys::Function>() {
            let _ = f.call0(&abort);
        }
    }
    let _ = device.remove_event_listener_with_callback("advertisementreceived", on_adv.as_ref().unchecked_ref());
    result
}

/// Asks the browser to keep the screen on, which also keeps Android from putting the
/// tab (and with it the Bluetooth link) to sleep during a session. The browser drops
/// the lock whenever the page is hidden, so call this again when it is shown.
/// Returns the lock to release, or `None` where the Screen Wake Lock API is missing.
pub async fn keep_screen_on() -> Option<JsValue> {
    let nav = web_sys::window()?.navigator();
    let wl = js_sys::Reflect::get(&nav, &"wakeLock".into()).ok().filter(|v| !v.is_undefined())?;
    let req = js_sys::Reflect::get(&wl, &"request".into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
    let p = req.call1(&wl, &"screen".into()).ok()?;
    JsFuture::from(js_sys::Promise::from(p)).await.ok()
}

/// Releases a lock from [`keep_screen_on`].
pub fn release_screen(lock: &JsValue) {
    if let Ok(f) = js_sys::Reflect::get(lock, &"release".into()).and_then(|f| f.dyn_into::<js_sys::Function>().map_err(JsValue::from)) {
        let _ = f.call0(lock);
    }
}
