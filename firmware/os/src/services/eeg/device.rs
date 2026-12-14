//! Acquisition and presentation share absolute sample deadlines on Core0.
//! Synchronous NAND I/O and page DSP run on the preemptible services executor.
use super::{
    storage::{self, File, BLOCK},
    *,
};
use crate::platform::runtime::{executors::services, frequency, time::now_us};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use core::{cell::RefCell, hint::black_box};
use critical_section::Mutex;
use eeg_dsp::{
    ads1299::{self, FrameAssembler, FRAME_BYTES},
    page::{Input, Output, Pages},
    recording::HEADER_BYTES,
    PayloadCrc,
};
use embassy_futures::select::{select, Either};
use embassy_sync::{
    blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex},
    channel::Channel,
    signal::Signal,
};
use embassy_time::Timer;

static NAV: Mutex<core::cell::Cell<Option<Navigation>>> = Mutex::new(core::cell::Cell::new(None));
pub fn navigate(request: Navigation) {
    critical_section::with(|cs| NAV.borrow(cs).set(Some(request)));
}
pub fn take_navigation() -> Option<Navigation> {
    critical_section::with(|cs| NAV.borrow(cs).take())
}
static REQUEST: Signal<CriticalSectionRawMutex, Option<Config>> = Signal::new();
struct Shared {
    config: Option<Config>,
    run: u32,
    revision: u32,
    latest: Option<Snapshot>,
    last: Option<(Config, Snapshot)>,
    paused_at: Option<u64>,
    held_us: u64,
    panel: Histogram<1000, 256>,
    window_to_panel: Histogram<10_000, 320>,
    painted: u32,
    retry: bool,
}
static STATE: Mutex<RefCell<Shared>> = Mutex::new(RefCell::new(Shared {
    config: None,
    run: 0,
    revision: 0,
    latest: None,
    last: None,
    paused_at: None,
    held_us: 0,
    panel: Histogram::new(),
    window_to_panel: Histogram::new(),
    painted: 0,
    retry: false,
}));
fn state<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow(cs).borrow_mut()))
}
pub fn configure(config: Option<Config>, paused: bool) {
    let changed = state(|s| {
        let changed = config != s.config;
        if changed {
            s.run = s.run.wrapping_add(1);
            s.config = config;
            s.latest = None;
            s.held_us = 0;
            s.paused_at = None;
        }
        if config.is_some() {
            match (paused, s.paused_at) {
                (true, None) => s.paused_at = Some(now_us()),
                (false, Some(at)) => {
                    s.held_us += now_us() - at;
                    s.paused_at = None;
                }
                _ => {}
            }
        }
        changed
    });
    if changed {
        REQUEST.signal(config);
    }
}
fn logical_time() -> (u64, bool) {
    state(|s| {
        (
            s.paused_at.unwrap_or_else(now_us).saturating_sub(s.held_us),
            s.paused_at.is_some(),
        )
    })
}
async fn until(deadline: u64) {
    loop {
        let (now, paused) = logical_time();
        if !paused && now >= deadline {
            return;
        }
        Timer::after_micros(if paused { 25_000 } else { deadline - now }).await;
    }
}
pub fn snapshot_after(revision: u32) -> Option<Snapshot> {
    state(|s| s.latest.filter(|x| x.revision != revision))
}
pub fn take_retry() -> bool {
    state(|s| core::mem::take(&mut s.retry))
}
pub fn painted(stamp: Stamp, success: bool, at_us: u64) {
    state(|s| {
        if s.run != stamp.run || stamp.window <= s.painted {
            return;
        }
        let Some(view) = s.latest.as_mut() else {
            return;
        };
        if !success {
            view.stats.panel_errors += 1;
            s.retry = true;
            return;
        }
        view.stats.merged += stamp.window - s.painted - 1;
        s.painted = stamp.window;
        s.panel
            .record(at_us.saturating_sub(stamp.at_us).min(u32::MAX as u64) as u32);
        view.stats.panel = s.panel.timing();
        if let Some(due) = stamp.window_due_us {
            let sample_clock = s.paused_at.unwrap_or(at_us).saturating_sub(s.held_us);
            s.window_to_panel
                .record(sample_clock.saturating_sub(due).min(u32::MAX as u64) as u32);
            view.stats.window_to_panel = s.window_to_panel.timing();
        }
    });
}
fn update(run: u32, f: impl FnOnce(&mut Snapshot), redraw: bool) {
    state(|s| {
        if s.run != run {
            return;
        }
        if let Some(view) = s.latest.as_mut() {
            f(view);
            if redraw {
                s.revision = s.revision.wrapping_add(1);
                view.revision = s.revision;
            }
        }
    });
}

