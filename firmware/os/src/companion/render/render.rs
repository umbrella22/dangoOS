//! Scene to RGB565: compose palette indices, warp, look up the palette.
//!
//! 1. The base pose and the "under" layers are decoded into an index buffer.
//!    This step is skipped when the layer list did not change (signature
//!    cache), which is the common case while the fox only breathes.
//! 2. The index buffer is warped about the bottom centre with bilinear RGB565
//!    sampling. Subpixel breathing must not jump entire rows and columns.
//! 3. The "over" layers (Zzz, sweat, sparks) are stamped on top at their
//!    warped position, with a Bayer stipple instead of alpha for fades.

use crate::companion::render::skin::Skin;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use board_s31::geometry::DirtyRect;
use core::ops::Range;

use super::encode_rgb565;
use super::scene::ArticulatedLayer;
use crate::companion::render::math::{cos, round, sin, PI};
use crate::platform::runtime::memory::PixelMemory;
use {
    crate::companion::render::scene::Layer, crate::companion::render::scene::Scene,
    crate::companion::render::scene::Warp,
};
use {
    crate::companion::render::Img, crate::companion::render::H, crate::companion::render::PIXELS,
    crate::companion::render::TRANSPARENT, crate::companion::render::W,
};

/// 4x4 ordered-dither thresholds for [`Layer::fade`].
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Separate RGB565 into three lanes with room for a five-bit blend weight.
/// All weighted sums fit in u32 on the MCU; no 64-bit per-pixel arithmetic.
const COLOR_LANES: u32 = 0x07e0_f81f;
fn expanded(color: u16) -> u32 {
    let color = u32::from(color);
    (color | color << 16) & COLOR_LANES
}

fn blend(a: u32, b: u32, weight: u32) -> u32 {
    // Round each channel independently before removing its five guard bits.
    // a + (b - a) * weight / 32 saves a multiply; wrapping changes only
    // discarded high bits after the shift and final lane mask.
    a.wrapping_add(
        b.wrapping_sub(a)
            .wrapping_mul(weight)
            .wrapping_add(0x0200_8010)
            >> 5,
    ) & COLOR_LANES
}

#[derive(Clone, Copy, Default)]
struct Sample {
    left: i16,
    weight: u16,
}

fn sample(position: f32) -> Sample {
    let fixed = round(position * 32.0);
    Sample {
        left: (fixed >> 5) as i16,
        weight: (fixed & 31) as u16,
    }
}

/// Horizontal filtering of one source row. Reused as the next output row's
/// top row during breathing, instead of doing the same palette reads twice.
fn sample_row(
    indices: &[u8],
    source_y: i32,
    colors: &[u32; 256],
    xlut: &[Sample],
    out: &mut [u32],
) {
    if source_y < 0 || source_y >= H as i32 {
        out.fill(0);
        return;
    }
    let row = &indices[source_y as usize * W..(source_y as usize + 1) * W];
    for (o, sx) in out.iter_mut().zip(xlut) {
        let x = i32::from(sx.left);
        let a = row.get(x as usize).map_or(0, |&v| colors[v as usize]);
        let b = row.get((x + 1) as usize).map_or(0, |&v| colors[v as usize]);
        *o = if a == b {
            a
        } else {
            blend(a, b, u32::from(sx.weight))
        };
    }
}

#[cfg(test)]
fn warp(indices: &[u8], palette: &[u16], transform: Warp, out: &mut [u16]) {
    warp_to::<false>(
        indices,
        palette,
        visible_bounds(indices, palette),
        transform,
        out,
        (W, H),
        (0, 0),
    );
}

/// Convert already clipped, half-open raster ranges to inclusive pixel bounds.
fn raster_bounds(x: Range<usize>, y: Range<usize>) -> DirtyRect {
    if x.is_empty() || y.is_empty() {
        return DirtyRect::EMPTY;
    }
    DirtyRect {
        x0: x.start as u16,
        y0: y.start as u16,
        x1: (x.end - 1) as u16,
        y1: (y.end - 1) as u16,
    }
}

/// Bounds in the composed index image. Several palette entries can be black,
/// and transparent or absent entries also map to black.
fn visible_bounds(indices: &[u8], palette: &[u16]) -> DirtyRect {
    let mut visible = [false; 256];
    for (slot, &rgb) in visible.iter_mut().zip(palette) {
        *slot = rgb != 0;
    }
    let lit = |&index: &u8| visible[index as usize];
    let Some(first) = indices.iter().position(lit) else {
        return DirtyRect::EMPTY;
    };
    let last = indices.iter().rposition(lit).unwrap();
    let (top, bottom) = (first / W, last / W);
    let (mut left, mut right) = (first % W, first % W + 1);
    for row in indices[top * W..(bottom + 1) * W].chunks_exact(W) {
        if let Some(x) = row[..left].iter().position(lit) {
            left = x;
        }
        if let Some(x) = row[right..].iter().rposition(lit) {
            right += x + 1;
        }
    }
    raster_bounds(left..right, top..bottom + 1)
}

