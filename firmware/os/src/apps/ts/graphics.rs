//! Native app framebuffer and immutable access for the UI task.
use super::{
    abi,
    host::{invalid, output, HostError},
};
use alloc::sync::Arc;
use app_host::{
    esp_err,
    graphics::{Framebuffer, Rect, Rectangles},
};

pub struct Publication {
    screen: Arc<Framebuffer>,
    rectangles: Rectangles,
}
impl Publication {
    pub fn full_screen_pixels(&self) -> Option<&[u8]> {
        use crate::services::display::geometry::{HEIGHT, WIDTH};
        let [rect] = &*self.rectangles else {
            return None;
        };
        (rect.x == 0
            && rect.y == 0
            && rect.width == WIDTH as i32
            && rect.height == HEIGHT as i32
            && self.screen.width == WIDTH as u16
            && self.screen.height == HEIGHT as u16)
            .then(|| self.screen.pixels())
    }
}
/// The view borrows the published framebuffer until the UI finishes copying.
pub struct Blit<'a> {
    pub x0: u16,
    pub y0: u16,
    pub x1: u16,
    pub y1: u16,
    pub pixels: *const u8,
    pub stride: usize,
    _owner: &'a [u8],
}
pub struct Blits<'a> {
    frame: &'a Publication,
    rectangles: core::slice::Iter<'a, Rect>,
}
impl<'a> Iterator for Blits<'a> {
    type Item = Blit<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let r = self.rectangles.next()?;
        let stride = usize::from(self.frame.screen.width) * 2;
        let pixels = &self.frame.screen.pixels()[r.y as usize * stride + r.x as usize * 2..];
        Some(Blit {
            x0: r.x as u16,
            y0: r.y as u16,
            x1: (r.x + r.width) as u16,
            y1: (r.y + r.height) as u16,
            pixels: pixels.as_ptr(),
            stride,
            _owner: pixels,
        })
    }
}
impl<'a> IntoIterator for &'a Publication {
    type Item = Blit<'a>;
    type IntoIter = Blits<'a>;

    fn into_iter(self) -> Self::IntoIter {
        Blits {
            frame: self,
            rectangles: self.rectangles.iter(),
        }
    }
}
#[derive(Default)]
pub(super) struct Graphics {
    pub(super) screen: Option<Arc<Framebuffer>>,
    pub(super) ui: bool,
}

impl Graphics {
    fn screen(&mut self) -> Result<&mut Framebuffer, HostError> {
        let screen = self
            .screen
            .as_mut()
            .ok_or_else(|| invalid("display is closed"))?;
        Arc::get_mut(screen)
            .ok_or_else(|| HostError::new(esp_err::INVALID_STATE, "display frame is pending"))
    }

    pub(super) fn present_frame(&mut self) -> Result<Option<Publication>, HostError> {
        let rectangles = output(self.screen()?.rectangles(false))?;
        Ok((!rectangles.is_empty()).then(|| Publication {
            screen: Arc::clone(self.screen.as_ref().unwrap()),
            rectangles,
        }))
    }
    pub(super) fn presented(&mut self) -> Result<(), HostError> {
        self.screen()?.presented();
        Ok(())
    }
    pub fn draw(&mut self, draw: abi::Draw) -> Result<(), HostError> {
        let screen = self.screen()?;
        if let Some(lines) = draw.waveform_lines() {
            for coordinates in lines {
                output(screen.draw(2, coordinates, draw.color, 0.0, 0.0))?;
            }
            return Ok(());
        }
        output(screen.draw(draw.operation, draw.coordinates, draw.color, 0.0, 0.0))
    }
    fn ensure_unleased(&self) -> Result<(), HostError> {
        if self.ui || self.screen.is_some() {
            return Err(invalid("screen already leased"));
        }
        Ok(())
    }

    pub(super) fn open_screen(&mut self, width: u16, height: u16) -> Result<(), HostError> {
        const LIMIT_BYTES: usize = 4 * 1024 * 1024;
        self.ensure_unleased()?;
        if usize::from(width) * usize::from(height) > LIMIT_BYTES / 2 {
            return Err(HostError::new(
                esp_err::NO_MEM,
                "native graphics budget exceeded",
            ));
        }
        self.screen = Some(Arc::new(output(Framebuffer::new(width, height, 1))?));
        Ok(())
    }

    pub(super) fn close_screen(&mut self) {
        self.screen = None;
    }

    pub(super) fn begin_frame(&mut self, clear: Option<u32>) -> Result<(), HostError> {
        output(self.screen()?.begin(clear))
    }

    pub(super) fn photo(
        &mut self,
        x: i32,
        y: i32,
        frame: &app_host::image::Frame,
    ) -> Result<(), HostError> {
        output(self.screen()?.bitmap(
            x,
            y,
            frame.width,
            frame.height,
            0,
            &frame.pixels,
            app_host::graphics::BitmapOptions {
                mode: 0,
                width: frame.width.into(),
                height: frame.height.into(),
                source_x: 0,
                source_y: 0,
                source_width: frame.width.into(),
                source_height: frame.height.into(),
                opacity: 255,
            },
        ))
    }

    pub(super) fn text_default_font(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        size: i32,
        color: u32,
    ) -> Result<(), HostError> {
        output(self.screen()?.text(x, y, text, size, color, None))
    }
}
