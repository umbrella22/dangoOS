//! Bounded display damage, preserving separated native flush regions.
use super::geometry::{DirtyRect, HEIGHT, WIDTH};

// Bound metadata and IRQ stack usage. Overflow coalesces to a covering rectangle.
const CAPACITY: usize = 16;
pub const FULL: DirtyRect = DirtyRect {
    x0: 0,
    y0: 0,
    x1: WIDTH as u16 - 1,
    y1: HEIGHT as u16 - 1,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    regions: [DirtyRect; CAPACITY],
    len: usize,
}

impl Default for Damage {
    fn default() -> Self {
        Self::new()
    }
}

impl Damage {
    pub const fn new() -> Self {
        Self {
            regions: [DirtyRect::EMPTY; CAPACITY],
            len: 0,
        }
    }
    pub fn full() -> Self {
        Self::from(FULL)
    }
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
    pub fn regions(&self) -> &[DirtyRect] {
        &self.regions[..self.len]
    }
    /// Only the first visible, small change following a touch may bypass TE.
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn take_response(&self, until: &mut Option<u64>, now: u64) -> bool {
        !self.is_empty()
            && until.take().is_some_and(|end| now <= end)
            && self.pixels() <= WIDTH * HEIGHT / 8
    }
    pub fn pixels(&self) -> usize {
        self.regions().iter().map(|r| r.width() * r.height()).sum()
    }
    pub fn is_full(&self) -> bool {
        self.regions() == [FULL]
    }

    pub fn add(&mut self, mut rect: DirtyRect) {
        if rect.is_empty() {
            return;
        }
        assert!(rect.is_valid(), "damage outside display");
        // Include initialized unchanged shadow pixels for legal panel windows.
        rect = rect.covering_panel_window();
        let mut i = 0;
        while i < self.len {
            let previous = self.regions[i];
            let joined = previous.union(rect);
            // Merge when this sends no more pixels than separate windows.
            if joined.width() * joined.height()
                <= previous.width() * previous.height() + rect.width() * rect.height()
            {
                rect = joined;
                self.len -= 1;
                self.regions[i] = self.regions[self.len];
                i = 0;
            } else {
                i += 1
            }
        }
        if self.len == CAPACITY {
            for old in self.regions() {
                rect = rect.union(*old)
            }
            self.len = 0;
        }
        self.regions[self.len] = rect;
        self.len += 1;
    }

    /// Include changes from a publication that never reached the panel.
    pub fn merge(&mut self, other: Self) {
        for rect in other.regions() {
            self.add(*rect)
        }
    }
}

impl From<DirtyRect> for Damage {
    fn from(rect: DirtyRect) -> Self {
        let mut damage = Self::new();
        damage.add(rect);
        damage
    }
}

/// Do not charge every frame a 30 ms timeout if panel TE is absent. Three
/// consecutive misses allow a short free-running interval; probe again even
/// when the panel is continuously busy. Standby resets this policy.
#[cfg(any(test, target_os = "none"))]
#[derive(Default)]
pub(super) struct TeSync {
    misses: u8,
    retry_ms: u64,
}
#[cfg(any(test, target_os = "none"))]
impl TeSync {
    pub fn should_wait(&self, now_ms: u64) -> bool {
        now_ms >= self.retry_ms
    }
    pub fn record(&mut self, edge: bool, now_ms: u64) {
        if edge {
            *self = Self::default();
        } else {
            self.misses = self.misses.saturating_add(1);
            if self.misses >= 3 {
                self.retry_ms = now_ms.saturating_add(250);
            }
        }
    }
}
#[cfg(test)]
#[test]
fn missing_te_backs_off_and_rearms_on_recovery() {
    let mut sync = TeSync::default();
    for time in [30, 60, 90] {
        assert!(sync.should_wait(time));
        sync.record(false, time);
    }
    assert!(!sync.should_wait(339));
    assert!(sync.should_wait(340));
    sync.record(true, 341);
    sync.record(false, 371);
    assert!(sync.should_wait(372));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn point(x: u16, y: u16) -> DirtyRect {
        DirtyRect {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        }
    }

    #[test]
    fn distant_controls_stay_local_and_edges_expand_to_panel_columns() {
        let mut d = Damage::from(point(1, 1));
        d.add(point(479, 479));
        assert_eq!(d.regions().len(), 2);
        assert_eq!(d.pixels(), 16);
        assert_eq!(
            d.regions()[0],
            DirtyRect {
                x0: 0,
                y0: 0,
                x1: 3,
                y1: 1
            }
        );
        assert_eq!(
            d.regions()[1],
            DirtyRect {
                x0: 476,
                y0: 478,
                x1: 479,
                y1: 479
            }
        );
    }

    #[test]
    fn adjacent_bands_merge_and_replaced_publications_retain_every_change() {
        let mut a = Damage::from(DirtyRect {
            x0: 0,
            y0: 0,
            x1: 479,
            y1: 23,
        });
        a.add(DirtyRect {
            x0: 0,
            y0: 24,
            x1: 479,
            y1: 47,
        });
        assert_eq!(
            a.regions(),
            &[DirtyRect {
                x0: 0,
                y0: 0,
                x1: 479,
                y1: 47
            }]
        );
        a.merge(Damage::from(point(479, 479)));
        assert_eq!(a.regions().len(), 2);
        a.merge(Damage::full());
        assert!(a.is_full());
    }

    #[test]
    fn metadata_overflow_still_covers_every_changed_pixel() {
        let mut d = Damage::new();
        for i in 0..50 {
            d.add(point(i * 8, i * 8))
        }
        for i in 0..50 {
            assert!(d
                .regions()
                .iter()
                .any(|r| r.x0 <= i * 8 && r.x1 >= i * 8 && r.y0 <= i * 8 && r.y1 >= i * 8));
        }
        assert!(d.regions().len() <= CAPACITY);
    }
}

#[test]
fn touch_response_is_local_bounded_and_one_shot() {
    let small = Damage::from(DirtyRect {
        x0: 20,
        x1: 28,
        y0: 30,
        y1: 36,
    });
    let mut deadline = Some(55);
    assert!(!Damage::new().take_response(&mut deadline, 10));
    assert!(small.take_response(&mut deadline, 55));
    assert!(!small.take_response(&mut deadline, 55));
    assert!(!small.take_response(&mut Some(55), 56));
    assert!(!Damage::full().take_response(&mut Some(55), 50));
}