pub fn status(last: bool) -> String {
    let data = state(|s| if last { s.last } else { s.config.zip(s.latest) });
    let Some((cfg, v)) = data else {
        return "@ok eeg idle".into();
    };
    let m = v.stats;
    // P50/P95/P99/max in microseconds, all observations since the pass began.
    let t = |x: Timing| format!("{}/{}/{}/{}", x.p50, x.p95, x.p99, x.max);
    format!(
        concat!(
            "@eeg-data source={:?} mode={:?} phase={:?} run={} segment={} first={} frames={}/{} end={} windows={} lit={}\n",
            "@eeg-rms fp1={:.4} fp2={:.4} late={} env_crc={:08x} badge_crc={:08x} bands_crc={:08x}\n",
            "@eeg-io read_n={} read_us={}\n@eeg-cpu decode_us={} clock_us={}\n",
            "@eeg-dsp pages={} sigma_us={} total_us={}\n@eeg-ui ui_n={} ui_us={} merged={} panel_errors={}\n",
            "@eeg-paced e2e_n={} e2e_us={}\n",
            "@ok eeg crc_us={} lookahead_ms={} ready_age_us={} work_us={}"
        ),
        cfg.source,
        cfg.mode,
        v.phase,
        v.stamp.run,
        v.segment,
        v.first_frame,
        m.acquired,
        v.total,
        v.end_frame,
        v.end_frame / 100,
        v.lit_windows,
        v.rms[0],
        v.rms[1],
        m.late,
        m.envelopes_crc,
        m.badges_crc,
        m.bands_crc,
        m.read.n,
        t(m.read),
        t(m.decode),
        t(m.clock),
        m.dsp.n,
        t(m.sigma),
        t(m.dsp),
        m.panel.n,
        t(m.panel),
        m.merged,
        m.panel_errors,
        m.window_to_panel.n,
        t(m.window_to_panel),
        m.crc_us,
        (v.required_frames - v.end_frame) * 2,
        v.ready_age_us,
        m.work_us
    )
}
type Queue<T, const N: usize> = Channel<NoopRawMutex, T, N>;
type Result<T> = core::result::Result<T, &'static str>;

