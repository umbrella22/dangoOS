//! Exercise the S31 timer C ABI with a native thread and a binary semaphore.
extern crate alloc;
extern crate self as esp_radio_rtos_driver;

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{mpsc, OnceLock},
    thread,
    time::{Duration, Instant},
};

#[path = "../src/platform/drivers/radio/classic/timers.rs"]
mod timers;

pub fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

pub fn current_task() -> NonNull<()> {
    thread_local! { static ID: u8 = const { 0 }; }
    ID.with(|id| NonNull::from(id).cast())
}

static JOIN_WAIT: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();

pub fn usleep(us: u32) {
    if let Some(wait) = JOIN_WAIT.get() {
        let _ = wait.try_send(());
    }
    thread::sleep(Duration::from_micros(u64::from(us)));
}

pub mod semaphore {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    pub enum SemaphoreKind {
        Counting { max: u32, initial: u32 },
    }
    pub struct SemaphoreHandle(Mutex<bool>, Condvar);
    impl SemaphoreHandle {
        pub fn new(SemaphoreKind::Counting { max, initial }: SemaphoreKind) -> Self {
            assert_eq!((max, initial), (1, 0));
            Self(Mutex::new(false), Condvar::new())
        }
        pub fn give(&self) -> bool {
            let mut pending = self.0.lock().unwrap();
            let already_set = std::mem::replace(&mut *pending, true);
            self.1.notify_one();
            !already_set
        }
        pub fn take_with_deadline(&self, deadline: Option<u64>) -> bool {
            let pending = self.0.lock().unwrap();
            let mut pending = match deadline {
                Some(at) => {
                    self.1
                        .wait_timeout_while(
                            pending,
                            Duration::from_micros(at.saturating_sub(super::now())),
                            |set| !*set,
                        )
                        .unwrap()
                        .0
                }
                None => self.1.wait_while(pending, |set| !*set).unwrap(),
            };
            std::mem::take(&mut *pending)
        }
    }
}

// Use the same opaque handles and layout as the C caller.
#[repr(C)]
struct Args {
    callback: unsafe extern "C" fn(*mut c_void),
    arg: *mut c_void,
    dispatch: i32,
    name: *const i8,
    skip: bool,
}
unsafe extern "C" {
    fn mosaico_bt_timer_create(args: *const Args, out: *mut usize) -> i32;
    fn mosaico_bt_timer_once(handle: usize, us: u64) -> i32;
    fn mosaico_bt_timer_periodic(handle: usize, us: u64) -> i32;
    fn mosaico_bt_timer_stop(handle: usize) -> i32;
    fn mosaico_bt_timer_delete(handle: usize) -> i32;
    fn mosaico_bt_timer_active(handle: usize) -> bool;
}

fn create<T>(callback: unsafe extern "C" fn(*mut c_void), context: &T) -> usize {
    let args = Args {
        callback,
        arg: ptr::from_ref(context).cast_mut().cast(),
        dispatch: 0,
        name: ptr::null(),
        skip: false,
    };
    let mut handle = 0;
    assert_eq!(unsafe { mosaico_bt_timer_create(&args, &mut handle) }, 0);
    handle
}

type Gate = (mpsc::Sender<()>, std::sync::Mutex<mpsc::Receiver<()>>);
unsafe extern "C" fn hold(arg: *mut c_void) {
    let gate = unsafe { &*arg.cast::<Gate>() };
    gate.0.send(()).unwrap();
    gate.1.lock().unwrap().recv().unwrap();
}

unsafe extern "C" fn notify(arg: *mut c_void) {
    unsafe { &*arg.cast::<mpsc::Sender<()>>() }
        .send(())
        .unwrap();
}

struct Cancel {
    me: std::sync::atomic::AtomicUsize,
    other: usize,
    done: mpsc::Sender<(i32, i32, i32)>,
}

unsafe extern "C" fn cancel_due_timers(arg: *mut c_void) {
    let c = unsafe { &*arg.cast::<Cancel>() };
    let me = c.me.load(std::sync::atomic::Ordering::Acquire);
    let result = unsafe {
        (
            mosaico_bt_timer_stop(c.other),
            mosaico_bt_timer_stop(me),
            mosaico_bt_timer_delete(me),
        )
    };
    c.done.send(result).unwrap();
}

#[test]
fn earlier_deadlines_interrupt_wait_and_callbacks_can_cancel_due_timers_and_themselves() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let limit = Duration::from_secs(3);
    assert!(!timers::initialized());
    assert!(timers::init_signal());
    assert!(timers::initialized());
    assert!(!timers::init_signal());
    thread::spawn(timers::run);
    let (fired, events) = mpsc::channel::<()>();
    let other = create(notify, &fired);
    let (entered, started) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let gate: Gate = (entered, std::sync::Mutex::new(wait));
    let holding = create(hold, &gate);
    let (done, results) = mpsc::channel();
    let cancel = Cancel {
        me: AtomicUsize::new(0),
        other,
        done,
    };
    let first = create(cancel_due_timers, &cancel);
    cancel.me.store(first, Ordering::Release);
    unsafe {
        assert_eq!(mosaico_bt_timer_once(other, 60_000_000), 0);
        assert_eq!(mosaico_bt_timer_once(holding, 1_000), 0);
    }
    started.recv_timeout(limit).unwrap();
    // Keep the worker inside a callback until *both* following timers are due.
    unsafe {
        assert_eq!(mosaico_bt_timer_stop(other), 0);
        assert_eq!(mosaico_bt_timer_periodic(first, 1), 0);
        assert_eq!(mosaico_bt_timer_once(other, 1_000), 0);
    }
    thread::sleep(Duration::from_millis(5));
    let (wait_signal, waiting) = mpsc::sync_channel(1);
    JOIN_WAIT.set(wait_signal).unwrap();
    let (deleted, deletion_done) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            deleted
                .send(unsafe { mosaico_bt_timer_delete(holding) })
                .unwrap();
        });
        waiting.recv_timeout(limit).unwrap();
        assert!(matches!(
            deletion_done.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        release.send(()).unwrap();
        assert_eq!(deletion_done.recv_timeout(limit).unwrap(), 0);
    });
    assert_eq!(results.recv_timeout(limit).unwrap(), (0, 0, 0));
    assert!(events.try_recv().is_err());
    unsafe {
        assert!(!mosaico_bt_timer_active(other));
        assert_eq!(mosaico_bt_timer_once(other, 1_000), 0);
        events.recv_timeout(limit).unwrap();
        assert_eq!(mosaico_bt_timer_stop(other), 0x103); // one-shot fired
        assert_eq!(mosaico_bt_timer_delete(other), 0);
    }
}