fn warp_to<const BIG_ENDIAN: bool>(
    indices: &[u8],
    palette: &[u16],
    source: DirtyRect,
    transform: Warp,
    out: &mut [u16],
    size: (usize, usize),
    origin: (i32, i32),
) -> DirtyRect {
    let (width, height) = size;
    if source.is_empty() {
        out[..width * height].fill(0);
        return DirtyRect::EMPTY;
    }
    if transform.angle_deg != 0.0 || transform.fit != 1.0 {
        return warp_rotated::<BIG_ENDIAN>(indices, palette, source, transform, out, size, origin);
    }
    let (ox, oy) = (origin.0 as usize, origin.1 as usize);
    if transform == Warp::IDENTITY {
        out[..width * height].fill(0);
        let x = source.x0 as usize..source.x1 as usize + 1;
        let y = source.y0 as usize..source.y1 as usize + 1;
        for sy in y.clone() {
            let start = (oy + sy) * width + ox + x.start;
            let row = &mut out[start..start + x.len()];
            for (o, &v) in row
                .iter_mut()
                .zip(&indices[sy * W + x.start..sy * W + x.end])
            {
                *o = encode_rgb565::<BIG_ENDIAN>(palette.get(v as usize).copied().unwrap_or(0));
            }
        }
        return raster_bounds(ox + x.start..ox + x.end, oy + y.start..oy + y.end);
    }

    // Small fixed tables on the UI stack, with no per-frame heap allocation
    // and no second RGB canvas. Palette indices were checked at skin load.
    let mut colors = [0; 256];
    for (slot, &color) in colors.iter_mut().zip(palette) {
        *slot = expanded(color);
    }
    let ax = W as f32 / 2.0;
    let ay = (H - 1) as f32;
    let mut xlut = [Sample::default(); super::VIEW_W];
    let xlut = &mut xlut[..width];
    for (x, slot) in xlut.iter_mut().enumerate() {
        *slot = sample(ax + (x as f32 - origin.0 as f32 - transform.dx as f32 - ax) / transform.sx);
    }
    // Include the pixel before the visible source: its second tap can be lit.
    let intersects_source =
        |sx: &Sample| sx.left >= source.x0 as i16 - 1 && sx.left <= source.x1 as i16;
    let Some(x0) = xlut.iter().position(intersects_source) else {
        out[..width * height].fill(0);
        return DirtyRect::EMPTY;
    };
    let x1 = xlut.iter().rposition(intersects_source).unwrap() + 1;
    let xlut = &xlut[x0..x1];
    let mut row_a = [0; super::VIEW_W];
    let mut row_b = [0; super::VIEW_W];
    let (mut a, mut b) = (&mut row_a[..xlut.len()], &mut row_b[..xlut.len()]);
    let mut previous = None;
    let mut rows = height..0;
    for y in 0..height {
        let row = &mut out[y * width..(y + 1) * width];
        let sy =
            sample(ay - (ay - (y as f32 - origin.1 as f32 - transform.dy as f32)) / transform.sy);
        let top = i32::from(sy.left);
        if top < i32::from(source.y0) - 1 || top > i32::from(source.y1) {
            row.fill(0);
            continue;
        }
        match previous {
            Some(p) if p == top => {}
            Some(p) if p + 1 == top => {
                core::mem::swap(&mut a, &mut b);
                sample_row(indices, top + 1, &colors, xlut, b);
            }
            _ => {
                sample_row(indices, top, &colors, xlut, a);
                sample_row(indices, top + 1, &colors, xlut, b);
            }
        }
        previous = Some(top);
        rows.start = rows.start.min(y);
        rows.end = y + 1;
        row[..x0].fill(0);
        row[x1..].fill(0);
        let row = &mut row[x0..x1];
        for ((o, &top), &bottom) in row.iter_mut().zip(a.iter()).zip(b.iter()) {
            let rgb = if top == bottom {
                top
            } else {
                blend(top, bottom, u32::from(sy.weight))
            };
            *o = encode_rgb565::<BIG_ENDIAN>((rgb | rgb >> 16) as u16);
        }
    }
    raster_bounds(x0..x1, rows)
}

