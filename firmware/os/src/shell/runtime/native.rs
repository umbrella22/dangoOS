//! Foreground engine RPCs on the sole LVGL task.

#[cfg(feature = "lua-engine")]
mod lua {
    use crate::apps::runtime as script;
    use alloc::string::String;
    use app_host::ui::{UiCommand, UiReply};

    pub use crate::apps::native_ui::NativeUiService as Service;

    #[inline(always)]
    pub fn execute(service: &mut Service, command: UiCommand) {
        complete(service.submit(command));
    }

    pub fn resume(service: &mut Service) {
        complete(service.resume());
    }

    fn complete(step: Result<Option<UiReply>, String>) {
        match step {
            Ok(None) => {}
            Ok(Some(reply)) => script::complete_lvgl(Ok(reply)),
            Err(error) => script::complete_lvgl(Err(error)),
        }
    }

    pub fn release(service: &mut Service) {
        let pending = service.has_pending();
        service.release();
        if pending {
            script::complete_lvgl(Err("UI request cancelled by release".into()));
        }
    }
}

#[cfg(feature = "lua-engine")]
pub(super) use lua::{execute, release, resume, Service};

#[cfg(feature = "ts-native-app")]
#[path = "embedts_ui.rs"]
mod embedts;

#[cfg(feature = "ts-native-app")]
pub(super) use embedts::{execute, release, resume, Service};
