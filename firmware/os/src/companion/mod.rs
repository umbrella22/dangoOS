//! companion functionality.

pub mod behavior;
pub mod render;
pub mod runtime;
pub mod skins;
pub mod status;
pub mod widget;

#[cfg(any(target_os = "none", test))]
use crate::services::display::damage::Damage;
use crate::services::display::geometry::DirtyRect;

/// The character covers these pixels against black, with link icons drawn last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HomeFrame {
    character: DirtyRect,
    icons: Option<status::Icons>,
}

/// The Home image the panel actually finished displaying.
#[cfg(any(target_os = "none", test))]
#[derive(Default)]
pub(crate) struct HomePanel(Option<HomeFrame>);

#[cfg(any(target_os = "none", test))]
impl HomePanel {
    /// The previous lease may have been dropped long ago. Its bounds suffice to
    /// erase the old silhouette from the new, fully composed frame.
    pub(crate) fn damage(&self, next: Option<HomeFrame>, restore: bool) -> Damage {
        let (Some(previous), Some(next), false) = (self.0, next, restore) else {
            return Damage::full();
        };
        let mut damage = Damage::from(previous.character);
        damage.add(next.character);
        if next.icons != previous.icons {
            damage.add(status::BOUNDS);
        }
        damage
    }

    pub(crate) fn finished(&mut self, frame: Option<HomeFrame>, completed: bool) {
        self.0 = if completed { frame } else { None };
    }
}

#[cfg(test)]
mod home_upload_tests;
