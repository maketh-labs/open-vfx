use super::geometry::{geometry_paths, point, window, Measure, DEFAULT_PATH};
use super::*;
use std::borrow::Cow;
use std::ops::RangeInclusive;

fn pattern(src: Option<&Raster>) -> Option<Cow<'_, Raster>> {
    let src = src?;
    if src.points.is_some() {
        return None;
    }
    if src.gray {
        return Some(Cow::Borrowed(src));
    }
    let mut out = Raster::new(src.width, src.height, true);
    for (to, &[r, g, b, _]) in out.pixels.iter_mut().zip(&src.pixels) {
        let v = (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64) as f32;
        *to = [v, v, v, 1.0];
    }
    Some(Cow::Owned(out))
}

pub(super) struct PaintWork(usize);
impl PaintWork {
    pub fn new() -> Self {
        Self(WORK_LIMIT)
    }

    pub fn tiles(
        &mut self,
        center: Point,
        extent: Point,
        samples: usize,
        ctx: &Context,
    ) -> Result<[RangeInclusive<i64>; 2], String> {
        let axis = |center: f64, extent: f64, size: usize, wrap: bool| {
            if !center.is_finite() || !extent.is_finite() {
                return Err(WORK_ERROR.to_owned());
            }
            if !wrap {
                let span = (center + extent).min(1.0) - (center - extent).max(0.0);
                let covered = if span > 0.0 {
                    ((span * size as f64).ceil() as usize + 1).min(size)
                } else {
                    0
                };
                return Ok((0..=0, 1usize, covered));
            }
            let first = (-center - extent).ceil();
            let last = (1.0 - center + extent).floor();
            if first.abs().max(last.abs()) >= (1u64 << 53) as f64 {
                return Err(WORK_ERROR.to_owned());
            }
            let copies = (last - first + 1.0) as usize;
            let covered = ((2.0 * extent * size as f64).ceil() as usize)
                .saturating_add(1)
                .min(size);
            Ok((
                first as i64..=last as i64,
                copies,
                copies.saturating_mul(covered),
            ))
        };
        let (xs, x_copies, width) = axis(center[0], extent[0], ctx.width, ctx.wrap_x)?;
        let (ys, y_copies, height) = axis(center[1], extent[1], ctx.height, ctx.wrap_y)?;
        let copies = x_copies.saturating_mul(y_copies);
        let total = width
            .saturating_mul(height)
            .saturating_mul(samples)
            .max(copies);
        self.0 = self.0.checked_sub(total).ok_or(WORK_ERROR)?;
        Ok([xs, ys])
    }
}

struct Stamp<'a> {
    x: f64,
    y: f64,
    radius: f64,
    aspect: f64,
    angle: f64,
    strength: f64,
    kind: &'a str,
    hard: bool,
    samples: usize,
    combine: &'a str,
}
impl Default for Stamp<'_> {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            radius: 0.0,
            aspect: 1.0,
            angle: 0.0,
            strength: 1.0,
            kind: "dot",
            hard: false,
            samples: 1,
            combine: "max",
        }
    }
}

