//! Tiny software rasterizer: span-filled SDF shapes with analytic AA,
//! scanline polygon fill, cached glyph rendering. All coordinates are in
//! "dp" of a 360-wide design space; `scale` maps dp -> pixels.
//!
//! Performance notes (1080x2400, target <8ms/frame on a mid-range phone):
//! shapes fill per-row interior spans (slice fill when opaque, integer
//! alpha blend otherwise) and only evaluate SDFs in the ~1px AA edge
//! band; clips reduce to a per-row inner/outer x-interval; backdrop
//! blurs (glass / blur_rrect / tab wave) run on downsampled buffers
//! with integer box blur + integer bilinear upsample; scratch buffers
//! live in the Canvas and are reused across frames (no per-frame
//! allocations in the hot paths).

use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// FxHash-style hasher: std SipHash dominates per-char cache lookups.
#[derive(Default)]
struct FastHasher(u64);
impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    #[inline]
    fn write_u8(&mut self, n: u8) { self.write(&[n]); }
    #[inline]
    fn write_u16(&mut self, n: u16) { self.write(&n.to_le_bytes()); }
    #[inline]
    fn write_u32(&mut self, n: u32) { self.write(&n.to_le_bytes()); }
    #[inline]
    fn write_u64(&mut self, n: u64) { self.write(&n.to_le_bytes()); }
    #[inline]
    fn write_usize(&mut self, n: usize) { self.write(&n.to_le_bytes()); }
    #[inline]
    fn finish(&self) -> u64 { self.0 }
}
type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub u8, pub u8, pub u8, pub u8);

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color(r, g, b, 255)
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color(r, g, b, a)
    }
    pub fn alpha(self, a: f32) -> Self {
        Color(self.0, self.1, self.2, (self.3 as f32 * a.clamp(0.0, 1.0)) as u8)
    }
    pub fn lerp(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2), m(self.3, other.3))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

#[derive(Clone, Copy)]
enum Clip {
    Rect(Rect),
    RRect(Rect, f32),
    Circle(f32, f32, f32),
}

impl Clip {
    /// coverage factor 0..1 at dp point (aa width ~1px), fast paths for
    /// deep interior / exterior (no sqrt unless in the AA band).
    fn coverage(&self, x: f32, y: f32, aa: f32) -> f32 {
        let half = 0.5 * aa;
        let d = match *self {
            Clip::Rect(r) => {
                if x >= r.x + half && x <= r.x + r.w - half && y >= r.y + half && y <= r.y + r.h - half {
                    return 1.0;
                }
                if x < r.x - half || x > r.x + r.w + half || y < r.y - half || y > r.y + r.h + half {
                    return 0.0;
                }
                let dx = (r.x - x).max(x - (r.x + r.w));
                let dy = (r.y - y).max(y - (r.y + r.h));
                dx.max(dy)
            }
            Clip::RRect(r, rad) => {
                let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
                let qx = (x - r.cx()).abs() - (r.w / 2.0 - rad);
                let qy = (y - r.cy()).abs() - (r.h / 2.0 - rad);
                if qx > 0.0 && qy > 0.0 {
                    // corner quadrant: compare squared distances first
                    let d2 = qx * qx + qy * qy;
                    let ri = rad - half;
                    if ri >= 0.0 && d2 <= ri * ri {
                        return 1.0;
                    }
                    let ro = rad + half;
                    if d2 >= ro * ro {
                        return 0.0;
                    }
                    d2.sqrt() - rad
                } else {
                    // straight region: sdf is axis distance, no sqrt
                    let d = qx.max(qy) - rad;
                    if d <= -half {
                        return 1.0;
                    }
                    if d >= half {
                        return 0.0;
                    }
                    d
                }
            }
            Clip::Circle(cx, cy, rad) => {
                let dx = x - cx;
                let dy = y - cy;
                let d2 = dx * dx + dy * dy;
                let ri = rad - half;
                if ri >= 0.0 && d2 <= ri * ri {
                    return 1.0;
                }
                let ro = rad + half;
                if d2 >= ro * ro {
                    return 0.0;
                }
                d2.sqrt() - rad
            }
        };
        (0.5 - d / aa).clamp(0.0, 1.0)
    }

    /// Outer bounds in dp (coverage may be >0 inside).
    fn bounds(&self, aa: f32) -> (f32, f32, f32, f32) {
        let half = 0.5 * aa;
        match *self {
            Clip::Rect(r) | Clip::RRect(r, _) => {
                (r.x - half, r.y - half, r.x + r.w + half, r.y + r.h + half)
            }
            Clip::Circle(cx, cy, rad) => (cx - rad - half, cy - rad - half, cx + rad + half, cy + rad + half),
        }
    }
}

pub fn rrect_sdf(x: f32, y: f32, r: Rect, rad: f32) -> f32 {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
    let qx = (x - r.cx()).abs() - (r.w / 2.0 - rad);
    let qy = (y - r.cy()).abs() - (r.h / 2.0 - rad);
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    let outside = if ax > 0.0 && ay > 0.0 {
        (ax * ax + ay * ay).sqrt()
    } else {
        ax.max(ay)
    };
    outside + qx.max(qy).min(0.0) - rad
}

// ---------------------------------------------------------- integer core

#[inline]
pub fn pack(c: Color) -> u32 {
    (c.0 as u32) | ((c.1 as u32) << 8) | ((c.2 as u32) << 16) | ((c.3 as u32) << 24)
}

/// Integer alpha blend of packed RGB, `a` in 0..=256 (256 = opaque).
/// RB channels are blended together in one multiply pair.
#[inline]
fn blend_packed(dst: u32, src: u32, a: u32) -> u32 {
    if a == 0 {
        return dst;
    }
    if a >= 256 {
        return src | 0xff00_0000;
    }
    let ia = 256 - a;
    let rb = (((src & 0x00ff_00ff) * a + (dst & 0x00ff_00ff) * ia + 0x0080_0080) >> 8) & 0x00ff_00ff;
    let g = (((src & 0x0000_ff00) * a + (dst & 0x0000_ff00) * ia + 0x0000_8000) >> 8) & 0x0000_ff00;
    rb | g | 0xff00_0000
}

#[inline]
fn avg2(a: u32, b: u32) -> u32 {
    (((a & 0x00fe_fefe) + (b & 0x00fe_fefe)) >> 1) | 0xff00_0000
}

/// Blend with quarter weights (0/64/128/192/256) via packed averages:
/// much cheaper than blend_packed's multiplies. Sample coordinates
/// are quantised to 1/4px, invisible in blurred/lens imagery.
#[inline]
fn blend_q(a: u32, b: u32, w: u32) -> u32 {
    match w {
        0 => a | 0xff00_0000,
        64 => avg2(a, avg2(a, b)),
        128 => avg2(a, b),
        192 => avg2(b, avg2(a, b)),
        _ => b | 0xff00_0000,
    }
}

/// Coverage-scaled alpha: base (0..=256) * cov (0..=1) -> 0..=256.
#[inline]
fn cov_a(base: u32, cov: f32) -> u32 {
    if cov >= 1.0 {
        return base;
    }
    if cov <= 0.0 {
        return 0;
    }
    ((base as f32 * cov).round() as i32).clamp(0, 256) as u32
}

// ------------------------------------------------------------- intervals
/// Pixel x-interval [x0, x1); empty when x1 <= x0.
type Iv = (i32, i32);
const IV_EMPTY: Iv = (0, 0);

#[inline]
fn iv_ok(a: Iv) -> bool {
    a.1 > a.0
}
#[inline]
fn iv_isect(a: Iv, b: Iv) -> Iv {
    (a.0.max(b.0), a.1.min(b.1))
}

/// Subtract up to 5 intervals from `a`; writes pieces into `out`.
fn iv_sub(a: Iv, subs: &[Iv], out: &mut [Iv; 6]) -> usize {
    let mut cur = [IV_EMPTY; 6];
    let mut n = if iv_ok(a) {
        cur[0] = a;
        1
    } else {
        0
    };
    for &s in subs {
        if n == 0 {
            break;
        }
        if !iv_ok(s) {
            continue;
        }
        let mut next = [IV_EMPTY; 6];
        let mut m = 0;
        for c in cur.iter().take(n) {
            let c = *c;
            if s.1 <= c.0 || s.0 >= c.1 {
                next[m] = c;
                m += 1;
            } else {
                if s.0 > c.0 {
                    next[m] = (c.0, s.0);
                    m += 1;
                }
                if s.1 < c.1 {
                    next[m] = (s.1, c.1);
                    m += 1;
                }
            }
        }
        cur = next;
        n = m;
    }
    out[..n].copy_from_slice(&cur[..n]);
    n
}

/// Pixels whose centres lie inside dp interval [x0, x1].
#[inline]
fn iv_inner_px(x0: f32, x1: f32, s: f32) -> Iv {
    (
        (x0 * s - 0.5).ceil() as i32,
        ((x1 * s - 0.5).floor() as i32).saturating_add(1),
    )
}
/// Pixels that may touch dp interval [x0, x1] (generous by <1px).
#[inline]
fn iv_outer_px(x0: f32, x1: f32, s: f32) -> Iv {
    (
        (x0 * s - 0.5).floor() as i32,
        ((x1 * s - 0.5).ceil() as i32).saturating_add(1),
    )
}

/// Half-width (dp) of the row slice of {p : rrect_sdf(p) <= -inset} at
/// height y. inset > 0 shrinks, inset < 0 expands.
fn rrect_half(r: Rect, rad: f32, y: f32, inset: f32) -> Option<f32> {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let dy = (y - r.cy()).abs();
    if dy > r.h / 2.0 - inset || r.w / 2.0 - inset < 0.0 {
        return None;
    }
    let qy = dy - (r.h / 2.0 - rad);
    if qy <= 0.0 {
        Some(r.w / 2.0 - inset)
    } else {
        let rr = rad - inset;
        if qy > rr {
            None
        } else {
            Some(r.w / 2.0 - rad + (rr * rr - qy * qy).max(0.0).sqrt())
        }
    }
}

fn rrect_row_iv(r: Rect, rad: f32, y: f32, inset: f32, s: f32, outer: bool) -> Iv {
    match rrect_half(r, rad, y, inset) {
        None => IV_EMPTY,
        Some(half) => {
            if outer {
                iv_outer_px(r.cx() - half, r.cx() + half, s)
            } else {
                iv_inner_px(r.cx() - half, r.cx() + half, s)
            }
        }
    }
}

fn circle_row_iv(cx: f32, cy: f32, rad: f32, y: f32, inset: f32, s: f32, outer: bool) -> Iv {
    let rr = rad - inset;
    let dy = y - cy;
    if rr < 0.0 || dy.abs() > rr {
        return IV_EMPTY;
    }
    let half = (rr * rr - dy * dy).max(0.0).sqrt();
    if outer {
        iv_outer_px(cx - half, cx + half, s)
    } else {
        iv_inner_px(cx - half, cx + half, s)
    }
}

fn rect_row_iv(r: Rect, y: f32, inset: f32, s: f32, outer: bool) -> Iv {
    if (y - r.cy()).abs() > r.h / 2.0 - inset || r.w / 2.0 - inset < 0.0 {
        return IV_EMPTY;
    }
    let half = r.w / 2.0 - inset;
    if outer {
        iv_outer_px(r.cx() - half, r.cx() + half, s)
    } else {
        iv_inner_px(r.cx() - half, r.cx() + half, s)
    }
}

// ------------------------------------------------- downsampled blur core

/// Downsample src region [ox,px1) x [oy,py1) by integer factor f into
/// `out` (reused). f=2 averages the full 2x2 block; f>=3 averages a
/// 2x2 sub-grid of the block (the following blur hides the rest).
fn downsample_into(
    src: &[u32],
    src_w: usize,
    src_h: usize,
    ox: i32,
    oy: i32,
    px1: i32,
    py1: i32,
    f: i32,
    out: &mut Vec<u32>,
) -> (usize, usize) {
    let hw = (((px1 - ox) + f - 1) / f).max(0) as usize;
    let hh = (((py1 - oy) + f - 1) / f).max(0) as usize;
    out.resize(hw * hh, 0);
    if hw == 0 || hh == 0 {
        return (hw, hh);
    }
    if f == 1 {
        for j in 0..hh {
            let sy = (oy + j as i32).clamp(0, src_h as i32 - 1) as usize;
            let sx0 = ox.clamp(0, src_w as i32 - 1) as usize;
            let n = hw.min(src_w - sx0);
            out[j * hw..j * hw + n].copy_from_slice(&src[sy * src_w + sx0..sy * src_w + sx0 + n]);
            for i in n..hw {
                out[j * hw + i] = src[sy * src_w + src_w - 1];
            }
        }
        return (hw, hh);
    }
    let (o0, o1) = if f == 2 { (0, 1) } else { (f / 4, (3 * f) / 4) };
    if ox >= 0 && oy >= 0 && px1 <= src_w as i32 && py1 <= src_h as i32 && (f == 2 || f == 4) {
        // chunk-based: no per-sample bounds checks / index math
        let fu = f as usize;
        let (ou0, ou1) = (o0 as usize, o1 as usize);
        for j in 0..hh {
            let by = (oy as usize) + j * fu;
            let y0 = (by + ou0).min(src_h - 1);
            let y1 = (by + ou1).min(src_h - 1);
            let row0 = &src[y0 * src_w + ox as usize..y0 * src_w + px1 as usize];
            let row1 = &src[y1 * src_w + ox as usize..y1 * src_w + px1 as usize];
            let out_row = &mut out[j * hw..(j + 1) * hw];
            let mut done = 0usize;
            for ((c0, c1), o) in row0
                .chunks_exact(fu)
                .zip(row1.chunks_exact(fu))
                .zip(out_row.iter_mut())
            {
                *o = avg2(avg2(c0[ou0], c0[ou1]), avg2(c1[ou0], c1[ou1]));
                done += 1;
            }
            // tail block (region width not a multiple of f): clamp
            for (i, o) in out_row.iter_mut().enumerate().skip(done) {
                let bx = ox + i as i32 * f;
                let x0 = (bx + o0).clamp(0, src_w as i32 - 1) as usize;
                let x1 = (bx + o1).clamp(0, src_w as i32 - 1) as usize;
                *o = avg2(
                    avg2(src[y0 * src_w + x0], src[y0 * src_w + x1]),
                    avg2(src[y1 * src_w + x0], src[y1 * src_w + x1]),
                );
            }
        }
        return (hw, hh);
    }
    let max_x = src_w as i32 - 1;
    let max_y = src_h as i32 - 1;
    for j in 0..hh {
        let by = oy + j as i32 * f;
        let y0 = (by + o0).clamp(0, max_y) as usize;
        let y1 = (by + o1).clamp(0, max_y) as usize;
        let (r0, r1) = (y0 * src_w, y1 * src_w);
        for i in 0..hw {
            let bx = ox + i as i32 * f;
            let x0 = (bx + o0).clamp(0, max_x) as usize;
            let x1 = (bx + o1).clamp(0, max_x) as usize;
            out[j * hw + i] = avg2(avg2(src[r0 + x0], src[r0 + x1]), avg2(src[r1 + x0], src[r1 + x1]));
        }
    }
    (hw, hh)
}