/// Inverse affine sampling. The existing row-cache path remains available for
/// ordinary breathing; rotation adds no canvas and no per-frame allocation.
fn warp_rotated<const BIG_ENDIAN: bool>(
    indices: &[u8],
    palette: &[u16],
    source: DirtyRect,
    t: Warp,
    out: &mut [u16],
    size: (usize, usize),
    origin: (i32, i32),
) -> DirtyRect {
    let (width, height) = size;
    let mut colors = [0; 256];
    for (slot, &color) in colors.iter_mut().zip(palette) {
        *slot = expanded(color);
    }
    let (cx, cy, ay) = (W as f32 / 2.0, H as f32 / 2.0, (H - 1) as f32);
    let r = t.angle_deg * PI / 180.0;
    let (c, s) = (cos(r) / t.fit, sin(r) / t.fit);
    let (du, dv) = (c / t.sx, -s / t.sy);
    let color = |x: i32, y: i32| {
        if x < 0 || x >= W as i32 || y < 0 || y >= H as i32 {
            0
        } else {
            colors[indices[y as usize * W + x as usize] as usize]
        }
    };
    out[..width * height].fill(0);
    // The source has large black margins above the ears. Keep the expanded
    // viewport from doubling affine work on those margins. Two source pixels
    // around the silhouette retain the complete bilinear filter footprint.
    let (l, source_top, r, b) = (
        f32::from(source.x0) - 2.0,
        f32::from(source.y0) - 2.0,
        f32::from(source.x1 + 1) + 2.0,
        f32::from(source.y1 + 1) + 2.0,
    );
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (x, y) in [(l, source_top), (r, source_top), (l, b), (r, b)] {
        let (x, y) = t.forward(x, y);
        bounds[0] = bounds[0].min(x + origin.0 as f32);
        bounds[1] = bounds[1].min(y + origin.1 as f32);
        bounds[2] = bounds[2].max(x + origin.0 as f32);
        bounds[3] = bounds[3].max(y + origin.1 as f32);
    }
    let left = (round(bounds[0]) - 2).clamp(0, width as i32) as usize;
    let right = (round(bounds[2]) + 2).clamp(0, width as i32) as usize;
    let top = (round(bounds[1]) - 2).clamp(0, height as i32) as usize;
    let bottom = (round(bounds[3]) + 2).clamp(0, height as i32) as usize;
    for y in top..bottom {
        let (x0, y0) = (
            left as f32 - origin.0 as f32 - t.dx as f32 - cx,
            y as f32 - origin.1 as f32 - t.dy as f32 - cy,
        );
        let mut u = cx + (x0 * c + y0 * s) / t.sx;
        let mut v = ay + (cy - ay - x0 * s + y0 * c) / t.sy;
        for o in &mut out[y * width + left..y * width + right] {
            let (px, py) = (sample(u), sample(v));
            let (x, y) = (i32::from(px.left), i32::from(py.left));
            let top = blend(color(x, y), color(x + 1, y), u32::from(px.weight));
            let bottom = blend(color(x, y + 1), color(x + 1, y + 1), u32::from(px.weight));
            let rgb = blend(top, bottom, u32::from(py.weight));
            *o = encode_rgb565::<BIG_ENDIAN>((rgb | rgb >> 16) as u16);
            u += du;
            v += dv;
        }
    }
    raster_bounds(left..right, top..bottom)
}

/// Stamp the built-in RLE placeholder directly into its destination, skipping transparent runs.
fn stamp_rle(buf: &mut [u8], stride: usize, rows: usize, img: &Img, skin: &Skin, x0: i32, y0: i32) {
    let rle = &skin.blob()[img.off as usize..img.off as usize + img.len as usize];
    let w = img.w as i32;
    let mut i = 0;
    for row in 0..img.h as i32 {
        let y = y0 + row;
        let mut x = 0i32;
        while x < w && i + 1 < rle.len() {
            let n = rle[i] as i32;
            let v = rle[i + 1];
            i += 2;
            if v != TRANSPARENT && y >= 0 && (y as usize) < rows {
                let a = (x0 + x).max(0);
                let b = (x0 + x + n).min(stride as i32);
                if a < b {
                    let base = y as usize * stride;
                    buf[base + a as usize..base + b as usize].fill(v);
                }
            }
            x += n;
        }
    }
}

fn decode_layer(img: &Img, skin: &Skin, pixels: &mut Vec<u8>) {
    let (w, h) = (usize::from(img.w), usize::from(img.h));
    pixels.resize(w * h, TRANSPARENT);
    if skin.indexed_zlib() {
        skin.decode_indexed(img, pixels);
    } else {
        pixels.fill(TRANSPARENT);
        stamp_rle(pixels, w, h, img, skin, 0, 0);
    }
}

/// Copy an unscaled patch into the composed source. Clip once for all rows.
fn stamp_indices(buf: &mut [u8], pixels: &[u8], img: &Img, x0: i32, y0: i32, behind: bool) {
    let xs = (-x0).clamp(0, i32::from(img.w)) as usize
        ..(W as i32 - x0).clamp(0, i32::from(img.w)) as usize;
    if xs.is_empty() {
        return;
    }
    let x = (x0 + xs.start as i32) as usize;
    for sy in (-y0).max(0)..(H as i32 - y0).min(i32::from(img.h)) {
        let dst = (y0 + sy) as usize * W + x;
        let src = sy as usize * usize::from(img.w);
        for (pixel, &index) in buf[dst..dst + xs.len()]
            .iter_mut()
            .zip(&pixels[src + xs.start..src + xs.end])
        {
            if index != TRANSPARENT && (!behind || *pixel == TRANSPARENT) {
                *pixel = index;
            }
        }
    }
}

// Each v4 package has a single immutable body. Keep only the unmodified
// indices, never a previously shifted, blinked or articulated composition.
// Failed allocation is remembered for this run of articulated frames.
enum RigBody {
    Cold,
    Unavailable,
    Ready(PixelMemory),
}

/// Composes scenes into RGB565 canvases.
pub struct FoxRenderer {
    idx: Vec<u8>,
    rig_body: RigBody,
    #[cfg(test)]
    body_hits: u32,
    scratch: Vec<u8>,
    visible: DirtyRect,
    signature: u64,
    skin: Option<Rc<Skin>>,
    /// Frames that reused the composed index buffer.
    pub reused: u32,
}

impl FoxRenderer {
    pub fn new() -> Self {
        Self {
            idx: vec![0; PIXELS],
            rig_body: RigBody::Cold,
            #[cfg(test)]
            body_hits: 0,
            scratch: Vec::new(),
            visible: DirtyRect::EMPTY,
            signature: 0,
            skin: None,
            reused: 0,
        }
    }

