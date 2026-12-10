//! A completed contact survives between polls even when a tap fits in one frame.
#[derive(Clone, Copy, Default, serde::Serialize)]
pub(super) struct Touch {
    presses: u32,
    releases: u32,
    pressed: bool,
    start_x: i32,
    start_y: i32,
    #[serde(skip)]
    last_x: i32,
    #[serde(skip)]
    last_y: i32,
    #[serde(skip)]
    drag_x: i32,
    #[serde(skip)]
    drag_y: i32,
    end_x: i32,
    end_y: i32,
}

impl Touch {
    #[cfg(target_os = "none")]
    const EMPTY: Self = Self {
        presses: 0,
        releases: 0,
        pressed: false,
        start_x: 0,
        start_y: 0,
        last_x: 0,
        last_y: 0,
        drag_x: 0,
        drag_y: 0,
        end_x: 0,
        end_y: 0,
    };

    fn update(&mut self, x: i32, y: i32, pressed: bool) {
        match (self.pressed, pressed) {
            (false, true) => {
                self.presses = self.presses.wrapping_add(1);
                self.last_x = x;
                self.last_y = y;
                self.drag_x = x;
                self.drag_y = y;
            }
            (true, true) => {
                self.last_x = x;
                self.last_y = y;
            }
            (true, false) => {
                // The release can contain the controller's empty coordinates.
                self.releases = self.releases.wrapping_add(1);
                self.start_x = self.drag_x;
                self.start_y = self.drag_y;
                self.end_x = self.last_x;
                self.end_y = self.last_y;
            }
            (false, false) => {}
        }
        self.pressed = pressed;
    }
}

#[cfg(target_os = "none")]
pub(super) use device::{reset, snapshot, update};

#[cfg(target_os = "none")]
mod device {
    use super::Touch;
    use core::cell::Cell;
    static TOUCH: critical_section::Mutex<Cell<Touch>> =
        critical_section::Mutex::new(Cell::new(Touch::EMPTY));

    pub fn update(x: i32, y: i32, pressed: bool) {
        critical_section::with(|cs| {
            let cell = TOUCH.borrow(cs);
            let mut touch = cell.get();
            touch.update(x, y, pressed);
            cell.set(touch);
        });
    }

    pub fn reset() {
        critical_section::with(|cs| TOUCH.borrow(cs).set(Touch::default()));
    }

    pub(in super::super) fn snapshot() -> Touch {
        critical_section::with(|cs| TOUCH.borrow(cs).get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_swipe_survives_poll_and_following_contact() {
        let mut touch = Touch::default();
        touch.update(40, 100, true);
        touch.update(100, 105, true);
        touch.update(0, 0, false);
        touch.update(50, 20, true);
        assert_eq!(touch.presses, 2);
        assert_eq!(touch.releases, 1);
        assert_eq!((touch.start_x, touch.start_y), (40, 100));
        assert_eq!((touch.end_x, touch.end_y), (100, 105));
    }
}