async fn read_blocks(
    file: Arc<File>,
    len: usize,
    free: &Queue<Vec<u8>, 2>,
    ready: &Queue<Vec<u8>, 1>,
    run: u32,
    expected_crc: u32,
) -> Result<()> {
    let mut io = Box::new(Histogram::<10, 512>::new());
    let mut crc = PayloadCrc::new();
    for offset in (0..len).step_by(BLOCK) {
        let (buf, us) = file
            .block(
                HEADER_BYTES + offset,
                free.receive().await,
                (len - offset).min(BLOCK),
            )
            .await?;
        io.record(us);
        crc.update(&buf);
        if offset + buf.len() == len && crc.clone().finalize() != expected_crc {
            return Err("Playback CRC mismatch");
        }
        let snapshot = io.timing();
        update(run, |v| v.stats.read = snapshot, false);
        ready.send(buf).await;
    }
    Ok(())
}
async fn acquire(
    h: u32,
    mode: Mode,
    origin: u64,
    free: &Queue<Vec<u8>, 2>,
    ready: &Queue<Vec<u8>, 1>,
    pages: &Queue<Option<Input>, 1>,
    run: u32,
) -> Result<()> {
    let mut collector = Pages::new(h);
    let mut assembler = FrameAssembler::default();
    let mut decode = Histogram::<1, 128>::new();
    let mut late = 0;
    let mut acquired = 0;
    let mut remaining = h as usize * FRAME_BYTES;
    while remaining > 0 {
        let block = ready.receive().await;
        remaining -= block.len();
        let mut bytes = block.as_slice();
        while let Some(frame) = assembler.take_frame(&mut bytes) {
            let due = origin + (u64::from(acquired) + 1) * 2000;
            if mode == Mode::Paced {
                until(due).await;
            }
            let start = now_us();
            // Force all eight signed words and status into the measured path.
            let uv = black_box(black_box(ads1299::decode(black_box(&frame))?).eeg_uv());
            let end = now_us();
            decode.record((end - start) as u32);
            acquired += 1;
            if mode == Mode::Paced && logical_time().0 >= due + 2000 {
                late += 1;
            }
            collector.push(uv);
            if acquired % 500 == 0 || acquired == h {
                let time = decode.timing();
                update(
                    run,
                    |v| {
                        v.stats.decode = time;
                        v.stats.late = late;
                        v.stats.acquired = acquired;
                    },
                    mode == Mode::Paced,
                );
            }
            while let Some(page) = collector.take_ready() {
                pages.send(Some(page)).await;
            }
        }
        free.send(block).await;
    }
    assembler.finish()?;
    pages.send(None).await;
    Ok(())
}
struct Analysed {
    page: Output,
    ready_clock: u64,
}
async fn analyse(
    input: &Queue<Option<Input>, 1>,
    output: &Queue<Option<Analysed>, 1>,
    run: u32,
) -> Result<()> {
    let mut dsp = Histogram::<1000, 320>::new();
    let mut sigma = Histogram::<1000, 320>::new();
    while let Some(page) = input.receive().await {
        let (page, sigma_cost, cost) = services::run(move || {
            let start = now_us();
            let mut sigma_cost = 0;
            let result = page.analyse_with_sigma_timer(|| sigma_cost = (now_us() - start) as u32);
            (result, sigma_cost, (now_us() - start) as u32)
        })
        .await;
        let ready_clock = logical_time().0;
        dsp.record(cost);
        sigma.record(sigma_cost);
        let (dsp_stats, sigma_stats) = (dsp.timing(), sigma.timing());
        update(
            run,
            |v| {
                v.stats.dsp = dsp_stats;
                v.stats.sigma = sigma_stats;
            },
            false,
        );
        output
            .send(Some(Analysed {
                page: page?,
                ready_clock,
            }))
            .await;
    }
    output.send(None).await;
    Ok(())
}
async fn present(
    run: u32,
    mode: Mode,
    origin: u64,
    out: &Queue<Option<Analysed>, 1>,
) -> Result<()> {
    let mut play_origin = None;
    let mut fingerprints = eeg_dsp::page::WindowCrc::default();
    while let Some(result) = out.receive().await {
        let base = *play_origin.get_or_insert_with(|| {
            let now = logical_time().0;
            if mode == Mode::Paced {
                now.saturating_sub(200_000)
            } else {
                now
            }
        });
        let count = result.page.windows.len();
        for (i, window) in result.page.windows.into_iter().enumerate() {
            if mode != Mode::Fast {
                until(base + u64::from(window.end_frame) * 2000).await;
            } else {
                until(0).await;
            }
            fingerprints.record(&window);
            let publish = mode != Mode::Fast || i + 1 == count;
            update(
                run,
                |v| {
                    v.append(window, result.page.required_frames);
                    v.ready_age_us = result
                        .ready_clock
                        .saturating_sub(origin + u64::from(window.end_frame) * 2000);
                    if publish {
                        [v.stats.envelopes_crc, v.stats.badges_crc, v.stats.bands_crc] =
                            fingerprints.values();
                        v.stats.work_us = result.ready_clock.saturating_sub(origin);
                        v.stamp = Stamp {
                            run,
                            window: window.end_frame / 100,
                            at_us: now_us(),
                            window_due_us: (mode == Mode::Paced)
                                .then_some(origin + u64::from(window.end_frame) * 2000),
                        };
                    }
                },
                publish,
            );
        }
    }
    Ok(())
}
async fn pass(config: Config, run: u32) -> Result<()> {
    let (file, h, crc_us) = storage::open(config.source).await?;
    let mut baseline = Histogram::<1, 128>::new();
    for _ in 0..256 {
        let a = black_box(now_us());
        baseline.record((black_box(now_us()) - a) as u32);
    }
    let clock = baseline.timing();
    update(
        run,
        |v| {
            v.phase = Phase::Buffering;
            v.total = h.frames;
            v.first_frame = h.first_frame;
            v.segment = h.segment.id;
            v.stats.clock = clock;
            v.stats.crc_us = crc_us;
        },
        true,
    );
    let origin = logical_time().0;
    let (free, ready, pages, out) = (Queue::new(), Queue::new(), Queue::new(), Queue::new());
    for _ in 0..2 {
        free.try_send(vec![0; BLOCK]).unwrap();
    }
    futures_util::future::try_join4(
        read_blocks(
            file,
            h.frames as usize * FRAME_BYTES,
            &free,
            &ready,
            run,
            h.payload_crc32,
        ),
        acquire(h.frames, config.mode, origin, &free, &ready, &pages, run),
        analyse(&pages, &out, run),
        present(run, config.mode, origin, &out),
    )
    .await?;
    update(run, |v| v.phase = Phase::Complete, true);
    Ok(())
}
#[embassy_executor::task]
pub async fn worker() {
    let mut request = REQUEST.wait().await;
    loop {
        let Some(cfg) = request else {
            request = REQUEST.wait().await;
            continue;
        };
        let run = state(|s| {
            s.run = s.run.wrapping_add(1);
            s.revision = s.revision.wrapping_add(1);
            s.painted = 0;
            s.retry = false;
            s.panel = Histogram::new();
            s.window_to_panel = Histogram::new();
            s.latest = Some(Snapshot {
                revision: s.revision,
                stamp: Stamp {
                    run: s.run,
                    ..Default::default()
                },
                ..Default::default()
            });
            s.run
        });
        let playback = async {
            let _clock = frequency::device::performance();
            match Box::pin(pass(cfg, run)).await {
                Ok(()) => {
                    // Keep the final window on-screen and allow its tagged upload to complete.
                    until(logical_time().0 + 1_500_000).await;
                    state(|s| {
                        if s.run == run {
                            s.last = s.config.zip(s.latest);
                        }
                    });
                    for line in status(true).lines() {
                        log::info!("{line}");
                    }
                }
                Err(e) => {
                    update(run, |v| v.phase = Phase::Error(e), true);
                    log::warn!("eeg: {e}");
                    core::future::pending::<()>().await;
                }
            }
        };
        if let Either::First(next) = select(REQUEST.wait(), playback).await {
            request = next;
        }
    }
}