    fn compose(&mut self, scene: &Scene) {
        let sig = scene
            .under
            .signature(0xcbf2_9ce4_8422_2325 ^ scene.pose as u64);
        let sig = scene.rig.map_or(sig, |rig| rig.signature(sig));
        let same_skin = self
            .skin
            .as_ref()
            .is_some_and(|s| Skin::same_resources(s, &scene.skin));
        if same_skin && sig == self.signature {
            self.reused = self.reused.wrapping_add(1);
            return;
        }
        self.signature = sig;
        self.skin = Some(Rc::clone(&scene.skin));
        let pose = scene.skin.pose(scene.pose);
        let base = scene.rig.map_or(pose.base, |rig| rig.body);
        if !same_skin || scene.rig.is_none() {
            self.rig_body = RigBody::Cold;
        }
        if let RigBody::Ready(body) = &self.rig_body {
            self.idx.copy_from_slice(body.as_bytes());
            #[cfg(test)]
            {
                self.body_hits += 1;
            }
        } else if scene.skin.indexed_zlib() {
            scene.skin.decode_indexed(&base, &mut self.idx);
            if scene.rig.is_some() && matches!(self.rig_body, RigBody::Cold) {
                // Never spend internal RAM on this optional 352 x 336 cache.
                self.rig_body = PixelMemory::try_from_slice(&self.idx, true)
                    .map_or(RigBody::Unavailable, RigBody::Ready);
            }
        } else {
            stamp_rle(&mut self.idx, W, H, &base, &scene.skin, 0, 0);
        }
        if let Some(rig) = scene.rig {
            let dx = rig.body_dx.unsigned_abs() as usize;
            if dx > 0 && dx < W {
                let background = self.idx[0];
                for row in self.idx.chunks_exact_mut(W) {
                    if rig.body_dx > 0 {
                        row.copy_within(..W - dx, dx);
                        row[..dx].fill(background);
                    } else {
                        row.copy_within(dx.., 0);
                        row[W - dx..].fill(background);
                    }
                }
            }
            let dy = rig.body_dy.unsigned_abs() as usize;
            if dy > 0 && dy < H {
                let background = self.idx[0];
                if rig.body_dy > 0 {
                    self.idx.copy_within(..(H - dy) * W, dy * W);
                    self.idx[..dy * W].fill(background);
                } else {
                    self.idx.copy_within(dy * W.., 0);
                    self.idx[(H - dy) * W..].fill(background);
                }
            }
            for ear in rig.ears {
                self.articulated_into_idx(ear, &scene.skin, true);
            }
        }
        for l in scene.under.iter() {
            let mut layer = *l;
            layer.dx += scene.rig.map_or(0, |rig| rig.body_dx);
            layer.dy += scene.rig.map_or(0, |rig| rig.body_dy);
            self.layer_into_idx(&layer, &scene.skin);
        }
        if let Some(rig) = scene.rig {
            for hand in rig.hands {
                self.articulated_into_idx(hand, &scene.skin, false);
            }
        }
        self.visible = visible_bounds(&self.idx, scene.skin.palette());
    }

