//! Engine-independent device snapshots and output routing.
use app_host::esp_err;
pub fn hardware_snapshot() -> app_host::HardwareSnapshot {
    let mut snapshot = crate::services::input::sensors::hardware_snapshot();
    snapshot.onboard = crate::services::power::button_task::snapshot();
    snapshot.led_generation = crate::services::feedback::lights::generation();
    if crate::services::feedback::haptic::available() {
        snapshot.available |= 32;
    } else {
        snapshot.available &= !32;
    }
    if crate::services::feedback::lights::available() {
        snapshot.available |= 16;
    } else {
        snapshot.available &= !16;
    }
    snapshot
}

pub fn hardware_request(request: app_host::HardwareRequest) -> Result<(), i32> {
    use crate::companion::behavior::affect::HapticPattern;
    use app_host::{HapticPreset, HardwareRequest};
    match request {
        HardwareRequest::Haptic(preset) => {
            if !crate::services::feedback::haptic::available() {
                return Err(esp_err::NOT_SUPPORTED);
            }
            if !crate::services::feedback::haptic::enabled() {
                return Err(esp_err::INVALID_STATE);
            }
            let pattern = match preset {
                HapticPreset::Panic => HapticPattern::Panic,
                HapticPreset::Angry => HapticPattern::Angry,
                HapticPreset::Surprised => HapticPattern::Surprised,
                HapticPreset::Puzzled => HapticPattern::Puzzled,
                HapticPreset::Happy => HapticPattern::Happy,
                HapticPreset::Satisfied => HapticPattern::Satisfied,
                HapticPreset::Confused => HapticPattern::Confused,
                HapticPreset::Listening => HapticPattern::Listening,
                HapticPreset::Thinking => HapticPattern::Thinking,
                HapticPreset::Error => HapticPattern::Error,
                HapticPreset::ModuleInsert => HapticPattern::ModuleInsert,
                HapticPreset::ModuleRemove => HapticPattern::ModuleRemove,
                HapticPreset::MagneticContact => HapticPattern::MagneticContact,
            };
            if crate::services::feedback::haptic::play(pattern) {
                Ok(())
            } else {
                Err(esp_err::INVALID_STATE)
            }
        }
        HardwareRequest::LedFrame(frame) => crate::services::feedback::lights::app_frame(frame),
        HardwareRequest::LedRelease => {
            crate::services::feedback::lights::app_release();
            Ok(())
        }
    }
}
