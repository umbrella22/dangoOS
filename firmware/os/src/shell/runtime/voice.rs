//! Synchronize recording controls and the companion's voice activity.
use super::*;
use crate::companion::behavior::{
    affect::{EventKind, EventSource, SensorEvent},
    Expression,
};
// A failed turn has no text; the companion shows Error briefly instead.
const ERROR_MS: u64 = 4_000;
#[derive(Default)]
pub(super) struct Sync {
    revision: u32,
    last_ms: u64,
    activity: Option<Expression>,
    // The session whose failure was shown and when, so it is shown once.
    error: Option<(u32, u64)>,
}
impl Sync {
    fn set_activity(&mut self, runtime: &mut Runtime, now_ms: u64, activity: Option<Expression>) {
        if activity != self.activity {
            self.activity = activity;
            runtime.on_sensor(SensorEvent {
                at_ms: now_ms,
                source: EventSource::System,
                kind: EventKind::Activity(activity.unwrap_or(Expression::Idle)),
            });
        }
    }
    pub fn poll(
        &mut self,
        app: &mut MosaicoApp,
        ui: &mut Ui<AppMsg>,
        runtime: &mut Runtime,
        now_ms: u64,
    ) {
        use crate::services::voice::{device, Command, Phase};
        if let Some(action) = app.take_voice_action() {
            match action {
                Command::Toggle => {
                    device::toggle();
                }
                Command::Cancel => device::cancel(),
                _ => (),
            }
        }
        // Only Activity(Idle) clears Error, so end it here after its hold.
        if self.activity == Some(Expression::Error)
            && self
                .error
                .is_some_and(|(_, at)| now_ms.saturating_sub(at) >= ERROR_MS)
        {
            self.set_activity(runtime, now_ms, None);
        }
        let revision = device::revision();
        if revision != self.revision && now_ms.saturating_sub(self.last_ms) >= 100 {
            self.revision = revision;
            self.last_ms = now_ms;
            let previous = app.page();
            let snapshot = device::snapshot();
            let activity = match snapshot.phase {
                Phase::Replying => Some(Expression::Thinking),
                Phase::Speaking => Some(Expression::Speaking),
                Phase::Error => match self.error {
                    Some((session, _)) if session == snapshot.session => {
                        self.activity.filter(|a| *a == Expression::Error)
                    }
                    _ => {
                        self.error = Some((snapshot.session, now_ms));
                        Some(Expression::Error)
                    }
                },
                _ => None,
            };
            app.set_voice(snapshot);
            self.set_activity(runtime, now_ms, activity);
            if previous != app.page() || app.page() == Page::App(AppId::Voice) {
                ui.mark_dirty();
            }
        }
    }
}
