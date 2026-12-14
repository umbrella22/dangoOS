//! The only EmbedTS adapter that knows how this board assigns keys and feedback.
use embedts_device::Service;
#[cfg(any(target_os = "none", test))]
use embedts_device::{Battery, Button};

pub(super) const SERVICES: &[Service] = &[
    Service::Touch,
    Service::Motion,
    Service::Button,
    Service::Tone,
    Service::Feedback,
    Service::Battery,
];

#[cfg(any(target_os = "none", test))]
fn gauge(hw: &app_host::HardwareSnapshot) -> Battery {
    if hw.valid & 32 == 0 {
        return Battery::default();
    }
    Battery {
        valid: true,
        percent: hw.soc,
        millivolts: hw.voltage_mv,
        milliamps: hw.current_ma,
        charging: hw.charging != 0,
    }
}
#[cfg(any(target_os = "none", test))]
fn pressed(ready: bool, levels: [u32; 2], key: Button) -> bool {
    let index = match key {
        Button::Primary | Button::Left => 0,
        Button::Secondary | Button::Right => 1,
    };
    ready && levels[index] != 0
}
#[cfg(target_os = "none")]
pub(super) struct Peripherals {
    pub live: u32,
    pub peak: u32,
}
#[cfg(target_os = "none")]
impl embedts_device::Device for Peripherals {
    const SERVICES: &'static [Service] = SERVICES;
    async fn touch(&self, ms: u32) -> Option<embedts_device::Touch> {
        Some(super::motion::touch(ms).await)
    }
    async fn motion(&self, ms: u32) -> Option<embedts_device::Motion> {
        Some(super::motion::read(ms, self.live, self.peak).await)
    }
    fn button(&self, key: Button) -> Option<bool> {
        Some(match key {
            Button::Primary | Button::Secondary => {
                let onboard = crate::services::power::button_task::snapshot();
                pressed(onboard.ready != 0, onboard.pressed, key)
            }
            Button::Left | Button::Right => crate::services::input::sensors::sample(|hw| {
                pressed(hw.valid & 64 != 0, hw.button_pressed, key)
            })
            .unwrap_or(false),
        })
    }
    fn battery(&self) -> Option<Battery> {
        Some(crate::services::input::sensors::sample(gauge).unwrap_or_default())
    }
    fn tone(&self, hz: u16, ms: u16) -> Option<bool> {
        Some(crate::services::audio::task::play_tone(
            hz.into(),
            ms.into(),
        ))
    }
    fn feedback(&self) -> Option<bool> {
        use crate::apps::host_device::hardware_request;
        use app_host::{HapticPreset, HardwareRequest};
        let lights = hardware_request(HardwareRequest::LedFrame([[24, 12, 0]; 6]));
        let haptic = hardware_request(HardwareRequest::Haptic(HapticPreset::Satisfied));
        Some(lights.is_ok() || haptic.is_ok())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logical_keys_require_fresh_levels_and_gauge_keeps_signed_current() {
        for (key, down) in [
            (Button::Primary, true),
            (Button::Secondary, false),
            (Button::Left, true),
            (Button::Right, false),
        ] {
            assert!(!pressed(false, [1, 0], key));
            assert_eq!(pressed(true, [1, 0], key), down);
        }
        let mut hw = app_host::HardwareSnapshot {
            soc: 51,
            current_ma: -110,
            ..Default::default()
        };
        assert!(!gauge(&hw).valid);
        hw.valid = 32;
        assert_eq!((gauge(&hw).percent, gauge(&hw).milliamps), (51, -110));
    }
}
