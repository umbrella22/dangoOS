//! Validated, owned skin resources. No file-backed pointer reaches the renderer.
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use miniz_oxide::inflate::{
    core::{decompress, inflate_flags, DecompressorOxide},
    TINFLStatus,
};
use {
    crate::companion::render::data, crate::companion::render::FoxPose,
    crate::companion::render::Img, crate::companion::render::Pose, crate::companion::render::H,
    crate::companion::render::W,
};

pub const MAGIC: &[u8; 8] = b"MSKIN01\0";
pub const VERSION: u32 = 4;
pub const HEADER: usize = 36;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const POSES: usize = 25;
pub const GROUPS: usize = 11;

#[derive(Clone, Copy, Debug)]
pub struct RigHand {
    pub img: Img,
    /// Pivot in the hand image, in source pixels.
    pub pivot: [i16; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct BalanceRig {
    pub body: Img,
    pub hands: [RigHand; 2],
    /// Effort, dizzy, weary, startled; transparent face patches.
    pub faces: [Img; 4],
    pub ears: [RigHand; 2],
    pub blink: Img,
}

// A non-inlined return lets Box::write initialize the large Huffman tables
// directly in its heap allocation. Box::default() leaves a 10 KiB temporary
// on the RISC-V stack, even in the optimized firmware.
#[inline(never)]
fn new_decompressor() -> DecompressorOxide {
    DecompressorOxide::new()
}

/// Validation reuses the decoder and its largest output buffer across layers.
#[derive(Default)]
struct SkinDecoder {
    state: Option<Box<DecompressorOxide>>,
    output: Vec<u8>,
}
impl SkinDecoder {
    fn decompress(&mut self, input: &[u8], limit: usize) -> Result<&[u8], TINFLStatus> {
        let state = self
            .state
            .get_or_insert_with(|| Box::write(Box::new_uninit(), new_decompressor()));
        state.init();
        if self.output.len() < limit {
            self.output.resize(limit, 0);
        }
        let (status, _, written) = decompress(
            state,
            input,
            &mut self.output[..limit],
            0,
            inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
                | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        if status != TINFLStatus::Done {
            return Err(status);
        }
        Ok(&self.output[..written])
    }
}

#[derive(Debug)]
pub struct OwnedPose {
    pub base: Img,
    pub groups: [Vec<Img>; GROUPS],
}
/// Borrowed view shared by the static placeholder and validated packages.
pub struct PoseView<'a> {
    pub base: Img,
    pub blink: &'a [Img],
    pub mouth_closed: &'a [Img],
    pub mouth_wide: &'a [Img],
    pub ear: &'a [Img],
    pub gaze_left: &'a [Img],
    pub gaze_right: &'a [Img],
    pub symbols: &'a [Img],
    pub tremble: &'a [Img],
    pub spiral: [&'a [Img]; 3],
}
impl<'a> From<&'a Pose> for PoseView<'a> {
    fn from(p: &'a Pose) -> Self {
        Self {
            base: p.base,
            blink: p.blink,
            mouth_closed: p.mouth_closed,
            mouth_wide: p.mouth_wide,
            ear: p.ear,
            gaze_left: p.gaze_left,
            gaze_right: p.gaze_right,
            symbols: p.symbols,
            tremble: p.tremble,
            spiral: p.spiral,
        }
    }
}
#[derive(Debug)]
struct Package {
    palette: Vec<u16>,
    poses: Vec<OwnedPose>,
    bytes: Vec<u8>,
    blob_start: usize,
    balance: BalanceRig,
}
#[derive(Debug)]
pub struct Skin {
    package: Option<Package>,
}
impl Skin {
    pub fn balance_rig(&self) -> Option<BalanceRig> {
        self.package.as_ref().map(|p| p.balance)
    }
    pub(crate) fn same_resources(a: &Rc<Self>, b: &Rc<Self>) -> bool {
        Rc::ptr_eq(a, b) || (a.package.is_none() && b.package.is_none())
    }
    pub fn builtin() -> Rc<Self> {
        Rc::new(Self { package: None })
    }
    pub fn palette(&self) -> &[u16] {
        self.package.as_ref().map_or(&data::PALETTE, |p| &p.palette)
    }
    pub fn blob(&self) -> &[u8] {
        self.package
            .as_ref()
            .map_or(data::BLOB, |p| &p.bytes[p.blob_start..])
    }
    pub(crate) fn indexed_zlib(&self) -> bool {
        self.package.is_some()
    }
    pub(crate) fn decode_indexed(&self, img: &Img, pixels: &mut [u8]) {
        let source = &self.blob()[img.off as usize..img.off as usize + img.len as usize];
        // validate_img checked the zlib checksum before publishing this immutable
        // package. Rendering only needs the decoded bytes and their exact length.
        let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
            pixels,
            core::iter::once(source),
            true,
            true,
        );
        // Both stream and output dimensions were validated before this
        // immutable resource was published. A render cannot change either.
        assert_eq!(written, Ok(pixels.len()));
    }
    pub fn pose(&self, pose: FoxPose) -> PoseView<'_> {
        let Some(package) = &self.package else {
            return (&data::PLACEHOLDER_POSE).into();
        };
        let p = &package.poses[pose as usize];
        let g = &p.groups;
        PoseView {
            base: p.base,
            blink: &g[0],
            mouth_closed: &g[1],
            mouth_wide: &g[2],
            ear: &g[3],
            gaze_left: &g[4],
            gaze_right: &g[5],
            symbols: &g[6],
            tremble: &g[7],
            spiral: [&g[8], &g[9], &g[10]],
        }
    }
    // The settings catalog reads only this prefix. Selection still validates
    // checksums, every layer and the complete rig before publishing a skin.
    pub(crate) fn header(bytes: &[u8], size: usize) -> Result<(usize, usize, u32), String> {
        if size > MAX_BYTES {
            return Err("skin transfer size".into());
        }
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return Err("skin binary magic/size".into());
        }
        let mut r = Reader { b: bytes, at: 8 };
        let version = r.u32()?;
        if version != VERSION || r.u16()? as usize != W || r.u16()? as usize != H {
            return Err("skin binary version/canvas".into());
        }
        let colors = r.u16()? as usize;
        let poses = r.u16()? as usize;
        let meta = r.u32()? as usize;
        let blob_len = r.u32()? as usize;
        let crc = r.u32()?;
        let reserved = r.u32()?;
        if poses != POSES {
            return Err("skin pose count".into());
        }
        if colors == 0
            || colors > 255
            || reserved != 0
            || meta > 65536
            || HEADER
                .checked_add(meta)
                .and_then(|n| n.checked_add(blob_len))
                != Some(size)
        {
            return Err("skin binary table/length".into());
        }
        Ok((colors, meta, crc))
    }
    pub fn parse(bytes: Vec<u8>) -> Result<Rc<Self>, String> {
        let (colors, meta, crc) = Self::header(&bytes, bytes.len())?;
        if crate::formats::crc32::crc32(&bytes[HEADER..]) != crc {
            return Err("skin binary checksum".into());
        }
        let end = HEADER + meta;
        let mut r = Reader {
            b: &bytes[..end],
            at: HEADER,
        };
        let palette = (0..colors)
            .map(|_| r.u16())
            .collect::<Result<Vec<_>, _>>()?;
        let mut decoder = SkinDecoder::default();
        let mut table = Vec::with_capacity(POSES);
        for id in 0..POSES {
            if r.u16()? as usize != id {
                return Err("skin missing/duplicate/out-of-order pose".into());
            }
            let base = r.img()?;
            let mut groups: [Vec<Img>; GROUPS] = core::array::from_fn(|_| Vec::new());
            for g in &mut groups {
                let n = r.u16()? as usize;
                if n.checked_mul(20)
                    .is_none_or(|size| size > r.b.len().saturating_sub(r.at))
                {
                    return Err("skin truncated layer table".into());
                }
                for _ in 0..n {
                    g.push(r.img()?);
                }
            }
            validate_layers(id, &groups)?;
            if base.x != 0
                || base.y != 0
                || base.w as usize != W
                || base.h as usize != H
                || base.over_bg
            {
                return Err("skin base dimensions".into());
            }
            validate_img(&base, &bytes[end..], colors, true, &mut decoder)?;
            for img in groups.iter().flatten() {
                validate_img(img, &bytes[end..], colors, false, &mut decoder)?;
            }
            table.push(OwnedPose { base, groups });
        }
        let body = r.img()?;
        if body.x != 0
            || body.y != 0
            || body.w as usize != W
            || body.h as usize != H
            || body.over_bg
        {
            return Err("skin balance body dimensions".into());
        }
        validate_img(&body, &bytes[end..], colors, false, &mut decoder)?;
        let hands = [
            r.rig_part(&bytes[end..], colors, &mut decoder)?,
            r.rig_part(&bytes[end..], colors, &mut decoder)?,
        ];
        let mut faces = [body; 4];
        for face in &mut faces {
            *face = r.img()?;
            if face.over_bg {
                return Err("skin balance face flags".into());
            }
            validate_img(face, &bytes[end..], colors, false, &mut decoder)?;
        }
        let ears = [
            r.rig_part(&bytes[end..], colors, &mut decoder)?,
            r.rig_part(&bytes[end..], colors, &mut decoder)?,
        ];
        let blink = r.img()?;
        if blink.over_bg {
            return Err("skin balance blink flags".into());
        }
        validate_img(&blink, &bytes[end..], colors, false, &mut decoder)?;
        let balance = BalanceRig {
            body,
            hands,
            faces,
            ears,
            blink,
        };
        if r.at != end {
            return Err("skin trailing metadata".into());
        }
        // All metadata and compressed layers have been checked before the resource can exist.
        Ok(Rc::new(Self {
            package: Some(Package {
                palette,
                poses: table,
                bytes,
                blob_start: end,
                balance,
            }),
        }))
    }
}
// Match the animator's simultaneous combinations, independently for the
// under/over buffers. Mutually exclusive mouth/spiral/gaze frames share capacity.
fn validate_layers(id: usize, g: &[Vec<Img>; GROUPS]) -> Result<(), String> {
    let blink = g[0].len();
    let symbols = g[6].len();
    let over = g[6].iter().filter(|i| i.over_bg).count();
    let under = symbols - over;
    let (u, o) = match id {
        0 => (blink.max(g[3].len()).max(g[4].len()).max(g[5].len()), 0), // Idle
        18 => (blink.max(g[4].len()).max(g[5].len()), 0),                // Peering
        10 => (blink + g[3].len(), 0),                                   // Listening
        11 => (blink, symbols.min(4)), // Thinking lights at most four dots
        12 => (blink + g[1].len().max(g[2].len()), 0), // Speaking
        1 | 4 => (blink, symbols),     // Sleep / Puzzled
        7 => (blink + under, over + g[7].len()), // Panic
        17 => (
            blink,
            (0..4)
                .map(|phase| {
                    g[6].iter()
                        .enumerate()
                        .filter(|(n, _)| *n == 0 || (phase + n * 7 / 4) % 4 < 3)
                        .count()
                })
                .max()
                .unwrap_or(0),
        ),
        5 => (
            blink + under + g[8].len().max(g[9].len()).max(g[10].len()),
            over,
        ), // Confused
        8 => (blink + symbols, 0),   // Angry
        16 => (blink + under, over), // Annoyed
        _ => (blink, 0),
    };
    if u > crate::companion::render::scene::MAX_LAYERS
        || o > crate::companion::render::scene::MAX_LAYERS
    {
        return Err("skin simultaneous layer capacity".into());
    }
    Ok(())
}

