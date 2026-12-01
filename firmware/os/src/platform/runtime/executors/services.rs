//! Preemptible Core0 services. Synchronous storage/codec work never runs on
//! the executor that pumps HCI, IP packets, touch, or the power latch.
use alloc::{boxed::Box, sync::Arc};
use embassy_executor::SendSpawner;
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use esp_hal::system::Cpu;
use esp_rtos::CurrentThreadHandle;

const SERVICES_PRIORITY: usize = 0;
const NETWORK_PRIORITY: usize = 1;

// Storage/encoding retain their own 16 KiB stack. The lazy Bluetooth lifecycle
// worker is separate, so a vendor wait cannot prevent filesystem progress.
#[cfg(not(feature = "embedscope"))]
pub const STACK_BYTES: usize = 16 * 1024;
// The optional second CDC adds framing and USB calls to this same thread.
// Physical startup testing exceeded the original 16 KiB stack during mount.
// Reserve 16 KiB more Internal heap; the main/IRQ and Core1 budgets are separate.
#[cfg(feature = "embedscope")]
pub const STACK_BYTES: usize = 32 * 1024;
static READY: Signal<CriticalSectionRawMutex, SendSpawner> = Signal::new();
type Job = Box<dyn FnOnce() + Send>;
static JOBS: Channel<CriticalSectionRawMutex, Job, 4> = Channel::new();
// A queued close retains its open descriptor, so at most MAX_FILES can exist.
static CLOSES: Channel<CriticalSectionRawMutex, i32, { fs::vfs::MAX_FILES }> = Channel::new();

/// Owned request/result, with backpressure. Dropping a caller never frees data
/// the worker still uses, and never cancels an in-flight filesystem operation.
pub async fn run<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> R {
    let done = Arc::new(Signal::<CriticalSectionRawMutex, R>::new());
    let reply = Arc::clone(&done);
    JOBS.send(Box::new(move || reply.signal(job()))).await;
    done.wait().await
}

// TLS runs as bounded synchronous jobs on the services thread. Share a time
// slice with the network executor during each job so handshake computation can
// progress even while the network executor is continually runnable.
pub async fn run_tls<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> R {
    run(move || {
        let worker = CurrentThreadHandle::get();
        worker.set_priority(NETWORK_PRIORITY);
        let result = job();
        worker.set_priority(SERVICES_PRIORITY);
        result
    })
    .await
}

pub fn close_later(fd: i32) {
    CLOSES
        .try_send(fd)
        .expect("queued closes cannot exceed open VFS descriptors");
}

#[embassy_executor::task]
async fn jobs() {
    loop {
        match embassy_futures::select::select(CLOSES.receive(), JOBS.receive()).await {
            embassy_futures::select::Either::First(fd) => {
                let _ = fs::global::with(|vfs| vfs.close(fd));
            }
            embassy_futures::select::Either::Second(job) => {
                let _performance = crate::platform::runtime::frequency::device::performance();
                job();
                // A producer may enqueue its next block as soon as this job
                // signals its result. Poll USB/control tasks between blocks.
                embassy_futures::yield_now().await;
            }
        }
    }
}

static VFS_LOCK: fs::global::LockHooks = fs::global::LockHooks {
    context_id: || {
        // RTOS threads on the same core can preempt one another. A core ID
        // would mistake a different thread for recursive VFS entry.
        let thread: usize;
        unsafe { core::arch::asm!("mv {0}, tp", out(reg) thread, options(nomem, nostack)) };
        assert_ne!(thread, 0, "VFS requires a running RTOS thread");
        thread
    },
    wait: || {
        let status: u32;
        unsafe { core::arch::asm!("csrr {0}, mstatus", out(reg) status, options(nomem, nostack)) };
        if !esp_hal::interrupt::RunLevel::current().is_thread() || status & 8 == 0 {
            return false;
        }
        esp_radio_rtos_driver::usleep(1_000);
        true
    },
};

pub async fn start() -> SendSpawner {
    fs::global::set_lock_hooks(&VFS_LOCK);
    // Priority 1 preempts priority 0 services. Native radio workers keep their
    // upstream priorities; the IRQ executors keep their hardware priorities.
    CurrentThreadHandle::get().set_priority(NETWORK_PRIORITY);
    esp_rtos::thread::ThreadSpawner::new(STACK_BYTES)
        .with_name("os_services")
        .with_priority(SERVICES_PRIORITY)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(|| {
            let executor = Box::leak(Box::new(esp_rtos::embassy::Executor::new()));
            executor.run(|spawner| {
                spawner.spawn(jobs().unwrap());
                READY.signal(spawner.make_send());
                log::info!(
                    "services: Core0 priority=0 stack={STACK_BYTES}; radio/input/power priority=1"
                );
            });
        })
        .detach();
    READY.wait().await
}
