use crate::{lattice_random, string, truthy, Context, Raster};
use serde_json::Value;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

mod geometry;
mod noise;
mod stamp;
mod strand;

const WORK_LIMIT: usize = 250_000_000;
const WORK_ERROR: &str = "This generator exceeds the per-frame rendering budget.";
const DEG: f64 = PI / 180.0;
type Point = [f64; 2];

pub fn generate(
    kind: &str,
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Option<Raster>, String> {
    generate_port(kind, p, inputs, ctx, 0)
}

pub fn generate_port(
    kind: &str,
    p: &Value,
    inputs: &[Option<&Raster>],
    ctx: &Context,
    port: usize,
) -> Result<Option<Raster>, String> {
    Ok(Some(match kind {
        "shape" => {
            if matches!(string(p, "type", "disc"), "polygon" | "star") {
                let sides = num(p, "sides", 4.0).max(3.0) as usize;
                let vertices = sides.saturating_mul(2);
                let work = vertices.saturating_mul(ctx.width * ctx.height);
                if vertices > 262_144 || work > WORK_LIMIT {
                    return Err(WORK_ERROR.into());
                }
            }
            shape(p, ctx)
        }
        "ramp" => ramp(p, ctx),
        "angularRamp" => angular_ramp(p, ctx),
        "blobField" => noise::blob_field(p, ctx),
        "perlin" => noise::perlin(p, ctx),
        "animatedNoise" => noise::animated(p, ctx),
        "cells" => noise::cells(p, ctx),
        "bezierShape" => geometry::bezier_shape(p, ctx, port),
        "tileSampler" => stamp::tile_sampler(p, inputs, ctx)?,
        "splatterCircular" => stamp::splatter_circular(p, inputs, ctx)?,
        "edgeScatter" => stamp::edge_scatter(p, inputs, ctx)?,
        "shapeMapper" => stamp::shape_mapper(p, inputs, ctx),
        "pathScatter" => stamp::path_scatter(p, inputs, ctx)?,
        "particleEmitter" => stamp::particle_emitter(p, inputs, ctx)?,
        "segArray" => strand::seg_array(p, ctx)?,
        "glyph" => strand::glyph(p, ctx),
        "stroke" => strand::stroke(p, ctx)?,
        _ => return Ok(None),
    }))
}

fn num(p: &Value, key: &str, fallback: f64) -> f64 {
    p[key]
        .as_f64()
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}
fn flag(p: &Value, key: &str, fallback: bool) -> bool {
    p.get(key)
        .filter(|value| !value.is_null())
        .map_or(fallback, truthy)
}

fn bounded(p: &Value, key: &str, fallback: f64, min: f64, max: f64) -> f64 {
    num(p, key, fallback).clamp(min, max)
}
fn count(p: &Value, key: &str, fallback: f64, min: usize, max: usize) -> usize {
    // The rings variant can have one ring, leaving no valid chord skip.
    num(p, key, fallback)
        .max(min as f64)
        .min(max as f64)
        .round() as usize
}
fn angle(p: &Value, key: &str, fallback: f64) -> f64 {
    (num(p, key, fallback) % 360.0) * DEG
}
fn c01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}
fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
fn sq(x: f64) -> f64 {
    x * x
}
fn fract(x: f64) -> f64 {
    x - x.floor()
}
fn round(x: f64) -> f64 {
    let lo = x.floor();
    if x - lo >= 0.5 {
        lo + 1.0
    } else {
        lo
    }
}
fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}
fn phase(since: f64, duration: f64) -> f64 {
    c01(since / duration.max(1e-6))
}
fn nonzero(x: f64, fallback: f64) -> f64 {
    if x == 0.0 || x.is_nan() {
        fallback
    } else {
        x
    }
}
fn pixel_size(width: usize, height: usize) -> f64 {
    1.0 / width.min(height) as f64
}
fn int32(x: f64) -> i32 {
    (x.trunc().rem_euclid(4294967296.0) as u32) as i32
}
fn avalanche(mut bits: u32) -> u32 {
    bits ^= bits >> 16;
    bits = bits.wrapping_mul(0x7feb352d);
    bits ^= bits >> 15;
    bits = bits.wrapping_mul(0x846ca68b);
    bits ^ (bits >> 16)
}
fn avalanche_unit(bits: u32) -> f64 {
    avalanche(bits) as f64 / 4294967296.0
}
fn random(x: i32, y: i32, seed: f64) -> f64 {
    avalanche_unit(
        (x as u32).wrapping_mul(0x85ebca6b)
            ^ (y as u32).wrapping_mul(0xc2b2ae35)
            ^ (int32(seed * 1024.0) as u32).wrapping_mul(0x27d4eb2f),
    )
}
fn particle_random(index: usize, piece: usize, lane: u32, seed: u32) -> f64 {
    avalanche_unit(
        seed ^ (index as u32).wrapping_mul(0x9e3779b9)
            ^ (piece as u32).wrapping_mul(0x85ebca6b)
            ^ lane.wrapping_mul(0xc2b2ae35),
    )
}
fn lattice(x: i32, y: i32, seed: f64) -> f64 {
    lattice_random(x, y, int32(seed))
}
fn gray(value: f64) -> [f32; 4] {
    let v = c01(value) as f32;
    [v, v, v, 1.0]
}
fn blank(ctx: &Context) -> Raster {
    let mut r = Raster::new(ctx.width, ctx.height, true);
    r.pixels.fill(gray(0.0));
    r
}
fn scalar_field(ctx: &Context, mut at: impl FnMut(f64, f64) -> f64) -> Raster {
    let mut r = Raster::new(ctx.width, ctx.height, true);
    for (y, row) in r.pixels.chunks_exact_mut(ctx.width).enumerate() {
        let v = (y as f64 + 0.5) / ctx.height as f64;
        for (x, out) in row.iter_mut().enumerate() {
            *out = gray(at((x as f64 + 0.5) / ctx.width as f64, v));
        }
    }
    r
}
fn rotate_uv(ctx: &Context, angle: f64, x: f64, y: f64) -> Point {
    let dx = if ctx.wrap_x { x - round(x) } else { x };
    let dy = if ctx.wrap_y { y - round(y) } else { y };
    let (s, c) = angle.sin_cos();
    [c * dx + s * dy, -s * dx + c * dy]
}
fn project(x: f64, y: f64, a: Point, b: Point) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    c01(((x - a[0]) * dx + (y - a[1]) * dy) / nonzero(dx * dx + dy * dy, 1.0))
}
fn signed_polygon(x: f64, y: f64, points: &[Point]) -> f64 {
    let mut inside = false;
    let mut nearest = f64::INFINITY;
    let mut a = points[points.len() - 1];
    for &b in points {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let t = project(x, y, a, b);
        nearest = nearest.min(sq(x - a[0] - t * dx) + sq(y - a[1] - t * dy));
        if (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) * dx / dy {
            inside = !inside;
        }
        a = b;
    }
    if inside {
        -nearest.sqrt()
    } else {
        nearest.sqrt()
    }
}