/// Separable sliding-window box blur, integer channels, `iters` H+V
/// rounds. Edge handling: coordinates clamp, divisor stays 2r+1.
fn box_blur_inplace(
    buf: &mut Vec<u32>,
    tmp: &mut Vec<u32>,
    sums: &mut Vec<u32>,
    w: usize,
    h: usize,
    radius: i32,
    iters: usize,
    saturate: bool,
) {
    if radius < 1 || iters == 0 || w == 0 || h == 0 {
        return;
    }
    let r = radius.min(60); // packed-sum headroom
    let n = (2 * r + 1) as u32;
    let inv = (65536 + n / 2) / n; // (sum * inv) >> 16 ~= sum / n
    tmp.resize(w * h, 0);
    // Packed channel sums: RB in one u32 (each channel sum <= 255*31
    // < 2^16, so no cross-channel carry), G in another.
    #[inline]
    fn pack_sum(srb: u32, sg: u32, inv: u32) -> u32 {
        (((srb & 0xffff) * inv) >> 16)
            | ((((sg >> 8) * inv) >> 16) << 8)
            | ((((srb >> 16) * inv) >> 16) << 16)
            | 0xff00_0000
    }
    for _ in 0..iters {
        // horizontal: buf -> tmp
        for y in 0..h {
            let row = y * w;
            let (mut srb, mut sg) = (0u32, 0u32);
            {
                let src_row = &buf[row..row + w];
                for dx in -r..=r {
                    let v = src_row[dx.clamp(0, w as i32 - 1) as usize];
                    srb += v & 0x00ff_00ff;
                    sg += v & 0x0000_ff00;
                }
            }
            // split borrows: read buf row, write tmp row
            let src_row = &buf[row..row + w];
            let dst_row = &mut tmp[row..row + w];
            for (x, d) in dst_row.iter_mut().enumerate() {
                if x > 0 {
                    let vo = src_row[(x as i32 - 1 - r).clamp(0, w as i32 - 1) as usize];
                    let vi = src_row[(x as i32 + r).clamp(0, w as i32 - 1) as usize];
                    srb = srb - (vo & 0x00ff_00ff) + (vi & 0x00ff_00ff);
                    sg = sg - (vo & 0x0000_ff00) + (vi & 0x0000_ff00);
                }
                *d = pack_sum(srb, sg, inv);
            }
        }
        // vertical: tmp -> buf, row-wise with per-column packed sums
        sums.clear();
        sums.resize(2 * w, 0);
        for dy in -r..=r {
            let row = dy.clamp(0, h as i32 - 1) as usize * w;
            let src_row = &tmp[row..row + w];
            for (sum_pair, &v) in sums.chunks_exact_mut(2).zip(src_row.iter()) {
                sum_pair[0] += v & 0x00ff_00ff;
                sum_pair[1] += v & 0x0000_ff00;
            }
        }
        for y in 0..h {
            if y > 0 {
                let ro = (y as i32 - 1 - r).clamp(0, h as i32 - 1) as usize * w;
                let ri = (y as i32 + r).clamp(0, h as i32 - 1) as usize * w;
                let row_out = &tmp[ro..ro + w];
                let row_in = &tmp[ri..ri + w];
                for ((sum_pair, &vo), &vi) in sums
                    .chunks_exact_mut(2)
                    .zip(row_out.iter())
                    .zip(row_in.iter())
                {
                    sum_pair[0] = sum_pair[0] - (vo & 0x00ff_00ff) + (vi & 0x00ff_00ff);
                    sum_pair[1] = sum_pair[1] - (vo & 0x0000_ff00) + (vi & 0x0000_ff00);
                }
            }
            let row = y * w;
            let dst_row = &mut buf[row..row + w];
            if saturate && iters == 1 {
                for (d, sum_pair) in dst_row.iter_mut().zip(sums.chunks_exact(2)) {
                    *d = saturate_px(pack_sum(sum_pair[0], sum_pair[1], inv));
                }
            } else {
                for (d, sum_pair) in dst_row.iter_mut().zip(sums.chunks_exact(2)) {
                    *d = pack_sum(sum_pair[0], sum_pair[1], inv);
                }
            }
        }
    }
}

/// Saturation 1.5, integer: out = (3c - lum) / 2.
#[inline]
fn saturate_px(v: u32) -> u32 {
    let (r, g, b) = ((v & 0xff) as i32, ((v >> 8) & 0xff) as i32, ((v >> 16) & 0xff) as i32);
    let lum = (55 * r + 183 * g + 18 * b) >> 8;
    let f = |c: i32| ((3 * c - lum) / 2).clamp(0, 255) as u32;
    f(r) | (f(g) << 8) | (f(b) << 16) | 0xff00_0000
}

/// Integer bilinear sample; u/v in 1/256 pixel units.
#[inline]
fn sample_bilinear_int(buf: &[u32], w: usize, h: usize, u256: i32, v256: i32) -> u32 {
    if w == 0 || h == 0 {
        return 0xff00_0000;
    }
    let x0 = u256 >> 8;
    let y0 = v256 >> 8;
    let wx = (((u256 & 0xff) + 32) >> 6) << 6;
    let wy = (((v256 & 0xff) + 32) >> 6) << 6;
    let xa = x0.clamp(0, w as i32 - 1) as usize;
    let xb = (x0 + 1).clamp(0, w as i32 - 1) as usize;
    let ya = y0.clamp(0, h as i32 - 1) as usize;
    let yb = (y0 + 1).clamp(0, h as i32 - 1) as usize;
    let top = blend_q(buf[ya * w + xa], buf[ya * w + xb], wx as u32);
    if wy == 0 {
        return top;
    }
    let bot = blend_q(buf[yb * w + xa], buf[yb * w + xb], wx as u32);
    blend_q(top, bot, wy as u32)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular = 0,
    Medium = 1,
    SemiBold = 2,
    Bold = 3,
    Black = 4,
    Mono = 5,
    MonoBold = 6,
}

struct GlyphImg {
    w: usize,
    h: usize,
    left: f32,
    top: f32,
    cov: Rc<Vec<u8>>,
}

struct TwEntry {
    text: String,
    size: u32,
    weight: u8,
    spacing: u32,
    width: f32,
}

/// Cached stroked-text alpha bitmap as per-row nonzero runs.
struct StrokeBmp {
    ox: f32, // px offset from pen origin (x, baseline) to bitmap origin
    oy: f32,
    rows: Vec<(i32, i32, u32, u32)>, // dy, dx, data offset, len
    data: Vec<u8>,
}

/// Cached scaled image (logo) as per-row runs of packed RGBA.
struct ImageBmp {
    rows: Vec<(i32, i32, u32, u32)>, // dy, dx, data offset, len
    data: Vec<u32>,                  // rgb | alpha<<24
}

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>, // packed RGBA: r | g<<8 | b<<16 | a<<24
    pub scale: f32,   // pixels per dp
    pub design_w: f32, // design width in dp (360 phone, window width desktop)
    clips: Vec<Clip>,
    // current transform: translate + scale about pivot + alpha multiplier
    tx: f32, ty: f32, tsx: f32, tsy: f32, tpx: f32, tpy: f32, talpha: f32,
    tstack: Vec<(f32, f32, f32, f32, f32, f32, f32)>,
    fonts: [FontArc; 7],
    glyphs: FastMap<(u8, u16, u32), GlyphImg>,
    // reusable scratch (taken out during complex ops, restored after)
    scratch_a: Vec<u32>,
    scratch_b: Vec<u32>,
    scratch_c: Vec<u32>,
    scratch_row: Vec<u32>,
    scratch_sums: Vec<u32>,
    poly_pts: Vec<(f32, f32)>,
    poly_cross: Vec<f32>,
    poly_spans: Vec<(f32, f32)>,
    poly_covs: Vec<u16>,
    arc_pts: Vec<(f32, f32)>,
    // caches
    tw_cache: RefCell<FastMap<u64, Vec<TwEntry>>>,
    adv_cache: FastMap<(u8, u16), f32>,        // advance per unit size
    kern_cache: FastMap<(u8, u16, u16), f32>,  // kern per unit size
    stroke_cache: FastMap<(String, u32, u32, u32, u32), Rc<StrokeBmp>>,
    image_cache: FastMap<(usize, usize, u32, u32, u32, bool, bool), Rc<ImageBmp>>,
}

fn load_font(bytes: &'static [u8]) -> FontArc {
    FontArc::try_from_slice(bytes).expect("bundled font")
}


