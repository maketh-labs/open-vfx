use std::collections::HashMap;

use super::*;
use super::{color::parse_color, neighborhood::blur_image};

const NO_SITE: f64 = 1e12;

fn distance_transform(input: &[f64], nearest: &mut [i32]) -> Vec<f64> {
    let mut candidates: Vec<usize> = Vec::with_capacity(input.len());
    let mut boundaries = Vec::with_capacity(input.len());
    for (q, &value) in input.iter().enumerate() {
        if value >= NO_SITE {
            continue;
        }
        let mut split = f64::NEG_INFINITY;
        while let Some(&v) = candidates.last() {
            split = (value + (q * q) as f64 - (input[v] + (v * v) as f64)) / (2 * (q - v)) as f64;
            if split > *boundaries.last().unwrap() {
                break;
            }
            candidates.pop();
            boundaries.pop();
        }
        if candidates.is_empty() {
            split = f64::NEG_INFINITY;
        }
        candidates.push(q);
        boundaries.push(split);
    }
    if candidates.is_empty() {
        nearest.fill(-1);
        return vec![NO_SITE; input.len()];
    }
    let mut j = 0;
    (0..input.len())
        .map(|q| {
            // At an exact intersection, retain the earlier site on this axis.
            while j + 1 < candidates.len() && boundaries[j + 1] < q as f64 {
                j += 1;
            }
            let site = candidates[j];
            let d = q as f64 - site as f64;
            if let Some(dst) = nearest.get_mut(q) {
                *dst = site as i32;
            }
            d * d + input[site]
        })
        .collect()
}

fn inside_distance(
    mask: &[bool],
    width: usize,
    height: usize,
    wrap: Wrap,
    reach: usize,
    to_shape: bool,
    mut sites: Option<&mut [i32]>,
) -> Vec<f32> {
    let border_x = if wrap.0 { reach.min(width) } else { 0 };
    let border_y = if wrap.1 { reach.min(height) } else { 0 };
    let mut row = vec![0.0; width + 2 * border_x];
    let mut column = vec![0.0; height + 2 * border_y];
    let mut tmp = vec![0.0; mask.len()];
    let mut out = vec![0.0; mask.len()];
    let mut nearest = vec![
        -1;
        if sites.is_some() {
            row.len().max(column.len())
        } else {
            0
        }
    ];
    let mut x_sites = vec![-1; if sites.is_some() { mask.len() } else { 0 }];
    for y in 0..height {
        for (i, v) in row.iter_mut().enumerate() {
            let x = (i + width - border_x) % width;
            *v = if mask[y * width + x] == to_shape {
                0.0
            } else {
                NO_SITE
            };
        }
        let result = distance_transform(&row, &mut nearest);
        tmp[y * width..(y + 1) * width].copy_from_slice(&result[border_x..border_x + width]);
        if sites.is_some() {
            for x in 0..width {
                let site = nearest[x + border_x];
                if site >= 0 {
                    x_sites[y * width + x] = ((site as usize + width - border_x) % width) as i32;
                }
            }
        }
    }
    for x in 0..width {
        for (i, v) in column.iter_mut().enumerate() {
            *v = tmp[((i + height - border_y) % height) * width + x];
        }
        let result = distance_transform(&column, &mut nearest);
        for y in 0..height {
            let i = y * width + x;
            out[i] = result[y + border_y].sqrt() as f32;
            if let Some(sites) = sites.as_deref_mut() {
                let site = nearest[y + border_y];
                if site >= 0 {
                    let row = (site as usize + height - border_y) % height;
                    sites[i] = (row * width) as i32 + x_sites[row * width + x];
                }
            }
        }
    }
    out
}

const CONTOUR_RADIUS: isize = 4;
const CONTOUR_WINDOW: usize = 9;
const CONTOUR_SIZE: usize = CONTOUR_WINDOW * CONTOUR_WINDOW;

