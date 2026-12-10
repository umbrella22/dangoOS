//! One owner for codec and I2S. File IO runs on the caller's thread; the DMA
//! worker runs on an interrupt executor and never enters VFS or flash writes.
use crate::services::radio::trace::{self, Stage};
use alloc::{format, string::String, sync::Arc, vec::Vec};
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{select, Either};
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    channel::Channel,
    signal::Signal,
};
use embassy_time::{Instant, Timer};
use {
    crate::platform::drivers::audio::codec::Codec, crate::platform::drivers::audio::pcm::Io,
    crate::platform::drivers::audio::pcm::Stream,
};
use {
    crate::services::audio::bluetooth_prefill_frames, crate::services::audio::wav,
    crate::services::audio::Command, crate::services::audio::Format,
    crate::services::audio::PcmQueue, crate::services::audio::Snapshot,
    crate::services::audio::State, crate::services::audio::BLUETOOTH_QUEUE_FRAMES,
};
static INFO: Mutex<CriticalSectionRawMutex, RefCell<Snapshot>> =
    Mutex::new(RefCell::new(Snapshot::new()));
static CHANGED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static STOP_EPOCH: AtomicU32 = AtomicU32::new(0);
static CONTROL: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub fn request_stop() {
    STOP_EPOCH.fetch_add(1, Ordering::AcqRel);
    STOP.store(true, Ordering::Release);
    CONTROL.signal(());
}
static STOPPED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static BT: Mutex<CriticalSectionRawMutex, RefCell<super::Bluetooth>> =
    Mutex::new(RefCell::new(super::Bluetooth::new()));
struct Request {
    format: Format,
    source: Source,
}
struct Tone {
    frequency: u32,
    total: u32,
    at: u32,
    phase: u32,
}

impl Tone {
    const RATE: u32 = 16_000;

    fn fill(&mut self, out: &mut [u8]) -> (usize, bool) {
        let mut count = 0;
        for stereo in out
            .chunks_exact_mut(4)
            .take((self.total - self.at) as usize)
        {
            // Ramp both ends to avoid clicks. The existing output path applies
            // the user volume, mute and speaker ceiling.
            let envelope = self.at.min(self.total - self.at - 1).min(80) as i16;
            let sample = if self.phase < Self::RATE / 2 { 85 } else { -85 } * envelope;
            stereo[..2].copy_from_slice(&sample.to_le_bytes());
            stereo[2..].copy_from_slice(&sample.to_le_bytes());
            self.at += 1;
            self.phase = (self.phase + self.frequency) % Self::RATE;
            count += 4;
        }
        (count, self.at == self.total)
    }
}