/// Expand one vertically-blended source row by factor F into dest
/// (dest length may have a tail < F, handled by caller). Slice-based
/// so the compiler drops bounds checks.
#[inline]
fn expand_row<const F: usize>(dest: &mut [u32], row: &[u32], weights: [u32; 4], alpha: u32) {
    let chunks = dest.chunks_exact_mut(F);
    if alpha >= 256 && F == 2 {
        for (chunk, pair) in chunks.zip(row.windows(2)) {
            chunk[0] = pair[0] | 0xff00_0000;
            chunk[1] = avg2(pair[0], pair[1]);
        }
        return;
    }
    if alpha >= 256 && F == 4 {
        for (chunk, pair) in chunks.zip(row.windows(2)) {
            let (p, q) = (pair[0], pair[1]);
            let m = avg2(p, q);
            chunk[0] = p | 0xff00_0000;
            chunk[1] = avg2(p, m);
            chunk[2] = m;
            chunk[3] = avg2(q, m);
        }
        return;
    }
    for (chunk, pair) in chunks.zip(row.windows(2)) {
        let (p, q) = (pair[0], pair[1]);
        for k in 0..F {
            let wx = weights[k];
            let val = if wx == 0 { p } else { blend_packed(p, q, wx) };
            chunk[k] = if alpha >= 256 {
                val | 0xff00_0000
            } else {
                blend_packed(chunk[k], val, alpha)
            };
        }
    }
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas {
            w,
            h,
            px: vec![0; w * h],
            scale: w as f32 / 360.0,
            design_w: 360.0,
            clips: Vec::new(),
            tx: 0.0, ty: 0.0, tsx: 1.0, tsy: 1.0, tpx: 0.0, tpy: 0.0, talpha: 1.0,
            tstack: Vec::new(),
            // Roboto = Android's default typeface, what the original
            // HyperSpring UI renders with (sans-serif / -medium / 600/700/800).
            fonts: [
                load_font(include_bytes!("../assets/fonts/roboto_regular.ttf")),
                load_font(include_bytes!("../assets/fonts/roboto_medium.ttf")),
                load_font(include_bytes!("../assets/fonts/roboto_medium.ttf")),
                load_font(include_bytes!("../assets/fonts/roboto_bold.ttf")),
                load_font(include_bytes!("../assets/fonts/roboto_black.ttf")),
                load_font(include_bytes!("../assets/fonts/mono_regular.ttf")),
                load_font(include_bytes!("../assets/fonts/mono_bold.ttf")),
            ],
            glyphs: FastMap::default(),
            scratch_a: Vec::new(),
            scratch_b: Vec::new(),
            scratch_c: Vec::new(),
            scratch_row: Vec::new(),
            scratch_sums: Vec::new(),
            poly_pts: Vec::new(),
            poly_cross: Vec::new(),
            poly_spans: Vec::new(),
            poly_covs: Vec::new(),
            arc_pts: Vec::new(),
            tw_cache: RefCell::new(FastMap::default()),
            adv_cache: FastMap::default(),
            kern_cache: FastMap::default(),
            stroke_cache: FastMap::default(),
            image_cache: FastMap::default(),
        }
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if w != self.w || h != self.h {
            self.w = w;
            self.h = h;
            self.px = vec![0; w * h];
            self.scale = w as f32 / self.design_w;
        }
    }

    /// Set design width (dp); scale recomputes so dp map to pixels.
    pub fn set_design_width(&mut self, dw: f32) {
        self.design_w = dw.max(1.0);
        self.scale = self.w as f32 / self.design_w;
    }

    /// design width in dp
    pub fn dw(&self) -> f32 {
        self.w as f32 / self.scale
    }

    /// design height in dp for current aspect
    pub fn dh(&self) -> f32 {
        self.h as f32 / self.scale
    }

    pub fn clear(&mut self, c: Color) {
        let v = pack(c);
        self.px.fill(v);
    }

    pub fn push_clip_rect(&mut self, r: Rect) {
        let r = self.map_rect(r);
        self.clips.push(Clip::Rect(r));
    }
    pub fn push_clip_rrect(&mut self, r: Rect, rad: f32) {
        let r = self.map_rect(r);
        self.clips.push(Clip::RRect(r, rad * self.tsx));
    }
    pub fn push_clip_circle(&mut self, cx: f32, cy: f32, rad: f32) {
        let (cx, cy) = self.map_pt(cx, cy);
        self.clips.push(Clip::Circle(cx, cy, rad * self.tsx));
    }
    /// Push translate/scale-about-pivot/alpha (composes with current).
    pub fn push_transform(&mut self, dx: f32, dy: f32, sx: f32, sy: f32, px: f32, py: f32, alpha: f32) {
        self.tstack.push((self.tx, self.ty, self.tsx, self.tsy, self.tpx, self.tpy, self.talpha));
        // new point p' = T_old( pivot + (p-pivot)*s + d )
        let (ox, oy) = (self.tx, self.ty);
        self.tx = ox + self.tsx * (px - px * sx + dx);
        self.ty = oy + self.tsy * (py - py * sy + dy);
        self.tsx *= sx;
        self.tsy *= sy;
        self.talpha *= alpha.clamp(0.0, 1.0);
    }
    pub fn pop_transform(&mut self) {
        if let Some(t) = self.tstack.pop() {
            (self.tx, self.ty, self.tsx, self.tsy, self.tpx, self.tpy, self.talpha) = t;
        }
    }
    fn map_pt(&self, x: f32, y: f32) -> (f32, f32) {
        (self.tx + x * self.tsx, self.ty + y * self.tsy)
    }
    fn map_rect(&self, r: Rect) -> Rect {
        let (x, y) = self.map_pt(r.x, r.y);
        Rect::new(x, y, r.w * self.tsx, r.h * self.tsy)
    }
    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    #[inline]
    fn clip_cov(&self, x: f32, y: f32) -> f32 {
        if self.clips.is_empty() {
            return 1.0;
        }
        let aa = 1.0 / self.scale;
        let mut c = 1.0f32;
        for clip in &self.clips {
            c *= clip.coverage(x, y, aa);
            if c <= 0.0 {
                return 0.0;
            }
        }
        c
    }

    /// Per-row clip intervals: pixels in `inner` have clip coverage 1,
    /// pixels outside `outer` have coverage 0; between them is the AA
    /// band (few px) handled per-pixel.
    #[inline]
    fn clip_row(&self, y: f32) -> (Iv, Iv) {
        let full = (0, self.w as i32);
        if self.clips.is_empty() {
            return (full, full);
        }
        let s = self.scale;
        let aa = 1.0 / s;
        let (mut inner, mut outer) = (full, full);
        for clip in &self.clips {
            let (ci, co) = match *clip {
                Clip::Rect(r) => (
                    rect_row_iv(r, y, 0.5 * aa, s, false),
                    rect_row_iv(r, y, -0.5 * aa, s, true),
                ),
                Clip::RRect(r, rad) => (
                    rrect_row_iv(r, rad, y, 0.5 * aa, s, false),
                    rrect_row_iv(r, rad, y, -0.5 * aa, s, true),
                ),
                Clip::Circle(cx, cy, rad) => (
                    circle_row_iv(cx, cy, rad, y, 0.5 * aa, s, false),
                    circle_row_iv(cx, cy, rad, y, -0.5 * aa, s, true),
                ),
            };
            inner = iv_isect(inner, ci);
            outer = iv_isect(outer, co);
            if !iv_ok(outer) {
                break;
            }
        }
        (inner, outer)
    }

    /// Pixel y-range that may have clip coverage > 0.
    fn clip_y_px(&self) -> (i32, i32) {
        if self.clips.is_empty() {
            return (0, self.h as i32);
        }
        let aa = 1.0 / self.scale;
        let (mut y0, mut y1) = (f32::MIN, f32::MAX);
        for clip in &self.clips {
            let b = clip.bounds(aa);
            y0 = y0.max(b.1);
            y1 = y1.min(b.3);
        }
        (
            ((y0 * self.scale).floor() as i32).clamp(0, self.h as i32),
            ((y1 * self.scale).ceil() as i32).clamp(0, self.h as i32),
        )
    }

    /// Pixel bbox that may have clip coverage > 0 (for glyph culling).
    fn clip_bbox_px(&self) -> Option<(i32, i32, i32, i32)> {
        if self.clips.is_empty() {
            return None;
        }
        let aa = 1.0 / self.scale;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MIN, f32::MIN, f32::MAX, f32::MAX);
        for clip in &self.clips {
            let b = clip.bounds(aa);
            x0 = x0.max(b.0);
            y0 = y0.max(b.1);
            x1 = x1.min(b.2);
            y1 = y1.min(b.3);
        }
        let s = self.scale;
        Some((
            (x0 * s).floor() as i32,
            (y0 * s).floor() as i32,
            (x1 * s).ceil() as i32,
            (y1 * s).ceil() as i32,
        ))
    }

    /// Effective alpha 0..=256 for a colour under the current transform.
    #[inline]
    fn alpha256(&self, c: Color) -> u32 {
        if c.3 == 255 && self.talpha >= 0.999 {
            return 256;
        }
        ((c.3 as f32 * self.talpha * (256.0 / 255.0)).round() as i32).clamp(0, 256) as u32
    }

    /// Fill/blend a row span with constant alpha (clamped to canvas).
    #[inline]
    fn fill_span(&mut self, iy: i32, iv: Iv, src: u32, a: u32) {
        if a == 0 || iy < 0 || iy as usize >= self.h {
            return;
        }
        let x0 = iv.0.max(0);
        let x1 = iv.1.min(self.w as i32);
        if x1 <= x0 {
            return;
        }
        let row = iy as usize * self.w;
        let slice = &mut self.px[row + x0 as usize..row + x1 as usize];
        if a >= 256 {
            slice.fill(src | 0xff00_0000);
        } else {
            for p in slice.iter_mut() {
                *p = blend_packed(*p, src, a);
            }
        }
    }

    fn bbox(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i32, i32, i32, i32) {
        let s = self.scale;
        (
            ((x0 * s).floor() as i32).max(0),
            ((y0 * s).floor() as i32).max(0),
            ((x1 * s).ceil() as i32).min(self.w as i32),
            ((y1 * s).ceil() as i32).min(self.h as i32),
        )
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        self.rrect(r, 0.0, c);
    }

    pub fn rrect(&mut self, r: Rect, rad: f32, c: Color) {
        let a = self.alpha256(c);
        if a == 0 {
            return;
        }
        let r = self.map_rect(r);
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let rad = (rad * self.tsx).abs();
        let s = self.scale;
        let aa = 1.0 / s;
        let src = pack(c);
        let (x0, mut y0, x1, mut y1) = self.bbox(r.x - aa, r.y - aa, r.x + r.w + aa, r.y + r.h + aa);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        let rad_c = rad.min(r.w / 2.0).min(r.h / 2.0);
        // straight-section x interval: coverage there depends only on y
        let mid_iv = iv_inner_px(r.x + rad_c, r.x + r.w - rad_c, s);
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(rrect_row_iv(r, rad, y, -aa, s, true), iv_isect(clip_out, (x0, x1)));
            if !iv_ok(outer) {
                continue;
            }
            let inner = iv_isect(rrect_row_iv(r, rad, y, aa, s, false), clip_in);
            let mut filled = [IV_EMPTY; 2];
            let mut n_filled = 0;
            if iv_ok(inner) {
                self.fill_span(iy, inner, src, a);
                filled[0] = inner;
                n_filled = 1;
            } else {
                // top/bottom AA rows: constant coverage across the
                // straight section, SDF only in the corner bands
                let d = rrect_sdf(r.cx(), y, r, rad);
                let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let span = iv_isect(mid_iv, clip_in);
                    if iv_ok(span) {
                        self.fill_span(iy, span, src, cov_a(a, cov));
                        filled[0] = span;
                        n_filled = 1;
                    }
                }
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &filled[..n_filled], &mut pieces);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let d = rrect_sdf(x, y, r, rad);
                    if d < aa {
                        let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0) * self.clip_cov(x, y);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            let idx = iy as usize * self.w + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    pub fn rrect_stroke(&mut self, r: Rect, rad: f32, width: f32, c: Color) {
        let a = self.alpha256(c);
        if a == 0 {
            return;
        }
        let r = self.map_rect(r);
        let rad = (rad * self.tsx).abs();
        let width = (width * self.tsx).abs();
        let s = self.scale;
        let aa = 1.0 / s;
        let src = pack(c);
        let pad = width / 2.0 + aa;
        let (x0, mut y0, x1, mut y1) = self.bbox(r.x - pad, r.y - pad, r.x + r.w + pad, r.y + r.h + pad);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        let rad_c = rad.min(r.w / 2.0).min(r.h / 2.0);
        let mid_iv = iv_inner_px(r.x + rad_c, r.x + r.w - rad_c, s);
        let half_w = width / 2.0;
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(
                rrect_row_iv(r, rad, y, -(half_w + aa), s, true),
                iv_isect(clip_out, (x0, x1)),
            );
            if !iv_ok(outer) {
                continue;
            }
            // hole: coverage 0 inside the shrunk rect
            let hole = rrect_row_iv(r, rad, y, half_w + aa, s, false);
            // full-coverage band (only when stroke wider than AA band)
            let mut filled = [IV_EMPTY; 4];
            let mut n_filled = 0;
            if half_w > aa {
                let f_out = iv_isect(rrect_row_iv(r, rad, y, -(half_w - aa), s, false), clip_in);
                let f_hole = rrect_row_iv(r, rad, y, half_w - aa, s, true);
                let mut pieces = [IV_EMPTY; 6];
                let n = iv_sub(f_out, &[f_hole], &mut pieces);
                for piece in pieces.iter().take(n) {
                    self.fill_span(iy, *piece, src, a);
                    if n_filled < 4 {
                        filled[n_filled] = *piece;
                        n_filled += 1;
                    }
                }
            }
            // straight top/bottom run: constant coverage across mid_iv
            let d_mid = rrect_sdf(r.cx(), y, r, rad);
            let cov_mid = (0.5 - (d_mid.abs() - half_w) / (2.0 * aa)).clamp(0.0, 1.0);
            if cov_mid > 0.0 && iv_ok(mid_iv) {
                let span0 = iv_isect(iv_isect(mid_iv, clip_in), outer);
                let mut subs = [IV_EMPTY; 5];
                subs[0] = hole;
                subs[1..1 + n_filled].copy_from_slice(&filled[..n_filled]);
                let mut pieces = [IV_EMPTY; 6];
                let n = iv_sub(span0, &subs[..1 + n_filled], &mut pieces);
                for piece in pieces.iter().take(n) {
                    self.fill_span(iy, *piece, src, cov_a(a, cov_mid));
                    if n_filled < 4 {
                        filled[n_filled] = *piece;
                        n_filled += 1;
                    }
                }
            }
            // remaining edge band pixels: SDF per pixel (narrow)
            let mut subs = [IV_EMPTY; 5];
            subs[0] = hole;
            subs[1..1 + n_filled].copy_from_slice(&filled[..n_filled]);
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &subs[..1 + n_filled], &mut pieces);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let d = rrect_sdf(x, y, r, rad).abs() - half_w;
                    if d < aa {
                        let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0) * self.clip_cov(x, y);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            let idx = iy as usize * self.w + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    /// Upsample a downsampled buffer span into row `iy` (integer
    /// bilinear; weights cycle with period f). alpha 256 = write.
    #[allow(clippy::too_many_arguments)]
    fn upsample_span(
        &mut self,
        half: &[u32],
        hw: usize,
        hh: usize,
        ox: i32,
        oy: i32,
        f: i32,
        iy: i32,
        iv: Iv,
        alpha: u32,
        row_scratch: &mut Vec<u32>,
    ) {
        if alpha == 0 || hw == 0 || hh == 0 || iy < 0 || iy as usize >= self.h {
            return;
        }
        let x0 = iv.0.max(0);
        let x1 = iv.1.min(self.w as i32);
        if x1 <= x0 {
            return;
        }
        let j = (iy - oy).div_euclid(f);
        let wy = ((iy - oy).rem_euclid(f) * 256 / f) as u32;
        let i_start = (x0 - ox).div_euclid(f);
        let i_end = (x1 - 1 - ox).div_euclid(f) + 1;
        row_scratch.resize((i_end - i_start + 1) as usize, 0);
        let ja = j.clamp(0, hh as i32 - 1) as usize;
        let jb = (j + 1).clamp(0, hh as i32 - 1) as usize;
        if i_start >= 0 && i_end < hw as i32 {
            let seg_a = &half[ja * hw + i_start as usize..=ja * hw + i_end as usize];
            if wy == 0 {
                row_scratch.copy_from_slice(seg_a);
            } else {
                let seg_b = &half[jb * hw + i_start as usize..=jb * hw + i_end as usize];
                for (dst, (&va, &vb)) in row_scratch.iter_mut().zip(seg_a.iter().zip(seg_b.iter())) {
                    *dst = blend_q(va, vb, wy);
                }
            }
        } else {
            for (k, i) in (i_start..=i_end).enumerate() {
                let ia = i.clamp(0, hw as i32 - 1) as usize;
                let va = half[ja * hw + ia];
                row_scratch[k] = if wy == 0 {
                    va
                } else {
                    blend_packed(va, half[jb * hw + ia], wy)
                };
            }
        }
        let mut weights = [0u32; 4];
        for (r, wgt) in weights.iter_mut().enumerate() {
            *wgt = (r as i32 * 256 / f) as u32;
        }
        let row_base = iy as usize * self.w;
        let rem0 = (x0 - ox).rem_euclid(f);
        if (2..=4).contains(&f) {
            // scalar head to block alignment, chunk expand, scalar tail
            let head = if rem0 == 0 { 0 } else { (f - rem0) as usize };
            let dest = &mut self.px[row_base + x0 as usize..row_base + x1 as usize];
            let head = head.min(dest.len());
            if head > 0 {
                let p = row_scratch[0];
                let q = row_scratch[1];
                for (k, d) in dest[..head].iter_mut().enumerate() {
                    let wx = weights[rem0 as usize + k];
                    let val = if wx == 0 { p } else { blend_q(p, q, wx) };
                    *d = if alpha >= 256 {
                        val | 0xff00_0000
                    } else {
                        blend_packed(*d, val, alpha)
                    };
                }
            }
            let row_off = if rem0 == 0 { 0 } else { 1 };
            let rest = &mut dest[head..];
            let full = rest.len() / f as usize * f as usize;
            match f {
                2 => expand_row::<2>(&mut rest[..full], &row_scratch[row_off..], weights, alpha),
                3 => expand_row::<3>(&mut rest[..full], &row_scratch[row_off..], weights, alpha),
                _ => expand_row::<4>(&mut rest[..full], &row_scratch[row_off..], weights, alpha),
            }
            if full < rest.len() {
                let p = row_scratch[row_off + full / f as usize];
                let q = row_scratch[row_off + full / f as usize + 1];
                for (k, d) in rest[full..].iter_mut().enumerate() {
                    let wx = weights[k];
                    let val = if wx == 0 { p } else { blend_q(p, q, wx) };
                    *d = if alpha >= 256 {
                        val | 0xff00_0000
                    } else {
                        blend_packed(*d, val, alpha)
                    };
                }
            }
            return;
        }
        // f == 1: direct copy/blend
        let dest = &mut self.px[row_base + x0 as usize..row_base + x1 as usize];
        for (d, &v) in dest.iter_mut().zip(row_scratch.iter()) {
            *d = if alpha >= 256 {
                v | 0xff00_0000
            } else {
                blend_packed(*d, v, alpha)
            };
        }
    }

    /// Backdrop blur inside a rounded rect: downsampled box blur
    /// (factor by radius/area; full-screen uses 4x) + integer
    /// bilinear upsample. Scratch buffers are reused.
    pub fn blur_rrect(&mut self, r: Rect, rad: f32, radius_dp: f32) {
        let r = self.map_rect(r);
        let rad = (rad * self.tsx).abs();
        let s = self.scale;
        let (x0, y0, x1, y1) = self.bbox(r.x, r.y, r.x + r.w, r.y + r.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rad_px = ((radius_dp * s) as i32).max(1);
        let area = (x1 - x0) as i64 * (y1 - y0) as i64;
        let f: i32 = if rad_px >= 12 && area > 100_000 {
            4
        } else if rad_px >= 4 {
            2
        } else {
            1
        };
        let pad = rad_px + 2;
        let ox = ((x0 - pad).max(0) / f) * f;
        let oy = ((y0 - pad).max(0) / f) * f;
        let px1 = (x1 + pad).min(self.w as i32);
        let py1 = (y1 + pad).min(self.h as i32);
        let mut buf = std::mem::take(&mut self.scratch_a);
        let mut tmp = std::mem::take(&mut self.scratch_b);
        let mut sums = std::mem::take(&mut self.scratch_sums);
        let mut row_scratch = std::mem::take(&mut self.scratch_row);
        let (hw, hh) = downsample_into(&self.px, self.w, self.h, ox, oy, px1, py1, f, &mut buf);
        let blur_r = ((rad_px as f32 / f as f32).round() as i32).max(1);
        box_blur_inplace(&mut buf, &mut tmp, &mut sums, hw, hh, blur_r, 1, false);
        let aa = 1.0 / s;
        let talpha_a = cov_a(256, self.talpha);
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let outer = iv_isect(rrect_row_iv(r, rad, y, -aa, s, true), (x0, x1));
            if !iv_ok(outer) {
                continue;
            }
            let inner = iv_isect(rrect_row_iv(r, rad, y, aa, s, false), (x0, x1));
            if iv_ok(inner) {
                self.upsample_span(&buf, hw, hh, ox, oy, f, iy, inner, talpha_a, &mut row_scratch);
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[inner], &mut pieces);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let d = rrect_sdf(x, y, r, rad);
                    if d >= aa {
                        continue;
                    }
                    let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                    let v = sample_bilinear_int(
                        &buf,
                        hw,
                        hh,
                        (ix - ox) * 256 / f,
                        (iy - oy) * 256 / f,
                    );
                    let pa = cov_a(talpha_a, cov);
                    if pa > 0 {
                        let idx = iy as usize * self.w + ix as usize;
                        self.px[idx] = blend_packed(self.px[idx], v, pa);
                    }
                }
            }
        }
        self.scratch_a = buf;
        self.scratch_b = tmp;
        self.scratch_sums = sums;
        self.scratch_row = row_scratch;
    }

    pub fn circle(&mut self, cx: f32, cy: f32, rad: f32, c: Color) {
        let a = self.alpha256(c);
        if a == 0 {
            return;
        }
        let (cx, cy) = self.map_pt(cx, cy);
        let rad = (rad * self.tsx).abs();
        let s = self.scale;
        let aa = 1.0 / s;
        let src = pack(c);
        if rad * s <= 7.0 && self.clips.is_empty() {
            // tiny circles (dot grid): direct dist2 loop, no intervals
            let (x0, y0, x1, y1) =
                self.bbox(cx - rad - aa, cy - rad - aa, cx + rad + aa, cy + rad + aa);
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let r_in = (rad - aa).max(0.0);
            let (ri2, ro2) = (r_in * r_in, (rad + aa) * (rad + aa));
            for iy in y0..y1 {
                let y = (iy as f32 + 0.5) / s;
                let dy = y - cy;
                let row = iy as usize * self.w;
                let dest = &mut self.px[row + x0 as usize..row + x1 as usize];
                let mut dx = (x0 as f32 + 0.5) / s - cx;
                let step = 1.0 / s;
                for dpx in dest.iter_mut() {
                    let d2 = dx * dx + dy * dy;
                    if d2 <= ri2 {
                        *dpx = blend_packed(*dpx, src, a);
                    } else if d2 < ro2 {
                        let cov = (0.5 - (d2.sqrt() - rad) / (2.0 * aa)).clamp(0.0, 1.0);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            *dpx = blend_packed(*dpx, src, pa);
                        }
                    }
                    dx += step;
                }
            }
            return;
        }
        let (x0, mut y0, x1, mut y1) =
            self.bbox(cx - rad - aa, cy - rad - aa, cx + rad + aa, cy + rad + aa);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(circle_row_iv(cx, cy, rad, y, -aa, s, true), iv_isect(clip_out, (x0, x1)));
            if !iv_ok(outer) {
                continue;
            }
            let inner = iv_isect(circle_row_iv(cx, cy, rad, y, aa, s, false), clip_in);
            if iv_ok(inner) {
                self.fill_span(iy, inner, src, a);
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[inner], &mut pieces);
            let dy = y - cy;
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let dx = x - cx;
                    let d2 = dx * dx + dy * dy;
                    let ro = rad + aa;
                    if d2 < ro * ro {
                        let cov = (0.5 - (d2.sqrt() - rad) / (2.0 * aa)).clamp(0.0, 1.0)
                            * self.clip_cov(x, y);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            let idx = iy as usize * self.w + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    /// radial glow: alpha falls off quadratically to edge (LUT + int blend)
    pub fn glow(&mut self, cx: f32, cy: f32, rad: f32, c: Color) {
        let base_a = self.alpha256(c);
        if base_a == 0 {
            return;
        }
        let (cx, cy) = self.map_pt(cx, cy);
        let rad = (rad * self.tsx).abs();
        if rad <= 0.0 {
            return;
        }
        let s = self.scale;
        let src = pack(c);
        let (x0, mut y0, x1, mut y1) = self.bbox(cx - rad, cy - rad, cx + rad, cy + rad);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        // alpha LUT by d2/rad2 in 1/256 steps
        let mut lut = [0u32; 257];
        for (i, e) in lut.iter_mut().enumerate() {
            let t = i as f32 / 256.0;
            let fall = (1.0 - t) * (1.0 - t);
            *e = cov_a(base_a, fall);
        }
        let rad_px = rad * s;
        let inv = 256.0 / (rad_px * rad_px);
        let cx_px = cx * s;
        let cy_px = cy * s;
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(circle_row_iv(cx, cy, rad, y, 0.0, s, true), iv_isect(clip_out, (x0, x1)));
            if !iv_ok(outer) {
                continue;
            }
            let dy = (iy as f32 + 0.5) - cy_px;
            let dy2 = dy * dy;
            let row = iy as usize * self.w;
            let main = iv_isect(outer, clip_in);
            if iv_ok(main) {
                let dest = &mut self.px[row + main.0 as usize..row + main.1 as usize];
                let mut dx = (main.0 as f32 + 0.5) - cx_px;
                for dpx in dest.iter_mut() {
                    let idx_lut = ((dx * dx + dy2) * inv) as usize;
                    if idx_lut < 256 {
                        let pa = lut[idx_lut];
                        if pa > 0 {
                            *dpx = blend_packed(*dpx, src, pa);
                        }
                    }
                    dx += 1.0;
                }
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[main], &mut pieces);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let dx = (ix as f32 + 0.5) - cx_px;
                    let idx_lut = ((dx * dx + dy2) * inv) as usize;
                    if idx_lut < 256 {
                        let x = (ix as f32 + 0.5) / s;
                        let pa = cov_a(lut[idx_lut], self.clip_cov(x, y));
                        if pa > 0 {
                            let idx = row + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        let a = self.alpha256(c);
        if a == 0 {
            return;
        }
        let (x0, y0) = self.map_pt(x0, y0);
        let (x1, y1) = self.map_pt(x1, y1);
        let width = (width * self.tsx).abs();
        let s = self.scale;
        let aa = 1.0 / s;
        let src = pack(c);
        let pad = width / 2.0 + aa;
        let (bx0, mut by0, bx1, mut by1) = self.bbox(
            x0.min(x1) - pad,
            y0.min(y1) - pad,
            x0.max(x1) + pad,
            y0.max(y1) + pad,
        );
        let (cy0, cy1) = self.clip_y_px();
        by0 = by0.max(cy0);
        by1 = by1.min(cy1);
        if (bx1 - bx0) * (by1 - by0) <= 900 && bx1 > bx0 && by1 > by0 {
            // short segment (icon polylines): direct dist2 loop
            let vx = x1 - x0;
            let vy = y1 - y0;
            let len2 = (vx * vx + vy * vy).max(1e-6);
            let half_w = width / 2.0;
            let r_out2 = (half_w + aa) * (half_w + aa);
            let no_clips = self.clips.is_empty();
            for iy in by0..by1 {
                let y = (iy as f32 + 0.5) / s;
                let row = iy as usize * self.w;
                if no_clips {
                    let dest = &mut self.px[row + bx0 as usize..row + bx1 as usize];
                    let mut x = (bx0 as f32 + 0.5) / s;
                    for dpx in dest.iter_mut() {
                        let t = (((x - x0) * vx + (y - y0) * vy) / len2).clamp(0.0, 1.0);
                        let dx = x - (x0 + vx * t);
                        let dy = y - (y0 + vy * t);
                        let d2 = dx * dx + dy * dy;
                        if d2 < r_out2 {
                            let cov =
                                (0.5 - (d2.sqrt() - half_w) / (2.0 * aa)).clamp(0.0, 1.0);
                            let pa = cov_a(a, cov);
                            if pa > 0 {
                                *dpx = blend_packed(*dpx, src, pa);
                            }
                        }
                        x += 1.0 / s;
                    }
                } else {
                    for ix in bx0..bx1 {
                        let x = (ix as f32 + 0.5) / s;
                        let t = (((x - x0) * vx + (y - y0) * vy) / len2).clamp(0.0, 1.0);
                        let dx = x - (x0 + vx * t);
                        let dy = y - (y0 + vy * t);
                        let d2 = dx * dx + dy * dy;
                        if d2 < r_out2 {
                            let cov = (0.5 - (d2.sqrt() - half_w) / (2.0 * aa)).clamp(0.0, 1.0)
                                * self.clip_cov(x, y);
                            let pa = cov_a(a, cov);
                            if pa > 0 {
                                let idx = row + ix as usize;
                                self.px[idx] = blend_packed(self.px[idx], src, pa);
                            }
                        }
                    }
                }
            }
            return;
        }
        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = (vx * vx + vy * vy).max(1e-6);
        let len = len2.sqrt();
        let half_w = width / 2.0;
        // Row slice of the capsule {dist to segment <= rr} as an interval.
        let capsule_iv = |y: f32, rr: f32, outer: bool| -> Iv {
            if rr < 0.0 {
                return IV_EMPTY;
            }
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for (ex, ey) in [(x0, y0), (x1, y1)] {
                let dy = y - ey;
                if dy.abs() <= rr {
                    let dx = (rr * rr - dy * dy).max(0.0).sqrt();
                    lo = lo.min(ex - dx);
                    hi = hi.max(ex + dx);
                }
            }
            // strip around the segment, clipped to projection range
            let (mut slo, mut shi) = (f32::MIN, f32::MAX);
            let mut strip_ok = true;
            if vy.abs() > 1e-6 {
                // |(x-x0)*vy - (y-y0)*vx| <= rr*len
                let base = x0 + (y - y0) * vx / vy;
                let ext = rr * len / vy.abs();
                slo = slo.max(base - ext);
                shi = shi.min(base + ext);
            } else if (y - y0).abs() > rr {
                strip_ok = false;
            }
            if vx.abs() > 1e-6 {
                let t0 = x0 - (y - y0) * vy / vx;
                let t1 = x0 + (len2 - (y - y0) * vy) / vx;
                slo = slo.max(t0.min(t1));
                shi = shi.min(t0.max(t1));
            } else {
                let proj = (y - y0) * vy;
                if proj < 0.0 || proj > len2 {
                    strip_ok = false;
                }
            }
            if strip_ok && shi >= slo {
                lo = lo.min(slo);
                hi = hi.max(shi);
            }
            if hi < lo {
                IV_EMPTY
            } else if outer {
                iv_outer_px(lo, hi, s)
            } else {
                iv_inner_px(lo, hi, s)
            }
        };
        let horizontal = vy.abs() <= 1e-4;
        for iy in by0..by1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(capsule_iv(y, half_w + aa, true), iv_isect(clip_out, (bx0, bx1)));
            if !iv_ok(outer) {
                continue;
            }
            let mut filled = [IV_EMPTY; 2];
            let mut n_filled = 0;
            if horizontal {
                // coverage constant along the run (hairlines)
                let d = (y - y0).abs() - half_w;
                let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let span = iv_isect(
                        iv_inner_px(x0.min(x1), x0.max(x1), s),
                        iv_isect(clip_in, outer),
                    );
                    if iv_ok(span) {
                        self.fill_span(iy, span, src, cov_a(a, cov));
                        filled[0] = span;
                        n_filled = 1;
                    }
                }
            } else if half_w > aa {
                let inner = iv_isect(capsule_iv(y, half_w - aa, false), clip_in);
                if iv_ok(inner) {
                    self.fill_span(iy, inner, src, a);
                    filled[0] = inner;
                    n_filled = 1;
                }
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &filled[..n_filled], &mut pieces);
            let r_out2 = (half_w + aa) * (half_w + aa);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let t = (((x - x0) * vx + (y - y0) * vy) / len2).clamp(0.0, 1.0);
                    let dx = x - (x0 + vx * t);
                    let dy = y - (y0 + vy * t);
                    let d2 = dx * dx + dy * dy;
                    if d2 < r_out2 {
                        // sqrt only inside the AA band
                        let cov = (0.5 - (d2.sqrt() - half_w) / (2.0 * aa)).clamp(0.0, 1.0)
                            * self.clip_cov(x, y);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            let idx = iy as usize * self.w + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, c: Color, close: bool) {
        if pts.len() < 2 {
            return;
        }
        for i in 0..pts.len() - 1 {
            self.line(pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, width, c);
        }
        if close {
            let a = pts[pts.len() - 1];
            let b = pts[0];
            self.line(a.0, a.1, b.0, b.1, width, c);
        }
    }

    /// scanline polygon fill with 4x vertical supersampling for AA;
    /// scratch vectors are reused (no per-row allocations).
    pub fn polygon(&mut self, pts_in: &[(f32, f32)], c: Color) {
        let base_a = self.alpha256(c);
        if pts_in.len() < 3 || base_a == 0 {
            return;
        }
        let src = pack(c);
        let mut pts = std::mem::take(&mut self.poly_pts);
        let mut crossings = std::mem::take(&mut self.poly_cross);
        let mut spans = std::mem::take(&mut self.poly_spans);
        let mut covs = std::mem::take(&mut self.poly_covs);
        pts.clear();
        pts.extend(pts_in.iter().map(|p| self.map_pt(p.0, p.1)));
        let s = self.scale;
        let min_y = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let max_y = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        let (cy0, cy1) = self.clip_y_px();
        let y_start = (((min_y * s).floor() as i32).max(0)).max(cy0);
        let y_end = (((max_y * s).ceil() as i32).min(self.h as i32)).min(cy1);
        let n = pts.len();
        for iy in y_start..y_end {
            spans.clear();
            for sub in 0..4 {
                let y = (iy as f32 + (sub as f32 + 0.5) / 4.0) / s;
                crossings.clear();
                for i in 0..n {
                    let (ax, ay) = pts[i];
                    let (bx, by) = pts[(i + 1) % n];
                    if (ay <= y && by > y) || (by <= y && ay > y) {
                        let t = (y - ay) / (by - ay);
                        crossings.push(ax + t * (bx - ax));
                    }
                }
                crossings.sort_by(|a, b| a.partial_cmp(b).unwrap());
                for pair in crossings.chunks_exact(2) {
                    spans.push((pair[0], pair[1]));
                }
            }
            if spans.is_empty() {
                continue;
            }
            let min_x = spans.iter().map(|sp| sp.0).fold(f32::MAX, f32::min);
            let max_x = spans.iter().map(|sp| sp.1).fold(f32::MIN, f32::max);
            let ix0 = ((min_x * s).floor() as i32).max(0);
            let ix1 = ((max_x * s).ceil() as i32).min(self.w as i32);
            if ix1 <= ix0 {
                continue;
            }
            covs.clear();
            covs.resize((ix1 - ix0) as usize, 0);
            for &(sx0, sx1) in spans.iter() {
                let j0 = ((sx0 * s).floor() as i32).max(ix0);
                let j1 = ((sx1 * s).ceil() as i32).min(ix1);
                for ix in j0..j1 {
                    let px0 = ix as f32 / s;
                    let px1 = (ix as f32 + 1.0) / s;
                    let overlap = (sx1.min(px1) - sx0.max(px0)).max(0.0) * s;
                    // coverage in 1/256 units, 4 sub-scanlines
                    covs[(ix - ix0) as usize] += (overlap * 64.0) as u16;
                }
            }
            let y_dp = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y_dp);
            let row = iy as usize * self.w;
            for (i, &cov) in covs.iter().enumerate() {
                if cov == 0 {
                    continue;
                }
                let ix = ix0 + i as i32;
                if ix < clip_out.0 || ix >= clip_out.1 {
                    continue;
                }
                let mut pa = ((base_a * cov.min(256) as u32 + 128) >> 8).min(256);
                if ix < clip_in.0 || ix >= clip_in.1 {
                    let x_dp = (ix as f32 + 0.5) / s;
                    pa = cov_a(pa, self.clip_cov(x_dp, y_dp));
                }
                if pa > 0 {
                    let idx = row + ix as usize;
                    self.px[idx] = blend_packed(self.px[idx], src, pa);
                }
            }
        }
        self.poly_pts = pts;
        self.poly_cross = crossings;
        self.poly_spans = spans;
        self.poly_covs = covs;
    }

    /// Blit an RGBA bitmap into `r`, clipped to a rounded rect of radius
    /// `rad` (dp). The scaled bitmap is cached per (source, dest size,
    /// radius, flip) and blitted as row runs; cache misses sample with
    /// integer bilinear. Honours transform (incl. negative scaleX from
    /// the logo coin-flip), clips and alpha.
    pub fn image_rgba(&mut self, r: Rect, rad: f32, iw: usize, ih: usize, rgba: &[u8]) {
        if iw == 0 || ih == 0 || rgba.len() < iw * ih * 4 {
            return;
        }
        let (ax, ay) = self.map_pt(r.x, r.y);
        let (bx, by) = self.map_pt(r.x + r.w, r.y + r.h);
        let (x0, x1) = (ax.min(bx), ax.max(bx));
        let (y0, y1) = (ay.min(by), ay.max(by));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
        let rad = rad * self.tsx.abs();
        let s = self.scale;
        let tw = (rect.w * s).round() as i32;
        let th = (rect.h * s).round() as i32;
        if tw <= 0 || th <= 0 {
            return;
        }
        let flip_x = bx < ax;
        let flip_y = by < ay;
        let key = (
            rgba.as_ptr() as usize,
            rgba.len(),
            tw as u32,
            th as u32,
            (rad * s * 4.0).round() as u32,
            flip_x,
            flip_y,
        );
        let bmp = match self.image_cache.get(&key) {
            Some(b) => b.clone(),
            None => {
                let b = Rc::new(Self::render_image_bmp(rect, rad, iw, ih, rgba, tw, th, flip_x, flip_y, s));
                if self.image_cache.len() > 32 {
                    self.image_cache.clear();
                }
                self.image_cache.insert(key, b.clone());
                b
            }
        };
        let dest_x = (x0 * s).round() as i32;
        let dest_y = (y0 * s).round() as i32;
        let talpha_a = cov_a(256, self.talpha);
        if talpha_a == 0 {
            return;
        }
        let no_clips = self.clips.is_empty();
        for &(dy, dx, off, len) in bmp.rows.iter() {
            let iy = dest_y + dy;
            if iy < 0 || iy as usize >= self.h {
                continue;
            }
            let run_x = dest_x + dx;
            let start = (-run_x).max(0) as usize;
            let end = ((self.w as i32 - run_x).max(0) as usize).min(len as usize);
            if end <= start {
                continue;
            }
            let row = iy as usize * self.w;
            let data = &bmp.data[off as usize + start..off as usize + end];
            if no_clips && talpha_a >= 256 {
                let dest = &mut self.px[row + (run_x + start as i32) as usize
                    ..row + (run_x + end as i32) as usize];
                for (dpx, &v) in dest.iter_mut().zip(data.iter()) {
                    let alpha = v >> 24;
                    if alpha >= 255 {
                        *dpx = v | 0xff00_0000;
                    } else if alpha > 0 {
                        let pa = alpha + (alpha >> 7);
                        *dpx = blend_packed(*dpx, v, pa.min(256));
                    }
                }
            } else {
                let y_dp = (iy as f32 + 0.5) / s;
                for (k, &v) in data.iter().enumerate() {
                    let alpha = v >> 24;
                    if alpha == 0 {
                        continue;
                    }
                    let mut pa = ((talpha_a * (alpha + (alpha >> 7)) + 128) >> 8).min(256);
                    if !no_clips {
                        let ix = run_x + (start + k) as i32;
                        let x_dp = (ix as f32 + 0.5) / s;
                        pa = cov_a(pa, self.clip_cov(x_dp, y_dp));
                    }
                    if pa > 0 {
                        let idx = row + (run_x + (start + k) as i32) as usize;
                        self.px[idx] = blend_packed(self.px[idx], v, pa);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_image_bmp(
        rect: Rect,
        rad: f32,
        iw: usize,
        ih: usize,
        rgba: &[u8],
        tw: i32,
        th: i32,
        flip_x: bool,
        flip_y: bool,
        s: f32,
    ) -> ImageBmp {
        let aa = 1.0 / s;
        let local = Rect::new(0.0, 0.0, rect.w, rect.h);
        let sample = |fx256: i32, fy256: i32| -> (u32, u32) {
            let fx = fx256.clamp(0, (iw as i32 - 1) * 256);
            let fy = fy256.clamp(0, (ih as i32 - 1) * 256);
            let ix = (fx >> 8) as usize;
            let iy = (fy >> 8) as usize;
            let jx = (ix + 1).min(iw - 1);
            let jy = (iy + 1).min(ih - 1);
            let wx = (fx & 0xff) as u32;
            let wy = (fy & 0xff) as u32;
            let mut out = [0u32; 4];
            for (ch, o) in out.iter_mut().enumerate() {
                let c00 = rgba[(iy * iw + ix) * 4 + ch] as u32;
                let c01 = rgba[(iy * iw + jx) * 4 + ch] as u32;
                let c10 = rgba[(jy * iw + ix) * 4 + ch] as u32;
                let c11 = rgba[(jy * iw + jx) * 4 + ch] as u32;
                let top = (c00 * (256 - wx) + c01 * wx) >> 8;
                let bot = (c10 * (256 - wx) + c11 * wx) >> 8;
                *o = (top * (256 - wy) + bot * wy) >> 8;
            }
            (out[0] | (out[1] << 8) | (out[2] << 16), out[3])
        };
        let mut rows = Vec::new();
        let mut data: Vec<u32> = Vec::new();
        for j in 0..th {
            let y = (j as f32 + 0.5) / s;
            let v = ((j as f32 + 0.5) / th as f32).clamp(0.0, 1.0);
            let v = if flip_y { 1.0 - v } else { v };
            let fy256 = ((v * ih as f32 - 0.5) * 256.0).round() as i32;
            let mut i = 0i32;
            while i < tw {
                // find run of covered pixels
                let covered = |i: i32| -> Option<u32> {
                    let x = (i as f32 + 0.5) / s;
                    let d = rrect_sdf(x, y, local, rad);
                    if d >= aa {
                        return None;
                    }
                    let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                    let u = ((i as f32 + 0.5) / tw as f32).clamp(0.0, 1.0);
                    let u = if flip_x { 1.0 - u } else { u };
                    let fx256 = ((u * iw as f32 - 0.5) * 256.0).round() as i32;
                    let (rgb, alpha) = sample(fx256, fy256);
                    let a_out = (alpha as f32 * cov).round() as u32;
                    if a_out == 0 {
                        None
                    } else {
                        Some(rgb | (a_out << 24))
                    }
                };
                match covered(i) {
                    None => i += 1,
                    Some(first) => {
                        let start = i;
                        let off = data.len() as u32;
                        data.push(first);
                        i += 1;
                        while i < tw {
                            match covered(i) {
                                Some(v) => {
                                    data.push(v);
                                    i += 1;
                                }
                                None => break,
                            }
                        }
                        rows.push((j, start, off, (i - start) as u32));
                    }
                }
            }
        }
        ImageBmp { rows, data }
    }

    // ---- text ----

    fn font(&self, w: Weight) -> &FontArc {
        &self.fonts[w as usize]
    }

    pub fn text_width(&self, text: &str, size: f32, weight: Weight, spacing: f32) -> f32 {
        // FNV-1a key over text + params; entries verified by string
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |b: u8| {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        };
        for b in text.bytes() {
            mix(b);
        }
        for b in size.to_bits().to_le_bytes() {
            mix(b);
        }
        mix(weight as u8);
        for b in spacing.to_bits().to_le_bytes() {
            mix(b);
        }
        {
            let cache = self.tw_cache.borrow();
            if let Some(entries) = cache.get(&hash) {
                for e in entries {
                    if e.text == text
                        && e.size == size.to_bits()
                        && e.weight == weight as u8
                        && e.spacing == spacing.to_bits()
                    {
                        return e.width;
                    }
                }
            }
        }
        // Android renders sp text at scaledDensity; the original proof
        // renders measure ~1.13x the nominal dp size. Match glyph widths.
        let size_dp = size * 1.13;
        let spacing_dp = spacing * size_dp;
        let font = self.font(weight);
        let scaled = font.as_scaled(PxScale::from(size_dp));
        let mut width = 0.0f32;
        let mut prev: Option<GlyphId> = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, gid);
            }
            width += scaled.h_advance(gid) + spacing_dp;
            prev = Some(gid);
        }
        if !text.is_empty() {
            width -= spacing_dp;
        }
        let mut cache = self.tw_cache.borrow_mut();
        if cache.len() > 8192 {
            cache.clear();
        }
        cache.entry(hash).or_default().push(TwEntry {
            text: text.to_string(),
            size: size.to_bits(),
            weight: weight as u8,
            spacing: spacing.to_bits(),
            width,
        });
        width
    }

    /// draw text with baseline at y; returns width
    pub fn text(
        &mut self,
        text: &str,
        x: f32,
        y_baseline: f32,
        size: f32,
        weight: Weight,
        c: Color,
        spacing: f32,
    ) -> f32 {
        let s = self.scale;
        let size = size * 1.13 * self.tsx;
        let spacing = spacing * size;
        let (x, y_baseline) = self.map_pt(x, y_baseline);
        let px_size = (size * s).round().max(1.0);
        let base_a = self.alpha256(c);
        let src = pack(c);
        let no_clips = self.clips.is_empty();
        let clip_bb = self.clip_bbox_px();
        let font = self.font(weight).clone();
        let scaled = font.as_scaled(PxScale::from(size));
        if self.adv_cache.len() > 8192 {
            self.adv_cache.clear();
            self.kern_cache.clear();
        }
        let mut cursor = x;
        let mut prev: Option<GlyphId> = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                let key = (weight as u8, p.0, gid.0);
                let kern_unit = match self.kern_cache.get(&key) {
                    Some(v) => *v,
                    None => {
                        let v = if size.abs() > 1e-6 { scaled.kern(p, gid) / size } else { 0.0 };
                        self.kern_cache.insert(key, v);
                        v
                    }
                };
                cursor += kern_unit * size;
            }
            let adv_key = (weight as u8, gid.0);
            let adv_unit = match self.adv_cache.get(&adv_key) {
                Some(v) => *v,
                None => {
                    let v = if size.abs() > 1e-6 { scaled.h_advance(gid) / size } else { 0.0 };
                    self.adv_cache.insert(adv_key, v);
                    v
                }
            };
            let adv = adv_unit * size;
            if ch != ' ' && base_a > 0 {
                // Quantise the raster size to whole pixels so the
                // continuous press/cascade scales reuse a handful of
                // cached glyphs instead of minting new ones per frame.
                let key = (weight as u8, gid.0, px_size as u32);
                if !self.glyphs.contains_key(&key) {
                    if self.glyphs.len() > 4096 {
                        self.glyphs.clear();
                    }
                    let glyph = ab_glyph::Glyph {
                        id: gid,
                        scale: PxScale::from(px_size),
                        position: ab_glyph::point(0.0, 0.0),
                    };
                    let img = match font.outline_glyph(glyph) {
                        Some(outlined) => {
                            let bb = outlined.px_bounds();
                            let w = bb.width().ceil() as usize;
                            let h = bb.height().ceil() as usize;
                            let mut cov = vec![0u8; w * h];
                            outlined.draw(|gx, gy, v| {
                                let idx = gy as usize * w + gx as usize;
                                if idx < cov.len() {
                                    cov[idx] = (v * 255.0) as u8;
                                }
                            });
                            GlyphImg { w, h, left: bb.min.x, top: bb.min.y, cov: Rc::new(cov) }
                        }
                        None => GlyphImg { w: 0, h: 0, left: 0.0, top: 0.0, cov: Rc::new(Vec::new()) },
                    };
                    self.glyphs.insert(key, img);
                }
                let img = self.glyphs.get(&key).unwrap();
                let (iw, ih, cov) = (img.w, img.h, img.cov.clone());
                let ix0 = (cursor * s + img.left).round() as i32;
                let iy0 = (y_baseline * s + img.top).round() as i32;
                let offscreen = ix0 + iw as i32 <= 0
                    || ix0 >= self.w as i32
                    || iy0 + ih as i32 <= 0
                    || iy0 >= self.h as i32;
                let culled = offscreen || match clip_bb {
                    Some((cx0, cy0, cx1, cy1)) => {
                        ix0 + iw as i32 <= cx0 || ix0 >= cx1 || iy0 + ih as i32 <= cy0 || iy0 >= cy1
                    }
                    None => false,
                };
                if !culled && iw > 0 && ih > 0 {
                    let gy0 = (-iy0).max(0) as usize;
                    let gy1 = ((self.h as i32 - iy0).max(0) as usize).min(ih);
                    let gx0 = (-ix0).max(0) as usize;
                    let gx1 = ((self.w as i32 - ix0).max(0) as usize).min(iw);
                    if no_clips {
                        // fast glyph blit: integer blend, no clip math
                        for gy in gy0..gy1 {
                            let row = (iy0 + gy as i32) as usize * self.w;
                            let cov_row = &cov[gy * iw + gx0..gy * iw + gx1];
                            let dest = &mut self.px
                                [row + (ix0 + gx0 as i32) as usize..row + (ix0 + gx1 as i32) as usize];
                            for (dpx, &v) in dest.iter_mut().zip(cov_row.iter()) {
                                if v > 0 {
                                    // v scaled to 0..=256
                                    let vv = v as u32 + (v as u32 >> 7);
                                    let pa = ((base_a * vv + 128) >> 8).min(256);
                                    *dpx = blend_packed(*dpx, src, pa);
                                }
                            }
                        }
                    } else {
                        for gy in gy0..gy1 {
                            let iy = iy0 + gy as i32;
                            let y_dp = (iy as f32 + 0.5) / s;
                            for gx in gx0..gx1 {
                                let v = cov[gy * iw + gx];
                                if v > 0 {
                                    let ix = ix0 + gx as i32;
                                    let x_dp = (ix as f32 + 0.5) / s;
                                    let cc = (v as f32 / 255.0) * self.clip_cov(x_dp, y_dp);
                                    let pa = cov_a(base_a, cc);
                                    if pa > 0 {
                                        let idx = iy as usize * self.w + ix as usize;
                                        self.px[idx] = blend_packed(self.px[idx], src, pa);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            cursor += adv + spacing;
            prev = Some(gid);
        }
        cursor - x - if text.is_empty() { 0.0 } else { spacing }
    }

    /// Stroked arc (angles in radians, 0 = +x, clockwise in screen space).
    pub fn arc(&mut self, cx: f32, cy: f32, rad: f32, a0: f32, a1: f32, width: f32, c: Color) {
        let steps = ((a1 - a0).abs() * rad).ceil().max(8.0) as usize;
        let mut pts = std::mem::take(&mut self.arc_pts);
        pts.clear();
        for i in 0..=steps {
            let a = a0 + (a1 - a0) * i as f32 / steps as f32;
            pts.push((cx + rad * a.cos(), cy + rad * a.sin()));
        }
        self.polyline(&pts, width, c, false);
        self.arc_pts = pts;
    }

    /// Stroked circle outline: full-coverage band spans + AA edge pixels.
    pub fn ring(&mut self, cx: f32, cy: f32, rad: f32, width: f32, c: Color) {
        let a = self.alpha256(c);
        if a == 0 {
            return;
        }
        let (cx, cy) = self.map_pt(cx, cy);
        let rad = (rad * self.tsx).abs();
        let width = (width * self.tsx).abs();
        let s = self.scale;
        let aa = 1.0 / s;
        let src = pack(c);
        let pad = width / 2.0 + aa;
        let (x0, mut y0, x1, mut y1) =
            self.bbox(cx - rad - pad, cy - rad - pad, cx + rad + pad, cy + rad + pad);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        let half_w = width / 2.0;
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let (clip_in, clip_out) = self.clip_row(y);
            let outer = iv_isect(
                circle_row_iv(cx, cy, rad, y, -(half_w + aa), s, true),
                iv_isect(clip_out, (x0, x1)),
            );
            if !iv_ok(outer) {
                continue;
            }
            let hole = circle_row_iv(cx, cy, rad, y, half_w + aa, s, false);
            let mut filled = [IV_EMPTY; 4];
            let mut n_filled = 0;
            if half_w > aa {
                let f_out = iv_isect(circle_row_iv(cx, cy, rad, y, -(half_w - aa), s, false), clip_in);
                let f_hole = circle_row_iv(cx, cy, rad, y, half_w - aa, s, true);
                let mut pieces = [IV_EMPTY; 6];
                let n = iv_sub(f_out, &[f_hole], &mut pieces);
                for piece in pieces.iter().take(n) {
                    self.fill_span(iy, *piece, src, a);
                    if n_filled < 4 {
                        filled[n_filled] = *piece;
                        n_filled += 1;
                    }
                }
            }
            let mut subs = [IV_EMPTY; 5];
            subs[0] = hole;
            subs[1..1 + n_filled].copy_from_slice(&filled[..n_filled]);
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &subs[..1 + n_filled], &mut pieces);
            let dy = y - cy;
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let dx = x - cx;
                    let dd = (dx * dx + dy * dy).sqrt() - rad;
                    let d = dd.abs() - half_w;
                    if d < aa {
                        let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0) * self.clip_cov(x, y);
                        let pa = cov_a(a, cov);
                        if pa > 0 {
                            let idx = iy as usize * self.w + ix as usize;
                            self.px[idx] = blend_packed(self.px[idx], src, pa);
                        }
                    }
                }
            }
        }
    }

    /// Text rotated about (px, py) by deg degrees (SplitTitle letters).
    pub fn text_rotated(&mut self, text: &str, x: f32, y_baseline: f32, size: f32, weight: Weight, c: Color, spacing: f32, px: f32, py: f32, deg: f32) {
        if deg.abs() < 0.01 {
            self.text(text, x, y_baseline, size, weight, c, spacing);
            return;
        }
        // Render via per-glyph inverse mapping into a scratch pass:
        // draw normally into a temp canvas region is costly; instead draw
        // each glyph bitmap rotated. Reuse text() on a clone is not
        // possible, so approximate by shearing per character column using
        // small vertical slices through clip rects. (Glyph culling by
        // clip bbox keeps each slice cheap.)
        let w = self.text_width(text, size, weight, spacing);
        let slices = 24;
        let rad = deg.to_radians();
        for i in 0..slices {
            let fx0 = i as f32 / slices as f32;
            let fx1 = (i + 1) as f32 / slices as f32;
            let mid_x = x + w * (fx0 + fx1) / 2.0;
            let dy = (mid_x - px) * rad.tan();
            self.push_clip_rect(Rect::new(x + w * fx0 - 0.5, y_baseline - size * 1.6, w / slices as f32 + 1.0, size * 2.2));
            self.push_transform(0.0, dy, 1.0, 1.0, 0.0, 0.0, 1.0);
            self.text(text, x, y_baseline, size, weight, c, spacing);
            self.pop_transform();
            self.pop_clip();
        }
        let _ = py;
    }

    /// Vertical gradient rect (TopBlur veil): one span per row.
    pub fn gradient_rect(&mut self, r: Rect, top: Color, mid: Color, bot: Color) {
        let r = self.map_rect(r);
        let s = self.scale;
        let (x0, mut y0, x1, mut y1) = self.bbox(r.x, r.y, r.x + r.w, r.y + r.h);
        let (cy0, cy1) = self.clip_y_px();
        y0 = y0.max(cy0);
        y1 = y1.min(cy1);
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let f = ((y - r.y) / r.h).clamp(0.0, 1.0);
            let c = if f < 0.45 { top.lerp(mid, f / 0.45) } else { mid.lerp(bot, (f - 0.45) / 0.55) };
            let a = self.alpha256(c);
            if a == 0 {
                continue;
            }
            let src = pack(c);
            let (clip_in, clip_out) = self.clip_row(y);
            let span = iv_isect((x0, x1), clip_in);
            if iv_ok(span) {
                self.fill_span(iy, span, src, a);
            }
            let outer = iv_isect((x0, x1), clip_out);
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[span], &mut pieces);
            for piece in pieces.iter().take(n) {
                for ix in piece.0..piece.1 {
                    let x = (ix as f32 + 0.5) / s;
                    let pa = cov_a(a, self.clip_cov(x, y));
                    if pa > 0 {
                        let idx = iy as usize * self.w + ix as usize;
                        self.px[idx] = blend_packed(self.px[idx], src, pa);
                    }
                }
            }
        }
    }

    /// GlassBar material: backdrop blur 3dp + saturation 1.5 + edge lens
    /// refraction (band 28dp, sample pulled toward centre) + chroma split.
    /// Half-resolution blur (saturation folded in), interior span copy,
    /// lens math only in the 12dp edge band; no framebuffer clone.
    pub fn glass_rrect(&mut self, r: Rect, rad: f32) {
        let r = self.map_rect(r);
        let rad = (rad * self.tsx).abs();
        let s = self.scale;
        let (x0, y0, x1, y1) = self.bbox(r.x, r.y, r.x + r.w, r.y + r.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let f: i32 = 2;
        let blur_px = ((5.0 * s) as i32).max(1);
        // lens pull <= 9dp + chroma ~1dp + blur 5dp
        let pad = ((15.0 * s) as i32) + 2;
        let ox = ((x0 - pad).max(0) / f) * f;
        let oy = ((y0 - pad).max(0) / f) * f;
        let px1 = (x1 + pad).min(self.w as i32);
        let py1 = (y1 + pad).min(self.h as i32);
        let mut buf = std::mem::take(&mut self.scratch_a);
        let mut tmp = std::mem::take(&mut self.scratch_b);
        let mut sums = std::mem::take(&mut self.scratch_sums);
        let mut row_scratch = std::mem::take(&mut self.scratch_row);
        let (hw, hh) = downsample_into(&self.px, self.w, self.h, ox, oy, px1, py1, f, &mut buf);
        let blur_r = ((blur_px as f32 / f as f32).round() as i32).max(1);
        box_blur_inplace(&mut buf, &mut tmp, &mut sums, hw, hh, blur_r, 1, true);
        // pull LUT over d in [-28, 0]
        let mut pull_lut = [0f32; 65];
        for (i, e) in pull_lut.iter_mut().enumerate() {
            let d = -28.0 + 28.0 * i as f32 / 64.0;
            let e01 = (-d / 28.0).clamp(0.0, 1.0);
            *e = (1.0 - (1.0 - (1.0 - e01) * (1.0 - e01)).sqrt()) * 9.0;
        }
        let aa = 1.0 / s;
        let talpha_a = cov_a(256, self.talpha);
        let (cx, cy) = (r.cx(), r.cy());
        let rad_c = rad.min(r.w / 2.0).min(r.h / 2.0);
        const BAND: f32 = 12.0;
        let mid_iv = iv_inner_px(r.x + rad_c, r.x + r.w - rad_c, s);
        // vertically-blended half row at v256 into dst (segment i0..=i1)
        let fill_vrow = |buf: &[u32], dst: &mut Vec<u32>, v256: i32, i0: i32, i1: i32| {
            dst.resize((i1 - i0 + 1) as usize, 0);
            let j = v256 >> 8;
            let wy = ((((v256 & 0xff) + 32) >> 6) << 6) as u32;
            let ja = j.clamp(0, hh as i32 - 1) as usize;
            let jb = (j + 1).clamp(0, hh as i32 - 1) as usize;
            if i0 >= 0 && i1 < hw as i32 {
                let seg_a = &buf[ja * hw + i0 as usize..=ja * hw + i1 as usize];
                if wy == 0 {
                    dst.copy_from_slice(seg_a);
                } else {
                    let seg_b = &buf[jb * hw + i0 as usize..=jb * hw + i1 as usize];
                    for (d, (&va, &vb)) in dst.iter_mut().zip(seg_a.iter().zip(seg_b.iter())) {
                        *d = blend_q(va, vb, wy);
                    }
                }
            } else {
                for (k, i) in (i0..=i1).enumerate() {
                    let ia = i.clamp(0, hw as i32 - 1) as usize;
                    let va = buf[ja * hw + ia];
                    dst[k] = if wy == 0 { va } else { blend_q(va, buf[jb * hw + ia], wy) };
                }
            }
        };
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            let outer = iv_isect(rrect_row_iv(r, rad, y, -aa, s, true), (x0, x1));
            if !iv_ok(outer) {
                continue;
            }
            let interior = iv_isect(rrect_row_iv(r, rad, y, BAND, s, false), (x0, x1));
            if iv_ok(interior) {
                self.upsample_span(&buf, hw, hh, ox, oy, f, iy, interior, talpha_a, &mut row_scratch);
            }
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[interior], &mut pieces);
            let top_bottom_zone = (y - cy).abs() > r.h / 2.0 - rad_c;
            for piece in pieces.iter().take(n) {
                // split piece into straight-section span + corner parts
                let straight = if top_bottom_zone {
                    iv_isect(*piece, mid_iv)
                } else {
                    IV_EMPTY
                };
                let mut rest = [IV_EMPTY; 6];
                let n_rest = iv_sub(*piece, &[straight], &mut rest);
                if iv_ok(straight) {
                    // d / pull / chroma constant across the span; sample
                    // three vertically-shifted rows (R/G/B chroma split)
                    let d = (y - cy).abs() - r.h / 2.0;
                    let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                    let pa = cov_a(talpha_a, cov);
                    if pa > 0 {
                        let ny = (y - cy).signum();
                        let lut_i = (((d + 28.0) / 28.0 * 64.0) as i32).clamp(0, 64) as usize;
                        let pull = pull_lut[lut_i];
                        let e01 = (-d / 28.0).clamp(0.0, 1.0);
                        let chroma = 0.6 * (1.0 - e01) * 1.6;
                        let v_of = |off: f32| ((y - ny * off) * s - oy as f32) as i32 * 128;
                        let i0 = (straight.0 - ox).div_euclid(2);
                        let i1 = (straight.1 - 1 - ox).div_euclid(2) + 1;
                        fill_vrow(&buf, &mut row_scratch, v_of(pull), i0, i1);
                        fill_vrow(&buf, &mut tmp, v_of(pull + chroma), i0, i1);
                        fill_vrow(&buf, &mut sums, v_of(pull - chroma), i0, i1);
                        let row_base = iy as usize * self.w;
                        let dest = &mut self.px[row_base + straight.0 as usize
                            ..row_base + straight.1 as usize];
                        // head to even alignment relative to ox
                        let rem0 = (straight.0 - ox).rem_euclid(2);
                        let head = if rem0 == 0 { 0 } else { 1usize.min(dest.len()) };
                        if head == 1 {
                            let col = (avg2(tmp[0], tmp[1]) & 0xff)
                                | (avg2(row_scratch[0], row_scratch[1]) & 0xff00)
                                | (avg2(sums[0], sums[1]) & 0xff0000);
                            dest[0] = if pa >= 256 {
                                col | 0xff00_0000
                            } else {
                                blend_packed(dest[0], col, pa)
                            };
                        }
                        let off = if rem0 == 0 { 0 } else { 1 };
                        let rest_dest = &mut dest[head..];
                        let full = rest_dest.len() / 2 * 2;
                        let chunks = rest_dest[..full].chunks_exact_mut(2);
                        let wg = row_scratch[off..].windows(2);
                        let wr = tmp[off..].windows(2);
                        let wb = sums[off..].windows(2);
                        for (((chunk, pg), pr), pb) in chunks.zip(wg).zip(wr).zip(wb) {
                            let col0 = (pr[0] & 0xff) | (pg[0] & 0xff00) | (pb[0] & 0xff0000);
                            let col1 = (avg2(pr[0], pr[1]) & 0xff)
                                | (avg2(pg[0], pg[1]) & 0xff00)
                                | (avg2(pb[0], pb[1]) & 0xff0000);
                            if pa >= 256 {
                                chunk[0] = col0 | 0xff00_0000;
                                chunk[1] = col1 | 0xff00_0000;
                            } else {
                                chunk[0] = blend_packed(chunk[0], col0, pa);
                                chunk[1] = blend_packed(chunk[1], col1, pa);
                            }
                        }
                        if full < rest_dest.len() {
                            let k = off + full / 2;
                            let col = (tmp[k] & 0xff)
                                | (row_scratch[k] & 0xff00)
                                | (sums[k] & 0xff0000);
                            let d = &mut rest_dest[full];
                            *d = if pa >= 256 {
                                col | 0xff00_0000
                            } else {
                                blend_packed(*d, col, pa)
                            };
                        }
                    }
                }
                // corner / side parts: lens with 8px segment
                // interpolation of sample coords + coverage
                for part in rest.iter().take(n_rest) {
                    let probe = |ix: i32| -> (f32, f32, f32, f32, f32, f32, f32) {
                        let x = (ix as f32 + 0.5) / s;
                        let d = rrect_sdf(x, y, r, rad);
                        let cov = (0.5 - d / (2.0 * aa)).clamp(0.0, 1.0);
                        let qx = (x - cx).abs() - (r.w / 2.0 - rad_c);
                        let qy = (y - cy).abs() - (r.h / 2.0 - rad_c);
                        let (nx, ny) = if qx > 0.0 && qy > 0.0 {
                            let ccx = cx + (x - cx).signum() * (r.w / 2.0 - rad_c);
                            let ccy = cy + (y - cy).signum() * (r.h / 2.0 - rad_c);
                            let (vx, vy) = (x - ccx, y - ccy);
                            let vl = (vx * vx + vy * vy).sqrt().max(0.001);
                            (vx / vl, vy / vl)
                        } else if qx > qy {
                            ((x - cx).signum(), 0.0)
                        } else {
                            (0.0, (y - cy).signum())
                        };
                        let lut_i = (((d + 28.0) / 28.0 * 64.0) as i32).clamp(0, 64) as usize;
                        let pull = pull_lut[lut_i];
                        let e01 = (-d / 28.0).clamp(0.0, 1.0);
                        let chroma = 0.6 * (1.0 - e01) * 1.6;
                        (
                            ((x - nx * pull) * s - ox as f32) * 128.0,
                            ((y - ny * pull) * s - oy as f32) * 128.0,
                            ((x - nx * (pull + chroma)) * s - ox as f32) * 128.0,
                            ((y - ny * (pull + chroma)) * s - oy as f32) * 128.0,
                            ((x - nx * (pull - chroma)) * s - ox as f32) * 128.0,
                            ((y - ny * (pull - chroma)) * s - oy as f32) * 128.0,
                            cov,
                        )
                    };
                    let row_base = iy as usize * self.w;
                    let mut ix = part.0;
                    while ix < part.1 {
                        let seg_end = (ix + 8).min(part.1);
                        let a0 = probe(ix);
                        let a1 = probe(seg_end);
                        let len = (seg_end - ix) as f32;
                        let d = (
                            (a1.0 - a0.0) / len,
                            (a1.1 - a0.1) / len,
                            (a1.2 - a0.2) / len,
                            (a1.3 - a0.3) / len,
                            (a1.4 - a0.4) / len,
                            (a1.5 - a0.5) / len,
                            (a1.6 - a0.6) / len,
                        );
                        let mut cur = a0;
                        let dest = &mut self.px
                            [row_base + ix as usize..row_base + seg_end as usize];
                        for dpx in dest.iter_mut() {
                            let pa = cov_a(talpha_a, cur.6);
                            if pa > 0 {
                                let base =
                                    sample_bilinear_int(&buf, hw, hh, cur.0 as i32, cur.1 as i32);
                                let nearest = |u256: i32, v256: i32| -> u32 {
                                    let i = ((u256 + 128) >> 8).clamp(0, hw as i32 - 1) as usize;
                                    let j = ((v256 + 128) >> 8).clamp(0, hh as i32 - 1) as usize;
                                    buf[j * hw + i]
                                };
                                let col = (nearest(cur.2 as i32, cur.3 as i32) & 0xff)
                                    | (base & 0xff00)
                                    | (nearest(cur.4 as i32, cur.5 as i32) & 0xff0000);
                                *dpx = blend_packed(*dpx, col, pa);
                            }
                            cur.0 += d.0;
                            cur.1 += d.1;
                            cur.2 += d.2;
                            cur.3 += d.3;
                            cur.4 += d.4;
                            cur.5 += d.5;
                            cur.6 += d.6;
                        }
                        ix = seg_end;
                    }
                }
            }
        }
        self.scratch_a = buf;
        self.scratch_b = tmp;
        self.scratch_sums = sums;
        self.scratch_row = row_scratch;
    }

    /// Outlined (ghost) text for the marquee: true glyph outlines stroked
    /// at 1.2dp, like Marquee.java Paint.Style.STROKE. Rendered once into
    /// a cached alpha bitmap (per text/size/spacing/scale) and blitted
    /// tinted; cache misses render via a temp Canvas.
    pub fn text_stroke(&mut self, text: &str, x: f32, y_baseline: f32, size: f32, weight: Weight, c: Color, spacing: f32) {
        let base_a = self.alpha256(c);
        if base_a == 0 {
            return;
        }
        let eff_sx = self.scale * self.tsx;
        let eff_sy = self.scale * self.tsy;
        if eff_sx <= 0.0 || eff_sy <= 0.0 {
            self.text_stroke_uncached(text, x, y_baseline, size, c, spacing);
            return;
        }
        // quantise effective scale so cascade animation reuses bitmaps
        let q_sx = ((eff_sx * 32.0).round() / 32.0).max(0.01);
        let q_sy = ((eff_sy * 32.0).round() / 32.0).max(0.01);
        let key = (
            text.to_string(),
            size.to_bits(),
            spacing.to_bits(),
            (q_sx * 32.0) as u32,
            (q_sy * 32.0) as u32,
        );
        let bmp = match self.stroke_cache.get(&key) {
            Some(b) => b.clone(),
            None => {
                let b = Rc::new(self.render_stroke_bmp(text, size, weight, spacing, q_sx, q_sy));
                if self.stroke_cache.len() > 64 {
                    self.stroke_cache.clear();
                }
                self.stroke_cache.insert(key, b.clone());
                b
            }
        };
        let (mx, my) = self.map_pt(x, y_baseline);
        let dest_x = (mx * self.scale + bmp.ox).round() as i32;
        let dest_y = (my * self.scale + bmp.oy).round() as i32;
        let src = pack(c);
        let no_clips = self.clips.is_empty();
        let s = self.scale;
        for &(dy, dx, off, len) in bmp.rows.iter() {
            let iy = dest_y + dy;
            if iy < 0 || iy as usize >= self.h {
                continue;
            }
            let row = iy as usize * self.w;
            let y_dp = (iy as f32 + 0.5) / s;
            for k in 0..len as usize {
                let ix = dest_x + dx + k as i32;
                if ix < 0 || ix as usize >= self.w {
                    continue;
                }
                let v = bmp.data[off as usize + k] as u32;
                if v == 0 {
                    continue;
                }
                let vv = v + (v >> 7);
                let mut pa = ((base_a * vv + 128) >> 8).min(256);
                if !no_clips {
                    let x_dp = (ix as f32 + 0.5) / s;
                    pa = cov_a(pa, self.clip_cov(x_dp, y_dp));
                }
                if pa > 0 {
                    let idx = row + ix as usize;
                    self.px[idx] = blend_packed(self.px[idx], src, pa);
                }
            }
        }
    }

    fn render_stroke_bmp(
        &self,
        text: &str,
        size: f32,
        weight: Weight,
        spacing: f32,
        q_sx: f32,
        q_sy: f32,
    ) -> StrokeBmp {
        let pad_dp = 3.0;
        let baseline_dp = size * 1.25;
        let text_w = self.text_width(text, size, weight, spacing) * 1.05 + 2.0 * pad_dp;
        let tw = ((text_w * q_sx).ceil() as usize).max(1);
        let th = ((size * 1.7 * q_sy).ceil() as usize).max(1);
        let mut temp = Canvas::new(tw, th);
        temp.scale = q_sx;
        temp.clear(Color::rgb(0, 0, 0));
        temp.push_transform(0.0, 0.0, 1.0, q_sy / q_sx, 0.0, 0.0, 1.0);
        temp.text_stroke_uncached(text, pad_dp, baseline_dp, size, Color::rgb(255, 255, 255), spacing);
        temp.pop_transform();
        let mut rows = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for j in 0..th {
            let mut i = 0usize;
            while i < tw {
                if temp.px[j * tw + i] & 0xff == 0 {
                    i += 1;
                    continue;
                }
                let start = i;
                let off = data.len() as u32;
                while i < tw && temp.px[j * tw + i] & 0xff != 0 {
                    data.push((temp.px[j * tw + i] & 0xff) as u8);
                    i += 1;
                }
                rows.push((j as i32, start as i32, off, (i - start) as u32));
            }
        }
        StrokeBmp {
            ox: -pad_dp * q_sx,
            oy: -baseline_dp * q_sy,
            rows,
            data,
        }
    }

    fn text_stroke_uncached(&mut self, text: &str, x: f32, y_baseline: f32, size: f32, c: Color, spacing: f32) {
        use std::sync::OnceLock;
        static FACE: OnceLock<ttf_parser::Face<'static>> = OnceLock::new();
        let face = FACE.get_or_init(|| {
            ttf_parser::Face::parse(include_bytes!("../assets/fonts/roboto_bold.ttf"), 0).unwrap()
        });
        let upem = face.units_per_em() as f32;
        let k = size * 1.13 / upem;
        struct B { contours: Vec<Vec<(f32, f32)>>, cur: Vec<(f32, f32)> }
        impl ttf_parser::OutlineBuilder for B {
            fn move_to(&mut self, x: f32, y: f32) {
                if !self.cur.is_empty() { self.contours.push(std::mem::take(&mut self.cur)); }
                self.cur.push((x, y));
            }
            fn line_to(&mut self, x: f32, y: f32) { self.cur.push((x, y)); }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                let (x0, y0) = *self.cur.last().unwrap_or(&(x, y));
                for i in 1..=8 {
                    let t = i as f32 / 8.0; let u = 1.0 - t;
                    self.cur.push((u*u*x0 + 2.0*u*t*x1 + t*t*x, u*u*y0 + 2.0*u*t*y1 + t*t*y));
                }
            }
            fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                let (x0, y0) = *self.cur.last().unwrap_or(&(x, y));
                for i in 1..=10 {
                    let t = i as f32 / 10.0; let u = 1.0 - t;
                    self.cur.push((u*u*u*x0 + 3.0*u*u*t*x1 + 3.0*u*t*t*x2 + t*t*t*x,
                                   u*u*u*y0 + 3.0*u*u*t*y1 + 3.0*u*t*t*y2 + t*t*t*y));
                }
            }
            fn close(&mut self) {
                if !self.cur.is_empty() { self.contours.push(std::mem::take(&mut self.cur)); }
            }
        }
        let mut pen = x;
        for ch in text.chars() {
            if let Some(gid) = face.glyph_index(ch) {
                let mut b = B { contours: Vec::new(), cur: Vec::new() };
                if face.outline_glyph(gid, &mut b).is_some() {
                    if !b.cur.is_empty() { b.contours.push(b.cur); }
                    for contour in b.contours {
                        let pts: Vec<(f32, f32)> = contour.iter()
                            .map(|(gx, gy)| (pen + gx * k, y_baseline - gy * k)).collect();
                        if pts.len() > 1 {
                            self.polyline(&pts, 1.2, c, true);
                        }
                    }
                }
                pen += face.glyph_hor_advance(gid).unwrap_or(0) as f32 * k + spacing * size * 1.13;
            } else {
                pen += size * 0.5 + spacing * size * 1.13;
            }
        }
    }

    pub fn text_centered(
        &mut self,
        text: &str,
        cx: f32,
        y_baseline: f32,
        size: f32,
        weight: Weight,
        c: Color,
        spacing: f32,
    ) {
        let w = self.text_width(text, size, weight, spacing);
        self.text(text, cx - w / 2.0, y_baseline, size, weight, c, spacing);
    }

    pub fn text_right(
        &mut self,
        text: &str,
        right: f32,
        y_baseline: f32,
        size: f32,
        weight: Weight,
        c: Color,
        spacing: f32,
    ) {
        let w = self.text_width(text, size, weight, spacing);
        self.text(text, right - w, y_baseline, size, weight, c, spacing);
    }
    // ------------------------------------------------ TabReveal wave
    // Software port of TabReveal.java's two AGSL shaders + blur:
    //  - PUSH (old page): pixels ahead of the wavefront sample from
    //    nearer the centre: push = amount * exp(-0.9*max(x,0)),
    //    x = (dist - radius)/width, width 40dp, amount 48dp*force.
    //  - then blur radius 10dp*t (RenderEffect chain: push, then blur),
    //    scale 1->0.92 about the tap pivot, alpha 1->0.45.
    //  - RIM (new page): within width 34dp inside the edge, sample
    //    pulled toward centre by amount*k^2 (amount 26dp*force,
    //    k = 1-e/width) + white shine 0.22*k^3.
    // force = 1 - t^3, t = WAVE-eased progress.
    // Both run on half-resolution / bbox-region buffers with integer
    // channels; no full-framebuffer clones or f32 tuple buffers.

    /// Composite the previous page snapshot with the original wave
    /// treatment. All geometry in dp; `src` is a same-size snapshot of
    /// the old page at scale 1. Pixels inside `skip_r` of the pivot are
    /// left alone (the new page's opaque disc covers them).
    #[allow(clippy::too_many_arguments)]
    pub fn composite_old_wave(
        &mut self,
        src: &[u32],
        cx: f32,
        cy: f32,
        k: f32,
        alpha: f32,
        blur_dp: f32,
        push_amount: f32,
        push_radius: f32,
        skip_r: f32,
    ) {
        let (w, h, s) = (self.w, self.h, self.scale);
        if src.len() != w * h || k <= 0.0 {
            return;
        }
        let mut down = std::mem::take(&mut self.scratch_a);
        let mut pushed = std::mem::take(&mut self.scratch_b);
        let mut tmp = std::mem::take(&mut self.scratch_c);
        let mut sums = std::mem::take(&mut self.scratch_sums);
        let mut row_scratch = std::mem::take(&mut self.scratch_row);
        // 1) downsample snapshot 2x; push+blur at half resolution
        let (hw, hh) = downsample_into(src, w, h, 0, 0, w as i32, h as i32, 2, &mut down);
        pushed.resize(hw * hh, 0);
        pushed.copy_from_slice(&down);
        if push_amount > 0.01 {
            // push LUT over xx in [-1, 5]
            let mut push_lut = [0f32; 257];
            for (i, e) in push_lut.iter_mut().enumerate() {
                let xx = -1.0 + 6.0 * i as f32 / 256.0;
                *e = push_amount * (-0.9 * xx.max(0.0)).exp();
            }
            let outer_r = push_radius + 200.0;
            let inner_r = push_radius - 40.0;
            for j in 0..hh {
                let y = (2 * j + 1) as f32 / s;
                let dy = y - cy;
                if dy.abs() >= outer_r {
                    continue;
                }
                let half = (outer_r * outer_r - dy * dy).max(0.0).sqrt();
                let outer: Iv = (
                    (((cx - half) * s / 2.0).floor() as i32).clamp(0, hw as i32),
                    (((cx + half) * s / 2.0).ceil() as i32).clamp(0, hw as i32),
                );
                let hole: Iv = if inner_r > 0.0 && dy.abs() < inner_r {
                    let hh2 = (inner_r * inner_r - dy * dy).max(0.0).sqrt();
                    (
                        (((cx - hh2) * s / 2.0).ceil() as i32).clamp(0, hw as i32),
                        (((cx + hh2) * s / 2.0).floor() as i32).clamp(0, hw as i32),
                    )
                } else {
                    IV_EMPTY
                };
                let mut pieces = [IV_EMPTY; 6];
                let n = iv_sub(outer, &[hole], &mut pieces);
                // probe sample coords at a point; interpolate per 8px
                let probe = |i: i32| -> (f32, f32) {
                    let x = (2 * i + 1) as f32 / s;
                    let dx = x - cx;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let xx = (dist - push_radius) / 40.0;
                    if !(-1.0..=5.0).contains(&xx) {
                        return (i as f32 * 256.0, j as f32 * 256.0);
                    }
                    let lut_i = (((xx + 1.0) / 6.0 * 256.0) as i32).clamp(0, 256) as usize;
                    let push = push_lut[lut_i];
                    let inv = 1.0 / dist.max(1.0);
                    (
                        (x - dx * inv * push) * s * 128.0,
                        (y - dy * inv * push) * s * 128.0,
                    )
                };
                for piece in pieces.iter().take(n) {
                    let mut i = piece.0;
                    while i < piece.1 {
                        let seg_end = (i + 8).min(piece.1);
                        let (u0, v0) = probe(i);
                        let (u1, v1) = probe(seg_end);
                        let len = (seg_end - i) as f32;
                        let (du, dv) = ((u1 - u0) / len, (v1 - v0) / len);
                        let (mut u, mut v) = (u0, v0);
                        let dest = &mut pushed[j * hw + i as usize..j * hw + seg_end as usize];
                        for dpx in dest.iter_mut() {
                            *dpx = sample_bilinear_int(&down, hw, hh, u as i32, v as i32);
                            u += du;
                            v += dv;
                        }
                        i = seg_end;
                    }
                }
            }
        }
        // 2) blur (RenderEffect radius 10dp*t; two box rounds, half res)
        let blur_px = (blur_dp * s * 0.85).round() as i32;
        if blur_px >= 1 {
            // one box round at half res, radius scaled by sqrt(2) to
            // match the variance of the original two full-res rounds
            let r_half = ((blur_px as f32 * 0.7071).round() as i32).max(1);
            box_blur_inplace(&mut pushed, &mut tmp, &mut sums, hw, hh, r_half, 1, false);
        }
        // 3) scale about pivot + alpha over current canvas, only
        //    outside the skip disc (per-row side spans), integer blend
        let alpha_a = ((alpha * self.talpha * 256.0).round() as i32).clamp(0, 256) as u32;
        if alpha_a > 0 {
            let dh = self.dh();
            let step256 = (128.0 / k).round() as i32; // du per output px, 1/256 units
            for iy in 0..h as i32 {
                let y = (iy as f32 + 0.5) / s;
                let dy = y - cy;
                let sy = cy + dy / k;
                if sy < 0.0 || sy > dh {
                    continue;
                }
                // x range where sx = cx + (x-cx)/k stays in [0, dw]
                // (360 phone design width; wide desktop is wider)
                let dw = self.dw();
                let row_iv = iv_isect(
                    iv_outer_px(cx - cx * k, cx + (dw - cx) * k, s),
                    (0, w as i32),
                );
                let hole: Iv = if skip_r > 0.0 && dy.abs() < skip_r {
                    let half = (skip_r * skip_r - dy * dy).max(0.0).sqrt();
                    iv_inner_px(cx - half, cx + half, s)
                } else {
                    IV_EMPTY
                };
                let mut pieces = [IV_EMPTY; 6];
                let n = iv_sub(row_iv, &[hole], &mut pieces);
                if n == 0 {
                    continue;
                }
                // vertical blend of the two source rows, once per row,
                // over the u-range the pieces need
                let v256 = (sy * s * 128.0) as i32;
                let j = v256 >> 8;
                // once the blur is meaningful, vertical nearest (row
                // copy) is invisible and much cheaper than blending
                let wy = if blur_px >= 4 {
                    0
                } else {
                    ((((v256 & 0xff) + 32) >> 6) << 6) as u32
                };
                let u_of = |ix: i32| -> i32 {
                    let x = (ix as f32 + 0.5) / s;
                    let sx = cx + (x - cx) / k;
                    (sx * s * 128.0) as i32
                };
                let u_min = u_of(pieces[0].0);
                let u_max = u_of(pieces[n - 1].1 - 1);
                let i_start = (u_min >> 8) - 2;
                // +3: fixed-point step rounding drifts a couple of
                // half-pixels across a full-width row
                let i_end = (u_max >> 8) + 3;
                row_scratch.resize((i_end - i_start + 1) as usize, 0);
                let ja = if blur_px >= 4 {
                    ((v256 + 128) >> 8).clamp(0, hh as i32 - 1) as usize
                } else {
                    j.clamp(0, hh as i32 - 1) as usize
                };
                let jb = (j + 1).clamp(0, hh as i32 - 1) as usize;
                for (kk, i) in (i_start..=i_end).enumerate() {
                    let ia = i.clamp(0, hw as i32 - 1) as usize;
                    let va = pushed[ja * hw + ia];
                    row_scratch[kk] = if wy == 0 {
                        va
                    } else {
                        blend_q(va, pushed[jb * hw + ia], wy)
                    };
                }
                let row_base = iy as usize * w;
                for piece in pieces.iter().take(n) {
                    let mut u256 = u_of(piece.0);
                    let dest = &mut self.px
                        [row_base + piece.0 as usize..row_base + piece.1 as usize];
                    for dpx in dest.iter_mut() {
                        let i = u256 >> 8;
                        let wx = ((((u256 & 0xff) + 32) >> 6) << 6) as u32;
                        let p = row_scratch[(i - i_start) as usize];
                        let val = if wx == 0 {
                            p
                        } else {
                            blend_q(p, row_scratch[(i + 1 - i_start) as usize], wx)
                        };
                        *dpx = blend_packed(*dpx, val, alpha_a);
                        u256 += step256;
                    }
                }
            }
        }
        self.scratch_a = down;
        self.scratch_b = pushed;
        self.scratch_c = tmp;
        self.scratch_sums = sums;
        self.scratch_row = row_scratch;
    }

    /// RIM glass edge on the already-composited frame: inside the disc,
    /// within `width`dp of the edge, pull the sample toward the centre
    /// and add the white shine. Geometry in dp (screen space). Copies
    /// only the bbox region into reusable scratch.
    pub fn rim_wave(&mut self, cx: f32, cy: f32, radius: f32, width: f32, amount: f32) {
        if amount <= 0.01 || radius <= 0.0 {
            return;
        }
        let (w, s) = (self.w, self.scale);
        let (x0, y0, x1, y1) = self.bbox(cx - radius - 2.0, cy - radius - 2.0, cx + radius + 2.0, cy + radius + 2.0);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rw = (x1 - x0) as usize;
        let rh = (y1 - y0) as usize;
        let mut region = std::mem::take(&mut self.scratch_a);
        region.resize(rw * rh, 0);
        for j in 0..rh {
            let src_row = (y0 as usize + j) * w + x0 as usize;
            region[j * rw..(j + 1) * rw].copy_from_slice(&self.px[src_row..src_row + rw]);
        }
        for iy in y0..y1 {
            let y = (iy as f32 + 0.5) / s;
            // annulus slice: dist in [radius-width, radius]
            let outer = iv_isect(circle_row_iv(cx, cy, radius, y, 0.0, s, true), (x0, x1));
            if !iv_ok(outer) {
                continue;
            }
            let hole = circle_row_iv(cx, cy, radius, y, width, s, false);
            let mut pieces = [IV_EMPTY; 6];
            let n = iv_sub(outer, &[hole], &mut pieces);
            let dy = y - cy;
            // sample coords/shine at a point, for segment interpolation
            let probe = |ix: i32| -> (f32, f32, f32) {
                let x = (ix as f32 + 0.5) / s;
                let dx = x - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                let e = (radius - dist).clamp(0.0, width);
                let k = 1.0 - e / width;
                let inv = 1.0 / dist.max(1.0);
                let pull = amount * k * k;
                (
                    ((x - dx * inv * pull) * s - x0 as f32) * 256.0,
                    ((y - dy * inv * pull) * s - y0 as f32) * 256.0,
                    0.22 * k * k * k * 255.0,
                )
            };
            for piece in pieces.iter().take(n) {
                let row_base = iy as usize * w;
                let mut ix = piece.0;
                while ix < piece.1 {
                    let seg_end = (ix + 8).min(piece.1);
                    let (u0, v0, sh0) = probe(ix);
                    let (u1, v1, sh1) = probe(seg_end);
                    let len = (seg_end - ix) as f32;
                    let (du, dv, dsh) = ((u1 - u0) / len, (v1 - v0) / len, (sh1 - sh0) / len);
                    let (mut u, mut v, mut sh) = (u0, v0, sh0);
                    let dest = &mut self.px[row_base + ix as usize..row_base + seg_end as usize];
                    for dpx in dest.iter_mut() {
                        let sampled = sample_bilinear_int(&region, rw, rh, u as i32, v as i32);
                        let shine = sh as u32;
                        let r = ((sampled & 0xff) + shine).min(255);
                        let g = (((sampled >> 8) & 0xff) + shine).min(255);
                        let b = (((sampled >> 16) & 0xff) + shine).min(255);
                        *dpx = r | (g << 8) | (b << 16) | 0xff00_0000;
                        u += du;
                        v += dv;
                        sh += dsh;
                    }
                    ix = seg_end;
                }
            }
        }
        self.scratch_a = region;
    }
}

