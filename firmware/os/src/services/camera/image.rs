//! SC101IOT/OV3640 UYVY decoding. BT.601 limited-range video levels.
use alloc::{boxed::Box, vec::Vec};
pub const PREVIEW_WIDTH: usize = 360;
pub const PREVIEW_HEIGHT: usize = 270;

pub fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = i32::from(y) - 16;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    [
        ((298 * c + 409 * e + 128) >> 8).clamp(0, 255) as u8,
        ((298 * c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8,
        ((298 * c + 516 * d + 128) >> 8).clamp(0, 255) as u8,
    ]
}
pub fn pixel(source: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
    let at = (y * width + (x & !1)) * 2;
    rgb(source[at + 1 + (x & 1) * 2], source[at], source[at + 2])
}
pub fn preview_row(
    source: &[u8],
    width: usize,
    height: usize,
    y: usize,
    out: &mut [u16],
    mirror: bool,
) {
    for (x, value) in out.iter_mut().enumerate() {
        let source_x = x * width / PREVIEW_WIDTH;
        let [r, g, b] = pixel(
            source,
            width,
            if mirror {
                width - 1 - source_x
            } else {
                source_x
            },
            y * height / PREVIEW_HEIGHT,
        );
        *value = ((u16::from(r) >> 3) << 11) | ((u16::from(g) >> 2) << 5) | (u16::from(b) >> 3);
    }
}
pub fn rgb888(
    source: &[u8],
    width: usize,
    height: usize,
    mirror: bool,
) -> Result<Vec<u8>, &'static str> {
    let pixels = uyvy_pixels(source, width, height)?;
    let rgb_bytes = pixels.checked_mul(3).ok_or("image-size")?;
    let mut out = Vec::with_capacity(rgb_bytes);
    for y in 0..height {
        for x in 0..width {
            out.extend_from_slice(&pixel(
                source,
                width,
                if mirror { width - 1 - x } else { x },
                y,
            ));
        }
    }
    Ok(out)
}

fn uyvy_pixels(source: &[u8], width: usize, height: usize) -> Result<usize, &'static str> {
    let pixels = width.checked_mul(height).ok_or("image-size")?;
    if width == 0
        || height == 0
        || width % 2 != 0
        || source.len() != pixels.checked_mul(2).ok_or("image-size")?
    {
        return Err("image-size");
    }
    Ok(pixels)
}

use jpeg_encoder::{
    ChromaSubsamplingMethod, Encoder, EncodingError, ImageBuffer, JfifWrite, JpegColorType,
    SamplingFactor,
};

struct UyvyFrame<'a> {
    source: &'a [u8],
    width: u16,
    height: u16,
    mirror: bool,
}

impl ImageBuffer for UyvyFrame<'_> {
    fn width(&self) -> u16 {
        self.width
    }
    fn height(&self) -> u16 {
        self.height
    }
    fn get_jpeg_color_type(&self) -> JpegColorType {
        JpegColorType::Ycbcr
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let width = usize::from(self.width);
        let [luma, cb, cr, _] = buffers;
        for x in 0..width {
            let column = if self.mirror { width - 1 - x } else { x };
            let [r, g, b] = pixel(self.source, width, column, usize::from(y));
            let (y, u, v) = jpeg_encoder::rgb_to_ycbcr(r, g, b);
            luma.push(y);
            cb.push(u);
            cr.push(v);
        }
    }
}

struct ChunkWriter<'a> {
    write: &'a mut dyn FnMut(&[u8]) -> Result<(), ()>,
    bytes: [u8; 1024],
    used: usize,
}

impl ChunkWriter<'_> {
    fn flush(&mut self) -> Result<(), EncodingError> {
        if self.used > 0 {
            (self.write)(&self.bytes[..self.used])
                .map_err(|()| EncodingError::Write(Default::default()))?;
            self.used = 0;
        }
        Ok(())
    }
}

impl JfifWrite for ChunkWriter<'_> {
    fn write_all(&mut self, mut data: &[u8]) -> Result<(), EncodingError> {
        while !data.is_empty() {
            let n = (self.bytes.len() - self.used).min(data.len());
            self.bytes[self.used..self.used + n].copy_from_slice(&data[..n]);
            self.used += n;
            data = &data[n..];
            if self.used == self.bytes.len() {
                self.flush()?;
            }
        }
        Ok(())
    }
}

// The four Huffman tables are large. Pass the encoder between these two calls
// on the heap so constructing the tables and writing NAND use separate frames
// on the 16 KiB services stack.
#[inline(never)]
fn camera_encoder<W: JfifWrite>(sink: W, quality: u8) -> Box<Encoder<W>> {
    Box::new(Encoder::new(sink, quality))
}

#[inline(never)]
fn write_frame<W: JfifWrite>(
    mut encoder: Box<Encoder<W>>,
    frame: UyvyFrame<'_>,
) -> Result<(), EncodingError> {
    // Preserve the existing quality-90 boundary and 2x2 box-averaged chroma.
    encoder.set_sampling_factor(if encoder.quality() <= 90 {
        SamplingFactor::F_2_2
    } else {
        SamplingFactor::F_1_1
    });
    encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Average);
    encoder.encode_image(frame)
}