fn shape(p: &Value, ctx: &Context) -> Raster {
    let kind = string(p, "type", "disc");
    let radius = bounded(p, "size", 0.37, 0.0, 4.0) / 2.0;
    if radius == 0.0 {
        return blank(ctx);
    }
    let feather = bounded(p, "soft", 0.002, 0.0001, 2.0) / 2.0;
    let soft = pixel_size(ctx.width, ctx.height).max(feather);
    let width = bounded(p, "width", 0.18, 0.0, 2.0);
    let aspect = bounded(p, "aspect", 1.0, 0.05, 20.0);
    let upright_x = matches!(kind, "triangle" | "poly" | "capsule" | "arc");
    let rot = angle(p, "rot", 0.0) - if upright_x { FRAC_PI_2 } else { 0.0 };
    let cx = 0.5 + num(p, "ox", 0.0);
    let mut cy = 0.5 - num(p, "oy", 0.0);
    let taper = bounded(p, "taper", 0.0, -1.0, 1.0);
    let spike_falloff = bounded(p, "falloff", 1.6, 0.0, 16.0) * 0.3;
    let spike_feather = bounded(p, "soft", 0.002, 0.0001, 2.0) * radius;
    let aa = 1.0 / ctx.width.max(ctx.height) as f64;
    let spike_edge = aa.max(spike_feather);
    let spike_shift = 0.5 * (1.0 - spike_feather / spike_edge);
    let drop_lobe = radius * (0.95 - 0.5 * bounded(p, "tail", 0.5, 0.0, 1.0));
    let drop_length = 2.0 * radius - drop_lobe;
    let drop_sin = drop_lobe / drop_length;
    let drop_cos = (1.0 - drop_sin * drop_sin).sqrt();
    let rounding = bounded(p, "round", 0.0, 0.0, 1.0) * radius;
    let sides = if kind == "triangle" {
        3
    } else {
        num(p, "sides", 4.0).trunc().max(3.0) as usize
    };
    let poly = matches!(kind, "triangle" | "poly");
    let flat = kind == "poly" && string(p, "orient", "") == "flat";
    let ratio = num(p, "starRatio", 1.0);
    let corner_round = c01(num(p, "round", 0.0));
    let cosine = (PI / sides as f64).cos();
    let fillet =
        poly && string(p, "roundStyle", "") == "fillet" && corner_round > 0.0 && ratio <= 1.001;
    let sector = 6.283185307 / sides as f64;
    let (sector_sin, sector_cos) = (sector / 2.0).sin_cos();
    let mut tip = if fillet {
        (1.0 - corner_round) / cosine + corner_round
    } else {
        1.0 / (cosine + (1.0 - cosine) * corner_round)
    };
    let mut side = 1.0;
    let mut star_fillet = None;
    if fillet && ratio < 0.999 {
        let blend = corner_round.min(0.95);
        let ex = ratio * sector_cos - 1.0 / sector_cos;
        let ey = ratio * sector_sin;
        let length = ex.hypot(ey).max(1e-9);
        let nx = ey / length;
        let ny = -ex / length;
        let rc = blend * nx / sector_cos;
        let ax = (1.0 - blend) / sector_cos;
        let valley = (nx / sector_cos - rc) / (sector_cos * nx + sector_sin * ny).max(1e-9);
        tip = (1.0 - blend + blend * nx) / cosine;
        side = 1.0 - blend + blend * nx / cosine;
        star_fillet = Some([rc, ax, valley * sector_cos - ax, valley * sector_sin]);
    }
    let top = if flat { side } else { tip };
    let bottom = if sides % 2 == 0 {
        top
    } else if flat {
        tip
    } else {
        side
    };
    let apothem = 2.0 * radius / (top + bottom);
    let fillet_radius = corner_round * apothem;
    let inset = apothem - fillet_radius;
    let inset_half_side = inset * (sector / 2.0).tan();
    if poly {
        cy += apothem * (top - bottom) / 2.0 * aspect;
    }
    let alias_sides = if kind == "diamond" { 4 } else { sides };
    let alias_ratio = bounded(
        p,
        "starRatio",
        if kind == "star" { 0.45 } else { 1.0 },
        0.04,
        1.0,
    );
    let alias_count = if alias_ratio < 0.999 {
        alias_sides.saturating_mul(2)
    } else {
        alias_sides
    };
    let alias_points: Vec<Point> = if matches!(kind, "diamond" | "polygon" | "star") {
        (0..alias_count)
            .map(|i| {
                let a = i as f64 * TAU / alias_count as f64 - FRAC_PI_2
                    + if string(p, "orient", "") == "flat" {
                        PI / alias_sides as f64
                    } else {
                        0.0
                    };
                let r = radius
                    * if i % 2 != 0 && alias_count != alias_sides {
                        alias_ratio
                    } else {
                        1.0
                    };
                [r * a.cos(), r * a.sin()]
            })
            .collect()
    } else {
        Vec::new()
    };
    let shift = 0.5 * (1.0 - feather / soft);
    let half_span = bounded(p, "span", 150.0, 0.0, 360.0) * DEG / 2.0;
    let spark_power = 1.0 - 0.72 * bounded(p, "concave", 0.6, 0.0, 1.0);
    let spark_norm = |a: f64, b: f64| {
        (a.abs().powf(spark_power) + b.abs().powf(spark_power)).powf(1.0 / spark_power)
    };
    scalar_field(ctx, |u, v| {
        let [mut x, mut y] = rotate_uv(ctx, rot, u - cx, v - cy);
        if upright_x {
            x /= aspect;
        } else {
            y /= aspect;
        }
        let r = x.hypot(y);
        let d = if poly {
            let a = y.atan2(x) + if flat { sector / 2.0 } else { 0.0 };
            let modulo = ((a % sector) + sector) % sector;
            if !(0.999..=1.001).contains(&ratio) {
                let a = modulo.min(sector - modulo);
                let tip = apothem
                    / if star_fillet.is_some() {
                        sector_cos
                    } else {
                        cosine
                    };
                let valley = apothem * ratio;
                let ex = valley * sector_cos - tip;
                let ey = valley * sector_sin;
                let length = ex.hypot(ey).max(1e-9);
                let px = r * a.cos();
                let py = r * a.sin();
                let edge = ((px - tip) * ey - py * ex) / length;
                if let Some([rc, ax, dx, dy]) = star_fillet {
                    let wx = px - ax * apothem;
                    let sx = dx * apothem;
                    let sy = dy * apothem;
                    let t = c01((wx * sx + py * sy) / (sx * sx + sy * sy).max(2.5e-13));
                    let distance = (wx - t * sx).hypot(py - t * sy);
                    (if edge + rc * apothem > 0.0 {
                        distance
                    } else {
                        -distance
                    }) - rc * apothem
                } else {
                    edge + corner_round * (r - apothem - edge)
                }
            } else {
                let a = modulo - sector / 2.0;
                let face = r * a.cos();
                if fillet {
                    let across = face - inset;
                    let along = (r * a.sin()).abs();
                    (if along > inset_half_side && across > 0.0 {
                        across.hypot(along - inset_half_side)
                    } else {
                        across
                    }) - fillet_radius
                } else {
                    face + corner_round * (r - face) - apothem
                }
            }
        } else if !alias_points.is_empty() {
            signed_polygon(x, y, &alias_points) - rounding
        } else {
            match kind {
                "ring" => (r - radius * 0.72).abs() - width / 4.0,
                "arc" => {
                    if width <= 0.0 {
                        return 0.0;
                    }
                    let a = y.atan2(x).abs();
                    let band = c01((width * 0.25 - (r - radius * 0.72).abs()) / soft + shift);
                    if half_span >= PI {
                        return band;
                    }
                    return band
                        * if taper > 1e-9 {
                            1.0 - smooth(c01(
                                (a - half_span * (1.0 - taper)) / nonzero(half_span * taper, 1.0)
                            ))
                        } else {
                            c01((half_span - a) / (soft / r.max(0.00005)) + shift)
                        };
                }
                "rect" | "box" | "square" => {
                    let bx = x.abs() - radius + rounding;
                    let by = y.abs() - radius + rounding;
                    bx.max(0.0).hypot(by.max(0.0)) + 0.0f64.min(bx.max(by)) - rounding
                }
                "capsule" => {
                    let cap = (radius * width * 0.5).max(0.00005);
                    let half = (radius * 0.75 - cap).max(0.0);
                    (x.abs() - half).max(0.0).hypot(y) - cap
                }
                "crescent" => {
                    let bite = bounded(p, "bite", 0.55, 0.0, 1.0);
                    let outer = c01((radius - r) / soft + shift);
                    let inner =
                        c01((radius - (x - radius * (2.05 - 1.75 * bite)).hypot(y)) / soft + shift);
                    return outer * (1.0 - inner);
                }
                "teardrop" => {
                    let h = y + radius;
                    let w = x.abs();
                    let along = h * drop_cos + w * drop_sin;
                    if along <= 0.0 {
                        w.hypot(h)
                    } else if along >= drop_length * drop_cos {
                        w.hypot(h - drop_length) - drop_lobe
                    } else {
                        w * drop_cos - h * drop_sin
                    }
                }
                "spike" => {
                    if y < -radius {
                        return 0.0;
                    }
                    let progress = ((y + radius) / (radius * 2.0)).min(1.0);
                    let side = radius * width * 0.5 * progress.powf(0.8);
                    let base = c01((radius - y) / spike_edge + spike_shift);
                    let coverage = c01((side - x.abs()) / spike_edge + spike_shift);
                    return base * coverage * progress.powf(spike_falloff);
                }
                "gauss" | "gaussian" => return (-0.5 * sq(r / (radius * 0.38))).exp(),
                "spark" | "sparkle" => {
                    if feather >= aa {
                        return c01((radius - spark_norm(x, y)) / feather);
                    }
                    if !ctx.wrap_x && !ctx.wrap_y {
                        let pad = (0.5 / ctx.width as f64).hypot(0.5 / ctx.height as f64)
                            * (1.0 / aspect).max(1.0);
                        if spark_norm((x.abs() - pad).max(0.0), (y.abs() - pad).max(0.0)) >= radius
                        {
                            return 0.0;
                        }
                        if spark_norm(x.abs() + pad, y.abs() + pad) <= radius - feather {
                            return 1.0;
                        }
                    }
                    let mut coverage = 0.0;
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let [px, py] = rotate_uv(
                                ctx,
                                rot,
                                u - cx + (sx as f64 - 1.5) / (4.0 * ctx.width as f64),
                                v - cy + (sy as f64 - 1.5) / (4.0 * ctx.height as f64),
                            );
                            coverage += c01((radius - spark_norm(px, py / aspect)) / feather);
                        }
                    }
                    return coverage / 16.0;
                }
                "blob" => return c01(1.0 - r / radius).powf(num(p, "falloff", 1.6)),
                _ => r - radius,
            }
        };
        c01(0.5 - (d + feather / 2.0) / soft)
    })
}

