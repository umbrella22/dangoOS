//! Compact Home link icons composed into the character's full-panel frame.
//! The panel and LVGL display the same pixels from one frame lease.
use crate::services::radio::{BluetoothState, Snapshot, WifiLink, WifiState};

mod icons;

pub const WIDTH: usize = 80;
pub const HEIGHT: usize = 34;
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Fixed panel position, independent of the character's motion.
pub const OFFSET: (i32, i32) = (((super::render::VIEW_W - WIDTH) / 2) as i32, 40);
#[cfg(any(target_os = "none", test))]
pub(crate) const BOUNDS: board_s31::geometry::DirtyRect = board_s31::geometry::DirtyRect {
    x0: OFFSET.0 as u16,
    y0: OFFSET.1 as u16,
    x1: OFFSET.0 as u16 + WIDTH as u16 - 1,
    y1: OFFSET.1 as u16 + HEIGHT as u16 - 1,
};
const MUTED: u16 = 0x7bef;
const DIM: u16 = 0x2945;
const CONNECTED: u16 = 0x8f16;
const BLUETOOTH: u16 = 0x6d9f;
const PENDING: u16 = 0xfda8;
const FAULT: u16 = 0xfacb;

/// Three measured strength levels; zero arcs means no RSSI sample is available.
fn signal_arcs(rssi_dbm: Option<i32>) -> u8 {
    match rssi_dbm {
        Some(-55..) => 3,
        Some(-67..=-56) => 2,
        Some(_) => 1,
        None => 0,
    }
}

fn draw<const BIG_ENDIAN: bool>(
    out: &mut [u16],
    stride: usize,
    mask: &[u8],
    width: usize,
    x: usize,
    y: usize,
    colors: &[u16],
) {
    for (index, &sample) in mask.iter().enumerate() {
        let alpha = u16::from(sample & 31);
        if alpha == 0 {
            continue;
        }
        let color = colors[usize::from(sample >> 5)];
        // Coverage over the cleared black band; full coverage is exactly RGB565.
        let r = (((color >> 11) & 31) * alpha + 8) / 16;
        let g = (((color >> 5) & 63) * alpha + 8) / 16;
        let b = ((color & 31) * alpha + 8) / 16;
        out[(y + index / width) * stride + x + index % width] =
            super::render::encode_rgb565::<BIG_ENDIAN>(r << 11 | g << 5 | b);
    }
}

/// Draw a compact band for previews and tooling, without allocating.
pub fn render(out: &mut [u16], status: Snapshot) {
    assert_eq!(out.len(), PIXELS);
    render_with_stride::<false>(out, WIDTH, status.into());
}

/// Compose the icons before publishing or uploading the full-panel frame.
/// Only the fixed status rectangle is cleared; no extra band buffer is needed.
pub fn render_panel(out: &mut [u16], status: Snapshot) {
    render_panel_encoded::<false>(out, status.into());
}

/// Compose into a frame whose storage words contain big-endian RGB565 bytes.
pub fn render_panel_rgb565be(out: &mut [u16], status: Snapshot) {
    render_panel_encoded::<true>(out, status.into());
}