    fn articulated_into_idx(&mut self, hand: ArticulatedLayer, skin: &Skin, behind: bool) {
        let img = hand.img;
        let (w, h) = (img.w as usize, img.h as usize);
        decode_layer(&img, skin, &mut self.scratch);
        if hand.angle_deg == 0.0 && hand.scale_x == 1.0 && hand.scale_y == 1.0 {
            stamp_indices(
                &mut self.idx,
                &self.scratch,
                &img,
                i32::from(img.x) + i32::from(hand.dx),
                i32::from(img.y) + i32::from(hand.dy),
                behind,
            );
            return;
        }
        let r = hand.angle_deg * PI / 180.0;
        let (c, s) = (cos(r), sin(r));
        let (px, py) = (hand.pivot[0] as f32, hand.pivot[1] as f32);
        let (cx, cy) = (
            img.x as f32 + px + hand.dx as f32,
            img.y as f32 + py + hand.dy as f32,
        );
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (x, y) in [
            (0.0, 0.0),
            (w as f32, 0.0),
            (0.0, h as f32),
            (w as f32, h as f32),
        ] {
            let (x, y) = (
                cx + (x - px) * hand.scale_x * c - (y - py) * hand.scale_y * s,
                cy + (x - px) * hand.scale_x * s + (y - py) * hand.scale_y * c,
            );
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
        for y in (round(bounds[1]) - 1).max(0)..(round(bounds[3]) + 2).min(H as i32) {
            for x in (round(bounds[0]) - 1).max(0)..(round(bounds[2]) + 2).min(W as i32) {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                let (u, v) = (
                    round(px + (dx * c + dy * s) / hand.scale_x),
                    round(py + (-dx * s + dy * c) / hand.scale_y),
                );
                if u < 0 || v < 0 || u >= w as i32 || v >= h as i32 {
                    continue;
                }
                let index = self.scratch[v as usize * w + u as usize];
                if index != TRANSPARENT
                    && (!behind || self.idx[y as usize * W + x as usize] == TRANSPARENT)
                {
                    self.idx[y as usize * W + x as usize] = index;
                }
            }
        }
    }

    fn layer_into_idx(&mut self, l: &Layer, skin: &Skin) {
        let img = &l.img;
        let unscaled = l.scale_q8 == 256 && l.fade >= 16;
        let (x, y) = (
            i32::from(img.x) + i32::from(l.dx),
            i32::from(img.y) + i32::from(l.dy),
        );
        if unscaled && !skin.indexed_zlib() {
            stamp_rle(&mut self.idx, W, H, img, skin, x, y);
            return;
        }
        decode_layer(img, skin, &mut self.scratch);
        if unscaled {
            stamp_indices(&mut self.idx, &self.scratch, img, x, y, false);
            return;
        }
        let (w, h) = (img.w as usize, img.h as usize);
        let s = l.scale_q8.max(16) as i32;
        let nw = (w as i32 * s + 128) >> 8;
        let nh = (h as i32 * s + 128) >> 8;
        let x0 = img.x as i32 + l.dx as i32 - (nw - w as i32) / 2;
        let y0 = img.y as i32 + l.dy as i32 - (nh - h as i32) / 2;
        for oy in 0..nh {
            let y = y0 + oy;
            if y < 0 || y >= H as i32 {
                continue;
            }
            let sy = ((oy << 8) / s).min(h as i32 - 1) as usize;
            for ox in 0..nw {
                let x = x0 + ox;
                if x < 0 || x >= W as i32 {
                    continue;
                }
                if l.fade < 16 && BAYER[(y & 3) as usize][(x & 3) as usize] >= l.fade {
                    continue;
                }
                let sx = ((ox << 8) / s).min(w as i32 - 1) as usize;
                let v = self.scratch[sy * w + sx];
                if v != TRANSPARENT {
                    self.idx[y as usize * W + x as usize] = v;
                }
            }
        }
    }

    /// Draw `scene` into `out` (`W * H` RGB565 pixels).
    pub fn render(&mut self, scene: &Scene, out: &mut [u16]) {
        self.render_target::<false>(scene, out, (W, H), (0, 0));
    }

    /// Draw at the original asset size and return bounds covering all nonblack pixels.
    pub fn render_panel(&mut self, scene: &Scene, out: &mut [u16]) -> DirtyRect {
        self.render_target::<false>(
            scene,
            out,
            (super::VIEW_W, super::VIEW_H),
            (super::VIEW_ORIGIN.0 as i32, super::VIEW_ORIGIN.1 as i32),
        )
    }

    /// Render the same colors with each storage word in big-endian byte order.
    /// The caller must publish the canvas with that encoding, never as native
    /// LVGL pixels. The returned bounds also cover the overlaid effects.
    pub fn render_panel_rgb565be(&mut self, scene: &Scene, out: &mut [u16]) -> DirtyRect {
        self.render_target::<true>(
            scene,
            out,
            (super::VIEW_W, super::VIEW_H),
            (super::VIEW_ORIGIN.0 as i32, super::VIEW_ORIGIN.1 as i32),
        )
    }

    fn render_target<const BIG_ENDIAN: bool>(
        &mut self,
        scene: &Scene,
        out: &mut [u16],
        size: (usize, usize),
        origin: (i32, i32),
    ) -> DirtyRect {
        let (width, height) = size;
        assert!(out.len() >= width * height, "fox canvas too short");
        self.compose(scene);
        let pal = scene.skin.palette();
        let lookup = |v: u8| -> u16 {
            if (v as usize) < pal.len() {
                pal[v as usize]
            } else {
                0
            }
        };

        let warp = scene.warp;
        let mut bounds =
            warp_to::<BIG_ENDIAN>(&self.idx, pal, self.visible, warp, out, size, origin);

        for l in scene.over.iter() {
            let img = &l.img;
            let (fx, fy) = warp.forward(img.x as f32 + l.dx as f32, img.y as f32 + l.dy as f32);
            let (x0, y0) = (round(fx) + origin.0, round(fy) + origin.1);
            let x = x0.max(0) as usize..(x0 + i32::from(img.w)).clamp(0, width as i32) as usize;
            let y = y0.max(0) as usize..(y0 + i32::from(img.h)).clamp(0, height as i32) as usize;
            bounds = bounds.union(raster_bounds(x, y));
            decode_layer(img, &scene.skin, &mut self.scratch);
            for sy in 0..img.h as i32 {
                let y = y0 + sy;
                if y < 0 || y >= height as i32 {
                    continue;
                }
                for sx in 0..img.w as i32 {
                    let x = x0 + sx;
                    if x < 0 || x >= width as i32 {
                        continue;
                    }
                    if l.fade < 16 && BAYER[(y & 3) as usize][(x & 3) as usize] >= l.fade {
                        continue;
                    }
                    let v = self.scratch[sy as usize * img.w as usize + sx as usize];
                    if v != TRANSPARENT {
                        out[y as usize * width + x as usize] =
                            encode_rgb565::<BIG_ENDIAN>(lookup(v));
                    }
                }
            }
        }
        bounds
    }
}

impl Default for FoxRenderer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_bounds_follow_palette_colors_and_include_both_bilinear_taps() {
        let palette = [0xffff, 0, 0];
        let mut indices = vec![2; PIXELS];
        indices[W] = TRANSPARENT;
        indices[2 * W] = 1;
        assert_eq!(visible_bounds(&indices, &palette), DirtyRect::EMPTY);
        for (x, y) in [(30, 40), (9, 45), (36, 45), (20, 60)] {
            indices[y * W + x] = 0;
        }
        let visible = visible_bounds(&indices, &palette);
        assert_eq!(visible, raster_bounds(9..37, 40..61));
        // Filtering the same pixels over the entire source is an independent
        // check of the margins, including mirrored and partially clipped poses.
        for (sx, sy, dx, dy) in [
            (1.13, 0.97, 0, 0),
            (-0.89, -0.65, 28, -420),
            (0.91, 1.1, -20, 2),
        ] {
            let transform = Warp {
                sx,
                sy,
                dx,
                dy,
                ..Warp::IDENTITY
            };
            let mut clipped = vec![0xabcd; PIXELS + 4];
            let mut full = vec![0; PIXELS];
            let bounds = warp_to::<true>(
                &indices,
                &palette,
                visible,
                transform,
                &mut clipped,
                (W, H),
                (0, 0),
            );
            warp_to::<true>(
                &indices,
                &palette,
                raster_bounds(0..W, 0..H),
                transform,
                &mut full,
                (W, H),
                (0, 0),
            );
            assert_eq!(&clipped[..PIXELS], full.as_slice());
            assert_eq!(&clipped[PIXELS..], &[0xabcd; 4]);
            assert!(full
                .iter()
                .enumerate()
                .filter(|(_, v)| **v != 0)
                .all(|(i, _)| {
                    (bounds.x0..=bounds.x1).contains(&((i % W) as u16))
                        && (bounds.y0..=bounds.y1).contains(&((i / W) as u16))
                }));
        }
    }

