//! Launcher grid and management confirmation.
mod icon;
use alloc::vec::Vec;
use alloc::{string::String, sync::Arc};

use rs_lvgl_ui::{symbol, Align, Color, FlexAlign, ItemAlign, Key, Size, View};

use crate::apps::registry::Registry;
use crate::shell::messages::AppMsg;
use crate::shell::navigation::route::AppId;

use crate::shell::components::page::*;
use crate::shell::theme::tokens::*;
const LETTER_COLORS: [Color; 4] = [
    Color::rgb(0x2E, 0x9E, 0x5B),
    Color::rgb(0xC8, 0x8A, 0x2E),
    Color::rgb(0x8A, 0x4F, 0xD8),
    Color::rgb(0x2E, 0x8E, 0xA8),
];

struct Tile {
    app: AppId,
    icon: &'static str,
    color: Color,
}

const NATIVE_TILES: [Tile; 5] = [
    Tile {
        app: AppId::Settings,
        icon: symbol::SETTINGS,
        color: Color::rgb(0x48, 0x48, 0x4E),
    },
    Tile {
        app: AppId::Sensors,
        icon: symbol::GPS,
        color: BLUE,
    },
    Tile {
        app: AppId::Timer,
        icon: symbol::BELL,
        color: ACCENT,
    },
    Tile {
        app: AppId::Camera,
        icon: symbol::IMAGE,
        color: GREEN,
    },
    Tile {
        app: AppId::EegReplay,
        icon: "EEG",
        color: Color::rgb(20, 98, 115),
    },
];

/// Launcher tiles per row.
const TILES_PER_ROW: usize = 3;
/// Rows that fit without scrolling.
const FIXED_ROWS: usize = 2;
/// Height of the scrolling grid when there are more rows.
const GRID_H: i16 = 330;

/// Reconciler key of an EmbedTS app's tile or page: a hash of its id, so a
/// rescan that moves the app keeps its widgets.
pub fn external_key(id: &str) -> Key {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in id.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    Key::Id(h)
}

