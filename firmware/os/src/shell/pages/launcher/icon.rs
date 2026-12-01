//! A mounted tile retains the service thread's immutable pixels through its
//! props. Only the descriptor and native image object live on the UI thread.
use crate::apps::registry::Icon;
use alloc::{boxed::Box, sync::Arc};
use core::ptr::NonNull;
use rs_lvgl::sys;
use rs_lvgl_ui::{CustomObject, CustomWidget, NativeObject, Obj, UiError};

unsafe extern "C" {
    fn lv_image_cache_drop(src: *const core::ffi::c_void);
}

#[derive(Default)]
pub(super) struct Image {
    descriptor: Option<Box<sys::lv_image_dsc_t>>,
}
impl Image {
    fn retire(&self) {
        if let Some(old) = self.descriptor.as_deref() {
            // The descriptor is still live. LVGL evicts both pixel and header caches.
            unsafe { lv_image_cache_drop(core::ptr::from_ref(old).cast()) };
        }
    }
}
impl CustomWidget for Image {
    type Props = Arc<Icon>;

    fn validate(icon: &Arc<Icon>) -> Result<(), UiError> {
        let bytes = usize::from(icon.width) * usize::from(icon.height);
        if icon.width == 0 || icon.height == 0 || bytes.checked_mul(2) != Some(icon.rgb565.len()) {
            return Err(UiError::InvalidProperty);
        }
        Ok(())
    }
    fn create(&mut self, parent: &mut Obj<'_>, _: &Arc<Icon>) -> Result<CustomObject, UiError> {
        let image = NonNull::new(unsafe { sys::lv_image_create(parent.raw().as_ptr()) })
            .ok_or(UiError::Allocation)?;
        // This newly created, direct child belongs to the mounted tree on success.
        unsafe { CustomObject::new(parent, image) }
            .inspect_err(|_| unsafe { sys::lv_obj_delete(image.as_ptr()) })
    }
    fn apply_props(&mut self, object: &mut CustomObject, icon: &Arc<Icon>) -> Result<(), UiError> {
        if self
            .descriptor
            .as_ref()
            .is_some_and(|d| d.data == icon.rgb565.as_ptr())
        {
            return Ok(());
        }
        let mut d = Box::new(sys::lv_image_dsc_t::default());
        d.header.set_magic(sys::LV_IMAGE_HEADER_MAGIC);
        d.header
            .set_cf(sys::lv_color_format_t_LV_COLOR_FORMAT_RGB565);
        d.header.set_w(u32::from(icon.width));
        d.header.set_h(u32::from(icon.height));
        d.header.set_stride(u32::from(icon.width) * 2);
        d.data_size = icon.rgb565.len() as u32;
        d.data = icon.rgb565.as_ptr();
        self.retire();
        // Old and new props are both alive throughout apply_props. Swap the
        // native reference before releasing the old descriptor.
        unsafe {
            sys::lv_image_set_src(object.obj().raw().as_ptr(), core::ptr::from_ref(&*d).cast())
        };
        self.descriptor = Some(d);
        Ok(())
    }
    fn delete(&mut self, _: &mut CustomObject) {
        self.retire();
        // The reconciler drops the descriptor and props after native deletion.
    }
}