    #[test]
    fn clipped_breathing_filter_matches_full_width_bilinear_pixels_and_preserves_the_tail() {
        fn check<const BIG_ENDIAN: bool>() {
            let palette: Vec<u16> = (0..32).map(|v| (v * 2137) as u16).collect();
            let indices: Vec<u8> = (0..PIXELS)
                .map(|i| {
                    if i % 17 == 0 {
                        TRANSPARENT
                    } else {
                        (i % 32) as u8
                    }
                })
                .collect();
            let source = |x: i32, y: i32| {
                if !(0..W as i32).contains(&x) || !(0..H as i32).contains(&y) {
                    return 0;
                }
                let index = indices[y as usize * W + x as usize];
                expanded(palette.get(index as usize).copied().unwrap_or(0))
            };
            let mix = |a, b, weight| if a == b { a } else { blend(a, b, weight) };
            for size in [(W, H), (super::super::VIEW_W, super::super::VIEW_H)] {
                let origin = if size == (W, H) { (0, 0) } else { (64, 88) };
                for (sx, sy) in [(0.88, 1.05), (1.12, 0.92), (-0.9, 1.15), (0.7, 0.8)] {
                    for (dx, dy) in [(-500, 0), (-80, -140), (0, 0), (120, 90), (500, 400)] {
                        let transform = Warp {
                            sx,
                            sy,
                            dx,
                            dy,
                            ..Warp::IDENTITY
                        };
                        let mut actual = vec![0x1234; size.0 * size.1 + 16];
                        warp_to::<BIG_ENDIAN>(
                            &indices,
                            &palette,
                            visible_bounds(&indices, &palette),
                            transform,
                            &mut actual,
                            size,
                            origin,
                        );
                        let ax = W as f32 / 2.0;
                        let ay = (H - 1) as f32;
                        // Independent scalar oracle filters all destination
                        // columns, including black margins and clipped edges.
                        for y in 0..size.1 {
                            let py =
                                sample(ay - (ay - (y as f32 - origin.1 as f32 - dy as f32)) / sy);
                            for x in 0..size.0 {
                                let px =
                                    sample(ax + (x as f32 - origin.0 as f32 - dx as f32 - ax) / sx);
                                let (left, top) = (i32::from(px.left), i32::from(py.left));
                                let a = mix(
                                    source(left, top),
                                    source(left + 1, top),
                                    u32::from(px.weight),
                                );
                                let b = mix(
                                    source(left, top + 1),
                                    source(left + 1, top + 1),
                                    u32::from(px.weight),
                                );
                                let rgb = mix(a, b, u32::from(py.weight));
                                assert_eq!(actual[y * size.0 + x], encode_rgb565::<BIG_ENDIAN>((rgb | rgb >> 16) as u16),
                                    "size={size:?} scale=({sx},{sy}) offset=({dx},{dy}) pixel=({x},{y})");
                            }
                        }
                        assert!(actual[size.0 * size.1..].iter().all(|&v| v == 0x1234));
                    }
                }
            }
        }
        check::<false>();
        check::<true>();
    }

