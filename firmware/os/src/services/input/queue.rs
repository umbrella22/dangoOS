//! Fixed-capacity multi-producer queue. A reader cannot see a partially
//! reordered FIFO, even when draining concurrently on the other core.
use crate::companion::behavior::affect::{EventKind, SensorEvent};
use core::cell::RefCell;
use critical_section::Mutex;
use heapless::Deque;

pub(crate) const CAPACITY: usize = 64;
pub(crate) struct Queue(Mutex<RefCell<Deque<SensorEvent, CAPACITY>>>);
impl Queue {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(RefCell::new(Deque::new())))
    }
    pub(super) fn push(&self, event: SensorEvent) -> Option<SensorEvent> {
        critical_section::with(|cs| {
            let mut q = self.0.borrow_ref_mut(cs);
            if q.push_back(event).is_ok() {
                return None;
            }
            // Move only the protected prefix. In the common case the oldest
            // sample is already at the front and no elements need moving.
            let Some(index) = q.iter().position(|e| !is_edge(e.kind)) else {
                return Some(event);
            };
            for i in (1..=index).rev() {
                q.swap(i, i - 1);
            }
            let dropped = q.pop_front();
            q.push_back(event).expect("one sample removed");
            dropped
        })
    }
    pub(crate) fn pop(&self) -> Option<SensorEvent> {
        critical_section::with(|cs| self.0.borrow_ref_mut(cs).pop_front())
    }
}

/// Edge events must not be evicted by the overflow policy.
pub(super) fn is_edge(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::TouchPet
            | EventKind::TouchPoke
            | EventKind::Presence(_)
            | EventKind::KeyDown
            | EventKind::KeyUp
            | EventKind::ButtonShort
            | EventKind::ButtonLong
            | EventKind::ButtonDouble
            | EventKind::MagneticApproach
            | EventKind::MagneticContact
            | EventKind::MagneticRelease { .. }
            | EventKind::MagneticWithdraw
            | EventKind::MagneticOrbit
            | EventKind::MagneticEdge { .. }
            | EventKind::ModuleInserted(_)
            | EventKind::ModuleRemoved(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::behavior::affect::EventSource;
    fn event(at_ms: u64, kind: EventKind) -> SensorEvent {
        SensorEvent {
            at_ms,
            kind,
            source: EventSource::KeyLeft,
        }
    }
    #[test]
    fn overflowing_a_wrapped_queue_preserves_every_surviving_event_in_order() {
        let q = Queue::new();
        for i in 0..55 {
            q.push(event(i, EventKind::KeyDown));
            q.pop();
        }
        for i in 0..64 {
            assert_eq!(
                q.push(event(
                    i,
                    match i {
                        0 => EventKind::KeyDown,
                        2 => EventKind::KeyUp,
                        _ => EventKind::LightLevel(0),
                    }
                )),
                None
            );
        }
        assert_eq!(
            q.push(event(64, EventKind::LightLevel(1))).unwrap().at_ms,
            1
        );
        assert_eq!(q.push(event(65, EventKind::KeyDown)).unwrap().at_ms, 3);
        for i in [0, 2].into_iter().chain(4..66) {
            assert_eq!(q.pop().unwrap().at_ms, i);
        }
        assert!(q.pop().is_none());
    }
    #[test]
    fn full_edge_queue_rejects_only_the_incoming_event() {
        let q = Queue::new();
        for i in 0..64 {
            q.push(event(i, EventKind::KeyDown));
        }
        for kind in [EventKind::LightLevel(0), EventKind::KeyUp] {
            assert_eq!(q.push(event(64, kind)), Some(event(64, kind)));
        }
        for i in 0..64 {
            assert_eq!(q.pop().unwrap().at_ms, i);
        }
    }
}
