//! BR/EDR audio service. A native worker owns blocking Bluedroid lifecycle calls;
//! this task keeps pumping HCI until every host thread has acknowledged stop.
use crate::services::radio::lifecycle::{BluetoothAction, HostOperation};
use crate::services::radio::{
    trace::{self, Stage},
    BluetoothState,
};
use alloc::{collections::VecDeque, format, string::String, vec::Vec};
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering},
};
use embassy_futures::select::{select, select3, Either};
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    channel::Channel,
    signal::Signal,
};
use embassy_time::{Instant, Timer};
use {crate::services::radio::lifecycle::Gate, crate::services::radio::lifecycle::Pause};
static UI_GATE: Gate = Gate::new();

/// Called by the UI between callbacks, before standby or OTA can suspend it.
pub fn ui_checkpoint() -> bool {
    UI_GATE.checkpoint()
}

async fn pause_ui() -> Result<Pause<'static>, &'static str> {
    let pause = UI_GATE.request().ok_or("UI pause busy")?;
    embassy_time::with_timeout(embassy_time::Duration::from_secs(2), async {
        while !pause.acknowledged() {
            Timer::after_millis(1).await;
        }
    })
    .await
    .map_err(|_| "UI pause timeout")?;
    Ok(pause)
}
static READY: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);
static DESIRED: AtomicBool = AtomicBool::new(false);
static RECOVERIES: AtomicU32 = AtomicU32::new(0);
static STATE: AtomicU8 = AtomicU8::new(0);
static CONNECTIONS: AtomicU32 = AtomicU32::new(0);
static RX: AtomicU32 = AtomicU32::new(0);
static TX: AtomicU32 = AtomicU32::new(0);
static AUTH: AtomicU32 = AtomicU32::new(0);
static TRANSPORT_ERROR: AtomicBool = AtomicBool::new(false);
static REQUEST: Channel<CriticalSectionRawMutex, BluetoothAction, 1> = Channel::new();
static DONE: Signal<CriticalSectionRawMutex, String> = Signal::new();
static HCI: Mutex<CriticalSectionRawMutex, RefCell<VecDeque<Vec<u8>>>> =
    Mutex::new(RefCell::new(VecDeque::new()));
