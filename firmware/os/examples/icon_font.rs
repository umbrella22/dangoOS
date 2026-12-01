//! Extract the five native 48 px icons from the locked LVGL font into MFNT.
//! Run with --write to regenerate the asset. With no arguments it verifies it.
use rs_lvgl::sys;
use rs_lvgl_ui::symbol;
use std::{fs, path::Path, ptr, slice};

fn icon_font() -> Vec<u8> {
    let icons = [
        symbol::OK,
        symbol::SETTINGS,
        symbol::IMAGE,
        symbol::BELL,
        symbol::GPS,
    ];
    let mut table = Vec::new();
    let mut pixels = Vec::new();
    // SAFETY: the host dependency defines this immutable, static LVGL font.
    let font = unsafe { &sys::lv_font_montserrat_48 };
    let mut header = b"MFNT\x01\x04".to_vec();
    for field in [font.line_height, font.base_line, icons.len() as i32] {
        header.extend(u16::try_from(field).unwrap().to_le_bytes());
    }
    header.extend([0; 4]);
    for icon in icons {
        let mut letters = icon.chars();
        let cp = letters.next().unwrap() as u32;
        assert!(letters.next().is_none());
        // SAFETY: LVGL initializes this output from a static, uncompressed glyph.
        let mut glyph = unsafe { std::mem::zeroed() };
        assert!(unsafe { sys::lv_font_get_glyph_dsc(font, &mut glyph, cp, 0) });
        assert!(ptr::eq(glyph.resolved_font, font));
        assert_eq!(
            glyph.format,
            sys::lv_font_glyph_format_t_LV_FONT_GLYPH_FORMAT_A4
        );
        assert_eq!(glyph.box_w % 2, 0, "rows must start on whole bytes");
        let stride = glyph.box_w / 2;
        assert!(glyph.stride == 0 || glyph.stride == stride);
        let len = usize::from(stride) * usize::from(glyph.box_h);
        // SAFETY: the descriptor above identifies this glyph's static A4 raster.
        let bitmap = unsafe { sys::lv_font_get_glyph_static_bitmap(&mut glyph) };
        assert!(!bitmap.is_null());
        table.extend(cp.to_le_bytes());
        table.extend(u32::try_from(pixels.len()).unwrap().to_le_bytes());
        table.extend(glyph.adv_w.to_le_bytes());
        table.extend([
            u8::try_from(glyph.box_w).unwrap(),
            u8::try_from(glyph.box_h).unwrap(),
        ]);
        table.extend([
            i8::try_from(glyph.ofs_x).unwrap() as u8,
            i8::try_from(glyph.ofs_y).unwrap() as u8,
            0,
            0,
        ]);
        pixels.extend_from_slice(unsafe { slice::from_raw_parts(bitmap.cast::<u8>(), len) });
    }
    header.extend(table);
    header.extend(pixels);
    header
}

fn main() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/assets/hub-icons-48.bin");
    let bytes = icon_font();
    match std::env::args().nth(1).as_deref() {
        Some("--write") => fs::write(path, bytes).unwrap(),
        None => assert!(
            fs::read(path).unwrap() == bytes,
            "regenerate hub-icons-48.bin"
        ),
        _ => panic!("usage: icon_font [--write]"),
    }
}