enum Source {
    Tone(Tone),
    Voice {
        id: u32,
        filter: crate::services::voice::capture::Downsample,
    },
    Speech(Arc<super::speech::Playback>),
    Wave(super::wave_file::Audio),
    Record {
        data: Vec<u8>,
        frames: u32,
    },
}
impl Request {
    fn recording(&self) -> bool {
        matches!(self.source, Source::Record { .. } | Source::Voice { .. })
    }
    fn complete(self, result: Result<(), &'static str>) {
        match self.source {
            Source::Voice { id, .. } => {
                super::capture::close(id, result.err());
                PENDING.store(false, Ordering::Release);
            }
            Source::Speech(playback) => {
                PENDING.store(false, Ordering::Release);
                playback.complete(result);
            }
            Source::Record { data, .. } => {
                DONE.signal(result.and_then(|()| wav::finish_recording(self.format, data)))
            }
            Source::Tone(_) => PENDING.store(false, Ordering::Release),
            Source::Wave(audio) => {
                DONE.signal(result.and_then(|()| audio.result()).map(|()| Vec::new()))
            }
        }
    }
}
pub fn start_speech(playback: Arc<super::speech::Playback>) -> Result<(), &'static str> {
    // A failed previous stream has already stopped DMA. A new request runs
    // the complete codec setup again, just like local WAV playback.
    if !READY.load(Ordering::Acquire) || crate::services::power::button_task::shutdown_requested() {
        return Err("音频服务未就绪");
    }
    if crate::services::radio::device::classic::state().enabled() {
        return Err("请先关闭蓝牙音频再播放");
    }
    if PENDING.swap(true, Ordering::AcqRel) {
        return Err("音频服务正忙");
    }
    STOP.store(false, Ordering::Release);
    if REQUEST
        .try_send(Request {
            format: Format {
                rate: super::speech::RATE,
                channels: 1,
            },
            source: Source::Speech(playback),
        })
        .is_err()
    {
        PENDING.store(false, Ordering::Release);
        return Err("音频请求队列正忙");
    }
    Ok(())
}
/// Enqueue a short game effect without taking over another audio stream.
pub fn play_tone(frequency: u32, ms: u32) -> bool {
    if !(100..=4000).contains(&frequency)
        || !(10..=250).contains(&ms)
        || !available()
        || crate::services::radio::device::classic::state().enabled()
        || PENDING.swap(true, Ordering::AcqRel)
    {
        return false;
    }
    STOP.store(false, Ordering::Release);
    if REQUEST
        .try_send(Request {
            format: Format {
                rate: Tone::RATE,
                channels: 1,
            },
            source: Source::Tone(Tone {
                frequency,
                total: ms * (Tone::RATE / 1000),
                at: 0,
                phase: 0,
            }),
        })
        .is_err()
    {
        PENDING.store(false, Ordering::Release);
        return false;
    }
    true
}