static OP: AtomicU8 = AtomicU8::new(0);
static HOST_DONE: AtomicBool = AtomicBool::new(false);
static HOST_RESULT: AtomicI32 = AtomicI32::new(0);
static HOST_PENDING: AtomicBool = AtomicBool::new(false);
static PUMP_WORK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static HOST_WORK: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static VOLUME_PENDING: AtomicBool = AtomicBool::new(false);
pub fn volume_changed() {
    VOLUME_PENDING.store(true, Ordering::Release);
    HOST_WORK.signal(());
}
pub fn state() -> BluetoothState {
    match STATE.load(Ordering::Acquire) {
        0 => BluetoothState::Off,
        1 => BluetoothState::Starting,
        2 => BluetoothState::Discoverable,
        3 => BluetoothState::Connected,
        4 => BluetoothState::Streaming,
        _ => BluetoothState::Fault,
    }
}
pub fn status() -> String {
    let last = trace::previous();
    let (pcm, queued) = crate::services::audio::task::bluetooth_progress();
    // Static profile/name information is returned by bt-on. Keep this record
    // short enough for full counters and the caller's internal_free field.
    format!(
        "@bt-last-boot session={} connected={} streaming={} packet={} queued={} playing={} underrun={} stopped={}\n@bt-pcm packets={} accepted_frames={} rejected={} queued={} starts={} underruns={}\n@bt-recovery desired={} completed={} native_pending={}\n@ok bt-status state={} connections={} hci_rx={} hci_tx={} auth={}",
        last.has(Stage::Session) as u8, last.has(Stage::Connected) as u8,
        last.has(Stage::Streaming) as u8, last.has(Stage::Packet) as u8,
        last.has(Stage::Queued) as u8, last.has(Stage::Playing) as u8,
        last.has(Stage::Underrun) as u8, last.has(Stage::Stopped) as u8,
        pcm.packets, pcm.accepted_frames, pcm.rejected_packets, queued, pcm.starts, pcm.underruns,
        DESIRED.load(Ordering::Acquire) as u8,
        RECOVERIES.load(Ordering::Relaxed),
        HOST_PENDING.load(Ordering::Acquire) as u8,
        state().name(),
        CONNECTIONS.load(Ordering::Relaxed),
        RX.load(Ordering::Relaxed),
        TX.load(Ordering::Relaxed),
        AUTH.load(Ordering::Relaxed)
    )
}
pub async fn execute(action: BluetoothAction) -> String {
    if !READY.load(Ordering::Acquire) {
        return "@err bt service starting".into();
    }
    // Even when a native call is still completing, an explicit off cancels
    // automatic recovery. It never cancels/frees the native operation itself.
    if action == BluetoothAction::Off {
        DESIRED.store(false, Ordering::Release);
    }
    if HOST_PENDING.load(Ordering::Acquire) {
        return "@err bt native operation still pending".into();
    }
    if action == BluetoothAction::On
        && matches!(
            state(),
            BluetoothState::Discoverable | BluetoothState::Connected | BluetoothState::Streaming
        )
    {
        return "@ok bt-on already active".into();
    }
    if action == BluetoothAction::Off && state() == BluetoothState::Off {
        return "@ok bt-off state=off".into();
    }
    if action != BluetoothAction::Off && crate::services::audio::task::local_busy() {
        return "@err bt local audio busy".into();
    }
    if PENDING.swap(true, Ordering::AcqRel) {
        return "@err bt busy".into();
    }
    struct Pending;
    impl Drop for Pending {
        fn drop(&mut self) {
            PENDING.store(false, Ordering::Release);
        }
    }
    let _pending = Pending;
    DESIRED.store(action != BluetoothAction::Off, Ordering::Release);
    DONE.reset();
    REQUEST.send(action).await;
    PUMP_WORK.signal(());
    DONE.wait().await
}
// Blocking lifecycle calls run on their own preemptible thread. HCI keeps
// running on the priority-1 Core0 executor while these calls sleep/wait.
#[embassy_executor::task]
pub async fn host_task() {
    loop {
        HOST_WORK.wait().await;
        let op = OP.swap(0, Ordering::AcqRel);
        if op != 0 {
            let result = unsafe {
                if op == 1 {
                    esp_bluedroid::mosaico_classic_volume(u32::from(
                        crate::services::audio::task::snapshot().volume,
                    ));
                    esp_bluedroid::mosaico_classic_start()
                } else {
                    esp_bluedroid::mosaico_classic_stop()
                }
            };
            HOST_RESULT.store(result, Ordering::Release);
            HOST_DONE.store(true, Ordering::Release);
            PUMP_WORK.signal(());
        }
        if VOLUME_PENDING.swap(false, Ordering::AcqRel) && state().enabled() {
            unsafe {
                esp_bluedroid::mosaico_classic_volume(u32::from(
                    crate::services::audio::task::snapshot().volume,
                ));
            }
        }
    }
}
fn host_op(op: u8) {
    assert!(!HOST_PENDING.swap(true, Ordering::AcqRel));
    HOST_DONE.store(false, Ordering::Release);
    OP.store(op, Ordering::Release);
    HOST_WORK.signal(());
}
fn startup_reply(request: Option<BluetoothAction>, reply: String) {
    if request.is_some() {
        DONE.signal(reply);
    } else {
        log::warn!("classic: automatic recovery {reply}");
    }
}
#[embassy_executor::task]
pub async fn task(mut device: esp_hal::peripherals::BT<'static>) {
    if !crate::services::power::battery_task::wait_boot().await {
        return;
    }
    READY.store(true, Ordering::Release);
    let mut next = None;
    let mut retry_start = false;
    let mut retry = crate::services::radio::Retry::new();
    loop {
        // A restart remains one caller-owned operation across complete host
        // and controller teardown. No other request can interleave its halves.
        let startup_request = if let Some(action) = next.take() {
            Some(action)
        } else if retry_start && DESIRED.load(Ordering::Acquire) {
            match select(
                REQUEST.receive(),
                Timer::at(Instant::from_millis(retry.deadline_ms())),
            )
            .await
            {
                Either::First(action) => Some(action),
                Either::Second(()) => None,
            }
        } else {
            Some(REQUEST.receive().await)
        };
        let action = startup_request.unwrap_or(BluetoothAction::On);
        if action == BluetoothAction::Off {
            STATE.store(0, Ordering::Release);
            retry_start = false;
            retry.reset();
            DONE.signal("@ok bt-off state=off".into());
            continue;
        }
        if crate::services::power::button_task::shutdown_requested() {
            DESIRED.store(false, Ordering::Release);
            startup_reply(startup_request, "@err bt shutdown pending".into());
            continue;
        }
        // Back off between failed recoveries, yielding memory and CPU to the
        // rest of the system. There is no total retry limit while desired on.
        retry_start = true;
        STATE.store(1, Ordering::Release);
        if !crate::platform::storage::nor::ready()
            || crate::services::update::boot::device::active()
            || crate::services::update::task::busy()
            || crate::services::audio::task::local_busy()
        {
            retry.failed(Instant::now().as_millis());
            startup_reply(
                startup_request,
                "@err bt resources busy; recovery deferred".into(),
            );
            continue;
        }
        // Reserve the two resident workers together, before the controller's
        // session allocations. Their stacks stay live after Bluetooth is off.
        if let Err(error) = crate::platform::runtime::executors::bluetooth::start()
            .and_then(|()| crate::platform::drivers::radio::classic::init_adapters())
        {
            retry.failed(Instant::now().as_millis());
            STATE.store(5, Ordering::Release);
            startup_reply(
                startup_request,
                format!("@err bt {error}; recovery deferred"),
            );
            continue;
        }
        let mut lifecycle = match pause_ui().await {
            Ok(pause) => Some(pause),
            Err(error) => {
                retry.failed(Instant::now().as_millis());
                startup_reply(startup_request, format!("@err bt {error}"));
                continue;
            }
        };
        if crate::services::power::button_task::shutdown_requested() {
            DESIRED.store(false, Ordering::Release);
            startup_reply(startup_request, "@err bt shutdown pending".into());
            continue;
        }
        STATE.store(1, Ordering::Release);

        HCI.lock(|q| q.borrow_mut().clear());
        TRANSPORT_ERROR.store(false, Ordering::Release);
        trace::start();
        let mut controller =
            match crate::platform::drivers::radio::classic::controller(device.reborrow()) {
                Ok(c) => c,
                Err(e) => {
                    retry.failed(Instant::now().as_millis());
                    STATE.store(1, Ordering::Release);
                    startup_reply(startup_request, format!("@err bt {e}"));
                    continue;
                }
            };
        if let Err(error) = crate::services::audio::task::prepare_bluetooth_pcm() {
            retry.failed(Instant::now().as_millis());
            STATE.store(5, Ordering::Release);
            startup_reply(
                startup_request,
                format!("@err bt {error}; recovery deferred"),
            );
            continue;
        }
        log::info!("classic: controller enabled; starting Bluedroid A2DP sink");

        host_op(1);
        let mut host_operation = Some(HostOperation::new(Instant::now().as_millis()));
        let mut starting = true;
        let mut stopping = false;
        let mut stop_request = None;
        let mut teardown_reply = None;
        let mut fault = None;

        loop {
            let mut traffic = false;
            for _ in 0..16 {
                let packet = HCI.lock(|q| q.borrow_mut().pop_front());
                let Some(packet) = packet else {
                    break;
                };
                traffic = true;
                match controller.write(&packet) {
                    Ok(n) if n == packet.len() => {
                        TX.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {
                        fault = Some("HCI transmit");
                    }
                }
                unsafe {
                    esp_bluedroid::mosaico_classic_send_available();
                }
            }
            for _ in 0..32 {
                let Some(mut packet) = controller.take_packet() else {
                    break;
                };
                if packet.is_empty() {
                    break;
                }
                traffic = true;
                if packet.len() > 1030 {
                    fault = Some("HCI receive");
                    break;
                }
                RX.fetch_add(1, Ordering::Relaxed);
                // The Classic H4 receiver consumes these bytes synchronously.
                if unsafe {
                    esp_bluedroid::mosaico_classic_receive(packet.as_mut_ptr(), packet.len() as u16)
                } != 0
                {
                    fault = Some("HCI receive rejected");
                }
            }
            if HOST_DONE.swap(false, Ordering::AcqRel) {
                let reply = host_operation.take().is_some_and(|mut op| op.complete());
                HOST_PENDING.store(false, Ordering::Release);
                let result = HOST_RESULT.load(Ordering::Acquire);
                if starting {
                    starting = false;
                    if result == 0 {
                        retry_start = false;
                        retry.reset();
                        STATE.store(if reply { 2 } else { 5 }, Ordering::Release);
                        drop(lifecycle.take());
                        if reply {
                            if startup_request.is_none() {
                                RECOVERIES.fetch_add(1, Ordering::Relaxed);
                            }
                            startup_reply(
                                startup_request,
                                format!(
                                    "@ok {} name=ESP-Mosaico_Audio profile=a2dp-sink codec=sbc",
                                    action.verb()
                                ),
                            );
                        } else {
                            fault = Some("late host start");
                        }
                    } else {
                        STATE.store(5, Ordering::Release);
                        if unsafe { esp_bluedroid::mosaico_classic_host_uninitialized() } {
                            if reply {
                                if startup_request.is_some() {
                                    teardown_reply = Some(format!(
                                        "@err bt host start code={result}; recovery scheduled"
                                    ));
                                } else {
                                    log::warn!("classic: automatic start failed code={result}");
                                }
                            }
                            break;
                        }
                        if reply {
                            startup_reply(
                                startup_request,
                                format!("@err bt host start code={result}"),
                            );
                        }
                        fault = Some("host start failed");
                        drop(lifecycle.take());
                    }
                } else if stopping {
                    let request = stop_request.take();
                    if result == 0 && unsafe { esp_bluedroid::mosaico_classic_host_uninitialized() }
                    {
                        let audio = crate::services::audio::task::quiesce().await;
                        STATE.store(if audio { 0 } else { 5 }, Ordering::Release);
                        if reply && request.is_some() {
                            if audio && request == Some(BluetoothAction::Restart) {
                                if DESIRED.load(Ordering::Acquire) {
                                    next = Some(BluetoothAction::Restart);
                                } else {
                                    teardown_reply = Some("@ok bt-off state=off".into());
                                }
                            } else {
                                teardown_reply = Some(if audio {
                                    format!(
                                        "@ok bt-off state=off fault={}",
                                        fault.unwrap_or("none")
                                    )
                                } else {
                                    "@err bt codec stop failed".into()
                                });
                            }
                        }
                        break;
                    }
                    stopping = false;
                    retry.failed(Instant::now().as_millis());
                    drop(lifecycle.take());
                    STATE.store(5, Ordering::Release);
                    if reply && request.is_some() {
                        DONE.signal(format!(
                            "@err bt host stop code={result}; controller retained"
                        ));
                    }
                }
            }
            if host_operation
                .as_mut()
                .is_some_and(|op| op.timeout(Instant::now().as_millis()))
            {
                STATE.store(5, Ordering::Release);
                // The C future cannot be cancelled safely. Keep its controller
                // and HCI pump, refuse new native operations, and release the
                // UI pause. A stuck native worker can still require RESET.
                drop(lifecycle.take());
                if (starting && startup_request.is_some()) || stop_request.is_some() {
                    DONE.signal("@err bt host lifecycle timeout; controller retained".into());
                }
                stop_request = None;
                log::warn!("classic: host lifecycle timeout; native operation still pending");
            }
            if TRANSPORT_ERROR.swap(false, Ordering::AcqRel) {
                fault = Some("HCI queue overflow");
            }
            if !DESIRED.load(Ordering::Acquire) {
                fault = Some("disabled");
            }
            if !starting && !stopping {
                if let Ok(request) = REQUEST.try_receive() {
                    if request == BluetoothAction::On {
                        DONE.signal("@err bt host requires off before retry".into());
                    } else {
                        match pause_ui().await {
                            Ok(pause) => lifecycle = Some(pause),
                            Err(error) => {
                                DONE.signal(format!("@err bt {error}; controller retained"));
                                continue;
                            }
                        }
                        crate::services::audio::task::bluetooth_active(false);
                        stop_request = Some(request);
                        STATE.store(1, Ordering::Release);
                        host_op(2);
                        host_operation = Some(HostOperation::new(Instant::now().as_millis()));
                        stopping = true;
                    }
                } else if fault.is_some() && retry.due(Instant::now().as_millis()) {
                    match pause_ui().await {
                        Ok(pause) => lifecycle = Some(pause),
                        Err(_) => {
                            Timer::after_millis(10).await;
                            continue;
                        }
                    }
                    crate::services::audio::task::bluetooth_active(false);
                    stop_request = None;
                    host_op(2);
                    host_operation = Some(HostOperation::new(Instant::now().as_millis()));
                    stopping = true;
                }
            }
            if traffic {
                // Bound busy bursts so the controller, USB and audio keep their service time.
                Timer::after_millis(1).await;
            } else {
                let deadline = if !starting && !stopping && fault.is_some() {
                    Some(retry.deadline_ms())
                } else {
                    host_operation.as_ref().and_then(HostOperation::deadline_ms)
                };
                let timeout = async {
                    match deadline {
                        Some(ms) => Timer::at(Instant::from_millis(ms)).await,
                        None => core::future::pending().await,
                    }
                };
                select3(controller.wait_for_packet(), PUMP_WORK.wait(), timeout).await;
            }
        }
        // Controller teardown is reached only after host deinit succeeded.
        crate::services::audio::task::release_bluetooth_pcm();
        drop(controller);
        trace::record(Stage::Stopped);
        drop(lifecycle);
        HCI.lock(|q| q.borrow_mut().clear());
        if DESIRED.load(Ordering::Acquire) && next.is_none() {
            retry_start = true;
            retry.failed(Instant::now().as_millis());
            STATE.store(1, Ordering::Release);
        }
        if let Some(reply) = teardown_reply {
            DONE.signal(reply);
        }
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_hci_send(data: *mut u8, len: u16) {
    unsafe {
        let bytes = core::slice::from_raw_parts(data, len as usize);
        HCI.lock(|q| {
            let mut q = q.borrow_mut();
            if q.len() >= 32 {
                TRANSPORT_ERROR.store(true, Ordering::Release);
            } else {
                q.push_back(bytes.to_vec());
            }
        });
        PUMP_WORK.signal(());
    }
}
#[unsafe(no_mangle)]
extern "C" fn mosaico_bt_hci_available() -> bool {
    HCI.lock(|q| q.borrow().len() < 32)
}
#[unsafe(no_mangle)]
extern "C" fn mosaico_bt_event(kind: u32, a: u32, b: u32) {
    match kind {
        1 => match a {
            0 => {
                STATE.store(2, Ordering::Release);
                crate::services::audio::task::bluetooth_active(false);
            }
            2 => {
                STATE.store(3, Ordering::Release);
                trace::record(Stage::Connected);
                CONNECTIONS.fetch_add(1, Ordering::Relaxed);
            }
            _ => (),
        },
        2 => {
            let active = a == 1;
            if active {
                trace::record(Stage::Streaming);
            }
            STATE.store(if active { 4 } else { 3 }, Ordering::Release);
            crate::services::audio::task::bluetooth_active(active);
        }
        3 => crate::services::audio::task::bluetooth_format(a, b as u8),
        4 => {
            AUTH.store(a, Ordering::Release);
            log::info!("classic: pairing result={a}");
        }
        _ => (),
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_pcm(data: *const u8, len: u32) {
    if data.is_null() || len == 0 {
        return;
    }
    unsafe {
        crate::services::audio::task::bluetooth_pcm(core::slice::from_raw_parts(
            data,
            len as usize,
        ));
    }
}
#[unsafe(no_mangle)]
extern "C" fn mosaico_bt_remote_volume(v: u32) {
    if let Ok(v @ 0..=100) = u8::try_from(v) {
        crate::services::audio::task::remote_volume(v);
    }
}
