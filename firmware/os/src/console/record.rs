//! One queue entry per logical line. A CDC packet boundary is not a reply
//! boundary: a long @ok line must never be truncated or mixed with logs.
use alloc::vec::Vec;
use core::fmt::{self, Write};

const PACKET: usize = 160;
const MAX_REPLY: usize = 4096;

pub(super) enum Record {
    Inline(Line),
    Reboot(Line),
    Long(Vec<u8>),
}

pub(super) struct Line {
    bytes: [u8; PACKET],
    len: u8,
}

impl Line {
    pub(super) fn new() -> Self {
        Self {
            bytes: [0; PACKET],
            len: 0,
        }
    }

    pub(super) fn finish(mut self) -> Record {
        let n = self.len as usize;
        self.bytes[n..n + 2].copy_from_slice(b"\r\n");
        self.len += 2;
        Record::Inline(self)
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let n = self.len as usize;
        let count = text.floor_char_boundary((PACKET - 2 - n).min(text.len()));
        self.bytes[n..n + count].copy_from_slice(&text.as_bytes()[..count]);
        self.len += count as u8;
        Ok(())
    }
}

impl Record {
    pub(super) fn reply(text: &str) -> Self {
        if text.len() <= PACKET - 2 {
            let mut line = Line::new();
            let _ = line.write_str(text);
            return line.finish();
        }
        let mut bytes = Vec::new();
        if text.len() > MAX_REPLY || bytes.try_reserve_exact(text.len() + 2).is_err() {
            return Self::reply("@err console reply too large");
        }
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\r\n");
        Self::Long(bytes)
    }

    pub(super) fn reboot(text: &str) -> Option<Self> {
        match Self::reply(text) {
            Self::Inline(line) if text.len() <= PACKET - 2 => Some(Self::Reboot(line)),
            _ => None,
        }
    }

    pub(super) fn packets(&self) -> core::slice::Chunks<'_, u8> {
        let bytes = match self {
            Self::Inline(line) | Self::Reboot(line) => &line.bytes[..line.len as usize],
            Self::Long(bytes) => bytes.as_slice(),
        };
        bytes.chunks(PACKET)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_chunks_preserve_one_protocol_line_and_utf8() {
        for size in [0, 157, 158, 159, 160, 161, 318, 319, MAX_REPLY] {
            let text = "a".repeat(size);
            let r = Record::reply(&text);
            assert_eq!(
                r.packets().flatten().copied().collect::<Vec<_>>(),
                format!("{text}\r\n").as_bytes()
            );
            assert!(matches!(r, Record::Inline(_)) == (size <= PACKET - 2));
        }
        let listing = format!("@ok ls {} 团子 photo", "a".repeat(151));
        let r = Record::reply(&listing);
        assert_eq!(
            r.packets().flatten().copied().collect::<Vec<_>>(),
            format!("{listing}\r\n").as_bytes()
        );
        assert!(Record::reply(&"a".repeat(MAX_REPLY + 1))
            .packets()
            .next()
            .unwrap()
            .starts_with(b"@err "));
    }
    #[test]
    fn log_truncation_and_reboot_fence_are_not_protocol_continuations() {
        let mut line = Line::new();
        write!(line, "{}团", "a".repeat(157)).unwrap();
        let r = line.finish();
        assert_eq!(r.packets().len(), 1);
        assert!(core::str::from_utf8(r.packets().next().unwrap())
            .unwrap()
            .ends_with("\r\n"));
        assert!(matches!(
            Record::reboot("@ok reboot"),
            Some(Record::Reboot(_))
        ));
        assert!(Record::reboot(&"x".repeat(PACKET)).is_none());
    }
}
