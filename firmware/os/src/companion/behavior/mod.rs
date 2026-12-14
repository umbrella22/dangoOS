//! What the character feels and shows: sensors, buttons and touch in, one
//! [`Expression`] and one haptic pattern out.
//!
//! Pure `core` Rust with caller-supplied millisecond timestamps: no hardware,
//! no LVGL, no wall clock. The same code runs in host tests and on the device.
//!
//! - [`affect`]: sensor and button events (shake, magnet, light, presence,
//!   modules, battery) become an expression and a haptic pattern.
//! - [`personality`]: the tap ladder (curious, puzzled, annoyed, angry) with
//!   its noticing delay, hold times and anger cooldown.
//! - [`mood_light`]: the Interaction board LEDs follow the expression.
//! - [`runtime`]: merges both into the expression the screen shows, with a
//!   fixed priority so a touch reaction is not overwritten by ambient noise.

pub mod affect;
pub mod balance;
pub mod business;
pub mod magnet;
pub mod mood_light;
pub mod personality;

pub use crate::companion::runtime::Runtime;

/// Expressions the behavior engines can ask for, including business state.
///
/// `Tired` and `Dying` are battery baselines: they replace the resting face,
/// not a reaction. `Charging` briefly replaces Idle on a rising charge edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expression {
    Idle,
    Sleep,
    Curious,
    Happy,
    Puzzled,
    Confused,
    Surprised,
    Panic,
    Angry,
    Satisfied,
    Listening,
    Thinking,
    Speaking,
    Error,
    /// Low battery.
    Tired,
    /// Critical battery.
    Dying,
    /// Sudden dark: wide eyes, dilated pupils, straining to see.
    Peering,
    /// Sudden bright light: eyes squeezed shut, a paw shading them.
    Dazzled,
    NetworkDisconnected,
    NetworkConnected,
    BluetoothDisconnected,
    BluetoothConnected,
    MusicPlaying,
    Annoyed,
    Charging,
}

impl Expression {
    pub const ALL: [Self; 25] = [
        Self::Idle,
        Self::Sleep,
        Self::Curious,
        Self::Happy,
        Self::Puzzled,
        Self::Confused,
        Self::Surprised,
        Self::Panic,
        Self::Angry,
        Self::Satisfied,
        Self::Listening,
        Self::Thinking,
        Self::Speaking,
        Self::Error,
        Self::Tired,
        Self::Dying,
        Self::Peering,
        Self::Dazzled,
        Self::NetworkDisconnected,
        Self::NetworkConnected,
        Self::BluetoothDisconnected,
        Self::BluetoothConnected,
        Self::MusicPlaying,
        Self::Annoyed,
        Self::Charging,
    ];
}

#[cfg(test)]
mod tests {
    mod affect_events;
    mod ambient_timeline;
    mod keys_buttons;
    mod magnetic_events;
    mod module_events;
    mod personality;
    mod shake_timeline;
    mod sleep_wake;
    mod touch_gestures;
}