fn paint(
    image: &mut Raster,
    stamp: &Stamp,
    src: Option<&Raster>,
    ctx: &Context,
    work: &mut PaintWork,
) -> Result<(), String> {
    let &Stamp {
        x,
        y,
        radius,
        aspect,
        angle,
        strength,
        kind,
        hard,
        samples,
        combine,
    } = stamp;
    let (rx, ry) = (radius * aspect, radius);
    if rx <= 0.0 || ry <= 0.0 || strength <= 0.0 {
        return Ok(());
    }
    let edge_scale = radius / pixel_size(image.width, image.height);
    let (sin, cos) = angle.sin_cos();
    let w = (cos * rx).abs() + (sin * ry).abs();
    let h = (sin * rx).abs() + (cos * ry).abs();
    let [xs, ys] = work.tiles([x, y], [w, h], samples * samples, ctx)?;
    for tx in xs {
        for ty in ys.clone() {
            let (cx, cy) = (x + tx as f64, y + ty as f64);
            let [min_x, min_y, max_x, max_y] = window(image, cx - w, cy - h, cx + w, cy + h);
            for py in min_y..max_y {
                let dy = (py as f64 + 0.5) / image.height as f64 - cy;
                for px in min_x..max_x {
                    let dx = (px as f64 + 0.5) / image.width as f64 - cx;
                    let u = (cos * dx + sin * dy) / rx;
                    let v = (-sin * dx + cos * dy) / ry;
                    let value = if let Some(src) = src {
                        let mut sum = 0.0;
                        for j in 0..samples {
                            let sy =
                                ((j as f64 + 0.5) / samples as f64 - 0.5) / image.height as f64;
                            for i in 0..samples {
                                let sx =
                                    ((i as f64 + 0.5) / samples as f64 - 0.5) / image.width as f64;
                                let su = u + (cos * sx + sin * sy) / rx;
                                let sv = v + (-sin * sx + cos * sy) / ry;
                                if su.abs() <= 1.0 && sv.abs() <= 1.0 {
                                    sum += src.sample_rgba(
                                        (su + 1.0) / 2.0,
                                        (sv + 1.0) / 2.0,
                                        "zero",
                                        "zero",
                                    )[0];
                                }
                            }
                        }
                        sum / (samples * samples) as f64
                    } else {
                        if u.abs() > 1.0 || v.abs() > 1.0 {
                            continue;
                        }
                        let d = match kind {
                            "diamond" => u.abs() + v.abs(),
                            "square" | "box" => u.abs().max(v.abs()),
                            _ => u.hypot(v),
                        };
                        if kind == "ring" {
                            1.0 - smooth(c01((d - 0.7).abs() * 5.0))
                        } else if hard {
                            c01((1.0 - d) * edge_scale)
                        } else {
                            smooth(c01((1.0 - d) * 2.0))
                        }
                    };
                    let out = &mut image.pixels[py * image.width + px];
                    let previous = out[0] as f64;
                    let light = value * strength;
                    if light <= 0.0 || light.is_nan() {
                        continue;
                    }
                    let mixed = match combine {
                        "add" => (previous + light).min(1.0),
                        "screen" => 1.0 - (1.0 - previous) * (1.0 - c01(light)),
                        _ if light > previous => light,
                        _ => continue,
                    } as f32;
                    *out = [mixed, mixed, mixed, 1.0];
                }
            }
        }
    }
    Ok(())
}

pub(super) fn revealed(reveal: f64, order: &str, index: usize, total: usize, seed: f64) -> bool {
    if reveal >= 1.0 {
        return true;
    }
    if reveal <= 0.0 {
        return false;
    }
    let rank = if order == "random" {
        lattice(index as i32, 911, seed + 257.0)
    } else if total > 1 {
        index as f64 / total as f64
    } else {
        0.0
    };
    rank < reveal
}

fn size_random_factor(variation: f64, rand: f64) -> f64 {
    if variation <= 1.0 {
        1.0 - variation * rand
    } else {
        (1.0 - rand).powf(variation.min(3.0))
    }
}

fn input<'a>(inputs: &[Option<&'a Raster>], index: usize) -> Option<&'a Raster> {
    inputs.get(index).copied().flatten()
}

