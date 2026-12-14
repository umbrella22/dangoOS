//! Device v1. No HAL, executor, allocator or CPU-specific types on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Touch,
    Motion,
    Button,
    Tone,
    Feedback,
    Battery,
}
impl Service {
    pub const ALL: &'static [Self] = &[
        Self::Touch,
        Self::Motion,
        Self::Button,
        Self::Tone,
        Self::Feedback,
        Self::Battery,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Touch => "input.wait",
            Self::Motion => "sensor.motion",
            Self::Button => "input.button",
            Self::Tone => "output.tone",
            Self::Feedback => "output.feedback",
            Self::Battery => "power.battery",
        }
    }
}

/// Logical keys, never GPIO numbers. Missing/unready keys read as released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    Primary,
    Secondary,
    Left,
    Right,
}
impl Button {
    pub fn from_index(index: u32) -> Option<Self> {
        match index {
            0 => Some(Self::Primary),
            1 => Some(Self::Secondary),
            2 => Some(Self::Left),
            3 => Some(Self::Right),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Touch(u32),
    Motion(u32),
    Button(Button),
    Tone { hz: u16, ms: u16 },
    Feedback,
    Battery,
}
impl Command {
    pub const fn service(self) -> Service {
        match self {
            Self::Touch(_) => Service::Touch,
            Self::Motion(_) => Service::Motion,
            Self::Button(_) => Service::Button,
            Self::Tone { .. } => Service::Tone,
            Self::Feedback => Service::Feedback,
            Self::Battery => Service::Battery,
        }
    }
    pub const fn encode(self) -> (u32, u32) {
        match self {
            Self::Touch(ms) => (0, ms),
            Self::Motion(ms) => (1, ms),
            Self::Button(key) => (2, key as u32),
            Self::Tone { hz, ms } => (3, hz as u32 | ((ms as u32) << 16)),
            Self::Feedback => (4, 0),
            Self::Battery => (5, 0),
        }
    }
    pub fn decode(op: u32, arg: u32) -> Option<Self> {
        Some(match (op, arg) {
            (0, ms) => Self::Touch(ms),
            (1, ms) => Self::Motion(ms),
            (2, key) => Self::Button(Button::from_index(key)?),
            (3, v) => Self::Tone {
                hz: v as u16,
                ms: (v >> 16) as u16,
            },
            (4, 0) => Self::Feedback,
            (5, 0) => Self::Battery,
            _ => return None,
        })
    }
    pub const fn reply_bytes(self) -> usize {
        match self {
            Self::Touch(_) => 32,
            Self::Motion(_) => 96,
            Self::Battery => 20,
            Self::Button(_) | Self::Tone { .. } | Self::Feedback => 4,
        }
    }
}
