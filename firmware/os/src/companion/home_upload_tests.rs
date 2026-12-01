use super::{
    behavior::affect::{EventKind, EventSource, SensorEvent},
    render::{
        skin, FoxAnimator, FoxInput, FoxPose, FoxRenderer, Layer, Scene, VIEW_H, VIEW_PIXELS,
        VIEW_W,
    },
    status, HomeFrame, HomePanel,
};
use crate::services::display::{canvas_pool::CanvasPool, simulator::MemoryPanel};
use crate::services::radio::Snapshot;
use crate::{Expression, FoxControl, Runtime};
use board_s31::pixels::PixelFormat;

#[test]
fn full_slow_rotation_matches_every_full_frame_and_cuts_upload_bytes() {
    // Same 10 s IMU trajectory and 40 ms frames as balance_preview's full-slow case.
    let control = FoxControl::new(Expression::Idle);
    let mut runtime = Runtime::new(0, control.clone());
    let mut animator = FoxAnimator::with_skin(FoxPose::Idle, skin::reference());
    let mut renderer = FoxRenderer::new();
    let pool = CanvasPool::leak(VIEW_PIXELS);
    let size = (VIEW_W as u16, VIEW_H as u16);
    let mut panel = MemoryPanel::new(size, PixelFormat::Rgb565Be);
    let mut history = HomePanel::default();
    let icons = Snapshot::new().into();
    let (mut frames, mut bytes, mut windows) = (0, 0, 0);
    for at in (10u64..=10_000).step_by(10) {
        let moving = at.saturating_sub(500).min(7200);
        if at % 20 == 0 {
            let angle = (moving as f32 * 50.0 / 1000.0).to_radians();
            for kind in [
                EventKind::Accel {
                    ax_mg: (angle.sin() * 1000.0) as i16,
                    ay_mg: (angle.cos() * 1000.0) as i16,
                    az_mg: 0,
                },
                EventKind::Gyro {
                    gx_dps: 0,
                    gy_dps: 0,
                    gz_dps: if at > 500 && moving < 7200 { 50 } else { 0 },
                },
            ] {
                runtime.on_sensor(SensorEvent {
                    at_ms: at,
                    source: EventSource::Imu,
                    kind,
                });
            }
        }
        runtime.tick(at);
        animator.set_pose(control.expression().into());
        animator.advance(10);
        if at % 40 != 0 {
            continue;
        }
        let scene = animator.scene(FoxInput {
            balance: control.balance(),
            ..FoxInput::REST
        });
        let mut lease = pool.acquire().unwrap();
        let pixels = lease.pixels_mut();
        let character = renderer.render_panel_rgb565be(&scene, pixels);
        status::render_panel_encoded::<true>(pixels, icons);
        lease.publish_encoded(
            true,
            Some(HomeFrame {
                character,
                icons: Some(icons),
            }),
        );
        let lease = pool.take_ready().unwrap();
        let source = lease.source(size);
        let damage = history.damage(lease.home_frame(), false);
        for &area in damage.regions() {
            let upload = panel.upload(area, area, source);
            bytes += upload.bytes;
            windows += upload.windows;
        }
        assert!(panel.matches(source), "partial upload at {at} ms");
        history.finished(lease.home_frame(), true);
        frames += 1;
    }
    let full_bytes = frames * VIEW_PIXELS * 2;
    std::println!("full-slow RGB565: {frames} frames, {bytes}/{full_bytes} pixel bytes, {windows} windows (including first full frame)");
    assert_eq!(frames, 250);
    assert!(bytes * 100 <= full_bytes * 60);
}

#[test]
fn replaced_lease_does_not_advance_the_character_or_icon_baseline() {
    use crate::services::radio::{BluetoothState, WifiLink};
    let skin = skin::reference();
    let symbol = skin.pose(FoxPose::Sleep).symbols[0];
    let connected = Snapshot {
        bluetooth: BluetoothState::Connected,
        wifi_link: WifiLink::Connected {
            rssi_dbm: Some(-60),
        },
        ..Snapshot::new()
    };
    let pool = CanvasPool::leak(VIEW_PIXELS);
    let size = (VIEW_W as u16, VIEW_H as u16);
    let mut renderer = FoxRenderer::new();
    let mut panel = MemoryPanel::new(size, PixelFormat::Rgb565Be);
    let mut history = HomePanel::default();
    let mut queued = None;
    for (step, (offset, status)) in [
        (-210, None),
        (160, Some(connected)),
        (190, Some(connected)),
        (0, Some(Snapshot::new())),
        (500, None),
        (-500, None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut scene = Scene::with_skin(FoxPose::Sleep, skin.clone());
        scene.warp.dx = offset;
        scene.warp.angle_deg = 18.0;
        // Stippled symbol well outside the warped body, including clipped edges.
        scene.over.push(Layer {
            dx: -120,
            dy: -90,
            fade: 10,
            ..Layer::at(&symbol)
        });
        let mut write = pool.acquire().unwrap();
        let pixels = write.pixels_mut();
        let character = renderer.render_panel(&scene, pixels);
        let icons = status.map(Into::into);
        if let Some(icons) = icons {
            super::status::render_panel_encoded::<false>(pixels, icons);
        }
        write.publish_encoded(false, Some(HomeFrame { character, icons }));
        let frame = pool.take_ready().unwrap();
        if step == 1 {
            queued = Some(frame);
            continue;
        }
        drop(queued.take());
        let damage = history.damage(frame.home_frame(), false);
        for &area in damage.regions() {
            panel.upload(area, area, frame.source(size));
        }
        assert!(panel.matches(frame.source(size)), "step {step}");
        history.finished(frame.home_frame(), true);
    }
}
