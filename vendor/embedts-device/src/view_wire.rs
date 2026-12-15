//! Little-endian ABI 4 payloads for the foreground View service.
use alloc::{rc::Rc, vec::Vec};

pub const MOUNT: u8 = 1;
pub const RENDER: u8 = 2;
pub const POLL_ACTIONS: u8 = 3;
/// Separate `view.unmount` v1 capability, not implied by the original View service.
pub const UNMOUNT: u8 = 4;
/// Value-bearing event pairs are only requested for interactive controls.
pub const POLL_VALUES: u8 = 5;
pub const BASE_WIDGETS: usize = 16;
pub const WIDGETS_MAX: usize = 32;
pub const EVENTS_MAX: usize = 256;
pub const REQUEST_BYTES_MAX: usize = 16 * 1024;

const POSITION: u8 = 1;
const SIZE: u8 = 2;
const TEXT: u8 = 4;
const VALUE: u8 = 8;
const CANVAS: u8 = 16;
const STYLED: u8 = 0x80;

type Result<T> = core::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Label,
    Button,
    Switch,
    Slider,
    Progress,
    Image,
    Icon,
    Canvas,
}
impl Kind {
    pub fn interactive(self) -> bool {
        matches!(self, Self::Switch | Self::Slider)
    }
    pub fn has_value(self) -> bool {
        self.interactive() || self == Self::Progress
    }
    pub fn has_text(self) -> bool {
        matches!(self, Self::Label | Self::Button | Self::Icon)
    }
    pub fn validate(self, value: u8) -> Result<()> {
        let max = match self {
            Self::Switch => 1,
            Self::Slider | Self::Progress => 100,
            _ => 0,
        };
        if value > max {
            return Err("invalid view value");
        }
        Ok(())
    }
}

