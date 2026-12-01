//! Recording controls and progress for the companion voice turn.
use crate::{
    services::voice::{Phase, Snapshot},
    shell::{components::page::*, messages::AppMsg, theme::tokens::*},
};
use alloc::format;
use rs_lvgl_ui::{Align, Key, Size, Style, TextAlign, View};

fn button(key: &'static str, label: &'static str, msg: AppMsg, primary: bool) -> View<AppMsg> {
    rs_lvgl_ui::button(label)
        .key(Key::Named(key))
        .scrollable(false)
        .on_click(msg)
        .style(
            Style::plain()
                .background(if primary { ACCENT } else { CARD_HI })
                .radius(25)
                .width(Size::Px(156))
                .height(Size::Px(50))
                .font(font_20())
                .text_color(TEXT),
        )
}
pub fn view(model: &Snapshot) -> View<AppMsg> {
    let status = match model.phase {
        Phase::Idle => "按 AI 键开始",
        Phase::Preparing => "正在准备…",
        Phase::Listening => "正在录音，再按 AI 键发送",
        Phase::Transcribing => "正在识别…",
        Phase::Replying => "正在回复…",
        Phase::Speaking => "正在播放…",
        Phase::Done => "回复完成",
        Phase::Cancelled => "已取消",
        Phase::Error => "本次对话未完成",
    };
    let (primary, action) = match model.phase {
        Phase::Listening => ("结束并发送", AppMsg::VoiceToggle),
        Phase::Preparing | Phase::Transcribing | Phase::Replying | Phase::Speaking => {
            ("取消", AppMsg::VoiceCancel)
        }
        _ => ("开始录音", AppMsg::VoiceToggle),
    };
    let mut controls = rs_lvgl_ui::row([])
        .key(Key::Named("controls"))
        .scrollable(false)
        .width(Size::Content)
        .height(Size::Content)
        .align(Align::TopCenter)
        .offset(0, 378)
        .gap(12)
        .child(button("primary", primary, action, true));
    if model.phase == Phase::Listening {
        controls = controls.child(button("cancel", "取消", AppMsg::VoiceCancel, false));
    }
    let body = rs_lvgl_ui::container()
        .scrollable(false)
        .width(Size::Percent(100))
        .height(Size::Percent(100))
        .child(
            text(
                format!(
                    "{}  {}.{}s",
                    status,
                    model.recorded_ms / 1000,
                    model.recorded_ms % 1000 / 100
                ),
                font_20(),
                MUTED,
            )
            .key(Key::Named("status"))
            .width(Size::Px(400))
            .text_align(TextAlign::Center)
            .align(Align::TopCenter)
            .offset(0, 84),
        )
        // Replies and errors are spoken or shown by the companion, not as text;
        // dynamic service strings are outside the HUB glyph subset.
        .child(
            text_static(
                "再按一次 AI 键发送，双击取消。\n每次最多录音 60 秒。",
                font_20(),
                MUTED,
            )
            .key(Key::Named("hint"))
            .width(Size::Px(360))
            .text_align(TextAlign::Center)
            .align(Align::TopCenter)
            .offset(0, 156),
        )
        .child(controls);
    page("app-voice", "语音", body)
}
