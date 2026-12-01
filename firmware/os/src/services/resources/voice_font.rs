//! Optional 20px CJK text resource, loaded once on first voice use. It lives on
//! NAND independently of the main application image.
use crate::formats::bitmap_font::FontData;
use crate::platform::runtime::buffers::ExternalBytes;
pub const PATH: &str = "/data/ui/voice-20.bin";
pub const STAGING: &str = "/data/ui/.voice-font-incoming";
pub const STAGED: &str = "/data/ui/.voice-font-incoming/font/font.bin";
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

pub struct Font {
    bytes: ExternalBytes,
}
impl Font {
    fn size(vfs: &mut fs::Vfs, path: &str) -> Result<usize, &'static str> {
        let size = vfs.stat(path).map_err(|_| "请先安装语音中文字库")?.size as usize;
        if !(16..=MAX_BYTES).contains(&size) {
            return Err("语音字库大小无效");
        }
        Ok(size)
    }
    fn validated(bytes: ExternalBytes) -> Result<Self, &'static str> {
        let data = FontData::parse(&bytes).map_err(|_| "语音字库格式无效")?;
        if data.line_height() != 26 || data.base_line() != 5 {
            return Err("语音字库需要 20px 字号");
        }
        if !(0x4e00..=0x9fff)
            .chain(0x20..=0x7e)
            .all(|cp| data.find(cp).is_some())
        {
            return Err("语音字库缺少中文或英文字符");
        }
        Ok(Self { bytes })
    }
    pub fn read(vfs: &mut fs::Vfs, path: &str) -> Result<Self, &'static str> {
        let size = Self::size(vfs, path)?;
        let mut bytes = ExternalBytes::try_zeroed(size).map_err(|_| "语音字库需要连续 PSRAM")?;
        let fd = vfs
            .open(path, fs::OpenFlags::READ)
            .map_err(|_| "无法打开语音字库")?;
        let result = (|| {
            let mut offset = 0;
            while offset < size {
                let end = (offset + 4096).min(size);
                let n = vfs
                    .read(fd, &mut bytes[offset..end])
                    .map_err(|_| "无法读取语音字库")?;
                if n == 0 {
                    return Err("语音字库被截断");
                }
                offset += n;
            }
            Ok(())
        })();
        let closed = vfs.close(fd);
        result?;
        closed.map_err(|_| "无法关闭语音字库")?;
        Self::validated(bytes)
    }
    pub fn data(&self) -> FontData<'_> {
        // SAFETY: read validated this immutable owned allocation.
        unsafe { FontData::from_validated(&self.bytes) }
    }
}
pub fn commit(vfs: &mut fs::Vfs) -> Result<(), &'static str> {
    drop(Font::read(vfs, STAGED)?);
    vfs.rename(STAGED, PATH).map_err(|_| "无法保存语音字库")
}
