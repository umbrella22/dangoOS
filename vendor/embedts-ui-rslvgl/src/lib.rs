//! Run the EmbedTS view SDK on a host-owned LVGL container.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

extern crate alloc;

#[cfg(feature = "escope")]
mod observe;
pub use embedts_device::view_wire as wire;

use alloc::{boxed::Box, collections::VecDeque, ffi::CString, rc::Rc, vec::Vec};
use core::{cell::RefCell, ptr::NonNull};
use rs_lvgl_sys as lv;
use wire::{Change, Kind, Request, WidgetSpec};
mod canvas;
mod controls;
use controls::{Fonts, Image};

type Result<T> = core::result::Result<T, &'static str>;
type EventQueue = Rc<RefCell<VecDeque<[u8; 2]>>>;

struct Click {
    kind: Kind,
    index: u8,
    queue: EventQueue,
}

unsafe extern "C" fn clicked(event: *mut lv::lv_event_t) {
    // LVGL holds this allocation until its owning widget is deleted.
    let click = unsafe { &*lv::lv_event_get_user_data(event).cast::<Click>() };
    let mut queue = click.queue.borrow_mut();
    if queue.len() == wire::EVENTS_MAX {
        queue.pop_front();
    }
    // Only registered on buttons, sliders and switches of the matching kind.
    let value = unsafe {
        let obj = lv::lv_event_get_target_obj(event);
        match click.kind {
            Kind::Switch => lv::lv_obj_has_state(obj, lv::lv_state_t_LV_STATE_CHECKED) as u8,
            Kind::Slider => lv::lv_slider_get_value(obj) as u8,
            _ => 0,
        }
    };
    queue.push_back([click.index, value]);
}

struct Widget {
    kind: Kind,
    _image: Option<Image>,
    canvas: Option<Rc<canvas::Layer>>,
    object: NonNull<lv::lv_obj_t>,
    label: NonNull<lv::lv_obj_t>,
    #[cfg(feature = "escope")]
    text: CString,
    click: Option<NonNull<Click>>,
}

impl Drop for Widget {
    fn drop(&mut self) {
        // Delete the object before freeing the userdata retained by LVGL.
        unsafe {
            lv::lv_obj_delete(self.object.as_ptr());
            if let Some(click) = self.click {
                drop(Box::from_raw(click.as_ptr()));
            }
        }
    }
}

struct Screen {
    container: NonNull<lv::lv_obj_t>,
    widgets: Vec<Widget>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.widgets.clear();
        unsafe { lv::lv_obj_delete(self.container.as_ptr()) };
    }
}

/// Process View requests on the host's LVGL owner thread.
///
/// A mounted app owns a child container and its descendants. The host owns
/// the passed-in root and controls display refresh, theme, fonts and input.
pub struct Adapter {
    budget: usize,
    fonts: Fonts,
    root: NonNull<lv::lv_obj_t>,
    screen: Option<Screen>,
    events: EventQueue,
    #[cfg(feature = "escope")]
    revision: u32,
}

impl Adapter {
    /// # Safety
    ///
    /// Construct, use and drop on the LVGL thread. Keep the host root, its
    /// display and LVGL alive throughout the adapter lifetime. The host must
    /// allow the adapter exclusive ownership of the children it creates.
    pub unsafe fn new(root: NonNull<lv::lv_obj_t>) -> Self {
        Self {
            budget: wire::BASE_WIDGETS,
            fonts: Default::default(),
            root,
            screen: None,
            events: Rc::new(RefCell::new(VecDeque::new())),
            #[cfg(feature = "escope")]
            revision: 1,
        }
    }

    /// Enforce a per-screen object budget before creating the LVGL subtree.
    pub fn with_budget(mut self, widgets: usize) -> Self {
        self.budget = widgets.min(wire::WIDGETS_MAX);
        self
    }

    /// Bind body/title/heading tokens to native fonts. Unbound tokens inherit.
    /// # Safety
    /// Each non-null font must stay valid for the lifetime of this adapter.
    pub unsafe fn with_fonts(mut self, fonts: [*const lv::lv_font_t; 3]) -> Self {
        self.fonts = fonts;
        self
    }