    #[test]
    fn animated_body_cache_matches_fresh_decode_and_resets_on_skin_change() {
        use crate::companion::render::{FoxAnimator, FoxInput, FoxPose};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/skins");
        let mut cached = FoxRenderer::new();
        let mut fresh = FoxRenderer::new();
        let mut input = FoxInput::REST;
        input.balance.active = true;
        for id in ["default", "eclipse", "normal", "black-blue", "gemini"] {
            let skin = Skin::parse(std::fs::read(root.join(id).join("fox.bin")).unwrap()).unwrap();
            let mut animator = FoxAnimator::with_skin(FoxPose::Idle, skin);
            let hits = cached.body_hits;
            let count = if id == "gemini" { 50 } else { 6 };
            for frame in 0..count {
                input.look_x = if frame == 2 { 6. } else { 0. };
                input.balance.grip = if frame == 3 { 0.8 } else { 0. };
                let scene = animator.scene(input);
                assert!(scene.rig.is_some());
                cached.compose(&scene);
                // Simulate unavailable PSRAM: skip caching, inflate each body.
                fresh.skin = Some(Rc::clone(&scene.skin));
                fresh.rig_body = RigBody::Unavailable;
                fresh.compose(&scene);
                assert!(matches!(fresh.rig_body, RigBody::Unavailable));
                assert!(fresh.idx == cached.idx, "{id} frame {frame}");
                assert_eq!(fresh.visible, cached.visible);
                animator.advance(40);
            }
            assert_eq!(cached.body_hits - hits, count - 1, "{id}");
        }
        cached.compose(&Scene::still(FoxPose::Idle));
        assert!(matches!(cached.rig_body, RigBody::Cold));
    }

    #[test]
    fn wire_pixels_match_native_across_articulation_rotation_and_skin_changes() {
        use crate::companion::render::{FoxAnimator, FoxInput, FoxPose, VIEW_PIXELS};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/skins");
        let mut native = FoxRenderer::new();
        let mut wire = FoxRenderer::new();
        let mut actual = vec![0; VIEW_PIXELS];
        let mut expected = vec![0; VIEW_PIXELS];
        for name in [
            "default",
            "eclipse",
            "normal",
            "black-blue",
            "gemini",
            "default",
        ] {
            let skin =
                Skin::parse(std::fs::read(root.join(name).join("fox.bin")).unwrap()).unwrap();
            let mut animator = FoxAnimator::new(FoxPose::Idle);
            animator.set_skin(skin);
            for pose in [FoxPose::Idle, FoxPose::Panic, FoxPose::Sleep, FoxPose::Idle] {
                animator.set_pose(pose);
                for (step, angle) in [(33, 0.0), (71, 90.0), (193, 180.0), (53, 270.0)] {
                    animator.advance(step);
                    let mut input = FoxInput::REST;
                    input.balance.active = true;
                    let mut scene = animator.scene(input);
                    scene.warp.angle_deg = angle;
                    actual.fill(0xabcd);
                    expected.fill(0x1234);
                    wire.render_panel_rgb565be(&scene, &mut actual);
                    native.render_panel(&scene, &mut expected);
                    assert!(
                        actual
                            .iter()
                            .zip(&expected)
                            .all(|(&w, &n)| u16::from_be(w) == n),
                        "{name} {pose:?} step={step} angle={angle}"
                    );
                }
            }
        }
        // Exercise the unscaled palette path as well as breathing and rotation.
        let scene = Scene::still(FoxPose::Idle);
        wire.render_panel_rgb565be(&scene, &mut actual);
        native.render_panel(&scene, &mut expected);
        assert!(actual
            .iter()
            .zip(&expected)
            .all(|(&w, &n)| u16::from_be(w) == n));
    }

    #[test]
    fn panel_keeps_original_pixels_and_full_size_rotations_inside_the_viewport() {
        use crate::companion::render::{VIEW_H, VIEW_ORIGIN, VIEW_PIXELS, VIEW_W};
        let scene = Scene::still(super::super::FoxPose::Idle);
        let mut renderer = FoxRenderer::new();
        let mut source = vec![0; PIXELS];
        renderer.render(&scene, &mut source);
        let mut panel = vec![0x1234; VIEW_PIXELS + 4];
        renderer.render_panel(&scene, &mut panel);
        for y in 0..H {
            let at = (VIEW_ORIGIN.1 + y) * VIEW_W + VIEW_ORIGIN.0;
            assert_eq!(&panel[at..at + W], &source[y * W..(y + 1) * W]);
        }
        // Compare every quarter/diagonal with a larger reference render. Any
        // lost source pixel or clipped silhouette changes the nonblack count.
        let palette = scene.skin.palette();
        let mut reference = vec![0; 720 * 720];
        for angle in (0..360).step_by(15) {
            let t = Warp {
                angle_deg: angle as f32,
                ..Warp::IDENTITY
            };
            warp_to::<false>(
                &renderer.idx,
                palette,
                renderer.visible,
                t,
                &mut panel,
                (VIEW_W, VIEW_H),
                (VIEW_ORIGIN.0 as i32, VIEW_ORIGIN.1 as i32),
            );
            warp_to::<false>(
                &renderer.idx,
                palette,
                renderer.visible,
                t,
                &mut reference,
                (720, 720),
                (VIEW_ORIGIN.0 as i32 + 120, VIEW_ORIGIN.1 as i32 + 120),
            );
            assert!(
                reference.chunks_exact(720).enumerate().all(|(y, row)| {
                    row.iter().enumerate().all(|(x, &pixel)| {
                        pixel == 0
                            || ((120..120 + VIEW_W).contains(&x)
                                && (120..120 + VIEW_H).contains(&y))
                    })
                }),
                "silhouette extends beyond the panel at {angle}"
            );
        }
        assert_eq!(&panel[VIEW_PIXELS..], &[0x1234; 4]);
    }