fn contour_xy(i: usize) -> (isize, isize) {
    (
        (i % CONTOUR_WINDOW) as isize - CONTOUR_RADIUS,
        (i / CONTOUR_WINDOW) as isize - CONTOUR_RADIUS,
    )
}

#[derive(Clone, Copy)]
struct Contour {
    center_x: f64,
    center_y: f64,
    normal_x: f64,
    normal_y: f64,
    confidence: f64,
}

fn antialiased(value: f64) -> bool {
    value > 1e-4 && value < 1.0 - 1e-4
}

fn contour_line(
    samples: &[f64; CONTOUR_SIZE],
    weights: &[f64; CONTOUR_SIZE],
    threshold: f64,
    nx: f64,
    ny: f64,
) -> Option<Contour> {
    let (mut slope_sum, mut slope_weight, mut count) = (0.0, 0.0, 0);
    for (i, &a) in samples.iter().enumerate() {
        if !antialiased(a) {
            continue;
        }
        count += 1;
        if i % CONTOUR_WINDOW < CONTOUR_WINDOW - 1 && nx.abs() > 0.3 && antialiased(samples[i + 1])
        {
            let rise = (samples[i + 1] - a) / nx;
            if rise > 0.0 {
                slope_weight += weights[i];
                slope_sum += rise * weights[i];
            }
        }
        if i + CONTOUR_WINDOW < samples.len()
            && ny.abs() > 0.3
            && antialiased(samples[i + CONTOUR_WINDOW])
        {
            let rise = (samples[i + CONTOUR_WINDOW] - a) / ny;
            if rise > 0.0 {
                slope_weight += weights[i];
                slope_sum += rise * weights[i];
            }
        }
    }
    if count < 3 {
        return None;
    }
    let slope = if slope_weight > 1e-6 {
        (slope_sum / slope_weight).clamp(0.05, 4.0)
    } else {
        1.0
    };
    let (mut mass, mut center_x, mut center_y, mut xx, mut yy, mut xy) =
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &sample) in samples.iter().enumerate() {
        if !antialiased(sample) {
            continue;
        }
        let w = weights[i];
        let delta = (threshold - sample) / slope;
        let (x, y) = contour_xy(i);
        let (px, py) = (x as f64 + nx * delta, y as f64 + ny * delta);
        let (dx, dy) = (px - center_x, py - center_y);
        mass += w;
        center_x += dx * w / mass;
        center_y += dy * w / mass;
        xx += w * dx * (px - center_x);
        yy += w * dy * (py - center_y);
        xy += w * dx * (py - center_y);
    }
    let trace = xx + yy;
    let det = xx * yy - xy * xy;
    let minor = trace * 0.5 - (trace * trace * 0.25 - det).max(0.0).sqrt();
    let (mut normal_x, mut normal_y) = (xy, minor - xx);
    if normal_x.abs() + normal_y.abs() < 1e-12 {
        (normal_x, normal_y) = (minor - yy, xy);
    }
    let length = (normal_x * normal_x + normal_y * normal_y).sqrt();
    if length < 1e-12 {
        return None;
    }
    normal_x /= length;
    normal_y /= length;
    if normal_x * nx + normal_y * ny < 0.0 {
        (normal_x, normal_y) = (-normal_x, -normal_y);
    }
    Some(Contour {
        center_x,
        center_y,
        normal_x,
        normal_y,
        confidence: clamp01((0.15 - (minor.max(0.0) / mass).sqrt()) / 0.1),
    })
}