/// Integer bilinear upscale from the render canvas to the window
/// buffer, separable (horizontal into a reused intermediate, then
/// vertical into the window) with precomputed per-axis maps
/// (src index pair + 8-bit fraction) rebuilt only on resize.
pub struct Upscaler {
    win_w: usize,
    win_h: usize,
    src_w: usize,
    src_h: usize,
    x_map: Vec<(u32, u32, u32)>,
    y_map: Vec<(u32, u32, u32)>,
    /// Two horizontally-upscaled source rows (streaming vertical
    /// pass: the full intermediate frame never touches RAM).
    inter: [Vec<u32>; 2],
    inter_idx: [i32; 2],
}

fn axis_map(dst_len: usize, src_len: usize) -> Vec<(u32, u32, u32)> {
    (0..dst_len)
        .map(|d| {
            let pos = ((d as f32 + 0.5) * src_len as f32 / dst_len as f32 - 0.5)
                .clamp(0.0, (src_len - 1) as f32);
            let i0 = pos.floor() as u32;
            let frac = ((pos - i0 as f32) * 256.0).round() as u32;
            if frac >= 256 {
                let i = (i0 + 1).min(src_len as u32 - 1);
                (i, i, 0)
            } else {
                (i0, (i0 + 1).min(src_len as u32 - 1), frac)
            }
        })
        .collect()
}