/// 0 = inherited color/font. Radius 255 keeps the host default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub color: u32,
    pub accent: u32,
    pub font: u8,
    pub radius: u8,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            color: 0,
            accent: 0,
            font: 0,
            radius: 255,
        }
    }
}
impl Style {
    fn validate(self) -> Result<()> {
        if self.font > 3
            || [self.color, self.accent]
                .iter()
                .any(|&c| c != 0 && c >> 24 != 255)
        {
            return Err("invalid view style");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Appearance<'a> {
    pub kind: Kind,
    pub style: Style,
    /// Image only: width, height, then tightly packed little-endian RGB565.
    pub image: &'a [u8],
}
fn image_len(width: u8, height: u8) -> Result<usize> {
    if !(1..=32).contains(&width) || !(1..=32).contains(&height) {
        return Err("invalid view image dimensions");
    }
    Ok(2 + width as usize * height as usize * 2)
}

/// `view.canvas` v1. One opaque, input-transparent display list. Local
/// coordinates are signed; zero extents are invisible. No pointer crosses ABI.
pub const RECTS_MAX: usize = 32;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub rgb565: u16,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Canvas {
    pub clear: u16,
    pub rects: Vec<Rect>,
}
impl Canvas {
    fn encode(&self, bytes: &mut Vec<u8>) -> Result<()> {
        if self.rects.len() > RECTS_MAX {
            return Err("too many embedded canvas rectangles");
        }
        bytes.push(self.rects.len() as u8);
        bytes.extend_from_slice(&self.clear.to_le_bytes());
        for r in &self.rects {
            for word in [r.x as u16, r.y as u16, r.width, r.height, r.rgb565] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        Ok(())
    }
    // Do not pass LVGL's special coordinate/size encodings to the host.
    pub fn bounds(position: Option<[i32; 2]>, size: Option<[i32; 2]>) -> Result<()> {
        if position.is_some_and(|p| p.iter().any(|&n| i16::try_from(n).is_err()))
            || size.is_some_and(|s| s.iter().any(|n| !(1..=4096).contains(n)))
        {
            return Err("invalid embedded canvas bounds");
        }
        Ok(())
    }
}

pub struct WidgetSpec<'a> {
    pub appearance: Appearance<'a>,
    pub canvas: Option<Rc<Canvas>>,
    pub value: u8,
    pub position: [i32; 2],
    pub size: [i32; 2],
    pub text: &'a str,
}

pub struct Change<'a> {
    pub index: u8,
    pub canvas: Option<Rc<Canvas>>,
    pub value: Option<u8>,
    pub position: Option<[i32; 2]>,
    pub size: Option<[i32; 2]>,
    pub text: Option<&'a str>,
}

pub enum Request<'a> {
    Mount(Vec<WidgetSpec<'a>>),
    Render(Vec<Change<'a>>),
    PollActions,
    PollValues,
    Unmount,
}

pub fn encode_mount<'a>(widgets: impl ExactSizeIterator<Item = WidgetSpec<'a>>) -> Result<Vec<u8>> {
    if widgets.len() > WIDGETS_MAX {
        return Err("view exceeds its screen widget limit");
    }
    let mut bytes = alloc::vec![MOUNT, widgets.len() as u8];
    for widget in widgets {
        let Appearance { kind, style, image } = widget.appearance;
        kind.validate(widget.value)?;
        style.validate()?;
        if !kind.has_text() && !widget.text.is_empty() {
            return Err("unexpected control text");
        }
        let styled = style != Style::default();
        bytes.push(kind as u8 | if styled { STYLED } else { 0 });
        if styled {
            bytes.extend_from_slice(&style.color.to_le_bytes());
            bytes.extend_from_slice(&style.accent.to_le_bytes());
            bytes.extend_from_slice(&[style.font, style.radius]);
        }
        if kind.has_value() {
            bytes.push(widget.value);
        }
        if kind == Kind::Image {
            if image.len() < 2 || image.len() != image_len(image[0], image[1])? {
                return Err("invalid view pixels");
            }
            bytes.extend_from_slice(image);
        } else if !image.is_empty() {
            return Err("unexpected view pixels");
        }
        if (kind == Kind::Canvas) != widget.canvas.is_some() {
            return Err("expected display list only for canvas");
        }
        if let Some(canvas) = widget.canvas {
            Canvas::bounds(Some(widget.position), Some(widget.size))?;
            canvas.encode(&mut bytes)?;
        }
        encode_pair(&mut bytes, widget.position);
        encode_pair(&mut bytes, widget.size);
        encode_text(&mut bytes, widget.text)?;
    }
    Ok(bytes)
}

pub fn encode_render<'a>(changes: impl IntoIterator<Item = Change<'a>>) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    for change in changes {
        let mut fields = 0;
        if change.position.is_some() {
            fields |= POSITION;
        }
        if change.size.is_some() {
            fields |= SIZE;
        }
        if change.text.is_some() {
            fields |= TEXT;
        }
        if change.value.is_some() {
            fields |= VALUE;
        }
        if change.canvas.is_some() {
            fields |= CANVAS;
        }
        if fields == 0 {
            continue;
        }
        if bytes.is_empty() {
            bytes.extend_from_slice(&[RENDER, 0]);
        }
        if bytes[1] as usize == WIDGETS_MAX {
            return Err("view exceeds its screen widget limit");
        }
        bytes[1] += 1;
        bytes.extend_from_slice(&[change.index, fields]);
        if let Some(position) = change.position {
            encode_pair(&mut bytes, position);
        }
        if let Some(size) = change.size {
            encode_pair(&mut bytes, size);
        }
        if let Some(text) = change.text {
            encode_text(&mut bytes, text)?;
        }
        if let Some(v) = change.value {
            bytes.push(v);
        }
        if let Some(canvas) = change.canvas {
            canvas.encode(&mut bytes)?;
        }
    }
    if bytes.len() > REQUEST_BYTES_MAX {
        return Err("view request exceeds its byte limit");
    }
    Ok((!bytes.is_empty()).then_some(bytes))
}

