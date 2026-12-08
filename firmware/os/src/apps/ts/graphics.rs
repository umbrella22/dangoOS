//! Native app framebuffer and immutable snapshots for the UI task.
use super::{
    abi,
    host::{invalid, output, HostError},
};
use alloc::{sync::Arc, vec::Vec};
use app_host::{
    esp_err,
    graphics::{Framebuffer, Rect, Rectangles},
};

pub struct Publication {
    pub pixels: Arc<Vec<u8>>,
    pub rectangles: Rectangles,
    pub width: u16,
}
/// The view borrows a publication that retains its immutable pixel allocation.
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
        let stride = usize::from(self.frame.width) * 2;
        let pixels = &self.frame.pixels[r.y as usize * stride + r.x as usize * 2..];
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
    pub(super) screen: Option<Framebuffer>,
    pub(super) ui: bool,
    publication: Option<Arc<Vec<u8>>>,
}

impl Graphics {
    fn reserve(&self, bytes: usize) -> Result<(), HostError> {
        const LIMIT: usize = 4 * 1024 * 1024;
        let used = self.screen.as_ref().map_or(0, Framebuffer::bytes)
            + self.publication.as_ref().map_or(0, |pixels| pixels.len());
        if used.saturating_add(bytes) > LIMIT {
            return Err(HostError::new(
                esp_err::NO_MEM,
                "native graphics budget exceeded",
            ));
        }
        Ok(())
    }

    fn screen(&mut self) -> Result<&mut Framebuffer, HostError> {
        self.screen
            .as_mut()
            .ok_or_else(|| invalid("display is closed"))
    }

    pub(super) fn present_frame(&mut self) -> Result<Publication, HostError> {
        let (rectangles, width, length) = {
            let screen = self.screen()?;
            (
                output(screen.rectangles(false))?,
                screen.width,
                screen.pixels().len(),
            )
        };
        if !rectangles.is_empty() {
            let source = self.screen.as_ref().unwrap().pixels();
            if let Some(bytes) = self
                .publication
                .as_mut()
                .and_then(Arc::get_mut)
                .filter(|bytes| bytes.len() == length)
            {
                let stride = usize::from(width) * 2;
                for rect in &rectangles {
                    let start = rect.x as usize * 2;
                    let count = rect.width as usize * 2;
                    for row in rect.y as usize..(rect.y + rect.height) as usize {
                        let offset = row * stride + start;
                        bytes[offset..offset + count]
                            .copy_from_slice(&source[offset..offset + count]);
                    }
                }
            } else {
                // An outstanding UI consumer keeps its immutable snapshot.
                // Allocate a new snapshot only when exclusive reuse is impossible.
                self.reserve(length)?;
                let mut bytes = output(app_host::graphics::buffer(length))?;
                bytes.copy_from_slice(self.screen.as_ref().unwrap().pixels());
                self.publication = Some(Arc::new(bytes));
            }
        }
        Ok(Publication {
            pixels: self
                .publication
                .clone()
                .unwrap_or_else(|| Arc::new(Vec::new())),
            rectangles,
            width,
        })
    }
    pub fn presented(&mut self) {
        if let Some(s) = self.screen.as_mut() {
            s.presented();
        }
    }
    pub fn draw(&mut self, draw: abi::Draw) -> Result<(), HostError> {
        output(
            self.screen()?
                .draw(draw.operation, draw.coordinates, draw.color, 0.0, 0.0),
        )
    }
    fn ensure_unleased(&self) -> Result<(), HostError> {
        if self.ui || self.screen.is_some() {
            return Err(invalid("screen already leased"));
        }
        Ok(())
    }

    pub(super) fn open_screen(&mut self, width: u16, height: u16) -> Result<(), HostError> {
        self.ensure_unleased()?;
        self.reserve(usize::from(width) * usize::from(height) * 2)?;
        self.screen = Some(output(Framebuffer::new(width, height, 1))?);
        Ok(())
    }

    pub(super) fn close_screen(&mut self) {
        self.screen = None;
        self.publication = None;
    }

    pub(super) fn begin_frame(&mut self, clear: Option<u32>) -> Result<(), HostError> {
        output(self.screen()?.begin(clear))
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