pub(super) fn tile_sampler(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Raster, String> {
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let Some(stamp) = pattern(input(inputs, 0)) else {
        return Ok(out);
    };
    let mask = pattern(input(inputs, 1));
    let cols = bounded(p, "count", 6.0, 0.0, 512.0);
    let rows = num(p, "countY", 0.0);
    let rows = if rows >= 1.0 { rows.min(512.0) } else { cols };
    let seed = num(p, "seed", 1.0);
    let total = cols as usize * rows as usize;
    let variation = bounded(p, "sizeRand", 0.0, 0.0, 3.0);
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    let coverage = bounded(p, "coverage", 1.0, 0.0, 1.0);
    let keep = flag(p, "revealKept", false) && reveal < 1.0;
    let order = string(p, "revealOrder", "");
    let mut kept = Vec::new();
    if reveal <= 0.0 {
        return Ok(out);
    }
    for gy in 0..rows.ceil() as usize {
        for gx in 0..cols.ceil() as usize {
            let i = gy * cols as usize + gx;
            if !keep && !revealed(reveal, order, i, total, seed) {
                continue;
            }
            let rnd = |offset| lattice(gx as i32, gy as i32, seed + offset);
            if rnd(173.0) > coverage {
                continue;
            }
            let x = (gx as f64 + 0.5 + (rnd(0.0) - 0.5) * num(p, "posRand", 0.0)) / cols;
            let y = (gy as f64 + 0.5 + (rnd(31.0) - 0.5) * num(p, "posRand", 0.0)) / rows;
            if let Some(mask) = &mask {
                let mx = (x * ctx.width as f64).floor().rem_euclid(ctx.width as f64) as usize;
                let my = (y * ctx.height as f64)
                    .floor()
                    .rem_euclid(ctx.height as f64) as usize;
                if mask
                    .pixels
                    .get(my * mask.width + mx)
                    .is_some_and(|v| v[0] < 0.5)
                {
                    continue;
                }
            }
            let factor = size_random_factor(variation, rnd(67.0));
            let radius = (1.0 / cols).min(1.0 / rows) * 0.5 * num(p, "size", 0.8) * factor;
            let sx = num(p, "sizeX", 1.0);
            let sy = num(p, "sizeY", 1.0);
            let sy = if sy > 0.0 { sy } else { sx };
            if radius * sx < 0.001 && radius * sy < 0.001 {
                continue;
            }
            let angle =
                angle(p, "rotOff", 0.0) + (rnd(97.0) - 0.5) * 6.2832 * num(p, "rotRand", 0.0);
            let strength = 1.0 - num(p, "briRand", 0.0) * rnd(131.0);
            let instance = Stamp {
                x,
                y,
                radius: radius * sy,
                aspect: sx / sy,
                angle,
                strength,
                combine: string(p, "combine", "max"),
                ..Stamp::default()
            };
            if keep {
                kept.push(instance);
            } else {
                paint(&mut out, &instance, Some(&stamp), ctx, &mut work)?;
            }
        }
    }
    for (index, instance) in kept.iter().enumerate() {
        if revealed(reveal, order, index, kept.len(), seed) {
            paint(&mut out, instance, Some(&stamp), ctx, &mut work)?;
        }
    }
    Ok(out)
}

pub(super) fn splatter_circular(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Raster, String> {
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let Some(stamp) = pattern(input(inputs, 0)) else {
        return Ok(out);
    };
    let count = bounded(p, "count", 12.0, 0.0, 1024.0);
    let seed = num(p, "seed", 7.0);
    let spread = bounded(p, "spread", 360.0, 0.0, 360.0);
    let start = (num(p, "rotOff", 0.0) - 90.0) * DEG;
    let radians = spread * DEG;
    let spacing = if count <= 1.0 {
        radians
    } else {
        radians
            / if spread >= 359.5 {
                count
            } else {
                count - 1.0 + radians / TAU
            }
    };
    let radius = bounded(p, "radius", 0.30, 0.0, 2.0);
    let r_jitter = bounded(p, "radJitter", 0.0, 0.0, 2.0);
    let a_jitter = bounded(p, "angJitter", 0.0, 0.0, 4.0);
    let size = bounded(p, "size", 0.12, 0.0, 3.0);
    let variation = bounded(p, "sizeRand", 0.0, 0.0, 3.0);
    let width = bounded(p, "width", 1.0, 0.0, 3.0);
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    let coverage = bounded(p, "coverage", 1.0, 0.0, 1.0);
    let order = string(p, "revealOrder", "");
    for i in 0..count.ceil() as usize {
        let rnd = |lane, offset| lattice(i as i32, lane, seed + offset);
        if !revealed(reveal, order, i, count as usize, seed) || rnd(89, 257.0) > coverage {
            continue;
        }
        let progress = if count > 1.0 {
            i as f64 / (count - 1.0)
        } else {
            0.0
        };
        let angle_jitter = (rnd(3, 0.0) - 0.5) * a_jitter;
        let bearing = start + spacing * (i as f64 + angle_jitter);
        let radial_jitter = (2.0 * rnd(17, 41.0) - 1.0) * r_jitter;
        let distance = radius * (1.0 + radial_jitter) * (1.0 + num(p, "radFade", 0.0) * progress);
        let size_scale = size_random_factor(variation, rnd(29, 83.0));
        let stamp_radius = size * size_scale * (1.0 + num(p, "sizeFade", 0.0) * progress).max(0.0);
        if stamp_radius < 0.002 {
            continue;
        }
        let aspect = width * (1.0 - bounded(p, "widthRand", 0.0, 0.0, 1.0) * rnd(47, 131.0));
        let angle = bearing + FRAC_PI_2 + TAU * num(p, "rotRand", 0.0) * (rnd(71, 211.0) - 0.5);
        let strength = (1.0 - bounded(p, "briRand", 0.0, 0.0, 1.0) * rnd(59, 173.0))
            * (1.0 - num(p, "briFade", 0.0) * progress);
        let half_width = stamp_radius * (aspect * ctx.width as f64).min(ctx.height as f64);
        let samples = if half_width < 1.5 {
            (2.0 / half_width.max(0.001)).ceil().clamp(2.0, 8.0) as usize
        } else {
            1
        };
        paint(
            &mut out,
            &Stamp {
                x: 0.5 + bearing.cos() * distance,
                y: 0.5 + bearing.sin() * distance,
                radius: stamp_radius,
                aspect,
                angle,
                strength,
                samples,
                combine: string(p, "combine", "max"),
                ..Stamp::default()
            },
            Some(&stamp),
            ctx,
            &mut work,
        )?;
    }
    Ok(out)
}

pub(super) fn shape_mapper(p: &Value, inputs: &[Option<&Raster>], ctx: &Context) -> Raster {
    let Some(src) = input(inputs, 0).filter(|image| image.points.is_none()) else {
        return blank(ctx);
    };
    let count = bounded(p, "count", 8.0, 0.0, 128.0);
    let low = num(p, "r0", 0.25);
    let spread = num(p, "r1", 0.45) - low;
    let span = (if spread < 0.0 { -1.0 } else { 1.0 }) * spread.abs().max(0.0001);
    let azimuth = angle(p, "phase", 0.0);
    let keep = (1.0 - bounded(p, "gap", 0.0, 0.0, 1.0)).max(0.0001);
    let margin = (1.0 - keep) / 2.0;
    let (wrap_x, wrap_y) = ctx
        .input_wrap
        .first()
        .copied()
        .unwrap_or((ctx.wrap_x, ctx.wrap_y));
    let remap = |plane: &Raster| {
        scalar_field(ctx, |u, v| {
            let radial = ((u - 0.5).hypot(v - 0.5) * 2.0 - low) / span;
            if !(0.0..=1.0).contains(&radial) {
                return 0.0;
            }
            let theta = ((v - 0.5).atan2(u - 0.5) - azimuth) / 6.283185 * count;
            let mut across = fract(theta);
            if flag(p, "mirror", false) && theta.floor() % 2.0 != 0.0 {
                across = 1.0 - across;
            }
            across = (across - margin) / keep;
            if !(0.0..=1.0).contains(&across) {
                return 0.0;
            }
            let along = ((1.0 - radial) * (src.height - 1) as f64 + 0.5) / src.height as f64;
            plane.sample(across, along, wrap_x, wrap_y)[0]
        })
    };
    if src.gray {
        return remap(src);
    }
    let mut out = Raster::new(ctx.width, ctx.height, false);
    let mut plane = Raster::new(src.width, src.height, true);
    for channel in 0..4 {
        for (dst, src) in plane.pixels.iter_mut().zip(&src.pixels) {
            let v = if channel == 3 {
                src[3]
            } else {
                (src[channel] as f64 * src[3] as f64) as f32
            };
            *dst = [v, v, v, 1.0];
        }
        for (dst, src) in out.pixels.iter_mut().zip(remap(&plane).pixels) {
            dst[channel] = src[0];
        }
    }
    for pixel in &mut out.pixels {
        let alpha = pixel[3] as f64;
        for c in &mut pixel[..3] {
            *c = if alpha > 0.0 {
                c01(*c as f64 / alpha) as f32
            } else {
                0.0
            };
        }
        pixel[3] = c01(alpha) as f32;
    }
    out
}

pub(super) fn edge_scatter(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Raster, String> {
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let Some(mask) = pattern(input(inputs, 0)) else {
        return Ok(out);
    };
    let Some(stamp) = pattern(input(inputs, 1)) else {
        return Ok(out);
    };
    let threshold = bounded(p, "threshold", 0.5, 0.0, 1.0);
    let count = bounded(p, "count", 24.0, 0.0, 2048.0);
    let seed = num(p, "seed", 7.0);
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    if count == 0.0 || reveal == 0.0 {
        return Ok(out);
    }
    let (width, height) = (ctx.width, ctx.height);
    let at = |x: usize, y: usize| {
        mask.pixels
            .get(y * width + x)
            .map_or(f64::NAN, |v| v[0] as f64)
    };
    let mut candidates = Vec::new();
    let (mut cx, mut cy) = (0.0, 0.0);
    for y in 0..height {
        for x in 0..width {
            if at(x, y) < threshold {
                continue;
            }
            if !((x > 0 && at(x - 1, y) < threshold)
                || (x + 1 < width && at(x + 1, y) < threshold)
                || (y > 0 && at(x, y - 1) < threshold)
                || (y + 1 < height && at(x, y + 1) < threshold))
            {
                continue;
            }
            let (u, v) = (
                (x as f64 + 0.5) / width as f64,
                (y as f64 + 0.5) / height as f64,
            );
            candidates.push((x, y, u, v));
            cx += u;
            cy += v;
        }
    }
    if candidates.is_empty() {
        return Ok(out);
    }
    cx /= candidates.len() as f64;
    cy /= candidates.len() as f64;
    let order_key = |&(_, _, u, v): &(usize, usize, f64, f64)| {
        let (dx, dy) = (u - cx, v - cy);
        (dy.atan2(dx), dx * dx + dy * dy)
    };
    candidates.sort_by(|a, b| {
        let (a, d1) = order_key(a);
        let (b, d2) = order_key(b);
        a.total_cmp(&b).then_with(|| d1.total_cmp(&d2))
    });
    let reach = round(3.0 * width as f64 / 256.0).max(2.0) as i32;
    let variation = bounded(p, "sizeRand", 0.5, 0.0, 3.0);
    let order = string(p, "revealOrder", "");
    for i in 0..count.ceil() as usize {
        if !revealed(reveal, order, i, count as usize, seed) {
            continue;
        }
        let rand = |lane, offset| lattice(i as i32, lane, seed + offset);
        let (px, py, u, v) = candidates[(rand(3, 0.0) * candidates.len() as f64).floor() as usize];
        let radius =
            bounded(p, "size", 0.08, 0.0, 1.0) * size_random_factor(variation, rand(29, 83.0));
        if radius < 0.002 {
            continue;
        }
        let (mut dx, mut dy) = (0.0, 0.0);
        for oy in -reach..=reach {
            for ox in -reach..=reach {
                let x = px as i32 + ox;
                let y = py as i32 + oy;
                if x < 0
                    || x >= width as i32
                    || y < 0
                    || y >= height as i32
                    || ox * ox + oy * oy > reach * reach
                {
                    continue;
                }
                let strength = c01(at(x as usize, y as usize));
                dx -= strength * ox as f64;
                dy -= strength * oy as f64;
            }
        }
        let length = dx.hypot(dy);
        let (nx, ny) = if length > 1e-9 {
            (dx / length, dy / length)
        } else {
            (0.0, -1.0)
        };
        let push = num(p, "inset", 0.0)
            + num(p, "push", 0.0) * (1.0 - rand(17, 41.0) * num(p, "pushRand", 0.5));
        let angle = (if flag(p, "along", flag(p, "align", true)) {
            ny.atan2(nx) + FRAC_PI_2
        } else {
            0.0
        }) + TAU * (rand(47, 131.0) - 0.5) * num(p, "rotRand", 0.0);
        paint(
            &mut out,
            &Stamp {
                x: u + nx * push,
                y: v + ny * push,
                radius,
                aspect: num(p, "width", 1.0),
                angle,
                strength: 1.0 - rand(59, 173.0) * num(p, "briRand", 0.0),
                combine: string(p, "combine", "max"),
                ..Stamp::default()
            },
            Some(&stamp),
            ctx,
            &mut work,
        )?;
    }
    Ok(out)
}

fn builtin_particle(kind: &str, ctx: &Context) -> Option<Raster> {
    if !matches!(kind, "spark" | "ring") {
        return None;
    }
    let q = 1.0 - 0.72 * 0.65;
    Some(scalar_field(ctx, |u, v| {
        let x = ((u - 0.5) / 0.49).abs();
        let y = ((v - 0.5) / 0.49).abs();
        if x > 1.0 || y > 1.0 {
            return 0.0;
        }
        if kind == "ring" {
            return c01((0.09 - (x.hypot(y) - 0.72).abs()) / 0.05);
        }
        c01((1.0 - (x.powf(q) + y.powf(q)).powf(1.0 / q)) / 0.05)
    }))
}

fn path_source<'a>(ins: &[Option<&'a Raster>]) -> Option<&'a [Point]> {
    ins.iter().flatten().find_map(|r| r.points.as_deref())
}
fn first_image<'a>(ins: &[Option<&'a Raster>]) -> Option<&'a Raster> {
    ins.iter().flatten().copied().find(|r| r.points.is_none())
}