/// Two-tap blend of packed RGBA pixels, `f` = weight of `b` (0..256).
/// SWAR: R and B share one multiply (their weighted sums stay below
/// 2^16 per field, so they never carry into each other); alpha is
/// forced opaque (the window surface is opaque).
#[inline]
fn blend2(a: u32, b: u32, f: u32) -> u32 {
    if f == 0 {
        return a | 0xFF00_0000;
    }
    let g = 256 - f;
    let rb = (((a & 0x00FF_00FF) * g + (b & 0x00FF_00FF) * f) >> 8) & 0x00FF_00FF;
    let gr = ((((a >> 8) & 0xFF) * g + ((b >> 8) & 0xFF) * f) >> 8) << 8;
    rb | gr | 0xFF00_0000
}

impl Upscaler {
    pub fn new(win_w: usize, win_h: usize, src_w: usize, src_h: usize) -> Upscaler {
        Upscaler {
            win_w,
            win_h,
            src_w,
            src_h,
            x_map: axis_map(win_w, src_w),
            y_map: axis_map(win_h, src_h),
            inter: [vec![0; win_w], vec![0; win_w]],
            inter_idx: [-1, -1],
        }
    }

    pub fn matches(&self, win_w: usize, win_h: usize, src_w: usize, src_h: usize) -> bool {
        self.win_w == win_w && self.win_h == win_h && self.src_w == src_w && self.src_h == src_h
    }