    /// Execute a binary ABI 4 View request. PollActions returns click indices
    /// in arrival order. Successful Mount and Render return an empty reply.
    pub fn request(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        match Request::decode(bytes)? {
            Request::Mount(specs) => self.mount(specs)?,
            Request::Render(changes) => self.render(changes)?,
            Request::Unmount => {
                if self.screen.is_none() {
                    return Err("no mounted view");
                }
                self.release();
            }
            Request::PollActions | Request::PollValues => {
                if self.screen.is_none() {
                    return Err("no mounted view");
                }
                let mut events = self.events.borrow_mut();
                return Ok(if bytes == [wire::POLL_VALUES] {
                    events.drain(..).flatten().collect()
                } else {
                    events.drain(..).map(|[index, _]| index).collect()
                });
            }
        }
        Ok(Vec::new())
    }

    fn mount(&mut self, specs: Vec<WidgetSpec<'_>>) -> Result<()> {
        if self.screen.is_some() {
            return Err("a view is already mounted");
        }
        if specs.len() > self.budget {
            return Err("view exceeds host widget budget");
        }
        // Build the tree while hidden. Dropping the local screen rolls back
        // both widgets and callbacks if any allocation or registration fails.
        let container = NonNull::new(unsafe { lv::lv_obj_create(self.root.as_ptr()) })
            .ok_or("could not allocate view root")?;
        unsafe {
            lv::lv_obj_add_flag(container.as_ptr(), lv::lv_obj_flag_t_LV_OBJ_FLAG_HIDDEN);
            lv::lv_obj_remove_style_all(container.as_ptr());
            lv::lv_obj_set_size(container.as_ptr(), lv::lv_pct(100), lv::lv_pct(100));
            lv::lv_obj_remove_flag(container.as_ptr(), lv::lv_obj_flag_t_LV_OBJ_FLAG_SCROLLABLE);
        }
        let mut screen = Screen {
            container,
            widgets: Vec::with_capacity(specs.len()),
        };
        for (index, spec) in specs.into_iter().enumerate() {
            screen.widgets.push(widget(
                container,
                index as u8,
                spec,
                &self.events,
                &self.fonts,
            )?);
        }
        unsafe {
            lv::lv_obj_remove_flag(container.as_ptr(), lv::lv_obj_flag_t_LV_OBJ_FLAG_HIDDEN);
            lv::lv_obj_update_layout(self.root.as_ptr());
        }
        self.screen = Some(screen);
        self.changed();
        Ok(())
    }