pub(super) fn path_scatter(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Raster, String> {
    let closed = flag(p, "closed", false);
    let tracks: Vec<_> = if let Some(source) = path_source(inputs) {
        vec![Measure::line([source])]
    } else {
        geometry_paths(p, ctx, false, string(p, "path", DEFAULT_PATH), closed, true)
            .iter()
            .map(|anchors| Measure::cubic(anchors, closed))
            .collect()
    };
    path_flow(p, inputs, ctx, &tracks)
}

fn path_flow(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
    tracks: &[Measure],
) -> Result<Raster, String> {
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let total_length: f64 = tracks.iter().map(|track| track.length).sum();
    if total_length == 0.0 {
        return Ok(out);
    }
    let emission = string(p, "emissionMode", "");
    let legacy = !matches!(emission, "stream" | "burst");
    let count = if legacy {
        (count(p, "count", 24.0, 0, 1024) * tracks.len()).min(1024)
    } else {
        count(p, "amount", 8.0, 0, 1024)
    };
    let duration = if legacy {
        bounded(p, "lifetime", 0.65, 0.001, 2.0)
    } else {
        (num(p, "life", 65.0) / 100.0).max(0.001)
    };
    let repeats = emission != "burst" || ctx.looped;
    let window = if emission == "burst" {
        bounded(p, "burstSpread", 0.0, 0.0, 100.0) / 100.0
    } else {
        1.0
    };
    let t = num(p, "t", ctx.time);
    let seed = int32(num(p, "seed", 7.0)) as u32;
    let radius = if legacy {
        num(p, "size", 0.025)
    } else {
        num(p, "particleDiameter", 5.0) / 200.0
    }
    .max(0.0);
    let variation = bounded(p, "sizeRand", 0.5, 0.0, 3.0);
    let start_size = bounded(p, "startSize", 1.0, 0.0, 4.0);
    let end_size = bounded(p, "endSize", 1.0, 0.0, 4.0);
    let mut fade_in = bounded(p, "fadeIn", 0.0, 0.0, 1.0);
    let mut fade_out = bounded(p, "fadeOut", 0.0, 0.0, 1.0);
    let scale = (fade_in + fade_out).max(1.0);
    fade_in /= scale;
    fade_out /= scale;
    let aspect = bounded(p, "aspect", 1.0, 0.05, 10.0);
    let kind = if legacy {
        "dot"
    } else {
        string(p, "particleShape", "dot")
    };
    let stamp =
        pattern(first_image(inputs)).or_else(|| builtin_particle(kind, ctx).map(Cow::Owned));
    let shares: Vec<_> = tracks
        .iter()
        .map(|track| count as f64 * track.length / total_length)
        .collect();
    let mut allocations: Vec<_> = shares.iter().map(|x| x.floor() as usize).collect();
    let remaining = count.saturating_sub(allocations.iter().sum());
    let mut priority: Vec<_> = shares
        .iter()
        .enumerate()
        .map(|(piece, share)| (piece, share - allocations[piece] as f64))
        .collect();
    priority.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (piece, _) in priority.into_iter().take(remaining) {
        allocations[piece] += 1;
    }
    let longest = allocations.iter().copied().max().unwrap_or(0);
    let mut rank = 0;
    let reverse = flag(p, "pathReverse", false);
    for i in 0..longest {
        for piece in 0..tracks.len() {
            if i >= allocations[piece] {
                continue;
            }
            let offset = if p["evenBirth"] != Value::Bool(false) {
                (rank as f64 + 0.5) / count as f64
            } else {
                particle_random(i, piece, 2, seed)
            } * window;
            rank += 1;
            let mut age = if repeats {
                fract(t - offset)
            } else {
                t - offset
            };
            if age < 0.0 || age >= duration {
                continue;
            }
            let size = size_random_factor(variation, particle_random(i, piece, 3, seed));
            let side = bounded(p, "posRand", 0.0, 0.0, 100.0) / 100.0
                * (particle_random(i, piece, 6, seed) - 0.5);
            while age < duration {
                let progress = age / duration;
                let [x, y, orientation] =
                    tracks[piece].sample(if reverse { 1.0 - progress } else { progress });
                let direction = orientation + if reverse { PI } else { 0.0 };
                let strength = (if fade_in > 0.0 {
                    smooth(phase(progress, fade_in))
                } else {
                    1.0
                }) * (if fade_out > 0.0 {
                    smooth(phase(1.0 - progress, fade_out))
                } else {
                    1.0
                });
                paint(
                    &mut out,
                    &Stamp {
                        x: x - direction.sin() * side,
                        y: y + direction.cos() * side,
                        radius: radius * size * mix(start_size, end_size, progress),
                        angle: if flag(p, "alignToPath", false) {
                            direction + FRAC_PI_2
                        } else {
                            0.0
                        },
                        kind,
                        strength,
                        aspect,
                        hard: true,
                        combine: string(p, "combine", "max"),
                        ..Stamp::default()
                    },
                    stamp.as_deref(),
                    ctx,
                    &mut work,
                )?;
                age += if repeats { 1.0 } else { duration };
            }
        }
    }
    Ok(out)
}

fn legacy_particle(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
    measure: Option<Measure>,
) -> Result<Raster, String> {
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let stamp = pattern(first_image(inputs));
    let emission = string(p, "emissionMode", "");
    let path_mode = string(p, "pathMode", "");
    let legacy = measure.is_some() && (path_mode == "legacy" || emission == "legacy");
    let count_key = if legacy || p["amount"].is_null() {
        "count"
    } else {
        "amount"
    };
    let count = count(p, count_key, 8.0, 0, 1024);
    let t = c01(num(p, "t", ctx.time));
    let seed = num(p, "seed", 7.0);
    let travel = if legacy {
        num(p, "speed", 0.2)
    } else {
        num(p, "travel", 36.0) / 100.0
    }
    .clamp(0.0, 3.6);
    let duration = if legacy {
        num(p, "lifetime", 0.65)
    } else {
        num(p, "life", 65.0) / 100.0
    }
    .clamp(0.01, 2.0);
    let birth_span = bounded(p, "birthSpan", 0.7, 0.0, 1.0);
    let fade_in = bounded(p, "fadeIn", 0.0, 0.0, 1.0);
    let fade_out = bounded(p, "fadeOut", 0.18, 0.0, 1.0);
    let degree = angle(p, "flightAngle", num(p, "angle", 0.0));
    let fan = bounded(
        p,
        "angleSpread",
        if measure.is_some() { 0.0 } else { 30.0 },
        0.0,
        360.0,
    ) * DEG;
    let burst = emission == "burst";
    for i in 0..count {
        let rand = |lane| random(i as i32, lane, seed);
        let u = if p["evenBirth"] != Value::Bool(false) {
            (i as f64 + 0.5) / count as f64
        } else {
            rand(1)
        };
        let start = if burst { 0.0 } else { u * birth_span };
        let live = measure.is_some() && path_mode == "follow";
        let age = if live && !burst {
            fract(t - start + 1.0)
        } else {
            t - start
        };
        if age < 0.0 || age > duration {
            continue;
        }
        let life = age / duration;
        let path_u = if flag(p, "pathReverse", false) {
            1.0 - u
        } else {
            u
        };
        let [mut x, mut y, orientation] = if let Some(measure) = &measure {
            measure.sample(if live {
                c01(path_u + life * 0.23)
            } else {
                path_u
            })
        } else {
            [
                0.5 + num(p, "ox", 0.0),
                0.5 - num(p, "oy", -0.25),
                -FRAC_PI_2,
            ]
        };
        let mut angle = orientation + degree + (rand(2) - 0.5) * fan;
        if string(p, "flyDirection", "") == "fixed" {
            angle = degree - FRAC_PI_2 + (rand(2) - 0.5) * fan;
        } else if measure.is_some() && (string(p, "flyDirection", "") == "normal" || legacy) {
            let direction = string(p, "direction", "");
            let side = if direction == "in"
                || ((flag(p, "angleMirror", false) || direction == "both") && i % 2 == 1)
            {
                -1.0
            } else {
                1.0
            };
            angle += side * FRAC_PI_2;
        }
        let drift = (rand(5) - 0.5) * bounded(p, "posRand", 0.0, 0.0, 100.0) / 100.0;
        let a = TAU * rand(6);
        let mut spread_x = 0.0;
        let mut spread_y = 0.0;
        let shape = string(p, "emissionShape", "");
        if measure.is_none() && !matches!(shape, "" | "point") {
            let w = bounded(p, "areaWidth", 30.0, 0.0, 100.0) / 200.0;
            let h = bounded(p, "areaHeight", 20.0, 0.0, 100.0) / 200.0;
            spread_x = if shape == "circle" {
                a.cos() * w
            } else {
                (u * 2.0 - 1.0) * w
            };
            spread_y = match shape {
                "line" => 0.0,
                "circle" => a.sin() * h,
                _ => (rand(7) * 2.0 - 1.0) * h,
            };
            let (s, c) = super::angle(p, "areaAngle", 0.0).sin_cos();
            (spread_x, spread_y) = (spread_x * c - spread_y * s, spread_x * s + spread_y * c);
        }
        let initial = if burst {
            bounded(p, "burstSpread", 0.0, 0.0, 100.0) / 100.0 * rand(8)
        } else {
            bounded(p, "spread", 0.0, 0.0, 2.0)
        };
        x += angle.cos() * travel * life + a.cos() * initial + drift + spread_x;
        y += angle.sin() * travel * life
            + a.sin() * initial
            + spread_y
            + bounded(p, "gravity", 0.0, -2.0, 2.0) * life * life;
        let diameter = if legacy {
            num(p, "size", 0.025)
        } else {
            num(p, "particleDiameter", num(p, "particleSize", 5.0)) / 256.0
        };
        let radius = diameter.max(0.0)
            * 0.5
            * (1.0 - bounded(p, "sizeRand", 0.3, 0.0, 1.0) * rand(3))
            * mix(
                bounded(p, "startSize", 1.0, 0.0, 4.0),
                bounded(p, "endSize", 0.55, 0.0, 4.0),
                life,
            );
        let strength = (if fade_in > 0.0 {
            phase(life, fade_in)
        } else {
            1.0
        }) * (if fade_out > 0.0 {
            phase(1.0 - life, fade_out)
        } else {
            1.0
        }) * (1.0 - bounded(p, "briRand", 0.0, 0.0, 1.0) * rand(4));
        paint(
            &mut out,
            &Stamp {
                x,
                y,
                radius,
                angle: if flag(p, "alignToPath", false) {
                    orientation
                } else {
                    angle
                },
                strength,
                combine: string(p, "combine", "max"),
                kind: string(p, "particleShape", "dot"),
                aspect: bounded(p, "aspect", 1.0, 0.05, 10.0),
                ..Stamp::default()
            },
            if flag(p, "shapeOn", false) {
                stamp.as_deref()
            } else {
                None
            },
            ctx,
            &mut work,
        )?;
    }
    Ok(out)
}

pub(super) fn particle_emitter(
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Raster, String> {
    let source = path_source(inputs);
    let path = string(p, "path", "");
    let emission = string(p, "emissionMode", "");
    let kind = string(p, "particleShape", "");
    if source.is_some()
        || !path.is_empty()
        || emission == "legacy"
        || matches!(kind, "square" | "diamond" | "ring")
        || ["gravity", "spread", "posRand", "briRand"]
            .iter()
            .any(|key| num(p, key, 0.0) != 0.0)
    {
        let measure = if let Some(points) = source {
            Some(Measure::line([points]))
        } else if !path.is_empty() {
            let paths = geometry_paths(p, ctx, false, path, flag(p, "closed", false), false);
            if paths.is_empty() {
                None
            } else {
                Some(Measure::line(
                    paths
                        .into_iter()
                        .map(|path| path.into_iter().map(point).collect::<Vec<_>>()),
                ))
            }
        } else {
            None
        };
        return legacy_particle(p, inputs, ctx, measure);
    }
    let mut out = blank(ctx);
    let mut work = PaintWork::new();
    let pattern = pattern(input(inputs, 0));
    let count = bounded(p, "amount", 8.0, 0.0, 1024.0).trunc() as usize;
    let seed = int32(num(p, "seed", 7.0)) as u32;
    let t = num(p, "t", 0.5);
    let duration = (num(p, "life", 65.0) / 100.0).max(0.001);
    let burst = emission == "burst";
    let repeats = !burst || ctx.looped;
    let birth_span = if burst {
        num(p, "burstSpread", 0.0).max(0.0) / 100.0
    } else {
        1.0
    };
    let travel = num(p, "travel", 36.0).max(0.0) / 100.0;
    let size = num(p, "particleDiameter", 5.0) / 200.0;
    let end_size = num(p, "endSize", 1.0).max(0.0);
    let variation = bounded(p, "sizeRand", 0.5, 0.0, 3.0);
    let fan = bounded(p, "angleSpread", 30.0, 0.0, 360.0);
    let width = num(p, "areaWidth", 30.0).max(0.0) / 100.0;
    let height = num(p, "areaHeight", 20.0).max(0.0) / 100.0;
    let (s, c) = (num(p, "areaAngle", 0.0) * DEG).sin_cos();
    let cx = 0.5 + num(p, "ox", 0.0);
    let cy = 0.5 - num(p, "oy", -0.25);
    let mut fade_in = c01(num(p, "fadeIn", 0.0));
    let mut fade_out = c01(num(p, "fadeOut", 0.0));
    let fades = (fade_in + fade_out).max(1.0);
    fade_in /= fades;
    fade_out /= fades;
    let shape = string(p, "emissionShape", "");
    for i in 0..count {
        let rnd = |lane| particle_random(i, 0, lane, seed);
        let birth = (if p["evenBirth"] != Value::Bool(false) {
            (i as f64 + 0.5) / count as f64
        } else {
            rnd(2)
        }) * birth_span;
        let mut age = if repeats { fract(t - birth) } else { t - birth };
        if age < 0.0 || age >= duration {
            continue;
        }
        let (x, y) = match shape {
            "circle" => {
                let a = rnd(1) * TAU;
                let r = rnd(6).sqrt() * width * 0.5;
                (a.cos() * r, a.sin() * r)
            }
            "line" | "area" => (
                (rnd(1) - 0.5) * width,
                if shape == "area" {
                    (rnd(6) - 0.5) * height
                } else {
                    0.0
                },
            ),
            _ => (0.0, 0.0),
        };
        let origin_x = cx + x * c - y * s;
        let origin_y = cy + x * s + y * c;
        let angle = (num(p, "flightAngle", 0.0) + (rnd(5) - 0.5) * fan) * DEG;
        let (nx, ny) = (angle.sin(), -angle.cos());
        let rotation = ny.atan2(nx) + FRAC_PI_2;
        let radius = size * size_random_factor(variation, rnd(3));
        while age < duration {
            let progress = age / duration;
            let strength = (if fade_in > 0.0 {
                smooth(c01(progress / fade_in))
            } else {
                1.0
            }) * (if fade_out > 0.0 {
                smooth(c01((1.0 - progress) / fade_out))
            } else {
                1.0
            });
            paint(
                &mut out,
                &Stamp {
                    x: origin_x + nx * (travel / duration) * age,
                    y: origin_y + ny * (travel / duration) * age,
                    radius: radius * mix(1.0, end_size, progress),
                    angle: rotation,
                    strength,
                    hard: true,
                    combine: string(p, "combine", "max"),
                    ..Stamp::default()
                },
                pattern.as_deref(),
                ctx,
                &mut work,
            )?;
            age += if repeats { 1.0 } else { duration };
        }
    }
    Ok(out)
}
