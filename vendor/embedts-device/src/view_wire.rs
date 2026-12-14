//! Little-endian ABI 4 payloads for the foreground View service.
use alloc::vec::Vec;

pub const MOUNT: u8 = 1;
pub const RENDER: u8 = 2;
pub const POLL_ACTIONS: u8 = 3;
/// Separate `view.unmount` v1 capability, not implied by the original View service.
pub const UNMOUNT: u8 = 4;
pub const WIDGETS_MAX: usize = 16;
pub const EVENTS_MAX: usize = 256;
pub const REQUEST_BYTES_MAX: usize = 16 * 1024;

const POSITION: u8 = 1;
const SIZE: u8 = 2;
const TEXT: u8 = 4;

type Result<T> = core::result::Result<T, &'static str>;

pub struct WidgetSpec<'a> {
    pub button: bool,
    pub position: [i32; 2],
    pub size: [i32; 2],
    pub text: &'a str,
}

pub struct Change<'a> {
    pub index: u8,
    pub position: Option<[i32; 2]>,
    pub size: Option<[i32; 2]>,
    pub text: Option<&'a str>,
}

pub enum Request<'a> {
    Mount(Vec<WidgetSpec<'a>>),
    Render(Vec<Change<'a>>),
    PollActions,
    Unmount,
}

pub fn encode_mount<'a>(widgets: impl ExactSizeIterator<Item = WidgetSpec<'a>>) -> Result<Vec<u8>> {
    if widgets.len() > WIDGETS_MAX {
        return Err("view exceeds its screen widget limit");
    }
    let mut bytes = alloc::vec![MOUNT, widgets.len() as u8];
    for widget in widgets {
        bytes.push(u8::from(widget.button));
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
                    let button = match reader.byte()? {
                        0 => false,
                        1 => true,
                        _ => return Err("unknown view widget type"),
                    };
                    widgets.push(WidgetSpec {
                        button,
                        position: reader.pair()?,
                        size: reader.size()?,
                        text: reader.text()?,
                    });
                }
                Self::Mount(widgets)
            }
            RENDER => {
                let count = reader.count()?;
                let mut changes = Vec::with_capacity(count);
                let mut used = 0u16;
                for _ in 0..count {
                    let index = reader.byte()?;
                    if index as usize >= WIDGETS_MAX || used & (1 << index) != 0 {
                        return Err("invalid or duplicate view widget index");
                    }
                    used |= 1 << index;
                    let fields = reader.byte()?;
                    if fields == 0 || fields & !(POSITION | SIZE | TEXT) != 0 {
                        return Err("invalid view update fields");
                    }
                    changes.push(Change {
                        index,
                        position: (fields & POSITION != 0)
                            .then(|| reader.pair())
                            .transpose()?,
                        size: (fields & SIZE != 0).then(|| reader.size()).transpose()?,
                        text: (fields & TEXT != 0).then(|| reader.text()).transpose()?,
                    });
                }
                Self::Render(changes)
            }
            POLL_ACTIONS => Self::PollActions,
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
