//! LVGL draws the two traces directly into its existing partial draw buffer.
use crate::services::eeg::POINTS;
use alloc::boxed::Box;
use core::ptr::NonNull;
use rs_lvgl::sys as lv;
use rs_lvgl_ui::{CustomObject, CustomWidget, NativeObject, Obj, UiError};

#[derive(Clone, PartialEq)]
pub(super) struct Trace {
    pub points: [[u16; 2]; POINTS],
    pub used: usize,
    pub top: u32,
}
// Units are tenths of a microvolt, the plotting precision only.
fn y(value: u32, top: u32) -> i32 {
    135 - (value.min(top) * 126 / top) as i32
}
#[derive(Default)]
pub(super) struct Plot {
    props: Option<Box<Trace>>,
}

unsafe extern "C" fn draw(event: *mut lv::lv_event_t) {
    // The mounted widget owns this stable box. All events and prop changes
    // are on the LVGL task and delete removes this handler before box drop.
    let trace = unsafe { &*lv::lv_event_get_user_data(event).cast::<Trace>() };
    let obj = unsafe { lv::lv_event_get_target_obj(event) };
    let layer = unsafe { lv::lv_event_get_layer(event) };
    let mut rect = lv::lv_area_t::default();
    unsafe { lv::lv_obj_get_coords(obj, &mut rect) };
    let mut d = lv::lv_draw_line_dsc_t::default();
    unsafe { lv::lv_draw_line_dsc_init(&mut d) };
    let mut line = |x0: i32, y0: i32, x1: i32, y1: i32, color: u32, width: i32, dash: i32| {
        d.p1.x = (rect.x1 + x0) as _;
        d.p1.y = (rect.y1 + y0) as _;
        d.p2.x = (rect.x1 + x1) as _;
        d.p2.y = (rect.y1 + y1) as _;
        d.width = width;
        d.dash_width = dash;
        d.dash_gap = dash;
        unsafe {
            d.color = lv::lv_color_hex(color);
            lv::lv_draw_line(layer, &d);
        }
    };
    for i in 0..=4 {
        let h = y(trace.top * i / 4, trace.top);
        line(26, h, 431, h, 0x263447, 1, 0);
    }
    for i in 1..5 {
        let x = 26 + i * 81;
        line(x, 9, x, 135, 0x202e3e, 1, 0);
    }
    let threshold = y((eeg_dsp::sigma::ALERT_UV_RMS * 10.0) as u32, trace.top);
    line(26, threshold, 431, threshold, 0xb17447, 1, 5);
    let x = |i: usize| 26 + ((POINTS - trace.used + i) * 405 / (POINTS - 1)) as i32;
    for (ch, color) in [(1, 0xfb923c), (0, 0x22d3ee)] {
        for i in 1..trace.used {
            line(
                x(i - 1),
                y(u32::from(trace.points[i - 1][ch]), trace.top),
                x(i),
                y(u32::from(trace.points[i][ch]), trace.top),
                color,
                2,
                0,
            );
        }
        if trace.used > 0 {
            let i = trace.used - 1;
            let h = y(trace.points[i][ch].into(), trace.top);
            line(x(i) - 2, h, x(i) + 2, h, color, 4, 0);
        }
    }
}

impl CustomWidget for Plot {
    type Props = Trace;
    fn create(&mut self, parent: &mut Obj<'_>, props: &Trace) -> Result<CustomObject, UiError> {
        let obj = NonNull::new(unsafe { lv::lv_obj_create(parent.raw().as_ptr()) })
            .ok_or(UiError::Allocation)?;
        // Custom widgets own their native layout and styles. This origin inside
        // the Sigma card gives the aligned panel rectangle (24,92)–(459,239).
        unsafe {
            lv::lv_obj_remove_style_all(obj.as_ptr());
            lv::lv_obj_set_size(obj.as_ptr(), 436, 148);
            lv::lv_obj_set_pos(obj.as_ptr(), 14, 30);
            lv::lv_obj_remove_flag(
                obj.as_ptr(),
                lv::lv_obj_flag_t_LV_OBJ_FLAG_CLICKABLE | lv::lv_obj_flag_t_LV_OBJ_FLAG_SCROLLABLE,
            );
        }
        let mut data = Box::new(props.clone());
        let cb = unsafe {
            lv::lv_obj_add_event_cb(
                obj.as_ptr(),
                Some(draw),
                lv::lv_event_code_t_LV_EVENT_DRAW_MAIN,
                core::ptr::from_mut(&mut *data).cast(),
            )
        };
        if cb.is_null() {
            unsafe { lv::lv_obj_delete(obj.as_ptr()) };
            return Err(UiError::Allocation);
        }
        self.props = Some(data);
        unsafe { CustomObject::new(parent, obj) }
            .inspect_err(|_| unsafe { lv::lv_obj_delete(obj.as_ptr()) })
    }
    fn apply_props(&mut self, obj: &mut CustomObject, props: &Trace) -> Result<(), UiError> {
        let data = self.props.as_deref_mut().ok_or(UiError::InvalidProperty)?;
        if *data != *props {
            data.clone_from(props);
            unsafe { lv::lv_obj_invalidate(obj.obj().raw().as_ptr()) };
        }
        Ok(())
    }
    fn delete(&mut self, obj: &mut CustomObject) {
        unsafe { lv::lv_obj_remove_event_cb(obj.obj().raw().as_ptr(), Some(draw)) };
    }
}