/// The voice session has initialized its bounded queue before reserving audio.
/// Once queued, only the audio owner releases PENDING after stopping I2S.
pub fn start_voice(id: u32) -> Result<(), &'static str> {
    if !READY.load(Ordering::Acquire) {
        return Err("音频服务未就绪");
    }
    if crate::services::power::button_task::shutdown_requested() {
        return Err("设备正在关机");
    }
    if crate::services::radio::device::classic::state().enabled() {
        return Err("请先关闭蓝牙音频再录音");
    }
    if PENDING.swap(true, Ordering::AcqRel) {
        return Err("音频服务正忙");
    }
    if let Err(e) = super::capture::start(id) {
        PENDING.store(false, Ordering::Release);
        return Err(e);
    }
    STOP.store(false, Ordering::Release);
    if REQUEST
        .try_send(Request {
            format: Format {
                rate: 48_000,
                channels: 1,
            },
            source: Source::Voice {
                id,
                filter: Default::default(),
            },
        })
        .is_err()
    {
        super::capture::close(id, Some("音频请求队列正忙"));
        PENDING.store(false, Ordering::Release);
        return Err("音频请求队列正忙");
    }
    Ok(())
}
static REQUEST: Channel<CriticalSectionRawMutex, Request, 1> = Channel::new();
static DONE: Signal<CriticalSectionRawMutex, Result<Vec<u8>, &'static str>> = Signal::new();
pub fn snapshot() -> Snapshot {
    INFO.lock(|s| *s.borrow())
}
pub fn available() -> bool {
    READY.load(Ordering::Acquire) && snapshot().state != State::Fault
}
fn update(f: impl FnOnce(&mut Snapshot)) {
    INFO.lock(|s| f(&mut s.borrow_mut()));
}
pub fn local_busy() -> bool {
    PENDING.load(Ordering::Acquire)
}
pub fn volume(value: u8) {
    set_volume(value, true);
}
pub fn remote_volume(value: u8) {
    set_volume(value, false);
}
fn set_volume(value: u8, notify_remote: bool) {
    if value <= 100 {
        change_output(|s| s.volume = value);
        if notify_remote {
            crate::services::radio::device::classic::volume_changed();
        }
    }
}
pub fn mute(value: bool) {
    change_output(|s| s.muted = value);
}
pub fn set_output_ceiling(value: super::volume::OutputCeiling) {
    change_output(|s| s.output_ceiling = value);
}
fn change_output(f: impl FnOnce(&mut Snapshot)) {
    update(f);
    CHANGED.store(true, Ordering::Release);
    CONTROL.signal(());
}
async fn apply_output(codec: &mut Codec) -> Result<(), &'static str> {
    let s = snapshot();
    codec.output(s.volume, s.output_ceiling, s.muted).await
}
/// The Classic lifecycle is the sole owner of queue installation and teardown.
pub fn prepare_bluetooth_pcm() -> Result<(), &'static str> {
    let queue =
        PcmQueue::try_new(BLUETOOTH_QUEUE_FRAMES).map_err(|_| "PCM queue allocation failed")?;
    BT.lock(|v| v.borrow_mut().install_queue(queue));
    Ok(())
}
pub fn release_bluetooth_pcm() {
    drop(BT.lock(|v| v.borrow_mut().release_queue()));
}
pub fn bluetooth_format(rate: u32, channels: u8) {
    BT.lock(|v| v.borrow_mut().set_format(rate, channels));
    CONTROL.signal(());
}
pub fn bluetooth_active(on: bool) {
    BT.lock(|v| v.borrow_mut().set_active(on));
    CONTROL.signal(());
}
pub fn bluetooth_pcm(bytes: &[u8]) {
    trace::record(Stage::Packet);
    let (ready, first_accepted) = BT.lock(|v| {
        let mut bt = v.borrow_mut();
        let first = bt.progress.accepted_frames == 0;
        let ready = bt.push(bytes);
        (ready, first && bt.progress.accepted_frames != 0)
    });
    if first_accepted {
        trace::record(Stage::Queued);
    }
    if ready {
        CONTROL.signal(());
    }
}
pub(crate) fn bluetooth_progress() -> (super::BluetoothProgress, usize) {
    BT.lock(|v| {
        let bt = v.borrow();
        (bt.progress, bt.queue.as_ref().map_or(0, PcmQueue::len))
    })
}
pub fn status() -> String {
    let s = snapshot();
    let result = format!("@ok audio-status state={} rate={} volume={} muted={} output_ceiling_db={} tx_frames={} rx_frames={} underruns={} overruns={} peak={} error={}",s.state.name(),s.rate,s.volume,u8::from(s.muted),s.output_ceiling.db(),s.tx_frames,s.rx_frames,s.underruns,s.overruns,s.peak,s.error.unwrap_or("none"));

    result
}
pub async fn quiesce() -> bool {
    if !READY.load(Ordering::Acquire) {
        return false;
    }
    bluetooth_active(false);
    STOPPED.reset();
    request_stop();
    embassy_time::with_timeout(embassy_time::Duration::from_secs(3), STOPPED.wait())
        .await
        .is_ok()
        && snapshot().state == State::Off
}
pub async fn execute(command: Command) -> String {
    match command {
        Command::Status => return status(),
        Command::Volume(v) => {
            volume(v);
            return format!("@ok audio-volume value={v}");
        }
        Command::Mute(v) => {
            mute(v);
            return format!("@ok audio-mute value={}", u8::from(v));
        }
        Command::Stop => {
            return if quiesce().await {
                "@ok audio-stop state=off".into()
            } else {
                "@err audio stop failed".into()
            }
        }
        _ => (),
    }
    if !READY.load(Ordering::Acquire) {
        return "@err audio service starting".into();
    }
    if crate::services::update::boot::device::active()
        || crate::services::update::task::busy()
        || crate::services::power::button_task::shutdown_requested()
    {
        return "@err audio OTA busy".into();
    }
    if crate::services::radio::device::classic::state().enabled() {
        return "@err audio disable Bluetooth before local playback or recording".into();
    }
    let epoch = STOP_EPOCH.load(Ordering::Acquire);
    if PENDING.swap(true, Ordering::AcqRel) {
        return "@err audio busy".into();
    }
    struct Pending;
    impl Drop for Pending {
        fn drop(&mut self) {
            PENDING.store(false, Ordering::Release);
        }
    }
    let _pending = Pending;
    STOP.store(false, Ordering::Release);
    let verb = command.verb();
    let mut save = None;
    let mut reader = None;
    let request = match command {
        Command::Play(path) => {
            use crate::platform::runtime::executors::services;
            let started = Instant::now();
            let opened = services::run(move || {
                fs::global::with(|v| Ok(super::wave_file::open(v, &path, services::close_later)))
            })
            .await;
            let (format, audio, input) = match opened {
                Ok(Ok(opened)) => opened,
                Ok(Err(error)) => return format!("@err audio {error}"),
                Err(_) => return "@err audio WAV read failed".into(),
            };
            reader = Some(input);
            log::info!(
                "audio: WAV prefetch ready ms={}",
                started.elapsed().as_millis()
            );
            Request {
                format,
                source: Source::Wave(audio),
            }
        }
        Command::Record { path, ms } => {
            save = Some(path);
            let frames = 16 * u32::from(ms);
            let data = match wav::recording_buffer(frames as usize * Format::SPEECH.frame_bytes()) {
                Ok(data) => data,
                Err(error) => return format!("@err audio {error}"),
            };
            Request {
                format: Format::SPEECH,
                source: Source::Record { data, frames },
            }
        }

        _ => unreachable!(),
    };
    if crate::services::power::button_task::shutdown_requested() {
        return "@err audio shutdown pending".into();
    }
    DONE.reset();
    if !critical_section::with(|_| {
        STOP_EPOCH.load(Ordering::Acquire) == epoch && REQUEST.try_send(request).is_ok()
    }) {
        return "@err audio cancelled".into();
    }
    let result = if let Some(mut reader) = reader {
        match select(DONE.wait(), reader.prefetch()).await {
            Either::First(result) => result,
            Either::Second(()) => DONE.wait().await,
        }
    } else {
        DONE.wait().await
    };
    match result {
        Ok(data) => {
            if let Some(path) = save {
                let bytes = data.len();
                let owned_path = path.clone();
                let result = crate::platform::runtime::executors::services::run(move || {
                    fs::global::with(|v| {
                        let path = owned_path;
                        let parent = path.rsplit_once('/').unwrap().0;
                        v.create_dir_all(parent)?;
                        let tmp = format!("{path}.tmp");
                        v.write_file(&tmp, &data)?;
                        v.rename(&tmp, &path)
                    })
                })
                .await;
                if result.is_err() {
                    return "@err audio recording save failed".into();
                }
                format!("@ok {verb} bytes={bytes} path={path}")
            } else {
                format!("@ok {verb} complete")
            }
        }
        Err(e) => format!("@err audio {e}"),
    }
}
async fn stop(
    codec: &mut Codec,
    io: &mut Io,
    stream: &mut Option<Stream>,
) -> Result<(), &'static str> {
    codec.amplifier(false);
    if let Some(s) = stream.take() {
        io.stop(s);
    }
    codec.stop().await
}
async fn start(
    codec: &mut Codec,
    io: &mut Io,
    rate: u32,
    output: bool,
    speech: bool,
) -> Result<Stream, &'static str> {
    update(|s| {
        s.state = State::Starting;
        s.rate = rate;
        s.error = None;
    });
    let mut stream = io.start(rate)?;
    // ES8311 initialization needs a running MCLK. Its shared I2C transactions
    // can outlast the DMA ring, especially at 44.1/48 kHz. Keep both directions
    // serviced while configuration waits; otherwise the finite silent priming
    // ring can stop before the first decoded frame reaches it.
    let mut discard = [0u8; 1024];
    let started = Instant::now();
    let mut last_pump = started;
    let mut max_gap_ms = 0;
    let mut primed = 0;
    let result = {
        let configure = async {
            codec.start(rate).await?;
            apply_output(codec).await
        };
        let mut configure = core::pin::pin!(configure);
        loop {
            match select(configure.as_mut(), stream.wait_for_activity()).await {
                Either::First(result) => break result,
                Either::Second(()) => {
                    let now = Instant::now();
                    max_gap_ms = max_gap_ms.max((now - last_pump).as_millis());
                    last_pump = now;
                    primed += stream.fill(|_| 0).1;
                    let _ = stream.receive(&mut discard);
                }
            }
        }
    };
    if let Err(e) = result {
        io.stop(stream);
        let _ = codec.stop().await;
        return Err(e);
    }
    if speech {
        // The codec needs MCLK for setup, but I2S TX uses a finite chain.
        // Start a fresh chain after the shared I2C transactions finish so an
        // exhausted silent priming transfer cannot strand the speech queue.
        log::info!(
            "audio: speech setup ms={} pump_gap_ms={max_gap_ms} primed_frames={primed}",
            started.elapsed().as_millis(),
        );
        io.stop(stream);
        stream = match io.start(rate) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = codec.stop().await;
                return Err(error);
            }
        };
    }
    codec.amplifier(output);
    Ok(stream)
}
// Service both DMA rings even while a codec-control future awaits shared I2C.
fn pump_stream(
    s: &mut Stream,
    local: &mut Option<Request>,
    bt_mode: bool,
    scratch: &mut [u8],
) -> (bool, bool) {
    let mut exhausted = false;
    let (tx, silence) = s.fill(|out| {
        if bt_mode {
            return BT.lock(|b| b.borrow_mut().queue.as_mut().map_or(0, |q| q.pop_into(out)));
        }
        let Some(r) = local.as_mut() else {
            return 0;
        };
        match &mut r.source {
            Source::Tone(tone) => {
                let (bytes, drained) = tone.fill(out);
                exhausted = drained;
                bytes
            }
            Source::Wave(audio) => {
                let (bytes, drained) = audio.fill(out);
                exhausted = drained;
                bytes
            }
            Source::Speech(playback) => {
                let (bytes, drained) = playback.fill(out);
                exhausted = drained;
                bytes
            }
            Source::Record { .. } | Source::Voice { .. } => 0,
        }
    });
    let rx = s.receive(scratch);
    let mut peak = 0u16;
    if let Some(Request {
        source: Source::Record { data, frames, .. },
        ..
    }) = local.as_mut()
    {
        for frame in scratch[..rx].chunks_exact(4) {
            if *frames == 0 {
                break;
            }
            let sample = i16::from_le_bytes([frame[0], frame[1]]);
            peak = peak.max(sample.unsigned_abs());
            data.extend_from_slice(&frame[..2]);
            *frames -= 1;
        }
        exhausted = *frames == 0;
    }
    if let Some(Request {
        source: Source::Voice { id, filter },
        ..
    }) = local.as_mut()
    {
        let n = filter.convert_in_place(&mut scratch[..rx]);
        let result = super::capture::push(*id, &scratch[..n]);
        if let Ok(status) = super::capture::status(*id) {
            exhausted = result.is_err()
                || status.finish
                || status.ms >= crate::services::voice::MAX_RECORDING_MS as u32;
        } else {
            exhausted = true;
        }
    }
    let playback_starved = !exhausted
        && local
            .as_ref()
            .is_some_and(|r| matches!(r.source, Source::Speech(_) | Source::Wave(_)));
    let (drops, first_underrun) = BT.lock(|b| {
        let mut bt = b.borrow_mut();
        let first = bt_mode && silence != 0 && bt.progress.underruns == 0;
        if bt_mode && silence != 0 {
            bt.progress.underruns = bt.progress.underruns.saturating_add(1);
        }
        (bt.drops, first)
    });
    if first_underrun {
        trace::record(Stage::Underrun);
    }
    update(|s| {
        s.tx_frames = s.tx_frames.saturating_add(tx as u32);
        s.rx_frames = s.rx_frames.saturating_add((rx / 4) as u32);
        s.overruns = drops;
        s.peak = peak;
        if (bt_mode || playback_starved) && silence != 0 {
            s.underruns = s.underruns.saturating_add(1);
        }
    });
    (exhausted, tx != 0 || silence != 0 || rx != 0)
}
#[embassy_executor::task]
pub async fn task(
    i2s: esp_hal::peripherals::I2S0<'static>,
    dma: esp_hal::peripherals::DMA_CH0<'static>,
    mclk: esp_hal::peripherals::GPIO54<'static>,
    bclk: esp_hal::peripherals::GPIO37<'static>,
    ws: esp_hal::peripherals::GPIO49<'static>,
    dout: esp_hal::peripherals::GPIO52<'static>,
    din: esp_hal::peripherals::GPIO40<'static>,
    pa: esp_hal::peripherals::GPIO45<'static>,
) {
    let mut io = Io::new(i2s, dma, mclk, bclk, ws, dout, din).expect("audio I2S initialization");
    let mut codec = Codec::new(pa);

    READY.store(true, Ordering::Release);
    let mut stream = None;
    let mut local: Option<Request> = None;
    let mut bt_epoch = 0;
    let mut bt_mode = false;
    let mut scratch = alloc::vec![0u8; 2048];
    let mut last_progress = Instant::now();
    let mut configured = false;
    loop {
        if crate::services::power::button_task::low_battery_requested() {
            if stream.is_some() || configured {
                let _ = stop(&mut codec, &mut io, &mut stream).await;
                configured = false;
            }
            if let Some(r) = local.take() {
                r.complete(Err("low battery shutdown"));
            }
            if let Ok(r) = REQUEST.try_receive() {
                r.complete(Err("low battery shutdown"));
            }
            bt_mode = false;
            update(|s| {
                s.state = State::Off;
                s.rate = 0;
                s.error = None;
            });
            STOPPED.signal(());
            select(REQUEST.ready_to_receive(), CONTROL.wait()).await;
            continue;
        }
        if STOP.swap(false, Ordering::AcqRel) {
            let stopped = local.take();
            let queued = REQUEST.try_receive().ok();
            let result = if stream.is_some() || configured {
                stop(&mut codec, &mut io, &mut stream).await
            } else {
                Ok(())
            };
            if let Some(r) = stopped {
                r.complete(Err("cancelled"));
            }
            if let Some(r) = queued {
                r.complete(Err("cancelled"));
            }
            configured = false;
            bt_mode = false;
            update(|s| {
                s.state = if result.is_ok() {
                    State::Off
                } else {
                    State::Fault
                };
                s.rate = 0;
                s.error = result.err();
            });
            STOPPED.signal(());
        }
        if stream.is_none() {
            if let Ok(r) = REQUEST.try_receive() {
                local = Some(r);
            }
            let target = BT.lock(|s| {
                let s = s.borrow();
                (
                    s.epoch,
                    s.active,
                    s.format,
                    s.queue.as_ref().map_or(0, PcmQueue::len),
                )
            });
            let next = local.as_ref().map(|r| r.format.rate).or_else(|| {
                if target.1 {
                    target
                        .2
                        .filter(|f| target.3 >= bluetooth_prefill_frames(*f))
                        .map(|f| f.rate)
                } else {
                    None
                }
            });
            if let Some(rate) = next {
                bt_mode = local.is_none();
                bt_epoch = target.0;
                let recording = local.as_ref().is_some_and(Request::recording);
                let output = !recording;
                let speech = local
                    .as_ref()
                    .is_some_and(|r| matches!(r.source, Source::Speech(_)));
                match start(&mut codec, &mut io, rate, output, speech).await {
                    Ok(mut s) => {
                        if recording {
                            // The ADC and RX ring have been running throughout
                            // codec setup. Discard startup/ramp samples before
                            // exposing a recording, while continuing to feed TX.
                            let settled = Instant::now() + embassy_time::Duration::from_millis(200);
                            while Instant::now() < settled {
                                s.fill(|_| 0);
                                let _ = s.receive(&mut scratch);
                                Timer::after_millis(2).await;
                            }
                        }

                        if let Some(Request {
                            source: Source::Voice { id, .. },
                            ..
                        }) = local.as_ref()
                        {
                            super::capture::ready(*id);
                        }
                        if bt_mode {
                            trace::record(Stage::Playing);
                            BT.lock(|b| {
                                let mut bt = b.borrow_mut();
                                bt.progress.starts = bt.progress.starts.saturating_add(1);
                            });
                        }
                        stream = Some(s);
                        configured = true;
                        last_progress = Instant::now();
                        update(|s| {
                            s.state = if recording {
                                State::Recording
                            } else {
                                State::Playing
                            }
                        });
                    }
                    Err(e) => {
                        codec.amplifier(false);
                        let _ = stop(&mut codec, &mut io, &mut stream).await;
                        if let Some(r) = local.take() {
                            r.complete(Err(e));
                        }
                        if bt_mode {
                            bluetooth_active(false);
                        }
                        update(|s| {
                            s.state = State::Fault;
                            s.error = Some(e);
                        });
                    }
                }
            }
        }
        if let Some(s) = stream.as_mut() {
            let changed = BT.lock(|b| {
                let b = b.borrow();
                bt_mode && (!b.active || b.epoch != bt_epoch)
            });
            if changed {
                let r = stop(&mut codec, &mut io, &mut stream).await;
                configured = false;
                update(|s| {
                    s.state = if r.is_ok() { State::Off } else { State::Fault };
                    s.error = r.err();
                });
                continue;
            }
            let (exhausted, progress) = pump_stream(s, &mut local, bt_mode, &mut scratch);
            if progress {
                last_progress = Instant::now();
            }
            let timeout = last_progress.elapsed().as_millis() > 250;
            if exhausted || timeout {
                if timeout {
                    log::error!("audio: I2S progress timeout");
                }
                // Drain the final TX descriptors before stopping the amplifier.
                if exhausted && !local.as_ref().is_some_and(Request::recording) {
                    let drain_until = Instant::now()
                        + embassy_time::Duration::from_millis(
                            Stream::tx_buffer_ms(snapshot().rate) + 12,
                        );
                    while Instant::now() < drain_until {
                        s.wait_for_activity().await;
                        s.fill(|_| 0);
                        let _ = s.receive(&mut scratch);
                    }
                }
                let result = stop(&mut codec, &mut io, &mut stream).await;
                configured = false;
                let result = if timeout {
                    Err("I2S progress timeout")
                } else {
                    result
                };
                if let Some(r) = local.take() {
                    r.complete(result);
                }
                if timeout && bt_mode {
                    bluetooth_active(false);
                }
                update(|s| {
                    s.state = if result.is_ok() {
                        State::Off
                    } else {
                        State::Fault
                    };
                    s.error = result.err();
                    s.rate = 0;
                });
            }
        }
        if CHANGED.swap(false, Ordering::AcqRel) && stream.is_some() {
            let r = {
                let configure = apply_output(&mut codec);
                let mut configure = core::pin::pin!(configure);
                loop {
                    match select(configure.as_mut(), Timer::after_millis(2)).await {
                        Either::First(result) => break result,
                        Either::Second(()) => {
                            if let Some(s) = stream.as_mut() {
                                let (_, progress) =
                                    pump_stream(s, &mut local, bt_mode, &mut scratch);
                                if progress {
                                    last_progress = Instant::now();
                                }
                            }
                        }
                    }
                }
            };
            if let Err(e) = r {
                codec.amplifier(false);
                STOP.store(true, Ordering::Release);
                update(|s| s.error = Some(e));
            }
        }
        if let Some(s) = stream.as_mut() {
            s.wait_for_activity().await;
        } else {
            select(REQUEST.ready_to_receive(), CONTROL.wait()).await;
        }
    }
}