pub(crate) fn render_panel_encoded<const BIG_ENDIAN: bool>(out: &mut [u16], icons: Icons) {
    use super::render::{VIEW_PIXELS, VIEW_W};
    assert_eq!(out.len(), VIEW_PIXELS);
    let offset = OFFSET.1 as usize * VIEW_W + OFFSET.0 as usize;
    render_with_stride::<BIG_ENDIAN>(&mut out[offset..], VIEW_W, icons);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Icons {
    wifi: u16,
    arcs: u8,
    bluetooth: u16,
}

impl From<Snapshot> for Icons {
    fn from(status: Snapshot) -> Self {
        let wifi_color = match status.wifi_link {
            WifiLink::Connected { .. } => CONNECTED,
            WifiLink::Disconnected => match status.wifi {
                WifiState::Off => DIM,
                WifiState::Idle => MUTED,
                WifiState::Fault => FAULT,
                _ => PENDING,
            },
        };
        let arcs = match status.wifi_link {
            WifiLink::Connected { rssi_dbm } => signal_arcs(rssi_dbm),
            WifiLink::Disconnected => 0,
        };
        let bluetooth_color = match status.bluetooth {
            BluetoothState::Off => DIM,
            BluetoothState::Starting => PENDING,
            BluetoothState::Discoverable => MUTED,
            BluetoothState::Connected | BluetoothState::Streaming => BLUETOOTH,
            BluetoothState::Fault => FAULT,
        };
        Self {
            wifi: wifi_color,
            arcs,
            bluetooth: bluetooth_color,
        }
    }
}

fn render_with_stride<const BIG_ENDIAN: bool>(out: &mut [u16], stride: usize, icons: Icons) {
    for y in 0..HEIGHT {
        out[y * stride..y * stride + WIDTH].fill(0);
    }
    let mut wifi = [DIM; 5];
    wifi[1] = icons.wifi;
    for arc in 0..usize::from(icons.arcs) {
        wifi[arc + 2] = CONNECTED;
    }
    draw::<BIG_ENDIAN>(out, stride, &icons::WIFI, icons::WIFI_WIDTH, 9, 4, &wifi);
    draw::<BIG_ENDIAN>(
        out,
        stride,
        &icons::BLUETOOTH,
        icons::BLUETOOTH_WIDTH,
        52,
        4,
        &[0, icons.bluetooth],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_composition_matches_the_band_and_preserves_surrounding_pixels() {
        use crate::companion::render::{VIEW_PIXELS, VIEW_W};
        let mut panel = alloc::vec![0xffff; VIEW_PIXELS];
        let mut wire = alloc::vec![0xffff; VIEW_PIXELS];
        let mut band = alloc::vec![0; PIXELS];
        for status in [
            Snapshot {
                wifi: WifiState::Connected,
                wifi_link: WifiLink::Connected {
                    rssi_dbm: Some(-55),
                },
                bluetooth: BluetoothState::Streaming,
                ip: None,
            },
            Snapshot {
                wifi: WifiState::Reconnecting,
                bluetooth: BluetoothState::Fault,
                ..Snapshot::new()
            },
            Snapshot::new(),
        ] {
            render_panel(&mut panel, status);
            render_panel_rgb565be(&mut wire, status);
            assert!(panel.iter().zip(&wire).all(|(&n, &w)| n == u16::from_be(w)));
            render(&mut band, status);
            for (index, &pixel) in panel.iter().enumerate() {
                let x = index % VIEW_W;
                let y = index / VIEW_W;
                let left = OFFSET.0 as usize;
                let top = OFFSET.1 as usize;
                let expected =
                    if (left..left + WIDTH).contains(&x) && (top..top + HEIGHT).contains(&y) {
                        band[(y - top) * WIDTH + x - left]
                    } else {
                        0xffff
                    };
                assert_eq!(pixel, expected, "panel pixel {x},{y}: {status:?}");
            }
        }
    }

    #[test]
    fn signal_arcs_distinguish_weak_links_and_unavailable_measurements() {
        for (dbm, arcs) in [
            (None, 0),
            (Some(-95), 1),
            (Some(-80), 1),
            (Some(-68), 1),
            (Some(-67), 2),
            (Some(-56), 2),
            (Some(-55), 3),
        ] {
            assert_eq!(signal_arcs(dbm), arcs);
        }
    }
    #[test]
    fn every_status_replaces_the_band_without_touching_adjacent_frame_pixels() {
        for wifi in [
            WifiState::Off,
            WifiState::Idle,
            WifiState::Scanning,
            WifiState::Associating,
            WifiState::Dhcp,
            WifiState::Connected,
            WifiState::Fault,
            WifiState::Reconnecting,
        ] {
            for bluetooth in [
                BluetoothState::Off,
                BluetoothState::Starting,
                BluetoothState::Discoverable,
                BluetoothState::Connected,
                BluetoothState::Streaming,
                BluetoothState::Fault,
            ] {
                for wifi_link in [
                    WifiLink::Disconnected,
                    WifiLink::Connected { rssi_dbm: None },
                    WifiLink::Connected {
                        rssi_dbm: Some(-55),
                    },
                ] {
                    let mut out = alloc::vec![0xffff; PIXELS + 2];
                    render(
                        &mut out[1..=PIXELS],
                        Snapshot {
                            wifi,
                            wifi_link,
                            bluetooth,
                            ip: None,
                        },
                    );
                    assert_eq!(out[0], 0xffff);
                    assert_eq!(out[PIXELS + 1], 0xffff);
                    assert!(out[1..=PIXELS].iter().all(|&p| p != 0xffff));
                }
            }
        }
    }
}