/// What a tile shows.
enum TileFace<'a> {
    Symbol(&'static str, Color),
    Icon(&'a Arc<crate::apps::registry::Icon>),
    /// An EmbedTS app without an icon: the first letter of its name.
    Letter(String, Color),
}

fn tile(
    key: Key,
    app: AppId,
    face: TileFace,
    name: &str,
    dim: bool,
    identity: Option<crate::apps::lifecycle::uninstall::Identity>,
) -> View<AppMsg> {
    let square = rs_lvgl_ui::container()
        .key(Key::Named("icon"))
        .scrollable(false)
        // Plain objects are clickable by default; the tap must land on the
        // tile, which owns the click handler.
        .clickable(false);
    let (bg, child) = match face {
        TileFace::Symbol(glyph, color) => (color, text(glyph, font_icon(), TEXT)),
        TileFace::Letter(letter, color) => (color, text(letter, font_30(), TEXT)),
        TileFace::Icon(icon) => (
            BG,
            rs_lvgl_ui::custom(icon::Image::default(), Arc::clone(icon)).clickable(false),
        ),
    };
    let square = square
        .background(bg)
        .radius(28)
        .width(Size::Px(96))
        .height(Size::Px(96))
        .opacity(if dim { 110 } else { 255 })
        .child(child.key(Key::Named("glyph")).align(Align::Center));
    rs_lvgl_ui::column([])
        .key(key)
        .scrollable(false)
        .clickable(true)
        .on_event(move |event| match event {
            rs_lvgl_ui::Event::ShortClicked => Some(
                identity
                    .map(AppMsg::OpenExternal)
                    .unwrap_or(AppMsg::Open(app)),
            ),
            rs_lvgl_ui::Event::LongPressed => identity.map(AppMsg::ManageAsk),
            rs_lvgl_ui::Event::PressLost | rs_lvgl_ui::Event::ScrollBegin => {
                Some(AppMsg::ManageCancel)
            }
            _ => None,
        })
        .width(Size::Px(120))
        .height(Size::Content)
        .gap(8)
        .justify_content(FlexAlign::Start)
        .align_items(ItemAlign::Center)
        .align_content(FlexAlign::Center)
        .child(square)
        .child(
            text(fit_name(name), font_24(), if dim { WEAK } else { TEXT }).key(Key::Named("name")),
        )
}

/// `name` shortened with "…" to fit under a 120 px tile at 24 px.
fn fit_name(name: &str) -> String {
    fit_text(name, 120)
}
pub fn launcher(registry: &Registry) -> View<AppMsg> {
    let mut tiles: Vec<View<AppMsg>> = NATIVE_TILES
        .iter()
        .map(|t| {
            tile(
                Key::Named(t.app.key()),
                t.app,
                if t.app == AppId::EegReplay {
                    TileFace::Letter(t.icon.into(), t.color)
                } else {
                    TileFace::Symbol(t.icon, t.color)
                },
                t.app.title(),
                false,
                None,
            )
        })
        .collect();
    for (i, entry) in registry.apps.iter().enumerate().take(u8::MAX as usize) {
        let face = match &entry.icon {
            Some(icon) => TileFace::Icon(icon),
            None => TileFace::Letter(
                entry
                    .title
                    .chars()
                    .next()
                    .map(String::from)
                    .unwrap_or_default(),
                LETTER_COLORS[i % LETTER_COLORS.len()],
            ),
        };
        tiles.push(tile(
            external_key(&entry.app.id),
            AppId::External(i as u8),
            face,
            &entry.title,
            false,
            crate::apps::lifecycle::uninstall::Identity::new(&entry.app.id, entry.origin),
        ));
    }
    let row_count = tiles.len().div_ceil(TILES_PER_ROW);
    let mut rows = Vec::with_capacity(row_count);
    let mut tiles = tiles.into_iter();
    for r in 0..row_count {
        rows.push(
            rs_lvgl_ui::row([])
                .key(Key::Id(r as u64))
                .scrollable(false)
                .width(Size::Content)
                .height(Size::Content)
                .gap(16)
                .children(tiles.by_ref().take(TILES_PER_ROW)),
        );
    }
    let grid = rs_lvgl_ui::column([]).key(Key::Named("tiles"));
    let grid = if row_count <= FIXED_ROWS {
        grid.scrollable(false)
            .width(Size::Content)
            .height(Size::Content)
            .gap(20)
            .justify_content(FlexAlign::Start)
            .align_items(ItemAlign::Center)
            .align_content(FlexAlign::Center)
            .align(Align::Center)
            .offset(0, 0)
    } else {
        grid.scrollable(true)
            .width(Size::Percent(100))
            .height(Size::Px(GRID_H))
            .gap(20)
            .justify_content(FlexAlign::Start)
            .align_items(ItemAlign::Center)
            .align_content(FlexAlign::Center)
            .align(Align::TopCenter)
            .offset(0, 84)
    };

    rs_lvgl_ui::container()
        .key(Key::Named("launcher"))
        .scrollable(false)
        .background(BG)
        .width(Size::Percent(100))
        .height(Size::Percent(100))
        .child(
            text("应用", font_30(), TITLE)
                .key(Key::Named("title"))
                .align(Align::TopCenter)
                .offset(0, 30),
        )
        .child(grid.children(rows))
        .child(
            text("上滑回到狐狸 · 左缘右滑返回", font_20(), WEAK)
                .key(Key::Named("hint"))
                .align(Align::BottomCenter)
                .offset(0, -44),
        )
        .child(home_indicator())
}

/// Confirmation is keyed separately from the grid. Identity is captured in
/// tile events; neither dialog nor execution relies on a registry index.
pub fn launcher_managed(
    registry: &Registry,
    confirmation: Option<crate::apps::lifecycle::uninstall::Identity>,
    busy: bool,
    toast: Option<&str>,
) -> View<AppMsg> {
    let mut root = launcher(registry);
    if let Some(identity) = confirmation {
        let name = registry
            .find(identity.id())
            .map(|i| registry.apps[i].title.as_str())
            .unwrap_or(identity.id());
        let name = fit_text(name, 232);
        let prompt = if identity.origin == crate::apps::registry::Origin::Data {
            alloc::format!("卸载 {name}？\n应用和数据将删除。\n如有出厂版本，将恢复显示。")
        } else {
            alloc::format!("清除 {name} 数据？\n出厂应用将保留。")
        };
        let dialog = rs_lvgl_ui::column([])
            .key(Key::Named("manage-dialog"))
            .clickable(true)
            .scrollable(false)
            .style(
                card()
                    .width(Size::Px(360))
                    .height(Size::Content)
                    .align(Align::Center)
                    .gap(20),
            )
            .child(text(prompt, font_24(), TEXT).width(Size::Px(320)))
            .child(
                rs_lvgl_ui::container()
                    .clickable(true)
                    .scrollable(false)
                    .style(card().width(Size::Px(300)).height(Size::Px(56)))
                    .key(Key::Named("manage-confirm"))
                    .on_click(AppMsg::ManageConfirm)
                    .child(
                        text("确认", font_24(), TEXT)
                            .align(Align::Center)
                            .clickable(false),
                    ),
            )
            .child(
                rs_lvgl_ui::container()
                    .clickable(true)
                    .scrollable(false)
                    .style(card().width(Size::Px(300)).height(Size::Px(56)))
                    .key(Key::Named("manage-cancel"))
                    .on_click(AppMsg::ManageCancel)
                    .child(
                        text("取消", font_24(), TEXT)
                            .align(Align::Center)
                            .clickable(false),
                    ),
            );
        root = root.child(
            rs_lvgl_ui::container()
                .key(Key::Named("manage-overlay"))
                .clickable(true)
                .scrollable(false)
                .on_click(AppMsg::ManageCancel)
                .background(BG)
                .width(Size::Percent(100))
                .height(Size::Percent(100))
                .align(Align::Center)
                .child(dialog),
        );
    } else if busy || toast.is_some() {
        root = root.child(
            text(
                if busy {
                    "正在处理…"
                } else {
                    toast.unwrap_or("")
                },
                font_24(),
                TEXT,
            )
            .key(Key::Named("manage-toast"))
            .style(card().align(Align::BottomCenter).width(Size::Percent(100))),
        );
    }
    root
}

pub const REMOVED_TOAST: &str = "应用已卸载";
pub const CLEARED_TOAST: &str = "应用数据已清除";

pub const SOURCE_CHANGED_TOAST: &str = "应用来源已变化，请重新确认";
