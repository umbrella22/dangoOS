//! Registry publication and foreground application requests.
use super::*;
use crate::shell::lifecycle::device::start_external_page;
/// Apply a request from the USB push protocol (see `apps`).
pub(super) fn apply_apps_request(
    app: &mut MosaicoApp,
    req: apps::Request,
    registry: Option<crate::apps::registry::Registry>,
) {
    let page = app.page();
    let open_id = app.external_entry(page).map(|e| e.app.id.clone());
    if req.reload {
        app.set_registry(registry.expect("rescan result precedes UI publication"));
    }
    match req.action {
        Some(apps::Action::Run(id)) => match app.registry().find(&id) {
            Some(i) => {
                let target = Page::App(AppId::External(i as u8));
                if app.page() == target {
                    if !req.reload {
                        start_external_page(app, target);
                    }
                } else {
                    // The page change starts it (see the main loop).
                    app.go(target);
                    return;
                }
            }
            None => warn!("apps: run {id}: no such app"),
        },
        Some(apps::Action::Stop) => {
            if is_external_page(app.page()) {
                app.go(Page::Launcher);
            }
            return;
        }
        None => {}
    }
    if req.reload && is_external_page(page) {
        let still = app.external_entry(app.page());
        match still {
            Some(entry) if open_id.as_deref() == Some(entry.app.id.as_str()) => {
                info!("apps: restarting {}", entry.app.id);
                foreground::start(entry.app.clone());
            }
            _ => foreground::stop(),
        }
    }
}
