//! Placeholder for a foreground EmbedTS application.
use alloc::string::String;

use rs_lvgl_ui::{Align, Color, Key, Size, View};

use crate::apps::registry::AppEntry;
use crate::shell::messages::AppMsg;

use crate::shell::components::page::*;
use crate::shell::pages::launcher::external_key;
use crate::shell::theme::tokens::*;
pub fn app(entry: Option<&AppEntry>) -> View<AppMsg> {
    let (key, title, status) = match entry {
        Some(e) => (
            external_key(&e.app.id),
            e.title.clone(),
            String::from("正在启动…"),
        ),
        None => (
            Key::Named("app-external"),
            String::from("应用"),
            String::from("应用已移除"),
        ),
    };
    rs_lvgl_ui::container()
        .key(key)
        .scrollable(false)
        .background(Color::rgb(0, 0, 0))
        .width(Size::Percent(100))
        .height(Size::Percent(100))
        .child(
            text(title, font_30(), TITLE)
                .key(Key::Named("title"))
                .align(Align::Center)
                .offset(0, -20),
        )
        .child(
            text(status, font_20(), WEAK)
                .key(Key::Named("status"))
                .align(Align::Center)
                .offset(0, 24),
        )
        .child(home_indicator())
}
