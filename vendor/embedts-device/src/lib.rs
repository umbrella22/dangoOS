#![no_std]
//! A board implements only its advertised services. The app never sees pins,
//! driver registers or task handles. Input futures must be safe to drop on STOP.
#[cfg(feature = "view")]
extern crate alloc;
pub mod abi;
#[cfg(feature = "view")]
pub mod view_wire;
pub mod wire;
pub use wire::{Button, Command, Service};

#[derive(Clone, Copy, Default)]
pub struct Touch {
    pub presses: u32,
    pub releases: u32,
    pub pressed: bool,
    pub start: [i32; 2],
    pub end: [i32; 2],
    pub edge_ms: u32,
}
#[derive(Clone, Copy, Default)]
pub struct Motion {
    pub touch: Touch,
    pub sequence: u32,
    pub dropped: u32,
    pub pending: u32,
    /// None on timeout or touch-only wake. Zero is a valid wrapping timestamp.
    pub sample_ms: Option<u32>,
    pub accel_mg: Option<[i32; 3]>,
    pub gyro_dps: Option<[i32; 3]>,
    pub magnetic_ut: Option<[f32; 3]>,
    pub heap_bytes: u32,
    pub peak_bytes: u32,
}
#[derive(Clone, Copy, Default)]
pub struct Battery {
    pub valid: bool,
    pub percent: u32,
    pub millivolts: u32,
    pub milliamps: i32,
    pub charging: bool,
}

/// A missing service is an error; a busy output returns Some(false). An
/// installed gauge without a sample returns Some(Battery::default()).
#[allow(async_fn_in_trait)]
pub trait Device {
    const SERVICES: &'static [Service];
    async fn touch(&self, _timeout_ms: u32) -> Option<Touch> {
        None
    }
    async fn motion(&self, _timeout_ms: u32) -> Option<Motion> {
        None
    }
    fn button(&self, _key: Button) -> Option<bool> {
        None
    }
    fn tone(&self, _hz: u16, _ms: u16) -> Option<bool> {
        None
    }
    fn feedback(&self) -> Option<bool> {
        None
    }
    fn battery(&self) -> Option<Battery> {
        None
    }
}

pub struct Packet {
    bytes: [u8; 96],
    len: usize,
}
impl Packet {
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    fn put(&mut self, value: u32) {
        self.bytes[self.len..self.len + 4].copy_from_slice(&value.to_le_bytes());
        self.len += 4;
    }
    fn touch(&mut self, t: Touch) {
        for v in [
            t.presses,
            t.releases,
            t.pressed as u32,
            t.start[0] as u32,
            t.start[1] as u32,
            t.end[0] as u32,
            t.end[1] as u32,
            t.edge_ms,
        ] {
            self.put(v)
        }
    }
}
/// Check the same capability list used for installation *before* any side effect.
pub async fn dispatch<D: Device>(device: &D, cmd: Command) -> Option<Packet> {
    if !D::SERVICES.contains(&cmd.service()) {
        return None;
    }
    let mut out = Packet {
        bytes: [0; 96],
        len: 0,
    };
    match cmd {
        Command::Touch(ms) => out.touch(device.touch(ms).await?),
        Command::Motion(ms) => {
            let m = device.motion(ms).await?;
            out.touch(m.touch);
            out.put(m.sequence);
            out.put(m.dropped);
            out.put(m.pending);
            out.put(m.sample_ms.unwrap_or_default());
            out.put(
                u32::from(m.accel_mg.is_some())
                    | (u32::from(m.gyro_dps.is_some()) << 1)
                    | (u32::from(m.sample_ms.is_some()) << 2)
                    | (u32::from(m.magnetic_ut.is_some()) << 4),
            );
            for axis in m
                .accel_mg
                .unwrap_or_default()
                .into_iter()
                .chain(m.gyro_dps.unwrap_or_default())
            {
                out.put(axis as u32);
            }
            for axis in m.magnetic_ut.unwrap_or_default() {
                out.put(axis.to_bits());
            }
            out.put(m.heap_bytes);
            out.put(m.peak_bytes);
        }
        Command::Button(key) => out.put(device.button(key)? as u32),
        Command::Tone { hz, ms } => out.put(device.tone(hz, ms)? as u32),
        Command::Feedback => out.put(device.feedback()? as u32),
        Command::Battery => {
            let b = device.battery()?;
            out.put(b.valid as u32);
            out.put(b.percent);
            out.put(b.millivolts);
            out.put(b.milliamps as u32);
            out.put(b.charging as u32);
        }
    }
    debug_assert_eq!(out.len, cmd.reply_bytes());
    Some(out)
}
