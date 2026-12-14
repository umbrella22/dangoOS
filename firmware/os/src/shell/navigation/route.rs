//! Logical routes. EmbedTS identities are stable across registry rescans; indices
//! are resolved only when constructing a launcher or foreground page.
use super::gesture::SystemGesture;
use crate::apps::{lifecycle::uninstall::Identity, registry::Registry};
use crate::shell::pages::settings::model::Page as SettingsPage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Home,
    Launcher,
    Settings(SettingsPage),
    Sensors,
    EegReplay,
    Timer,
    Camera,
    Voice,
    External(Identity),
    UnavailableExternal,
}
impl Route {
    pub fn page(self, registry: &Registry) -> Page {
        match self {
            Self::Home => Page::Home,
            Self::Launcher => Page::Launcher,
            Self::Settings(_) => Page::App(AppId::Settings),
            Self::Sensors => Page::App(AppId::Sensors),
            Self::EegReplay => Page::App(AppId::EegReplay),
            Self::Timer => Page::App(AppId::Timer),
            Self::Camera => Page::App(AppId::Camera),
            Self::Voice => Page::App(AppId::Voice),
            // Running/reload follows the stable id, including a valid data
            // override. Launcher and management check the captured origin.
            Self::External(identity) => Page::App(AppId::External(
                registry
                    .find(identity.id())
                    .map_or(u8::MAX, |index| index as u8),
            )),
            Self::UnavailableExternal => Page::App(AppId::External(u8::MAX)),
        }
    }
    pub fn after(self, gesture: SystemGesture) -> Self {
        match (self, gesture) {
            (Self::Home, SystemGesture::Up) => Self::Launcher,
            (_, SystemGesture::Up) => Self::Home,
            (Self::Home, SystemGesture::Back) => Self::Home,
            (Self::Launcher, SystemGesture::Back) => Self::Home,
            (Self::Settings(page), SystemGesture::Back) if page != SettingsPage::Root => {
                Self::Settings(page.back())
            }
            (_, SystemGesture::Back) => Self::Launcher,
        }
    }
}

/// The apps: the native ones, then the EmbedTS apps of the [`registry`] by their
/// index there (the launcher lists them in that order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppId {
    Settings,
    Sensors,
    EegReplay,
    Timer,
    Camera,
    Voice,
    External(u8),
}

impl AppId {
    /// Launcher entries; the voice page is opened by the dedicated AI key.
    pub const NATIVE: [AppId; 5] = [
        AppId::Settings,
        AppId::Sensors,
        AppId::Timer,
        AppId::Camera,
        AppId::EegReplay,
    ];

    /// Name of a native app under its icon and in the page title.
    pub const fn title(self) -> &'static str {
        match self {
            AppId::Settings => "设置",
            AppId::Sensors => "传感器",
            AppId::Timer => "计时器",
            AppId::Camera => "相机",
            AppId::EegReplay => "EEG",
            AppId::Voice => "语音",
            AppId::External(_) => "EmbedTS",
        }
    }

    /// Stable key of a native app's page for the reconciler.
    pub const fn key(self) -> &'static str {
        match self {
            AppId::Settings => "app-settings",
            AppId::Sensors => "app-sensors",
            AppId::Timer => "app-timer",
            AppId::Camera => "app-camera",
            AppId::EegReplay => "app-eeg",
            AppId::Voice => "app-voice",
            AppId::External(_) => "app-external",
        }
    }

    /// The registry index, for EmbedTS apps.
    pub const fn external_index(self) -> Option<usize> {
        match self {
            AppId::External(i) => Some(i as usize),
            _ => None,
        }
    }
}

/// Which page is on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The fox.
    Home,
    /// The app grid.
    Launcher,
    App(AppId),
}

impl Page {
    /// Where a system gesture leads from this page.
    pub fn after(self, gesture: SystemGesture) -> Page {
        match (self, gesture) {
            (Page::Home, SystemGesture::Up) => Page::Launcher,
            (_, SystemGesture::Up) => Page::Home,
            (Page::App(_), SystemGesture::Back) => Page::Launcher,
            (Page::Launcher, SystemGesture::Back) => Page::Home,
            (Page::Home, SystemGesture::Back) => Page::Home,
        }
    }

    /// Whether LVGL draws this page (everything but the fox).
    pub fn is_lvgl(self) -> bool {
        self != Page::Home
    }
}