fn refine_contour_distances(
    field: &mut [f32],
    sites: &[i32],
    levels: &[f32],
    ctx: &Context,
    threshold: f64,
    to_shape: bool,
    limit: f64,
) {
    let (width, height) = (ctx.width, ctx.height);
    let (wrap_x, wrap_y) = (ctx.wrap_x, ctx.wrap_y);
    let weights = std::array::from_fn(|i| {
        let (x, y) = contour_xy(i);
        (-((x * x + y * y) as f64) / 4.5).exp()
    });
    let level = if to_shape { 1.0 - threshold } else { threshold };
    let shortest = |d: f64, n: f64, wrap| {
        if wrap && d > n / 2.0 {
            d - n
        } else if wrap && d < -n / 2.0 {
            d + n
        } else {
            d
        }
    };
    let fit = |sx: usize, sy: usize| {
        let (mut gx, mut gy) = (0.0, 0.0);
        let samples = std::array::from_fn(|i| {
            let (x, y) = contour_xy(i);
            let (a, b) = (sx as isize + x, sy as isize + y);
            let sample =
                f64::from(levels[address(b, height, wrap_y) * width + address(a, width, wrap_x)]);
            let v = if to_shape { 1.0 - sample } else { sample };
            gx += v * x as f64 * weights[i];
            gy += v * y as f64 * weights[i];
            let valid = (wrap_x || (0..width as isize).contains(&a))
                && (wrap_y || (0..height as isize).contains(&b));
            if valid {
                v
            } else {
                -1.0
            }
        });
        let magnitude = (gx * gx + gy * gy).sqrt();
        if magnitude < 1e-6 {
            return None;
        }
        let initial = contour_line(&samples, &weights, level, gx / magnitude, gy / magnitude)?;
        contour_line(
            &samples,
            &weights,
            level,
            initial.normal_x,
            initial.normal_y,
        )
        .filter(|line| line.confidence != 0.0)
    };
    let mut lines = HashMap::new();
    for (i, value) in field.iter_mut().enumerate() {
        let original = f64::from(*value);
        if sites[i] < 0 || original <= 0.0 || original > limit {
            continue;
        }
        let site = sites[i] as usize;
        let (sx, sy) = (site % width, site / width);
        let line = if let Some(line) = lines.get(&site) {
            *line
        } else {
            let line = fit(sx, sy);
            if lines.len() < 65_536 {
                lines.insert(site, line);
            }
            line
        };
        let Some(line) = line else { continue };
        let dx = shortest(
            (i % width) as f64 - (sx as f64 + line.center_x),
            width as f64,
            wrap_x,
        );
        let dy = shortest(
            (i / width) as f64 - (sy as f64 + line.center_y),
            height as f64,
            wrap_y,
        );
        let corrected =
            (dx * line.normal_x + dy * line.normal_y + 0.5).clamp(original - 1.5, original + 0.5);
        *value = (original + (corrected - original) * line.confidence).max(0.0) as f32;
    }
}

pub(super) fn distance(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (width, height) = (ctx.width, ctx.height);
    let threshold = num(p, "threshold", 0.5);
    let levels: Vec<_> = (0..width * height)
        .map(|i| luminance(src, i) as f32)
        .collect();
    let mask: Vec<_> = levels.iter().map(|&v| f64::from(v) > threshold).collect();
    let aa = levels.iter().any(|&v| antialiased(f64::from(v)));
    let scale = (num(p, "dist", num(p, "scale", 10.0) / width as f64) * width as f64).max(1.0);
    let curve = num(p, "curve", 1.0);
    let side = string(p, "side", "inner");
    let reach = (scale.ceil() + 2.0) as usize;
    let field = |to_shape| {
        let mut sites = vec![-1; if aa { levels.len() } else { 0 }];
        let mut d = inside_distance(
            &mask,
            width,
            height,
            (ctx.wrap_x, ctx.wrap_y),
            reach,
            to_shape,
            aa.then_some(&mut sites),
        );
        if aa {
            refine_contour_distances(
                &mut d,
                &sites,
                &levels,
                ctx,
                threshold,
                to_shape,
                scale + 1.5,
            );
        }
        d
    };
    let inside = (side != "outer").then(|| field(false));
    let outside = (side != "inner").then(|| field(true));
    let glow_output = string(p, "output", "depth") == "glow";
    render(ctx, true, |_, _, x, y| {
        let i = y * width + x;
        let depth = inside
            .as_ref()
            .map_or(0.0_f32, |d| d[i])
            .max(outside.as_ref().map_or(0.0, |d| d[i]));
        let glow = fround(clamp01(1.0 - f64::from(depth) / scale).powf(curve));
        gray(if glow_output { glow } else { 1.0 - glow })
    })
}