    #[test]
    fn rgb565_blends_round_each_channel_without_bleeding_between_lanes() {
        let colors = [0, 0xffff, 0xf800, 0x07e0, 0x001f, 0x07ff, 0x8410];
        for a in colors {
            for b in colors {
                for weight in 0..=32 {
                    let mixed = blend(expanded(a), expanded(b), weight);
                    let actual = (mixed | mixed >> 16) as u16;
                    let mut expected = 0;
                    for (shift, mask) in [(11, 31), (5, 63), (0, 31)] {
                        let a = u32::from((a >> shift) & mask);
                        let b = u32::from((b >> shift) & mask);
                        expected |= (((a * (32 - weight) + b * weight + 16) / 32) as u16) << shift;
                    }
                    assert_eq!(actual, expected, "{a:04x} {b:04x} {weight}");
                }
            }
        }
    }

    #[test]
    fn breathing_does_not_snap_rows_or_columns_at_the_nearest_pixel_boundary() {
        let mut indices = vec![0; PIXELS];
        let mut before = vec![0; PIXELS];
        let mut after = vec![0; PIXELS];
        for horizontal in [true, false] {
            for y in 0..H {
                for x in 0..W {
                    indices[y * W + x] = (if horizontal { x } else { y } % 2) as u8;
                }
            }
            let (anchor, target) = if horizontal {
                (W / 2, 100)
            } else {
                (H - 1, 150)
            };
            for (fraction, out) in [(0.49, &mut before), (0.51, &mut after)] {
                let scale =
                    (target as f32 - anchor as f32) / (target as f32 + fraction - anchor as f32);
                let transform = Warp {
                    sx: if horizontal { scale } else { 1.0 },
                    sy: if horizontal { 1.0 } else { scale },
                    ..Warp::IDENTITY
                };
                warp(&indices, &[0, 0xffff], transform, out);
            }
            // A 0.02-pixel change formerly flipped this entire line from
            // black to white, exposing a moving rectangular sampling seam.
            let at = 150 * W + 100;
            assert_eq!(before[at], 0x8410);
            assert_eq!(after[at], before[at]);
        }
    }

    #[test]
    fn warping_preserves_integer_pixels_and_clips_to_black_without_touching_the_tail() {
        // Palette zero deliberately is not black: outside the source image
        // must still be black, independent of a package's palette ordering.
        let indices = vec![0; PIXELS];
        let mut out = vec![0x1234; PIXELS + 4];
        warp(&indices, &[0xf800], Warp::IDENTITY, &mut out);
        assert!(out[..PIXELS].iter().all(|&c| c == 0xf800));
        warp(
            &indices,
            &[0xf800],
            Warp {
                sx: 0.5,
                sy: 0.5,
                ..Warp::IDENTITY
            },
            &mut out,
        );
        assert_eq!(out[0], 0);
        assert_eq!(out[168 * W + 87], 0);
        assert_eq!(out[168 * W + 88], 0xf800);
        assert_eq!(out[(H - 1) * W + W / 2], 0xf800);
        assert_eq!(&out[PIXELS..], &[0x1234; 4]);
    }

    #[test]
    fn rotated_sampling_matches_forward_placement_and_keeps_output_bounds() {
        let mut indices = vec![0; PIXELS];
        for y in 190..211 {
            indices[y * W + 165..y * W + 186].fill(1);
        }
        let mut out = vec![0x1234; PIXELS + 4];
        for angle in [-180.0, -90.0, -37.0, 0.0, 45.0, 90.0, 180.0] {
            let transform = Warp {
                angle_deg: angle,
                fit: 0.78,
                dx: 9,
                dy: -12,
                sx: 1.03,
                sy: 0.97,
            };
            warp(&indices, &[0, 0xffff], transform, &mut out);
            let (x, y) = transform.forward(175.0, 200.0);
            assert_eq!(
                out[round(y) as usize * W + round(x) as usize],
                0xffff,
                "{angle}"
            );
            assert_eq!(&out[PIXELS..], &[0x1234; 4]);
        }
    }

    #[test]
    fn filtered_rows_survive_repeated_source_rows_and_skipped_source_rows() {
        let mut indices = vec![0; PIXELS];
        let mut out = vec![0; PIXELS];
        indices[170 * W..171 * W].fill(1);
        warp(
            &indices,
            &[0, 0xffff],
            Warp {
                sy: 2.0,
                ..Warp::IDENTITY
            },
            &mut out,
        );
        for (y, expected) in [(3, 0), (4, 0x8410), (5, 0xffff), (6, 0x8410), (7, 0)] {
            assert_eq!(out[y * W + W / 2], expected, "enlarged row {y}");
        }
        indices.fill(0);
        indices[169 * W..170 * W].fill(1);
        warp(
            &indices,
            &[0, 0xffff],
            Warp {
                sy: 0.5,
                ..Warp::IDENTITY
            },
            &mut out,
        );
        for (y, expected) in [(251, 0), (252, 0xffff), (253, 0)] {
            assert_eq!(out[y * W + W / 2], expected, "reduced row {y}");
        }
    }
}