    fn render(&mut self, changes: Vec<Change<'_>>) -> Result<()> {
        let screen = self.screen.as_mut().ok_or("no mounted view")?;
        // Validate every target and native text value before changing the tree.
        let texts = changes
            .iter()
            .map(|change| {
                if usize::from(change.index) >= screen.widgets.len() {
                    return Err("view update requires an owned widget");
                }
                let kind = screen.widgets[usize::from(change.index)].kind;
                if kind == Kind::Canvas {
                    wire::Canvas::bounds(change.position, change.size)?;
                } else if change.canvas.is_some() {
                    return Err("only canvas accepts a display list");
                }
                if change.text.is_some() && !kind.has_text() {
                    return Err("control cannot receive text");
                }
                if let Some(value) = change.value {
                    if !kind.has_value() {
                        return Err("control cannot receive a value");
                    }
                    kind.validate(value)?;
                }
                change.text.map(native_text).transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        for (change, text) in changes.into_iter().zip(texts) {
            let widget = &mut screen.widgets[usize::from(change.index)];
            let object = widget.object.as_ptr();
            unsafe {
                if let Some([x, y]) = change.position {
                    lv::lv_obj_set_pos(object, x, y);
                }
                if let Some([width, height]) = change.size {
                    lv::lv_obj_set_size(object, width, height);
                }
                if let Some(value) = change.value {
                    controls::value(object, widget.kind, value);
                }
                if let (Some(layer), Some(list)) = (&widget.canvas, change.canvas) {
                    layer.replace(object, list);
                }
                if let Some(text) = text {
                    lv::lv_label_set_text(widget.label.as_ptr(), text.as_ptr());
                    #[cfg(feature = "escope")]
                    {
                        widget.text = text;
                    }
                }
            }
        }
        // TreeSource reads LVGL's cached coordinates. Finish this render's
        // layout before exposing a new revision to observers.
        #[cfg(feature = "escope")]
        unsafe {
            lv::lv_obj_update_layout(self.root.as_ptr());
        }
        self.changed();
        Ok(())
    }

    /// End the current session and clear queued clicks before reusing the root.
    pub fn release(&mut self) {
        if self.screen.take().is_some() {
            self.changed();
        }
        self.events.borrow_mut().clear();
    }

    fn changed(&mut self) {
        #[cfg(feature = "escope")]
        self.layout_changed();
    }
}

fn native_text(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| "UI text contains a NUL")
}

fn widget(
    parent: NonNull<lv::lv_obj_t>,
    index: u8,
    spec: WidgetSpec<'_>,
    queue: &EventQueue,
    fonts: &Fonts,
) -> Result<Widget> {
    let text = native_text(spec.text)?;
    // SAFETY: parent is retained by an adapter on the LVGL owner thread.
    unsafe {
        let kind = spec.appearance.kind;
        let object = match kind {
            Kind::Label | Kind::Icon => lv::lv_label_create(parent.as_ptr()),
            Kind::Button => lv::lv_button_create(parent.as_ptr()),
            Kind::Switch => lv::lv_switch_create(parent.as_ptr()),
            Kind::Slider => lv::lv_slider_create(parent.as_ptr()),
            Kind::Progress => lv::lv_bar_create(parent.as_ptr()),
            Kind::Image => lv::lv_image_create(parent.as_ptr()),
            Kind::Canvas => lv::lv_obj_create(parent.as_ptr()),
        };
        let object = NonNull::new(object).ok_or("could not allocate view widget")?;
        let label = if kind == Kind::Button {
            let Some(label) = NonNull::new(lv::lv_label_create(object.as_ptr())) else {
                lv::lv_obj_delete(object.as_ptr());
                return Err("could not allocate button label");
            };
            lv::lv_obj_center(label.as_ptr());
            label
        } else {
            object
        };
        if kind == Kind::Canvas {
            lv::lv_obj_remove_style_all(object.as_ptr());
        }
        let [x, y] = spec.position;
        let [width, height] = spec.size;
        lv::lv_obj_set_pos(object.as_ptr(), x, y);
        lv::lv_obj_set_size(object.as_ptr(), width, height);
        if kind.has_text() {
            lv::lv_label_set_text(label.as_ptr(), text.as_ptr());
        }
        controls::style(object.as_ptr(), label.as_ptr(), spec.appearance, fonts);
        controls::value(object.as_ptr(), kind, spec.value);
        let image =
            (kind == Kind::Image).then(|| Image::attach(object.as_ptr(), spec.appearance.image));

        let mut widget = Widget {
            kind,
            _image: image,
            canvas: None,
            object,
            label,
            #[cfg(feature = "escope")]
            text,
            click: None,
        };
        if let Some(list) = spec.canvas {
            widget.canvas = Some(canvas::Layer::attach(object.as_ptr(), list)?);
        }
        if kind == Kind::Button || kind.interactive() {
            let click = Box::into_raw(Box::new(Click {
                kind,
                index,
                queue: Rc::clone(queue),
            }));
            widget.click = NonNull::new(click);
            let descriptor = lv::lv_obj_add_event_cb(
                object.as_ptr(),
                Some(clicked),
                if kind.interactive() {
                    lv::lv_event_code_t_LV_EVENT_VALUE_CHANGED
                } else {
                    lv::lv_event_code_t_LV_EVENT_CLICKED
                },
                click.cast(),
            );
            if descriptor.is_null() {
                return Err("could not register view click");
            }
        }
        Ok(widget)
    }
}

#[cfg(test)]
mod tests;
