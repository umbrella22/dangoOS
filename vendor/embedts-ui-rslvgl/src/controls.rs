//! Owner-thread application of validated, typed View fields.
use super::{Kind, lv, wire::Appearance};
use alloc::{boxed::Box, vec::Vec};

pub(super) type Fonts = [*const lv::lv_font_t; 3];

pub(super) unsafe fn value(obj: *mut lv::lv_obj_t, kind: Kind, v: u8) {
    // SAFETY: callers validate the kind and range before changing any widget.
    unsafe {
        match kind {
            Kind::Switch => lv::lv_obj_set_state(obj, lv::lv_state_t_LV_STATE_CHECKED, v != 0),
            Kind::Slider => lv::lv_slider_set_value(obj, v.into(), false),
            Kind::Progress => lv::lv_bar_set_value(obj, v.into(), false),
            _ => (),
        }
    }
}

pub(super) unsafe fn style(
    obj: *mut lv::lv_obj_t,
    label: *mut lv::lv_obj_t,
    appearance: Appearance<'_>,
    fonts: &Fonts,
) {
    let s = appearance.style;
    let kind = appearance.kind;
    // SAFETY: decoded styles contain only valid font tokens and host-owned
    // handles. LVGL copies the color values; fonts outlive the tree.
    unsafe {
        let color = |v: u32| lv::lv_color_make((v >> 16) as u8, (v >> 8) as u8, v as u8);
        if kind.has_text() {
            if s.color != 0 {
                lv::lv_obj_set_style_text_color(label, color(s.color), 0);
            }
            if s.font != 0 {
                let font = fonts[usize::from(s.font - 1)];
                if !font.is_null() {
                    lv::lv_obj_set_style_text_font(label, font, 0);
                }
            }
        }
        if kind == Kind::Button || kind.has_value() {
            let part = if kind == Kind::Button {
                0
            } else {
                lv::lv_part_t_LV_PART_INDICATOR
            };
            if s.accent != 0 {
                let state = if kind == Kind::Switch {
                    lv::lv_state_t_LV_STATE_CHECKED
                } else {
                    0
                };
                lv::lv_obj_set_style_bg_color(obj, color(s.accent), part | state);
            }
            if s.radius != 255 {
                lv::lv_obj_set_style_radius(obj, i32::from(s.radius), 0);
            }
        }
    }
}

unsafe extern "C" {
    fn lv_image_cache_drop(src: *const core::ffi::c_void);
}

// The input request expires at ACK. Keep a word-aligned pixel copy and a
// stable descriptor until after native object deletion and cache eviction.
pub(super) struct Image {
    descriptor: Box<lv::lv_image_dsc_t>,
    _pixels: Vec<u16>,
}
impl Image {
    pub(super) unsafe fn attach(obj: *mut lv::lv_obj_t, data: &[u8]) -> Self {
        let pixels: Vec<_> = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let mut d = Box::new(lv::lv_image_dsc_t::default());
        d.header.set_magic(lv::LV_IMAGE_HEADER_MAGIC);
        d.header
            .set_cf(lv::lv_color_format_t_LV_COLOR_FORMAT_RGB565);
        d.header.set_w(data[0].into());
        d.header.set_h(data[1].into());
        d.header.set_stride(u32::from(data[0]) * 2);
        d.data_size = (data.len() - 2) as u32;
        d.data = pixels.as_ptr().cast();
        unsafe {
            lv::lv_image_set_src(obj, core::ptr::from_ref(&*d).cast());
            lv::lv_image_set_inner_align(obj, lv::lv_image_align_t_LV_IMAGE_ALIGN_STRETCH);
        }
        Self {
            descriptor: d,
            _pixels: pixels,
        }
    }
}
impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            lv_image_cache_drop(core::ptr::from_ref(&*self.descriptor).cast());
        }
    }
}
