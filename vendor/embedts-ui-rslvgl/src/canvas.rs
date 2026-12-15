//! A passive View child. LVGL alone composites into its current draw layer;
//! neither the application nor the callback acquires a framebuffer or DMA lease.
use super::{
    Result, lv,
    wire::{Canvas, Rect},
};
use alloc::rc::Rc;
use core::cell::RefCell;

pub(super) struct Layer(RefCell<Rc<Canvas>>);
type Area = lv::lv_area_t;

fn clip(bounds: &Area, r: &Rect) -> Option<Area> {
    let x = bounds.x1 + i32::from(r.x);
    let y = bounds.y1 + i32::from(r.y);
    // LVGL areas are inclusive. Zero extents must not paint a single pixel.
    let a = Area {
        x1: x.max(bounds.x1),
        y1: y.max(bounds.y1),
        x2: (x + i32::from(r.width) - 1).min(bounds.x2),
        y2: (y + i32::from(r.height) - 1).min(bounds.y2),
    };
    (a.x1 <= a.x2 && a.y1 <= a.y2).then_some(a)
}

fn damage(bounds: Area, old: &Canvas, new: &Canvas) -> Option<Area> {
    if old.clear != new.clear {
        return Some(bounds);
    }
    let mut dirty: Option<Area> = None;
    for i in 0..old.rects.len().max(new.rects.len()) {
        let (before, after) = (old.rects.get(i), new.rects.get(i));
        if before == after {
            continue;
        }
        for a in [before, after]
            .into_iter()
            .flatten()
            .filter_map(|r| clip(&bounds, r))
        {
            dirty = Some(match dirty {
                Some(b) => Area {
                    x1: b.x1.min(a.x1),
                    y1: b.y1.min(a.y1),
                    x2: b.x2.max(a.x2),
                    y2: b.y2.max(a.y2),
                },
                None => a,
            });
        }
    }
    dirty
}

impl Layer {
    pub(super) unsafe fn attach(obj: *mut lv::lv_obj_t, list: Rc<Canvas>) -> Result<Rc<Self>> {
        let layer = Rc::new(Self(RefCell::new(list)));
        // SAFETY: widget retains the stable Rc through lv_obj_delete. No event
        // for this layer is registered until the object is fully initialized.
        unsafe {
            lv::lv_obj_remove_flag(
                obj,
                lv::lv_obj_flag_t_LV_OBJ_FLAG_CLICKABLE | lv::lv_obj_flag_t_LV_OBJ_FLAG_SCROLLABLE,
            );
            if lv::lv_obj_add_event_cb(
                obj,
                Some(draw),
                lv::lv_event_code_t_LV_EVENT_DRAW_MAIN,
                Rc::as_ptr(&layer).cast_mut().cast(),
            )
            .is_null()
            {
                return Err("cannot register canvas draw event");
            }
        }
        Ok(layer)
    }

    pub(super) unsafe fn replace(&self, obj: *mut lv::lv_obj_t, next: Rc<Canvas>) {
        // LVGL independently invalidates old/new object bounds on geometry
        // changes. For content-only edits invalidate one clipped union.
        unsafe {
            let mut bounds = Area::default();
            lv::lv_obj_get_coords(obj, &mut bounds);
            let prev = self.0.replace(next);
            let dirty = damage(bounds, &prev, &self.0.borrow());
            if let Some(a) = dirty {
                lv::lv_obj_invalidate_area(obj, &a);
            }
        }
    }
}

unsafe extern "C" fn draw(event: *mut lv::lv_event_t) {
    // SAFETY: only the owning UI thread draws or replaces lists. lv_draw_fill
    // copies each descriptor; draw tasks never borrow the retained commands.
    unsafe {
        let layer = lv::lv_event_get_layer(event);
        let state = &*lv::lv_event_get_user_data(event).cast::<Layer>();
        let list = state.0.borrow();
        let mut bounds = Area::default();
        lv::lv_obj_get_coords(lv::lv_event_get_target_obj(event), &mut bounds);
        let mut d = lv::lv_draw_fill_dsc_t::default();
        lv::lv_draw_fill_dsc_init(&mut d);
        let mut fill = |a: &Area, c: u16| {
            let (r, g, b) = ((c >> 11) as u8, ((c >> 5) & 63) as u8, (c & 31) as u8);
            d.color = lv::lv_color_make(r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2);
            lv::lv_draw_fill(layer, &d, a);
        };
        fill(&bounds, list.clear);
        // Always replay in painter order, including unchanged occluders. LVGL
        // intersects each fill with its current partial refresh clip.
        for r in &list.rects {
            if let Some(a) = clip(&bounds, r) {
                fill(&a, r.rgb565);
            }
        }
    }
}