/// Encode baseline JPEG from the DMA rows, using integer color conversion and DCT.
// Release the encoder stack frame before the caller closes and renames the photo.
#[inline(never)]
pub fn encode_jpeg(
    source: &[u8],
    width: u16,
    height: u16,
    mirror: bool,
    quality: u8,
    write: &mut dyn FnMut(&[u8]) -> Result<(), ()>,
) -> Result<(), &'static str> {
    uyvy_pixels(source, width.into(), height.into()).map_err(|_| "photo-encode")?;
    if !(1..=100).contains(&quality) {
        return Err("photo-encode");
    }
    let mut sink = ChunkWriter {
        write,
        bytes: [0; 1024],
        used: 0,
    };
    write_frame(
        camera_encoder(&mut sink, quality),
        UyvyFrame {
            source,
            width,
            height,
            mirror,
        },
    )
    .and_then(|()| sink.flush())
    .map_err(|e| match e {
        EncodingError::Write(_) => "photo-storage",
        _ => "photo-encode",
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use jpeg_encoder::ColorType;

    #[test]
    fn streaming_matches_packed_jpeg_at_edges_and_sampling_boundary() {
        for (width, height) in [(2u16, 1u16), (18, 17), (66, 41)] {
            let source: Vec<u8> = (0..usize::from(width) * usize::from(height) * 2)
                .map(|i| (i * 73 + i / 7) as u8)
                .collect();
            for mirror in [false, true] {
                let rgb = rgb888(&source, width.into(), height.into(), mirror).unwrap();
                for quality in [1, 75, 85, 90, 91, 95, 100] {
                    let mut expected = Vec::new();
                    let mut encoder = Encoder::new(&mut expected, quality);
                    encoder.set_sampling_factor(if quality <= 90 {
                        SamplingFactor::F_2_2
                    } else {
                        SamplingFactor::F_1_1
                    });
                    encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Average);
                    encoder.encode(&rgb, width, height, ColorType::Rgb).unwrap();
                    let mut streamed = Vec::new();
                    encode_jpeg(&source, width, height, mirror, quality, &mut |chunk| {
                        assert!(!chunk.is_empty() && chunk.len() <= 1024);
                        streamed.extend_from_slice(chunk);
                        Ok::<_, ()>(())
                    })
                    .unwrap();
                    assert_eq!(
                        expected, streamed,
                        "{width}x{height} mirror={mirror} q={quality}"
                    );
                }
            }
        }
    }

    #[test]
    fn write_errors_stop_the_stream_on_full_and_final_chunks() {
        let source: Vec<u8> = (0..64 * 64 * 2).map(|i| (i * 71 + i / 9) as u8).collect();
        for width in [2, 64] {
            let mut writes = 0;
            let result = encode_jpeg(
                &source[..width * width * 2],
                width as _,
                width as _,
                false,
                95,
                &mut |chunk| {
                    writes += 1;
                    assert_eq!(chunk.len() == 1024, width == 64);
                    Err(())
                },
            );
            assert_eq!(result, Err("photo-storage"));
            assert_eq!(writes, 1);
        }
        for (bytes, width, height, quality) in
            [(4, 2, 1, 0), (3, 2, 1, 85), (6, 3, 1, 85), (0, 2, 0, 85)]
        {
            assert_eq!(
                encode_jpeg(
                    &source[..bytes],
                    width,
                    height,
                    false,
                    quality,
                    &mut |_| -> Result<(), ()> { panic!("unexpected output") }
                ),
                Err("photo-encode")
            );
        }
    }
    #[test]
    fn video_levels_and_shared_chroma_are_decoded() {
        assert_eq!(rgb(16, 128, 128), [0, 0, 0]);
        assert_eq!(rgb(235, 128, 128), [255, 255, 255]);
        assert_eq!(rgb(81, 90, 240), [255, 0, 0]);
        assert_eq!(
            rgb888(&[128, 16, 128, 235], 2, 1, false).unwrap(),
            [0, 0, 0, 255, 255, 255]
        );
        assert_eq!(
            rgb888(&[128, 16, 128, 235], 2, 1, true).unwrap(),
            [255, 255, 255, 0, 0, 0]
        );
        assert!(rgb888(&[0; 3], 2, 1, false).is_err());
        assert!(rgb888(&[0; 6], 3, 1, false).is_err());
        assert!(rgb888(&[], 2, 0, false).is_err());
        assert!(rgb888(&[], usize::MAX, 2, false).is_err());
        let mut row = [0u16; PREVIEW_WIDTH];
        preview_row(&[128, 16, 128, 235], 2, 1, 0, &mut row, false);
        assert_eq!((row[0], row[PREVIEW_WIDTH - 1]), (0, 0xffff));
        preview_row(&[128, 16, 128, 235], 2, 1, 0, &mut row, true);
        assert_eq!((row[0], row[PREVIEW_WIDTH - 1]), (0xffff, 0));
    }
}