fn ramp(p: &Value, ctx: &Context) -> Raster {
    let (y, x) = angle(p, "angle", 0.0).sin_cos();
    let start = num(p, "start", 0.0);
    let span = (num(p, "end", 1.0) - start).max(0.0001);
    let curve = num(p, "curve", 1.0);
    scalar_field(ctx, |u, v| {
        c01((0.5 + (u - 0.5) * x + (v - 0.5) * y - start) / span).powf(curve)
    })
}
fn angular_ramp(p: &Value, ctx: &Context) -> Raster {
    let start = num(p, "start", 0.0);
    let sweep = num(p, "sweep", 360.0).max(1.0);
    let repeat = num(p, "repeat", 1.0).max(1.0);
    let curve = num(p, "curve", 1.0);
    scalar_field(ctx, |u, v| {
        let a = (v - 0.5).atan2(u - 0.5) * 180.0 / PI - start;
        let wrapped = a - (a / 360.0).floor() * 360.0;
        let segment = wrapped * repeat - (wrapped * repeat / 360.0).floor() * 360.0;
        c01(segment / sweep).powf(curve)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn oversized_wrapped_geometry_fails_before_expanding_tiles() {
        let ctx = Context {
            width: 32,
            height: 32,
            wrap_x: true,
            wrap_y: true,
            ..Context::default()
        };
        let source = blank(&ctx);
        let stamp = generate(
            "tileSampler",
            &json!({"count": 1, "size": 10_000}),
            &[Some(&source)],
            &ctx,
        );
        assert_eq!(stamp.err().as_deref(), Some(WORK_ERROR));
        let stroke = generate(
            "stroke",
            &json!({"x0": -10_000, "y0": -10_000, "x1": 10_000, "y1": 10_000}),
            &[],
            &ctx,
        );
        assert_eq!(stroke.err().as_deref(), Some(WORK_ERROR));
    }
}
