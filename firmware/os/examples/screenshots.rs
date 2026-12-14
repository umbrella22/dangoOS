//! Export README screenshots from the production native UI.
//! Run from the repository root: cargo run -p os --example screenshots -- OUT
mod support;

use rs_lvgl::{sys, Display};
use rs_lvgl_ui::{App, Ui};
use std::{cell::RefCell, fs as host_fs, io::Write, path::Path, ptr, rc::Rc, time::Duration};
use {
    os::apps::registry::IconCache, os::apps::registry::Registry, os::companion::render::skin::Skin,
    os::shell::app::theme, os::shell::components::splash::SplashControl,
    os::shell::navigation::route::AppId, os::shell::navigation::route::Page,
    os::shell::pages::settings::model as settings, os::AppMsg, os::Expression, os::FoxControl,
    os::MosaicoApp,
};

type Pixels = Rc<RefCell<Vec<u8>>>;

fn ppm(out: &Path, name: &str, pixels: &Pixels) {
    let mut file = host_fs::File::create(out.join(format!("{name}.ppm"))).unwrap();
    file.write_all(b"P6\n480 480\n255\n").unwrap();
    file.write_all(&pixels.borrow()).unwrap();
}
fn capture(out: &Path, name: &str, pixels: &Pixels) {
    unsafe {
        sys::lv_obj_invalidate(sys::lv_screen_active());
        sys::lv_refr_now(ptr::null_mut());
    }
    ppm(out, name, pixels);
}
fn run(ui: &mut Ui<AppMsg>, app: &mut MosaicoApp, ms: u32) {
    for _ in 0..ms.div_ceil(50) {
        rs_lvgl::tick_inc(Duration::from_millis(50));
        ui.tick(50).unwrap();
        ui.timer_handler();
        ui.drain(app, 32).unwrap();
    }
}
fn skin_choices(root: &Path) -> Vec<os::companion::skins::Choice> {
    let volume = fs::Fs::mount_or_format(
        Box::new(fs::RamDevice::new(4096, 32)),
        fs::Geometry::flash(32),
    )
    .unwrap()
    .0;
    let mut vfs = fs::Vfs::new();
    vfs.mount("data", volume);
    for id in support::skin_ids(&root.join("resources/skins")) {
        let directory = format!("/data/skins/{id}");
        vfs.create_dir_all(&directory).unwrap();
        let metadata =
            host_fs::read(root.join("resources/skins").join(id).join("skin.json")).unwrap();
        vfs.write_file(&format!("{directory}/skin.json"), &metadata)
            .unwrap();
    }
    os::companion::skins::choices(&mut vfs).unwrap()
}

