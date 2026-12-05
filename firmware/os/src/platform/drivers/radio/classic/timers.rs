//! esp_timer adapter with explicit callback quiescence. Timer handles and the
//! deadline worker share Arc ownership; external stop/delete join an in-flight call.
use alloc::{sync::Arc, vec::Vec};
use core::{
    cell::RefCell,
    ffi::{c_char, c_void},
    sync::atomic::{AtomicUsize, Ordering},
};
use critical_section::Mutex;
use embassy_sync::once_lock::OnceLock;
use esp_radio_rtos_driver::{
    self as rtos,
    semaphore::{SemaphoreHandle, SemaphoreKind},
};
#[repr(C)]
pub struct Args {
    callback: unsafe extern "C" fn(*mut c_void),
    arg: *mut c_void,
    dispatch: i32,
    name: *const c_char,
    skip: bool,
}
struct Timing {
    deadline: u64,
    period: u64,
    active: bool,
}
struct Timer {
    callback: unsafe extern "C" fn(*mut c_void),
    arg: usize,
    state: RefCell<Timing>,
    // Odd during an invocation, even after it returns.
    invocation: AtomicUsize,
}
// State is accessed only inside a critical section; callback data belongs to C
// and is released only after delete() has joined its last invocation.
unsafe impl Send for Timer {}
unsafe impl Sync for Timer {}
static TIMERS: Mutex<RefCell<Vec<Arc<Timer>>>> = Mutex::new(RefCell::new(Vec::new()));
static CHANGED: OnceLock<SemaphoreHandle> = OnceLock::new();
static WORKER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn initialized() -> bool {
    CHANGED.try_get().is_some()
}

/// Publish the signal after the sole lifecycle owner has reserved the worker.
pub(super) fn init_signal() -> bool {
    CHANGED
        .init(SemaphoreHandle::new(SemaphoreKind::Counting {
            max: 1,
            initial: 0,
        }))
        .is_ok()
}

fn changed() -> &'static SemaphoreHandle {
    CHANGED
        .try_get()
        .expect("Classic timer service initialized")
}

enum Next {
    Call(Arc<Timer>),
    Wait(Option<u64>),
}

// Claim only the next callback. Other due timers can still be cancelled from
// that callback, and a newly armed earlier deadline interrupts the wait.
fn next(now: u64) -> Next {
    critical_section::with(|cs| {
        let timers = TIMERS.borrow_ref(cs);
        let earliest = timers
            .iter()
            .filter_map(|t| {
                let s = t.state.borrow();
                s.active.then_some((s.deadline, t))
            })
            .min_by_key(|&(deadline, _)| deadline);
        match earliest {
            Some((at, timer)) if at <= now => {
                let mut s = timer.state.borrow_mut();
                s.active = s.period != 0;
                if s.active {
                    s.deadline = now.saturating_add(s.period);
                }
                timer.invocation.fetch_add(1, Ordering::Relaxed);
                Next::Call(timer.clone())
            }
            _ => Next::Wait(earliest.map(|(at, _)| at)),
        }
    })
}

pub(super) fn run() {
    WORKER.store(rtos::current_task().as_ptr() as usize, Ordering::Release);
    loop {
        match next(rtos::now()) {
            Next::Call(timer) => {
                unsafe { (timer.callback)(timer.arg as *mut c_void) };
                timer.invocation.fetch_add(1, Ordering::Release);
            }
            Next::Wait(deadline) => {
                // A give between the scan and the wait is retained.
                changed().take_with_deadline(deadline);
            }
        }
    }
}

fn join(timer: &Timer, invocation: usize) {
    if invocation & 1 == 0
        || WORKER.load(Ordering::Acquire) == rtos::current_task().as_ptr() as usize
    {
        return;
    }
    // A later arm may already be running by the time this caller resumes.
    while timer.invocation.load(Ordering::Acquire) == invocation {
        rtos::usleep(1000);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_create(args: *const Args, out: *mut *const Timer) -> i32 {
    unsafe {
        if args.is_null() || out.is_null() {
            return 0x102;
        }
        let args = &*args;
        let timer = Arc::new(Timer {
            callback: args.callback,
            arg: args.arg as usize,
            state: RefCell::new(Timing {
                deadline: 0,
                period: 0,
                active: false,
            }),
            invocation: AtomicUsize::new(0),
        });
        let handle = Arc::as_ptr(&timer);
        critical_section::with(|cs| TIMERS.borrow_ref_mut(cs).push(timer));
        out.write(handle);
        0
    }
}
fn arm(p: *const Timer, us: u64, periodic: bool) -> i32 {
    if p.is_null() || us == 0 {
        return 0x102;
    }
    let result = critical_section::with(|cs| {
        let timers = TIMERS.borrow_ref(cs);
        let Some(timer) = timers.iter().find(|t| Arc::as_ptr(t) == p) else {
            return 0x103;
        };
        let mut s = timer.state.borrow_mut();
        if s.active {
            return 0x103;
        }
        s.deadline = rtos::now().saturating_add(us);
        s.period = if periodic { us } else { 0 };
        s.active = true;
        0
    });
    if result == 0 {
        changed().give();
    }
    result
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_once(p: *const Timer, us: u64) -> i32 {
    arm(p, us, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_periodic(p: *const Timer, us: u64) -> i32 {
    arm(p, us, true)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_stop(p: *const Timer) -> i32 {
    if p.is_null() {
        return 0x102;
    }
    let stopped = critical_section::with(|cs| {
        let timers = TIMERS.borrow_ref(cs);
        let timer = timers.iter().find(|t| Arc::as_ptr(t) == p)?;
        let active = core::mem::replace(&mut timer.state.borrow_mut().active, false);
        Some((
            timer.clone(),
            active,
            timer.invocation.load(Ordering::Acquire),
        ))
    });
    let Some((timer, active, invocation)) = stopped else {
        return 0x103;
    };
    if active {
        changed().give();
    }
    join(&timer, invocation);
    if active {
        0
    } else {
        0x103
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_delete(p: *const Timer) -> i32 {
    if p.is_null() {
        return 0x102;
    }
    let removed = critical_section::with(|cs| {
        let mut timers = TIMERS.borrow_ref_mut(cs);
        let index = timers.iter().position(|t| Arc::as_ptr(t) == p)?;
        let timer = timers.remove(index);
        let invocation = timer.invocation.load(Ordering::Acquire);
        Some((timer, invocation))
    });
    let Some((timer, invocation)) = removed else {
        return 0x103;
    };
    changed().give();
    join(&timer, invocation);
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn mosaico_bt_timer_active(p: *const Timer) -> bool {
    critical_section::with(|cs| {
        TIMERS
            .borrow_ref(cs)
            .iter()
            .any(|t| Arc::as_ptr(t) == p && t.state.borrow().active)
    })
}
#[unsafe(no_mangle)]
extern "C" fn mosaico_bt_time_us() -> i64 {
    rtos::now() as i64
}