fn encode_pair(bytes: &mut Vec<u8>, pair: [i32; 2]) {
    for value in pair {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
}

fn encode_text(bytes: &mut Vec<u8>, text: &str) -> Result<()> {
    if bytes.len() + 2 + text.len() > REQUEST_BYTES_MAX {
        return Err("view request exceeds its byte limit");
    }
    bytes.extend_from_slice(&(text.len() as u16).to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    Ok(())
}

impl<'a> Request<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > REQUEST_BYTES_MAX {
            return Err("view request exceeds its byte limit");
        }
        let mut reader = Reader(bytes);
        let request = match reader.byte()? {
            MOUNT => {
                let count = reader.count()?;
                let mut widgets = Vec::with_capacity(count);
                for _ in 0..count {
                    let tag = reader.byte()?;
                    let kind = match tag & !STYLED {
                        0 => Kind::Label,
                        1 => Kind::Button,
                        2 => Kind::Switch,
                        3 => Kind::Slider,
                        4 => Kind::Progress,
                        5 => Kind::Image,
                        6 => Kind::Icon,
                        7 => Kind::Canvas,
                        _ => return Err("unknown view widget type"),
                    };
                    let style = if tag & STYLED != 0 {
                        let s = Style {
                            color: u32::from_le_bytes(reader.take(4)?.try_into().unwrap()),
                            accent: u32::from_le_bytes(reader.take(4)?.try_into().unwrap()),
                            font: reader.byte()?,
                            radius: reader.byte()?,
                        };
                        s.validate()?;
                        s
                    } else {
                        Style::default()
                    };
                    let value = if kind.has_value() { reader.byte()? } else { 0 };
                    kind.validate(value)?;
                    let image = if kind == Kind::Image {
                        let &[w, h, ..] = reader.0 else {
                            return Err("truncated view image");
                        };
                        reader.take(image_len(w, h)?)?
                    } else {
                        &[]
                    };
                    let spec = WidgetSpec {
                        appearance: Appearance { kind, style, image },
                        canvas: (kind == Kind::Canvas)
                            .then(|| reader.canvas())
                            .transpose()?,
                        value,
                        position: reader.pair()?,
                        size: reader.size()?,
                        text: reader.text()?,
                    };
                    if kind == Kind::Canvas {
                        Canvas::bounds(Some(spec.position), Some(spec.size))?;
                    }
                    if !kind.has_text() && !spec.text.is_empty() {
                        return Err("unexpected control text");
                    }
                    widgets.push(spec);
                }
                Self::Mount(widgets)
            }
            RENDER => {
                let count = reader.count()?;
                let mut changes = Vec::with_capacity(count);
                let mut used = 0u32;
                for _ in 0..count {
                    let index = reader.byte()?;
                    if index as usize >= WIDGETS_MAX || used & (1 << index) != 0 {
                        return Err("invalid or duplicate view widget index");
                    }
                    used |= 1 << index;
                    let fields = reader.byte()?;
                    if fields == 0 || fields & !(POSITION | SIZE | TEXT | VALUE | CANVAS) != 0 {
                        return Err("invalid view update fields");
                    }
                    changes.push(Change {
                        index,
                        position: (fields & POSITION != 0)
                            .then(|| reader.pair())
                            .transpose()?,
                        size: (fields & SIZE != 0).then(|| reader.size()).transpose()?,
                        text: (fields & TEXT != 0).then(|| reader.text()).transpose()?,
                        value: (fields & VALUE != 0).then(|| reader.byte()).transpose()?,
                        canvas: (fields & CANVAS != 0)
                            .then(|| reader.canvas())
                            .transpose()?,
                    });
                }
                Self::Render(changes)
            }
            POLL_ACTIONS => Self::PollActions,
            POLL_VALUES => Self::PollValues,
            UNMOUNT => Self::Unmount,
            _ => return Err("unknown view operation"),
        };
        if !reader.0.is_empty() {
            return Err("trailing bytes in view request");
        }
        Ok(request)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let (value, rest) = self
            .0
            .split_at_checked(size)
            .ok_or("truncated view request")?;
        self.0 = rest;
        Ok(value)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn canvas(&mut self) -> Result<Rc<Canvas>> {
        let count = usize::from(self.byte()?);
        if count > RECTS_MAX {
            return Err("too many embedded canvas rectangles");
        }
        let mut word =
            || -> Result<u16> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap())) };
        let clear = word()?;
        let mut rects = Vec::with_capacity(count);
        for _ in 0..count {
            rects.push(Rect {
                x: word()? as i16,
                y: word()? as i16,
                width: word()?,
                height: word()?,
                rgb565: word()?,
            });
        }
        Ok(Rc::new(Canvas { clear, rects }))
    }

    fn count(&mut self) -> Result<usize> {
        let count = usize::from(self.byte()?);
        if count > WIDGETS_MAX {
            return Err("view exceeds its screen widget limit");
        }
        Ok(count)
    }

    fn pair(&mut self) -> Result<[i32; 2]> {
        let x = i32::from_le_bytes(self.take(4)?.try_into().unwrap());
        let y = i32::from_le_bytes(self.take(4)?.try_into().unwrap());
        Ok([x, y])
    }

    fn size(&mut self) -> Result<[i32; 2]> {
        let [width, height] = self.pair()?;
        if width <= 0 || height <= 0 {
            return Err("positive widget size required");
        }
        Ok([width, height])
    }

    fn text(&mut self) -> Result<&'a str> {
        let len = u16::from_le_bytes(self.take(2)?.try_into().unwrap());
        core::str::from_utf8(self.take(len as usize)?).map_err(|_| "invalid view text UTF-8")
    }
}