fn validate_img(
    img: &Img,
    blob: &[u8],
    colors: usize,
    opaque: bool,
    decoder: &mut SkinDecoder,
) -> Result<(), String> {
    if img.w == 0
        || img.h == 0
        || img.x < 0
        || img.y < 0
        || img.x as usize + img.w as usize > W
        || img.y as usize + img.h as usize > H
    {
        return Err("skin image bounds".into());
    }
    let start = img.off as usize;
    let end = start
        .checked_add(img.len as usize)
        .ok_or("skin image offset overflow")?;
    let b = blob.get(start..end).ok_or("skin image outside blob")?;
    let size = img.w as usize * img.h as usize;
    let pixels = decoder
        .decompress(b, size)
        .map_err(|_| String::from("skin indexed zlib data"))?;
    if pixels.len() != size
        || pixels
            .iter()
            .any(|&v| (v as usize >= colors && v != 255) || (opaque && v == 255))
    {
        return Err("skin indexed length/palette/opacity".into());
    }
    Ok(())
}
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

#[cfg(test)]
mod balance_tests {
    use super::*;

    #[test]
    fn every_shipped_character_has_a_valid_v4_rig() {
        for id in ["default", "eclipse", "normal", "black-blue", "gemini"] {
            let path = alloc::format!(
                "{}/../../resources/skins/{id}/fox.bin",
                env!("CARGO_MANIFEST_DIR")
            );
            let skin = Skin::parse(std::fs::read(path).unwrap()).unwrap();
            let rig = skin.balance_rig().expect(id);
            assert_eq!((rig.body.w as usize, rig.body.h as usize), (W, H));
            for hand in rig.hands {
                assert!(hand.img.w < 80 && hand.img.h < 80);
                let mut pixels = alloc::vec![0; hand.img.w as usize * hand.img.h as usize];
                skin.decode_indexed(&hand.img, &mut pixels);
                assert!(pixels.contains(&255), "{id}: hand needs transparency");
                assert!(pixels.iter().any(|&v| v != 255));
            }
        }
        assert!(Skin::builtin().balance_rig().is_none());
        assert!(Skin::parse(fixture(0)).unwrap().balance_rig().is_some());
    }