#[cfg(feature = "eeg-demo")]
fn eeg_snapshot() -> os::services::eeg::Snapshot {
    use eeg_dsp::{
        ads1299,
        page::Pages,
        recording::{Header, HEADER_BYTES},
    };
    use os::services::eeg::{Snapshot, DEMO, POINTS};
    let header = Header::parse(DEMO[..HEADER_BYTES].try_into().unwrap()).unwrap();
    let mut pages = Pages::new(header.frames);
    let mut view = Snapshot {
        total: header.frames,
        segment: header.segment.id,
        ..Default::default()
    };
    for frame in DEMO[HEADER_BYTES..].chunks_exact(ads1299::FRAME_BYTES) {
        pages.push(ads1299::decode(frame).unwrap().eeg_uv());
        while let Some(page) = pages.take_ready() {
            let out = page.analyse().unwrap();
            for window in out.windows {
                view.append(window, out.required_frames);
                if view.used == POINTS && view.lit {
                    return view;
                }
            }
        }
    }
    view
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::env::args_os()
        .nth(1)
        .expect("output directory required");
    let out = Path::new(&out);
    host_fs::create_dir_all(out).unwrap();
    rs_lvgl::init();
    let pixels = Rc::new(RefCell::new(vec![0; 480 * 480 * 3]));
    let output = pixels.clone();
    let display = Display::register::<_, { 480 * 48 }>(480, 480, move |r| {
        let width = (r.area.x2 - r.area.x1 + 1) as usize;
        let height = (r.area.y2 - r.area.y1 + 1) as usize;
        let mut pixels = output.borrow_mut();
        for y in 0..height {
            for x in 0..width {
                let c = r.colors[y * width + x];
                let at = ((y + r.area.y1 as usize) * 480 + x + r.area.x1 as usize) * 3;
                pixels[at..at + 3].copy_from_slice(&[c.r(), c.g(), c.b()]);
            }
        }
    })
    .unwrap();
    let control = FoxControl::new(Expression::Idle);
    let mut app = MosaicoApp::new(control.clone(), SplashControl::new());
    control.set_radio_status(os::services::radio::Snapshot {
        wifi: os::services::radio::WifiState::Connected,
        wifi_link: os::services::radio::WifiLink::Connected {
            rssi_dbm: Some(-55),
        },
        bluetooth: os::services::radio::BluetoothState::Connected,
        ip: Some([192, 0, 2, 42]),
    });
    app.enter_fox();
    app.set_registry(Registry::factory(&mut IconCache::new()));
    let mut ui = Ui::new(&display, theme()).unwrap();
    ui.mount(&app).unwrap();
    let choices = skin_choices(&root);
    for id in std::iter::once("placeholder").chain(choices.iter().map(|c| c.id.as_str())) {
        control.set_skin(if id == "placeholder" {
            Skin::builtin()
        } else {
            Skin::parse(
                host_fs::read(root.join("resources/skins").join(id).join("fox.bin")).unwrap(),
            )
            .unwrap()
        });
        run(&mut ui, &mut app, 2500);
        capture(out, id, &pixels);
    }
    for (name, status) in [
        ("home-off", os::services::radio::Snapshot::new()),
        (
            "home-strong",
            os::services::radio::Snapshot {
                wifi: os::services::radio::WifiState::Connected,
                wifi_link: os::services::radio::WifiLink::Connected {
                    rssi_dbm: Some(-50),
                },
                bluetooth: os::services::radio::BluetoothState::Connected,
                ip: Some([192, 0, 2, 42]),
            },
        ),
        (
            "home-medium",
            os::services::radio::Snapshot {
                wifi: os::services::radio::WifiState::Connected,
                wifi_link: os::services::radio::WifiLink::Connected {
                    rssi_dbm: Some(-64),
                },
                bluetooth: os::services::radio::BluetoothState::Connected,
                ip: Some([192, 0, 2, 42]),
            },
        ),
        (
            "home-weak",
            os::services::radio::Snapshot {
                wifi: os::services::radio::WifiState::Connected,
                wifi_link: os::services::radio::WifiLink::Connected {
                    rssi_dbm: Some(-85),
                },
                bluetooth: os::services::radio::BluetoothState::Streaming,
                ip: Some([192, 0, 2, 42]),
            },
        ),
        (
            "home-connecting",
            os::services::radio::Snapshot {
                wifi: os::services::radio::WifiState::Associating,
                bluetooth: os::services::radio::BluetoothState::Starting,
                ..os::services::radio::Snapshot::new()
            },
        ),
        (
            "home-signal-unavailable",
            os::services::radio::Snapshot {
                wifi: os::services::radio::WifiState::Connected,
                wifi_link: os::services::radio::WifiLink::Connected { rssi_dbm: None },
                bluetooth: os::services::radio::BluetoothState::Discoverable,
                ip: Some([192, 0, 2, 42]),
            },
        ),
    ] {
        control.set_radio_status(status);
        run(&mut ui, &mut app, 100);
        capture(out, name, &pixels);
    }
    app.go(Page::Launcher);
    ui.mark_dirty();
    run(&mut ui, &mut app, 200);
    capture(out, "launcher", &pixels);
    #[cfg(feature = "eeg-demo")]
    {
        app.update(AppMsg::Open(AppId::EegReplay));
        app.eeg = Some(Box::new(eeg_snapshot()));
        ui.mark_dirty();
        run(&mut ui, &mut app, 200);
        capture(out, "eeg-replay", &pixels);
    }
    app.go(Page::App(AppId::Settings));
    app.settings_session_mut().info.storage_ready = true;
    app.settings_session_mut().skins = choices;
    app.settings_session_mut().selected_skin = "black-blue".into();
    ui.mark_dirty();
    run(&mut ui, &mut app, 200);
    capture(out, "settings", &pixels);
    // Exercise the longest bundled name in the root row as well as the chooser.
    app.settings_session_mut().selected_skin = "default".into();
    ui.mark_dirty();
    run(&mut ui, &mut app, 200);
    capture(out, "settings-default", &pixels);
    app.settings_session_mut().selected_skin = "black-blue".into();
    app.update(AppMsg::SettingsPage(settings::Page::Character));
    ui.mark_dirty();
    run(&mut ui, &mut app, 200);
    capture(out, "characters", &pixels);
    app.go(Page::App(AppId::Voice));
    for (name, phase, transcript, reply, error) in [
        (
            "voice-listening",
            os::services::voice::Phase::Listening,
            "",
            "",
            None,
        ),
        (
            "voice-reply",
            os::services::voice::Phase::Replying,
            "团子",
            "请先连接 Wi-Fi。",
            None,
        ),
        (
            "voice-error",
            os::services::voice::Phase::Error,
            "",
            "",
            Some("请先配置语音服务"),
        ),
    ] {
        app.set_voice(os::services::voice::Snapshot {
            session: 1,
            phase,
            recorded_ms: 2400,
            transcript: transcript.into(),
            reply: reply.into(),
            error,
            ..os::services::voice::Snapshot::default()
        });
        ui.mark_dirty();
        run(&mut ui, &mut app, 200);
        capture(out, name, &pixels);
    }
    ui.unmount();
    drop(ui);
    unsafe {
        display.delete();
        rs_lvgl::deinit();
    }
}