pub(super) fn outline(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (width, height) = (ctx.width, ctx.height);
    let threshold = num(p, "threshold", 0.5);
    let alpha = string(p, "source", "luma") == "alpha";
    let mask: Vec<_> = (0..width * height)
        .map(|i| {
            let v = if !src.gray && alpha {
                f64::from(src.pixels[i][3])
            } else {
                luminance(src, i)
            };
            v >= threshold
        })
        .collect();
    let thickness = (num(p, "width", 0.008) * width as f64).max(0.0);
    let size = thickness.max(1.5);
    let gain = (thickness / size).min(1.0);
    let softness = 1.5 + num(p, "soft", 0.0).max(0.0) * size;
    let side = string(p, "side", "outer");
    let reach = (size.ceil() + 3.0) as usize;
    let wrap = input_wrap(ctx, 0);
    let inside =
        (side != "outer").then(|| inside_distance(&mask, width, height, wrap, reach, false, None));
    let outside =
        (side != "inner").then(|| inside_distance(&mask, width, height, wrap, reach, true, None));
    let fill = if truthy(&p["keepFill"]) {
        num(p, "fillTone", 0.5)
    } else {
        0.0
    };
    render(ctx, true, |_, _, x, y| {
        let i = y * width + x;
        let field = if mask[i] { &inside } else { &outside };
        let depth = field.as_ref().map_or(0.0, |d| f64::from(d[i]));
        let line = if depth > 0.0 {
            clamp01((size - depth + 1.0) / softness) * gain
        } else {
            0.0
        };
        gray(line.max(if mask[i] { fill } else { 0.0 }))
    })
}

fn local_peak(distances: &[f32], ctx: &Context) -> Raster {
    let (width, height) = (ctx.width, ctx.height);
    let mut peak = distances.to_vec();
    for pass in 0..8 {
        let reverse = pass % 2 == 1;
        for j in 0..height {
            let y = if reverse { height - 1 - j } else { j };
            for k in 0..width {
                let x = if reverse { width - 1 - k } else { k };
                let i = y * width + x;
                if k != 0 {
                    let left = if reverse { i + 1 } else { i - 1 };
                    if distances[left] >= distances[i] {
                        peak[i] = peak[i].max(peak[left]);
                    }
                }
                if j != 0 {
                    let above = if reverse { i + width } else { i - width };
                    if distances[above] >= distances[i] {
                        peak[i] = peak[i].max(peak[above]);
                    }
                }
            }
        }
    }
    let mut raster = Raster::new(width, height, true);
    for (p, peak) in raster.pixels.iter_mut().zip(peak) {
        p[0] = peak;
    }
    blur_image(
        &raster,
        ctx,
        (false, false),
        (width.min(height) as f64 * 0.012).max(1.5),
    )
}

fn overlay(masks: &[(f64, [f64; 4])], mut pixel: [f64; 4]) -> [f64; 4] {
    for &(coverage, paint) in masks {
        if coverage <= 0.0 {
            continue;
        }
        for c in 0..3 {
            pixel[c] = paint[c] * coverage + pixel[c] * (1.0 - coverage);
        }
        pixel[3] = coverage + pixel[3] * (1.0 - coverage);
    }
    pixel
}

fn unpremultiply([r, g, b, a]: [f64; 4]) -> [f64; 4] {
    if a > 1e-6 {
        [r / a, g / a, b / a, a]
    } else {
        [0.0, 0.0, 0.0, a]
    }
}