    #[test]
    fn corrupt_hand_pivots_are_rejected_before_publishing_a_skin() {
        let mut bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/skins/default/fox.bin"
        ))
        .to_vec();
        let meta = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
        let last_pivot = HEADER + meta - 216 + 64;
        bytes[last_pivot..last_pivot + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        let crc = crate::formats::crc32::crc32(&bytes[HEADER..]);
        bytes[28..32].copy_from_slice(&crc.to_le_bytes());
        assert!(Skin::parse(bytes).unwrap_err().contains("hand pivot"));
    }

    #[test]
    fn rejects_legacy_versions_and_invalid_extra_pivots() {
        let original = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/skins/default/fox.bin"
        ))
        .to_vec();
        let meta = u32::from_le_bytes(original[20..24].try_into().unwrap()) as usize;
        let start = HEADER + meta - 216;
        for offset in [168, 192] {
            let mut bad = original.clone();
            bad[start + offset..start + offset + 2].copy_from_slice(&u16::MAX.to_le_bytes());
            fix_crc(&mut bad);
            assert!(Skin::parse(bad).unwrap_err().contains("hand pivot"));
        }
        let mut wrong = original.clone();
        wrong[8..12].copy_from_slice(&(VERSION - 1).to_le_bytes());
        assert_eq!(
            Skin::parse(wrong).unwrap_err(),
            "skin binary version/canvas"
        );

        // Independent rig gate: all 25 poses, but no articulation metadata.
        let mut missing = original;
        missing.drain(start..start + 216);
        missing[20..24].copy_from_slice(&((meta - 216) as u32).to_le_bytes());
        fix_crc(&mut missing);
        assert!(Skin::parse(missing).is_err());
    }

    #[test]
    fn holding_one_side_only_gently_stretches_the_leading_mitten() {
        use crate::companion::{
            behavior::balance::{BalanceStage, BalanceVisual},
            render::{FoxAnimator, FoxInput},
        };
        let animator = FoxAnimator::with_skin(FoxPose::Idle, reference());
        for side in [-1.0, 1.0] {
            let scene = animator.scene(FoxInput {
                balance: BalanceVisual {
                    active: true,
                    stage: BalanceStage::Struggling,
                    grip: 1.0,
                    drag: 1.0,
                    reach: 1.0,
                    hold_side: side,
                    ..BalanceVisual::REST
                },
                ..FoxInput::REST
            });
            let hands = scene.rig.unwrap().hands;
            let lead = if side < 0.0 { 0 } else { 1 };
            assert!(hands[lead].scale_y > hands[1 - lead].scale_y);
            for hand in hands {
                assert!(
                    hand.scale_y / hand.scale_x < 1.32,
                    "mitten keeps its round silhouette"
                );
            }
            assert!(
                hands[lead].dy < hands[1 - lead].dy,
                "one hand catches the side while the other follows"
            );
        }
    }

    #[test]
    fn completed_rotation_does_not_flash_the_old_confused_pose() {
        use crate::companion::{
            behavior::{
                affect::{EventKind, EventSource, SensorEvent},
                balance::{BalanceFace, BalanceVisual},
            },
            render::{FoxAnimator, FoxInput},
        };
        use crate::{Expression, FoxControl, Runtime};
        let control = FoxControl::new(Expression::Idle);
        let mut runtime = Runtime::new(0, Rc::clone(&control));
        let mut animator = FoxAnimator::with_skin(FoxPose::Idle, reference());
        let mut recovered_while_affect_was_still_dizzy = false;
        for at in (20u64..=4800).step_by(20) {
            let moving = at.saturating_sub(500).min(900);
            let angle = (moving as f32 * 0.6).to_radians();
            for kind in [
                EventKind::Accel {
                    ax_mg: (angle.sin() * 1000.0) as i16,
                    ay_mg: (angle.cos() * 1000.0) as i16,
                    az_mg: 0,
                },
                EventKind::Gyro {
                    gx_dps: 0,
                    gy_dps: 0,
                    gz_dps: if at > 500 && moving < 900 { 600 } else { 0 },
                },
            ] {
                runtime.on_sensor(SensorEvent {
                    at_ms: at,
                    source: EventSource::Imu,
                    kind,
                });
            }
            runtime.tick(at);
            animator.set_pose(control.expression().into());
            animator.advance(20);
            let balance = control.balance();
            let scene = animator.scene(FoxInput {
                balance,
                ..FoxInput::REST
            });
            if at > 3200 {
                assert_eq!(balance.face, BalanceFace::Neutral);
                assert_eq!(scene.pose, FoxPose::Idle);
                assert!(
                    scene.rig.is_some(),
                    "same layered body through recovery and the Idle handoff"
                );
                if control.expression() == Expression::Confused {
                    recovered_while_affect_was_still_dizzy = true;
                    assert!(balance.rotation_reaction);
                }
            }
        }
        assert!(recovered_while_affect_was_still_dizzy);
        let unrelated = FoxAnimator::with_skin(FoxPose::Confused, reference()).scene(FoxInput {
            balance: BalanceVisual {
                active: true,
                ..BalanceVisual::REST
            },
            ..FoxInput::REST
        });
        assert_eq!(unrelated.pose, FoxPose::Confused);
        assert!(unrelated.rig.is_none());
    }
}
impl Reader<'_> {
    fn rig_part(
        &mut self,
        blob: &[u8],
        colors: usize,
        decoder: &mut SkinDecoder,
    ) -> Result<RigHand, String> {
        let img = self.img()?;
        let pivot = [self.u16()? as i16, self.u16()? as i16];
        if img.over_bg
            || pivot[0] < 0
            || pivot[1] < 0
            || pivot[0] >= img.w as i16
            || pivot[1] >= img.h as i16
        {
            return Err("skin balance hand pivot".into());
        }
        validate_img(&img, blob, colors, false, decoder)?;
        Ok(RigHand { img, pivot })
    }
    fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let b = self
            .b
            .get(self.at..self.at + N)
            .ok_or("skin truncated metadata")?;
        self.at += N;
        Ok(b.try_into().unwrap())
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn img(&mut self) -> Result<Img, String> {
        let x = self.u16()? as i16;
        let y = self.u16()? as i16;
        let w = self.u16()?;
        let h = self.u16()?;
        let off = self.u32()?;
        let len = self.u32()?;
        let flags = self.u32()?;
        if flags > 1 {
            return Err("skin image flags/reserved".into());
        }
        Ok(Img {
            x,
            y,
            w,
            h,
            off,
            len,
            over_bg: flags == 1,
        })
    }
}

