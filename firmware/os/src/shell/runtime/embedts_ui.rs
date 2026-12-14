//! Own the EmbedTS foreground screen on the LVGL task.
use crate::apps::runtime as script;
use crate::shell::theme::{
    font::{HUB_20, HUB_24, HUB_30},
    tokens::{BG, TEXT},
};
use alloc::{string::String, vec::Vec};
use core::{ptr, ptr::NonNull};
use embedts_ui_rslvgl::{wire, Adapter};
use rs_lvgl::sys as lv;

struct Screen {
    // Drop the borrowed LVGL subtree before deleting its owning root.
    adapter: Adapter,
    root: ScreenRoot,
}

struct ScreenRoot {
    root: NonNull<lv::lv_obj_t>,
    previous: NonNull<lv::lv_obj_t>,
}

impl Drop for ScreenRoot {
    fn drop(&mut self) {
        unsafe {
            // A failed mount never replaced the active screen.
            if lv::lv_screen_active() == self.root.as_ptr() {
                lv::lv_screen_load(self.previous.as_ptr());
            }
            lv::lv_obj_delete(self.root.as_ptr());
        }
    }
}

pub struct Service {
    size: [i32; 2],
    screen: Option<Screen>,
}

impl Service {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            size: [width.into(), height.into()],
            screen: None,
        }
    }

    pub fn active(&self) -> bool {
        self.screen.is_some()
    }

    pub fn release(&mut self) {
        self.screen = None;
    }

    fn request(&mut self, request: &[u8]) -> Result<Vec<u8>, &'static str> {
        if let Some(screen) = &mut self.screen {
            let reply = screen.adapter.request(request)?;
            if request == [wire::UNMOUNT] {
                // Drop the foreground root and restore the shell before ACK.
                self.release();
            }
            return Ok(reply);
        }
        if request.first() != Some(&wire::MOUNT) {
            return Err("no mounted view");
        }

        // The shell's screen outlives the foreground app. The adapter and
        // screen guard run exclusively on this LVGL thread.
        let previous =
            NonNull::new(unsafe { lv::lv_screen_active() }).ok_or("no active LVGL screen")?;
        let root = NonNull::new(unsafe { lv::lv_obj_create(ptr::null_mut()) })
            .ok_or("could not allocate foreground screen")?;
        let [width, height] = self.size;
        unsafe {
            let object = root.as_ptr();
            lv::lv_obj_set_size(object, width, height);
            lv::lv_obj_set_style_pad_all(object, 0, 0);
            lv::lv_obj_set_style_bg_color(object, lv::lv_color_make(BG.r, BG.g, BG.b), 0);
            lv::lv_obj_set_style_bg_opa(object, 255, 0);
            lv::lv_obj_set_style_text_color(object, lv::lv_color_make(TEXT.r, TEXT.g, TEXT.b), 0);
            lv::lv_obj_set_style_text_font(object, HUB_20.as_raw(), 0);
        }
        let mut screen = Screen {
            adapter: unsafe {
                Adapter::new(root)
                    .with_budget(wire::WIDGETS_MAX)
                    .with_fonts([HUB_20.as_raw(), HUB_24.as_raw(), HUB_30.as_raw()])
            },
            root: ScreenRoot { root, previous },
        };
        let reply = screen.adapter.request(request)?;
        unsafe { lv::lv_screen_load(screen.root.root.as_ptr()) };
        self.screen = Some(screen);
        Ok(reply)
    }
}

pub fn execute(service: &mut Service, command: Vec<u8>) {
    script::complete_lvgl(service.request(&command).map_err(String::from));
}

pub fn release(service: &mut Service) {
    service.release();
}