pub(super) fn colorize(p: &Value, ins: [Option<&Raster>; 3], ctx: &Context) -> Raster {
    let mode = string(p, "mode", "auto");
    let paint = |key, fallback| {
        let text = string(p, key, fallback);
        parse_color(if text.is_empty() { fallback } else { text })
    };
    let core = paint("core", "#ffe14d");
    let body = paint("body", "#ff5500");
    let edge = paint("edge", "#b3001b");
    let edge_over = p["edgeOver"].as_bool() != Some(false);
    if mode == "masks" {
        let order = if edge_over { [1, 0, 2] } else { [2, 1, 0] };
        let paints = [core, body, edge];
        let body_base = truthy(&p["bodyColorOnly"]) && ins[1].is_some();
        return render(ctx, false, |_, _, x, y| {
            let at = y * ctx.width + x;
            let masks = ins.map(|src| clamp01(gray_at(src, at)));
            let layers =
                order.map(|i| (if i == 1 && body_base { 0.0 } else { masks[i] }, paints[i]));
            let background = if body_base {
                [
                    body[0] * masks[1],
                    body[1] * masks[1],
                    body[2] * masks[1],
                    1.0,
                ]
            } else {
                [0.0; 4]
            };
            unpremultiply(overlay(&layers, background))
        });
    }

    let Some(shape) = ins[1].or(ins[0]).or(ins[2]) else {
        return Raster::new(ctx.width, ctx.height, false);
    };
    let (width, height) = (ctx.width, ctx.height);
    if mode == "auto" {
        let edge_width = num(p, "edgeWidth", 0.01);
        let edge_at = edge_width * width as f64;
        let core_at = (edge_width + num(p, "bodyWidth", 0.03).max(0.0)) * width as f64;
        let soft = (num(p, "soft", 0.003) * width as f64).max(0.5);
        let relative = string(p, "coreMode", "absolute") == "relative";
        let mask: Vec<_> = (0..width * height)
            .map(|i| luminance(shape, i) > 0.5)
            .collect();
        let reach = if relative {
            width.max(height)
        } else {
            ((edge_at.max(core_at) + soft).ceil() + 2.0) as usize
        };
        let distance = inside_distance(
            &mask,
            width,
            height,
            (ctx.wrap_x, ctx.wrap_y),
            reach,
            false,
            None,
        );
        let peaks = relative.then(|| local_peak(&distance, ctx));
        let ratio = clamp01(num(p, "coreRatio", 0.5));
        return render(ctx, false, |_, _, x, y| {
            let i = y * width + x;
            let m = clamp01(luminance(shape, i));
            if m <= 0.0 {
                return [0.0; 4];
            }
            let threshold = peaks
                .as_ref()
                .map_or(core_at, |p| f64::from(p.pixels[i][0]) * ratio);
            let e = 1.0
                - smooth(
                    (f64::from(distance[i]) - (edge_at - soft))
                        / ((edge_at + soft) - (edge_at - soft)),
                );
            let c = smooth(
                (f64::from(distance[i]) - (threshold - soft))
                    / ((threshold + soft) - (threshold - soft)),
            );
            let core_layer = (fround(c * m), core);
            let edge_layer = (fround(e * m), edge);
            let body_layer = (m, body);
            let layers = if edge_over {
                [body_layer, core_layer, edge_layer]
            } else {
                [edge_layer, body_layer, core_layer]
            };
            let pixel = overlay(&layers, [0.0; 4]);
            if pixel[3] > 1e-6 && edge_over && m < 1.0 {
                let [r, g, b, _] = overlay(
                    &[(fround(c), core), (fround(e), edge)],
                    [body[0], body[1], body[2], 1.0],
                );
                return [r, g, b, pixel[3]];
            }
            unpremultiply(pixel)
        });
    }

    let tint = parse_color(string(p, "color", string(p, "tint", "#ffffff")));
    render(ctx, false, |_, _, x, y| {
        let i = y * width + x;
        let m = luminance(shape, i);
        [
            tint[0] * m,
            tint[1] * m,
            tint[2] * m,
            ins[0].map_or(0.0, |src| f64::from(src.pixels[i][3])) * tint[3],
        ]
    })
}