/// Tests exercise real distributable art, independently of the placeholder.
#[cfg(test)]
pub(crate) fn reference() -> Rc<Skin> {
    Skin::parse(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/skins/default/fox.bin"
        ))
        .to_vec(),
    )
    .unwrap()
}

#[cfg(test)]
pub(crate) fn fixture(xor: u16) -> Vec<u8> {
    fixture_with(xor, |_, _| {})
}
#[cfg(test)]
fn legacy_reference() -> Rc<Skin> {
    Skin::parse(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/legacy-default-v4.bin"
        ))
        .to_vec(),
    )
    .unwrap()
}
#[cfg(test)]
fn fixture_with(xor: u16, mut change: impl FnMut(usize, &mut [Vec<Img>; GROUPS])) -> Vec<u8> {
    fn img(b: &mut Vec<u8>, i: &Img) {
        for n in [i.x as u16, i.y as u16, i.w, i.h] {
            b.extend(n.to_le_bytes());
        }
        for n in [i.off, i.len, i.over_bg as u32] {
            b.extend(n.to_le_bytes());
        }
    }
    fn rig_part(b: &mut Vec<u8>, p: &RigHand) {
        img(b, &p.img);
        for n in [p.pivot[0] as u16, p.pivot[1] as u16] {
            b.extend(n.to_le_bytes());
        }
    }
    let source = legacy_reference();
    assert!(source.indexed_zlib());
    let blob = source.blob();
    let mut meta = Vec::new();
    for &c in source.palette() {
        meta.extend((c ^ xor).to_le_bytes());
    }
    for (id, pose) in FoxPose::ALL.into_iter().enumerate() {
        let p = source.pose(pose);
        meta.extend((id as u16).to_le_bytes());
        img(&mut meta, &p.base);
        let mut groups = [
            p.blink,
            p.mouth_closed,
            p.mouth_wide,
            p.ear,
            p.gaze_left,
            p.gaze_right,
            p.symbols,
            p.tremble,
            p.spiral[0],
            p.spiral[1],
            p.spiral[2],
        ]
        .map(|g| g.to_vec());
        change(id, &mut groups);
        for g in &groups {
            meta.extend((g.len() as u16).to_le_bytes());
            for i in g {
                img(&mut meta, i);
            }
        }
    }
    let rig = source.balance_rig().unwrap();
    img(&mut meta, &rig.body);
    for hand in &rig.hands {
        rig_part(&mut meta, hand);
    }
    for face in &rig.faces {
        img(&mut meta, face);
    }
    for ear in &rig.ears {
        rig_part(&mut meta, ear);
    }
    img(&mut meta, &rig.blink);
    let mut out = Vec::from(*MAGIC);
    out.extend(VERSION.to_le_bytes());
    for n in [
        W as u16,
        H as u16,
        source.palette().len() as u16,
        POSES as u16,
    ] {
        out.extend(n.to_le_bytes());
    }
    for n in [meta.len() as u32, blob.len() as u32, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend(meta);
    out.extend(blob);
    fix_crc(&mut out);
    out
}
#[cfg(test)]
pub(crate) fn fix_crc(b: &mut [u8]) {
    let crc = crate::formats::crc32::crc32(&b[HEADER..]);
    b[28..32].copy_from_slice(&crc.to_le_bytes());
}
#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use {
        crate::companion::render::FoxAnimator, crate::companion::render::FoxInput,
        crate::companion::render::FoxRenderer, crate::companion::render::Scene,
        crate::companion::render::PIXELS,
    };
    #[test]
    fn validation_decoder_reuses_state_and_enforces_limits_after_failed_streams() {
        let mut decoder = SkinDecoder::default();
        assert!(decoder.state.is_none());
        let plain: Vec<u8> = (0..16_384).map(|n| (n % 251) as u8).collect();
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&plain, 9);
        assert_eq!(decoder.decompress(&compressed, plain.len()).unwrap(), plain);
        let state = (&**decoder.state.as_ref().unwrap()) as *const DecompressorOxide;
        let scratch = decoder.output.as_ptr();
        let short = miniz_oxide::deflate::compress_to_vec_zlib(&plain[..32], 9);
        assert_eq!(decoder.decompress(&short, 32).unwrap(), &plain[..32]);
        assert_eq!(decoder.output.as_ptr(), scratch);
        assert!(decoder.decompress(&compressed, plain.len() - 1).is_err());
        assert!(decoder
            .decompress(&compressed[..compressed.len() - 1], plain.len())
            .is_err());
        let mut bad_checksum = compressed.clone();
        *bad_checksum.last_mut().unwrap() ^= 1;
        assert!(decoder.decompress(&bad_checksum, plain.len()).is_err());
        assert!(decoder.decompress(b"invalid", plain.len()).is_err());
        // Reset must recover from every previous failure, including a stream
        // that exhausted its output buffer, and retain the same allocation.
        for level in [0, 1, 9] {
            let encoded = miniz_oxide::deflate::compress_to_vec_zlib(&plain, level);
            assert_eq!(
                decoder.decompress(&encoded, plain.len() + 1).unwrap(),
                plain
            );
            assert_eq!(
                (&**decoder.state.as_ref().unwrap()) as *const DecompressorOxide,
                state
            );
        }
    }

    #[test]
    fn shipped_pose_colours_match_the_rgb565_reference() {
        // CRC-32 of the 25 decoded bases in FoxPose::ALL order, little-endian
        // RGB565. Independent of compression, palette ordering and animation.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/skins");
        for (id, expected) in [
            ("default", 0x960d_e09c),
            ("eclipse", 0x75cf_92b9),
            ("normal", 0x7bdd_3ad8),
            ("black-blue", 0x9e09_7c07),
            ("gemini", 0x655b_63e6),
        ] {
            let bytes = std::fs::read(root.join(id).join("fox.bin")).unwrap();
            let skin = Skin::parse(bytes.clone()).unwrap();
            assert!(skin.indexed_zlib());
            assert!(!skin.pose(FoxPose::Idle).blink.is_empty());
            let mut renderer = FoxRenderer::new();
            let mut frame = vec![0; PIXELS];
            let mut crc = !0;
            for pose in FoxPose::ALL {
                renderer.render(&Scene::with_skin(pose, Rc::clone(&skin)), &mut frame);
                assert!(frame.iter().any(|&v| v != 0), "{id}: {pose:?}");
                for row in frame.chunks_exact(W) {
                    let mut bytes = [0; W * 2];
                    for (pixel, dst) in row.iter().zip(bytes.chunks_exact_mut(2)) {
                        dst.copy_from_slice(&pixel.to_le_bytes());
                    }
                    crc = crate::formats::crc32::update(crc, &bytes);
                }
            }
            assert_eq!(!crc, expected, "{id} pose pixels changed");
            let scene = Scene::with_skin(FoxPose::Idle, Rc::clone(&skin));
            renderer.render(&scene, &mut frame);
            let reused = renderer.reused;
            renderer.render(&scene, &mut frame);
            assert_eq!(
                renderer.reused,
                reused + 1,
                "breathing does not inflate the base again"
            );
            // Corrupt compressed pixel data while preserving the outer CRC:
            // validation must still reject it before publishing a resource.
            let mut bad = bytes;
            let start = HEADER + u32::from_le_bytes(bad[20..24].try_into().unwrap()) as usize;
            bad[start] = 0;
            fix_crc(&mut bad);
            assert!(Skin::parse(bad).is_err());
        }
    }
    #[test]
    fn rejects_twenty_poses_even_with_intact_rig() {
        let mut bytes = fixture(0);
        let meta = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
        let end = HEADER + meta;
        let mut table = Reader {
            b: &bytes[..end],
            at: HEADER + legacy_reference().palette().len() * 2,
        };
        for _ in 0..20 {
            table.u16().unwrap();
            table.img().unwrap();
            for _ in 0..GROUPS {
                let count = table.u16().unwrap();
                for _ in 0..count {
                    table.img().unwrap();
                }
            }
        }
        let rig = end - 216;
        let removed = rig - table.at;
        bytes.drain(table.at..rig);
        bytes[18..20].copy_from_slice(&20u16.to_le_bytes());
        bytes[20..24].copy_from_slice(&((meta - removed) as u32).to_le_bytes());
        fix_crc(&mut bytes);
        assert_eq!(Skin::parse(bytes).unwrap_err(), "skin pose count");
    }
    #[test]
    fn rejects_compressed_wrapper() {
        let plain = fixture(0);
        let mut compressed = Vec::from(*b"MSKINZ1\0");
        compressed.extend((plain.len() as u32).to_le_bytes());
        compressed.extend(miniz_oxide::deflate::compress_to_vec_zlib(&plain, 9));
        assert!(Skin::parse(compressed).is_err());
    }
    #[test]
    fn external_default_is_pixel_identical_after_repacking_and_recolor_invalidates_cache() {
        let default = Skin::parse(fixture(0)).unwrap();
        let recolor = Skin::parse(fixture(0x7800)).unwrap();
        let mut r = FoxRenderer::new();
        let mut a = vec![0; PIXELS];
        let mut b = vec![0; PIXELS];
        r.render(&Scene::with_skin(FoxPose::Idle, legacy_reference()), &mut a);
        r.render(&Scene::with_skin(FoxPose::Idle, default), &mut b);
        assert_eq!(a, b);
        let mut animator = FoxAnimator::new(FoxPose::Idle);
        animator.set_skin(Rc::clone(&recolor));
        r.render(&animator.scene(FoxInput::REST), &mut b);
        assert_ne!(a, b);
        r.render(&Scene::with_skin(FoxPose::Idle, recolor), &mut b);
        assert_ne!(a, b);
        r.render(&Scene::with_skin(FoxPose::Idle, legacy_reference()), &mut b);
        assert_eq!(a, b);
    }
    #[test]
    fn all_external_default_poses_and_active_patches_match_after_repacking() {
        let skin = Skin::parse(fixture(0)).unwrap();
        let source = legacy_reference();
        let mut renderer = FoxRenderer::new();
        let mut a = vec![0; PIXELS];
        let mut b = vec![0; PIXELS];
        for pose in FoxPose::ALL {
            let mut builtin = FoxAnimator::with_skin(pose, Rc::clone(&source));
            let mut packed = FoxAnimator::with_skin(pose, Rc::clone(&skin));
            let mut blink_checked = false;
            // Advance the identical seeded schedules, rendering sparse fixed
            // mouth/spiral/symbol phases plus the first actual blink frame.
            for at in (10..=7000).step_by(10) {
                builtin.advance(10);
                packed.advance(10);
                let scene = builtin.scene(FoxInput::REST);
                let blink = scene
                    .under
                    .iter()
                    .any(|l| source.pose(pose).blink.iter().any(|i| i.off == l.img.off));
                if [10, 70, 130, 250, 700, 1200, 2300, 4000, 6500].contains(&at)
                    || (blink && !blink_checked)
                {
                    renderer.render(&scene, &mut a);
                    renderer.render(&packed.scene(FoxInput::REST), &mut b);
                    assert_eq!(a, b, "pose {pose:?} at {at}");
                    blink_checked |= blink;
                }
            }
            if !source.pose(pose).blink.is_empty() {
                assert!(blink_checked, "blink phase covered for {pose:?}");
            }
        }
        renderer.render(&Scene::still(FoxPose::Idle), &mut a);
        let before = renderer.reused;
        renderer.render(&Scene::still(FoxPose::Idle), &mut b);
        assert_eq!(
            renderer.reused,
            before + 1,
            "static placeholder scenes retain cache identity"
        );
    }

    #[test]
    fn rejects_bad_header_pose_dimensions_offsets_runs_palette_and_metadata() {
        let original = fixture(0);
        let colors = legacy_reference().palette().len();
        for (offset, bytes) in [
            (8, vec![2]),
            (12, vec![0, 0]),
            (18, vec![19, 0]),
            (HEADER + colors * 2, vec![1, 0]),
            (HEADER + colors * 2 + 2 + 4, vec![0, 0]),
            (HEADER + colors * 2 + 2 + 8, vec![255, 255, 255, 255]),
        ] {
            let mut bad = original.clone();
            bad[offset..offset + bytes.len()].copy_from_slice(&bytes);
            fix_crc(&mut bad);
            assert!(Skin::parse(bad).is_err(), "offset {offset}");
        }
        let meta = u32::from_le_bytes(original[20..24].try_into().unwrap()) as usize;
        for pair in [[0, 0], [255, 254], [255, 255]] {
            let mut bad = original.clone();
            bad[HEADER + meta..HEADER + meta + 2].copy_from_slice(&pair);
            fix_crc(&mut bad);
            assert!(Skin::parse(bad).is_err());
        }
        let mut bad = original.clone();
        bad.pop();
        assert!(Skin::parse(bad).is_err());
        let mut bad = original;
        bad[HEADER] ^= 1;
        assert!(Skin::parse(bad).is_err());
    }
    #[test]
    fn mutually_exclusive_spirals_share_capacity_but_simultaneous_mouth_and_blink_do_not() {
        let valid = fixture_with(0, |id, g| {
            if id == FoxPose::Confused as usize {
                for group in &mut g[8..11] {
                    let img = group[0];
                    group.resize(9, img);
                }
            }
        });
        assert!(
            Skin::parse(valid).is_ok(),
            "27 mutually exclusive spiral layers need only nine slots"
        );
        let invalid = fixture_with(0, |id, g| {
            if id == FoxPose::Speaking as usize {
                let blink = g[0][0];
                let mouth = g[1][0];
                g[0].resize(14, blink);
                g[1].resize(12, mouth);
            }
        });
        assert!(Skin::parse(invalid)
            .unwrap_err()
            .contains("simultaneous layer capacity"));
    }

    #[test]
    fn repeated_switches_release_resources_and_old_scenes_remain_renderable() {
        let mut animator = FoxAnimator::new(FoxPose::Happy);
        let mut renderer = FoxRenderer::new();
        let mut pixels = vec![0; PIXELS];
        let mut previous: Option<alloc::rc::Weak<Skin>> = None;
        for n in 0..20 {
            let skin = Skin::parse(fixture(n)).unwrap();
            let weak = Rc::downgrade(&skin);
            animator.set_skin(skin);
            let scene = animator.scene(FoxInput::REST);
            renderer.render(&scene, &mut pixels);
            if let Some(old) = previous.take() {
                assert!(old.upgrade().is_none());
            }
            previous = Some(weak);
        }
        let old_scene = animator.scene(FoxInput::REST);
        animator.set_skin(Skin::builtin());
        renderer.render(&old_scene, &mut pixels);
        let weak = previous.unwrap();
        assert!(weak.upgrade().is_some());
        drop(old_scene);
        renderer.render(&animator.scene(FoxInput::REST), &mut pixels);
        assert!(weak.upgrade().is_none());
    }
}
