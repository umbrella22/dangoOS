//! 480 × 480 Mosaico local replay. The data and plot timestamp share one snapshot.
mod plot;
use crate::{
    services::eeg::{Config, Mode, Phase, Snapshot, Source, Timing},
    shell::{components::page::font_20, messages::AppMsg},
};
use alloc::{format, string::String};
use eeg_dsp::sigma::ALERT_UV_RMS;
use rs_lvgl_ui::{Align, Color, Font, Key, Size, View};
const BG: Color = Color::rgb(8, 13, 21);
const CARD: Color = Color::rgb(16, 25, 38);
const TRACK: Color = Color::rgb(38, 51, 68);
const TEXT: Color = Color::rgb(234, 241, 248);
const MUTED: Color = Color::rgb(151, 171, 191);
const CYAN: Color = Color::rgb(34, 211, 238);
const ORANGE: Color = Color::rgb(251, 146, 60);

fn rect(x: i16, y: i16, w: i16, h: i16, c: Color, r: i16) -> View<AppMsg> {
    rs_lvgl_ui::container()
        .scrollable(false)
        .clickable(false)
        .align(Align::TopLeft)
        .offset(x, y)
        .width(Size::Px(w))
        .height(Size::Px(h))
        .padding(0)
        .border(CARD, 0)
        .radius(r)
        .background(c)
}
fn label(x: i16, y: i16, value: impl Into<String>, color: Color) -> View<AppMsg> {
    rs_lvgl_ui::label(value)
        .font(Font::montserrat_14())
        .text_color(color)
        .clickable(false)
        .align(Align::TopLeft)
        .offset(x, y)
}
fn button(x: i16, w: i16, text: &str, msg: AppMsg) -> View<AppMsg> {
    rect(x, 0, w, 42, TRACK, 10)
        .clickable(true)
        .on_click(msg)
        .child(label(0, 0, text, CYAN).align(Align::Center))
}
fn value(t: Timing, ms: bool) -> String {
    if t.n == 0 {
        return "--".into();
    }
    if ms {
        format!("{:.1} ms", t.p95 as f32 / 1000.0)
    } else {
        format!("{} us", t.p95)
    }
}
pub fn view(s: &Snapshot, cfg: Config, paused: bool) -> View<AppMsg> {
    let state = match s.phase {
        Phase::Checking => "CRC check",
        Phase::Buffering => "Buffering",
        Phase::Playing => "Playing",
        Phase::Complete => "Complete",
        Phase::Error(e) => e,
    };
    let sub = if matches!(s.phase, Phase::Error(_)) {
        String::from(state)
    } else if s.phase == Phase::Buffering && cfg.mode == Mode::Paced {
        format!("Buffering  {:.1} s", s.stats.acquired as f32 / 500.0)
    } else {
        format!(
            "500 SPS   {:.1} / {:.1} s",
            s.end_frame as f32 / 500.0,
            s.total as f32 / 500.0
        )
    };
    let source = button(
        231,
        61,
        match cfg.source {
            Source::Nor => "NOR",
            Source::Nand => "NAND",
        },
        AppMsg::EegSource,
    );
    #[cfg(not(feature = "eeg-demo"))]
    let source = source.clickable(false);
    let header = rect(10, 10, 460, 44, BG, 0)
        .child(button(
            20,
            40,
            "<",
            AppMsg::Gesture(crate::shell::navigation::gesture::SystemGesture::Back),
        ))
        .child(label(65, -1, "EEG 回放", TEXT).font(font_20()))
        .child(label(65, 24, sub, MUTED))
        .child(source)
        .child(button(298, 76, cfg.mode.label(), AppMsg::EegMode))
        .child(button(
            380,
            80,
            if paused { "Resume" } else { "Pause" },
            AppMsg::EegPause,
        ));
    let max = s.points[..s.used]
        .iter()
        .flatten()
        .copied()
        .max()
        .unwrap_or(0) as u32;
    let top = max.max(400).div_ceil(400) * 400;
    let trace = rs_lvgl_ui::custom(
        plot::Plot::default(),
        plot::Trace {
            points: s.points,
            used: s.used,
            top,
        },
    )
    .key(Key::Named("sigma-traces"));
    let channel = |n: usize| {
        if s.used == 0 {
            format!("Fp{} --", n + 1)
        } else {
            format!("Fp{} {:.1}", n + 1, s.rms[n])
        }
    };
    let sigma = rect(10, 62, 460, 188, CARD, 12)
        .child(label(14, 7, "Sigma   11-16 Hz", TEXT))
        .child(label(143, 7, "uV RMS", MUTED))
        .child(
            rect(213, 4, 82, 23, if s.lit { ORANGE } else { TRACK }, 7)
                .child(label(0, 0, "SPINDLE", if s.lit { BG } else { MUTED }).align(Align::Center)),
        )
        .child(label(301, 7, channel(0), CYAN))
        .child(label(380, 7, channel(1), ORANGE))
        .child(trace)
        .child(label(14, 32, format!("{}", top / 10), MUTED))
        .child(label(14, 94, format!("{}", top / 20), MUTED))
        .child(label(14, 157, "0", MUTED));
    let mut bands = rect(10, 258, 460, 134, CARD, 12)
        .child(label(14, 5, "Fp1   Band power", TEXT))
        .child(label(170, 5, format!("uV^2    Seg {}", s.segment), MUTED))
        .child(label(
            335,
            5,
            format!("Gate {:.0} uV", ALERT_UV_RMS),
            ORANGE,
        ));
    let max_power = s
        .bands
        .unwrap_or_default()
        .into_iter()
        .fold(1.0f32, f32::max);
    for (i, name) in ["Delta", "Theta", "Alpha", "Sigma", "Beta"]
        .into_iter()
        .enumerate()
    {
        let y = 28 + i as i16 * 20;
        let c = if i == 3 { ORANGE } else { CYAN };
        let p = s.bands.map(|v| v[i]);
        let width = p.map_or(0, |v| (v / max_power * 274.0) as i16);
        let mut track = rect(80, y + 5, 274, 6, TRACK, 3);
        if width > 0 {
            track = track.child(rect(0, 0, width, 6, c, 3));
        }
        bands = bands
            .child(label(14, y, name, if i == 3 { ORANGE } else { MUTED }))
            .child(track)
            .child(label(
                366,
                y,
                p.map_or_else(|| "--".into(), |n| format!("{n:.1}")),
                TEXT,
            ));
    }
    let m = s.stats;
    let lag = if s.used == 0 {
        "--".into()
    } else {
        format!("{:.1} s", (s.required_frames - s.end_frame) as f32 / 500.0)
    };
    let footer = rect(10, 400, 460, 70, CARD, 12)
        .child(label(14, 4, "Latency  P95", CYAN))
        .child(label(
            157,
            4,
            if cfg.mode == Mode::Paced {
                format!("Late  {}", m.late)
            } else {
                "Late  --".into()
            },
            MUTED,
        ))
        .child(label(
            309,
            4,
            if paused { "Paused" } else { state },
            if matches!(s.phase, Phase::Error(_)) {
                ORANGE
            } else {
                MUTED
            },
        ))
        .child(label(
            14,
            26,
            format!("Decode  {}", value(m.decode, false)),
            TEXT,
        ))
        .child(label(
            157,
            26,
            format!("4K I/O  {}", value(m.read, false)),
            TEXT,
        ))
        .child(label(
            309,
            26,
            format!("UI  {}", value(m.panel, true)),
            TEXT,
        ))
        .child(label(
            14,
            46,
            format!("Sigma/page  {}", value(m.sigma, true)),
            MUTED,
        ))
        .child(label(215, 46, format!("Lookahead  {lag}"), MUTED));
    rect(0, 0, 480, 480, BG, 0)
        .key(Key::Named("app-eeg"))
        .child(header)
        .child(sigma)
        .child(bands)
        .child(footer)
}