    /// Upscale `src` (src_w x src_h) into the locked window buffer.
    /// Caller guarantees bw <= win_w, bh <= win_h, bw <= stride, and
    /// the buffer holds at least bh rows of `stride` pixels.
    pub fn upscale(&mut self, src: &[u32], src_w: usize, src_h: usize, dst: *mut u32, stride: usize, bw: usize, bh: usize) {
        debug_assert_eq!((src_w, src_h), (self.src_w, self.src_h));
        if src.len() < src_w * src_h || bw == 0 || bh == 0 {
            return;
        }
        // Streaming separable upscale: horizontally upscale source
        // rows on demand into two cached row buffers, then blend
        // vertically straight into the window. No full intermediate
        // frame in RAM (that was ~8MB of extra traffic per frame).
        let bw = bw.min(self.win_w);
        for dy in 0..bh.min(self.win_h) {
            let (y0, y1, fy) = self.y_map[dy];
            // Resolve both rows to slots, reusing cached rows (y0 is
            // usually the previous frame row's y1).
            let mut slots = [0usize; 2];
            for (n, sy) in [y0 as usize, y1 as usize].into_iter().enumerate() {
                if self.inter_idx[0] == sy as i32 {
                    slots[n] = 0;
                } else if self.inter_idx[1] == sy as i32 {
                    slots[n] = 1;
                } else {
                    // evict the slot not holding the other row
                    let other = if n == 0 { y1 } else { y0 } as i32;
                    let slot = if self.inter_idx[0] == other { 1 } else { 0 };
                    let src_row = &src[sy * src_w..sy * src_w + src_w];
                    let dst_row = &mut self.inter[slot][..bw];
                    for (d, &(x0, x1, fx)) in dst_row.iter_mut().zip(&self.x_map[..bw]) {
                        // SAFETY: axis_map indices are < src_w.
                        let a = unsafe { *src_row.get_unchecked(x0 as usize) };
                        let b = unsafe { *src_row.get_unchecked(x1 as usize) };
                        *d = blend2(a, b, fx);
                    }
                    self.inter_idx[slot] = sy as i32;
                    slots[n] = slot;
                }
            }
            // SAFETY: caller guarantees bh rows of `stride` pixels
            // and bw <= stride.
            let dst_row = unsafe { std::slice::from_raw_parts_mut(dst.add(dy * stride), bw) };
            if fy == 0 {
                dst_row.copy_from_slice(&self.inter[slots[0]][..bw]);
            } else {
                let (r0, r1) = (&self.inter[slots[0]][..bw], &self.inter[slots[1]][..bw]);
                for ((d, &a), &b) in dst_row.iter_mut().zip(r0).zip(r1) {
                    *d = blend2(a, b, fy);
                }
            }
        }
    }
}
