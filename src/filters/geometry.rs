use std::collections::HashMap;

use super::*;

fn edge_mode<'a>(p: &'a Value, key: &str, default: &'a str, ctx: &'a Context) -> &'a str {
    let edge = string(p, key, default);
    if edge == "graph" {
        &ctx.auto_boundary
    } else {
        edge
    }
}

fn edges<'a>(p: &'a Value, ctx: &'a Context) -> (&'a str, &'a str) {
    let edge = edge_mode(p, "boundary", "transparent", ctx);
    let on_axis = |wrap: bool| {
        if edge != "graph" {
            edge
        } else if wrap {
            "repeat"
        } else {
            "clamp"
        }
    };
    (on_axis(ctx.auto_wrap_x), on_axis(ctx.auto_wrap_y))
}

pub(super) fn transform(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (ex, ey) = edges(p, ctx);
    let scale = |v: f64| {
        if v.abs() < 0.0001 {
            if v < 0.0 {
                -0.0001
            } else {
                0.0001
            }
        } else {
            v
        }
    };
    let sx = if p["sx"].is_null() {
        1.0
    } else {
        num(p, "sx", 1.0)
    };
    let sy = num(p, "sy", 0.0);
    let sy = scale(if sy > 0.0 { sy } else { sx });
    let sx = scale(sx);
    let (s, c) = (-num(p, "rot", 0.0) * PI / 180.0).sin_cos();
    let (px, py) = (num(p, "px", 0.0), -num(p, "py", 0.0));
    let (ox, oy) = (num(p, "ox", 0.0), -num(p, "oy", 0.0));
    let (flip_x, flip_y) = (truthy(&p["flipX"]), truthy(&p["flipY"]));
    let (w, h) = (ctx.width as f64, ctx.height as f64);
    let taps = |footprint: f64| (footprint + 0.5).floor().clamp(1.0, 16.0) as usize;
    let nx = taps((c / sx).hypot(((s / sy) * h) / w));
    let ny = taps(((-s / sx) * w / h).hypot(c / sy));
    let samples = (nx * ny) as f64;
    let mut out = Raster::new(ctx.width, ctx.height, src.gray);
    let premultiplied;
    let data = if src.gray {
        &src.pixels
    } else {
        premultiplied = src
            .pixels
            .iter()
            .map(|&[r, g, b, a]| [r * a, g * a, b * a, a])
            .collect();
        &premultiplied
    };
    let address_edge = |n: isize, size, mode| {
        if (0..size as isize).contains(&n) {
            Some(n as usize)
        } else if matches!(mode, "repeat" | "clamp") {
            Some(address(n, size, mode == "repeat"))
        } else {
            None
        }
    };
    let at = |x: Option<usize>, y: Option<usize>| match (x, y) {
        (Some(x), Some(y)) => data[y * src.width + x].map(f64::from),
        _ => [0.0; 4],
    };
    let channels = if src.gray { 1 } else { 4 };
    for y in 0..ctx.height {
        for x in 0..ctx.width {
            let mut total = [0.0; 4];
            for j in 0..ny {
                for i in 0..nx {
                    let u = (x as f64 + (i as f64 + 0.5) / nx as f64) / w - 0.5 - ox - px;
                    let v = (y as f64 + (j as f64 + 0.5) / ny as f64) / h - 0.5 - oy - py;
                    let a = (u * c - v * s) / sx + 0.5 + px;
                    let b = (u * s + v * c) / sy + 0.5 + py;
                    let a = if flip_x { 2.0 * (0.5 + px) - a } else { a };
                    let b = if flip_y { 2.0 * (0.5 + py) - b } else { b };
                    let tx = a * src.width as f64 - 0.5;
                    let ty = b * src.height as f64 - 0.5;
                    let (ix, iy) = (tx.floor(), ty.floor());
                    let (fx, fy) = (tx - ix, ty - iy);
                    let (l, r) = (
                        address_edge(ix as isize, src.width, ex),
                        address_edge((ix as isize).saturating_add(1), src.width, ex),
                    );
                    let (t, b) = (
                        address_edge(iy as isize, src.height, ey),
                        address_edge((iy as isize).saturating_add(1), src.height, ey),
                    );
                    let (tl, tr, bl, br) = (at(l, t), at(r, t), at(l, b), at(r, b));
                    for c in 0..channels {
                        let top = tl[c] + (tr[c] - tl[c]) * fx;
                        let bottom = bl[c] + (br[c] - bl[c]) * fx;
                        total[c] += top + (bottom - top) * fy;
                    }
                }
            }
            let to = &mut out.pixels[y * ctx.width + x];
            if src.gray {
                *to = gray(total[0] / samples).map(|x| x as f32);
            } else {
                let alpha = fround(total[3] / samples);
                for c in 0..3 {
                    to[c] = if alpha > 0.0 {
                        clamp01(fround(total[c] / samples) / alpha)
                    } else {
                        0.0
                    } as f32;
                }
                to[3] = alpha as f32;
            }
        }
    }
    out
}

fn axis_weights(size: usize, count: usize, invert: bool) -> Vec<[(usize, f64); 4]> {
    (0..size)
        .map(|i| {
            let uv = (i as f64 + 0.5) / size as f64;
            let p = (if invert { 1.0 - uv } else { uv }) * (count - 1) as f64;
            let base = p.floor();
            let t = p - base;
            let t2 = t * t;
            let t3 = t2 * t;
            let weights = [
                (-t + 2.0 * t2 - t3) / 2.0,
                1.0 + (-5.0 * t2 + 3.0 * t3) / 2.0,
                (t + 4.0 * t2 - 3.0 * t3) / 2.0,
                (-t2 + t3) / 2.0,
            ];
            std::array::from_fn(|k| {
                (
                    (base as isize + k as isize - 1).clamp(0, count as isize - 1) as usize,
                    weights[k],
                )
            })
        })
        .collect()
}

pub(super) fn mesh_warp(p: &Value, src: &Raster, ctx: &Context) -> Result<Raster, String> {
    ctx.warn("Mesh Warp interpolation may differ at fractional boundaries.");
    let cols = if p["count"].is_null() {
        4
    } else {
        round(num(p, "count", 4.0)).clamp(2.0, 10.0) as usize
    };
    let count_y = num(p, "countY", 0.0);
    let rows = if count_y != 0.0 {
        round(count_y).clamp(2.0, 10.0) as usize
    } else {
        cols
    };
    let strength = if p["strength"].is_null() {
        1.0
    } else {
        num(p, "strength", 1.0)
    };
    if !truthy(&p["grid"]) || strength == 0.0 {
        return Ok(src.clone());
    }
    let grid = p["grid"].as_str().ok_or("Invalid mesh control grid.")?;
    let cells = grid.split(';');
    if cells.clone().count() != cols * rows {
        return Err("Mesh dimensions do not match its control grid.".into());
    }
    let poses = cells.clone().next().unwrap().split(':').count();
    let parse_point = |pair: &str| -> Option<[f64; 2]> {
        let mut values = pair.split(',');
        let parse_coord = |s: &str| {
            if s.trim().is_empty() {
                Some(0.0)
            } else {
                s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
            }
        };
        let point = [parse_coord(values.next()?)?, parse_coord(values.next()?)?];
        values.next().is_none().then_some(point)
    };
    let key_times = string(p, "keyTimes", "");
    let parsed = key_times
        .split(',')
        .map(|x| x.trim().parse::<f64>().ok())
        .collect::<Option<Vec<_>>>();
    let times = parsed
        .filter(|v| {
            v.len() == poses
                && v.iter().all(|x| (0.0..=1.0).contains(x))
                && v.windows(2).all(|x| x[0] < x[1])
        })
        .unwrap_or_else(|| {
            (0..poses)
                .map(|i| {
                    if poses == 1 {
                        0.0
                    } else {
                        i as f64 / (poses - 1) as f64
                    }
                })
                .collect()
        });
    let t = clamp01(num(p, "t", 0.0));
    let last = times.partition_point(|&time| t > time).min(poses - 1);
    let first = last.saturating_sub(1);
    let f = if times[last] > times[first] {
        clamp01((t - times[first]) / (times[last] - times[first]))
    } else {
        0.0
    };
    let mut offsets = Vec::with_capacity(cols * rows);
    for cell in cells {
        let pairs = cell.split(':');
        if pairs.clone().count() != poses {
            return Err("Invalid mesh control point.".into());
        }
        let (mut a, mut b) = ([0.0; 2], [0.0; 2]);
        for (index, pair) in pairs.enumerate() {
            let point = parse_point(pair).ok_or("Invalid mesh control point.")?;
            if index == first {
                a = point;
            }
            if index == last {
                b = point;
            }
        }
        offsets.push(std::array::from_fn(|i| {
            (a[i] + (b[i] - a[i]) * f) * strength
        }));
    }
    if offsets.iter().all(|&offset| offset == [0.0, 0.0]) {
        return Ok(src.clone());
    }
    let (ex, ey) = edges(p, ctx);
    let xs = axis_weights(ctx.width, cols, false);
    let ys = axis_weights(ctx.height, rows, true);
    let mut out = Raster::new(ctx.width, ctx.height, src.gray);
    let mut row = vec![[0.0; 2]; cols];
    for (y, y_weights) in ys.iter().enumerate() {
        for (x, dst) in row.iter_mut().enumerate() {
            *dst = [0.0, 0.0];
            for &(j, weight) in y_weights {
                let offset = offsets[j * cols + x];
                dst[0] += offset[0] * weight;
                dst[1] += offset[1] * weight;
            }
        }
        for (x, x_weights) in xs.iter().enumerate() {
            let (mut dx, mut dy) = (0.0, 0.0);
            for &(i, weight) in x_weights {
                dx += row[i][0] * weight;
                dy += row[i][1] * weight;
            }
            out.pixels[y * ctx.width + x] = src
                .sample_rgba(
                    (x as f64 + 0.5) / ctx.width as f64 - dx,
                    (y as f64 + 0.5) / ctx.height as f64 + dy,
                    ex,
                    ey,
                )
                .map(|v| v as f32);
        }
    }
    Ok(out)
}

pub(super) fn swirl(p: &Value, src: &Raster, mask: Option<&Raster>, ctx: &Context) -> Raster {
    let amount = num(p, "amount", num(p, "intensity", 160.0)) * PI / 180.0;
    let (cx, cy) = (num(p, "cx", 0.0), -num(p, "cy", 0.0));
    let radius = num(p, "radius", 0.7).max(1e-9);
    color_through(src, ctx, |plane| {
        let read = scalar_sampler(plane, input_wrap(ctx, 0), false);
        render(ctx, true, |u, v, x, y| {
            let (dx, dy) = (u - 0.5 - cx, v - 0.5 - cy);
            let falloff = clamp01(1.0 - 2.0 * (dx * dx + dy * dy).sqrt() / radius);
            let mask = mask.map_or(1.0, |r| clamp01(luminance(r, y * ctx.width + x)));
            let (s, c) = (amount * falloff * falloff * mask).sin_cos();
            let sx = dx * c - dy * s + 0.5 + cx;
            let sy = dx * s + dy * c + 0.5 + cy;
            gray(read(
                sx * ctx.width as f64 - 0.5,
                sy * ctx.height as f64 - 0.5,
            ))
        })
    })
}

pub(super) fn radial_mirror(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    // Match the JavaScript renderer’s angle rounding before resampling straight RGBA.
    use ferrigura_jsmath::node::{atan2, cos, sin};

    let step = TAU / num(p, "segments", num(p, "count", 3.0)).trunc().max(1.0);
    let rot = num(p, "rot", 0.0) * PI / 180.0;
    let mirror = p["mirror"].as_bool() != Some(false);
    color_through(src, ctx, |plane| {
        let read = scalar_sampler(plane, input_wrap(ctx, 0), false);
        render(ctx, true, |u, v, _, _| {
            let (dx, dy) = (u - 0.5, v - 0.5);
            let radius = (dx * dx + dy * dy).sqrt();
            let angle = atan2(dy, dx) - rot;
            let local = angle - step * (angle / step).floor();
            let folded = rot
                + if mirror {
                    local.min(step - local)
                } else {
                    local
                };
            gray(read(
                (0.5 + cos(folded) * radius) * ctx.width as f64 - 0.5,
                (0.5 + sin(folded) * radius) * ctx.height as f64 - 0.5,
            ))
        })
    })
}

pub(super) fn polar(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let turn = (90.0 - num(p, "rot", 0.0)) * PI / 180.0;
    let repeats = num(p, "repeat", 1.0).max(1.0);
    let outer = num(p, "rOuter", 1.0);
    let span = num(p, "rInner", 0.0) - outer;
    let radial = if span.abs() < 1e-4 { -1e-4 } else { span };
    let unwrap = string(p, "mode", "wrap") == "unwrap";
    let outside = edge_mode(p, "outside", "clamp", ctx);
    let (w, h) = (ctx.width as f64, ctx.height as f64);
    color_through(src, ctx, |plane| {
        let read = scalar_sampler(
            plane,
            if unwrap {
                input_wrap(ctx, 0)
            } else {
                (true, false)
            },
            false,
        );
        render(ctx, true, |u, v, _, _| {
            if unwrap {
                let a = u * repeats * PI * 2.0 + turn;
                let r = (outer + v * radial) / 2.0;
                return gray(read(
                    (0.5 + a.cos() * r) * w - 0.5,
                    (0.5 + a.sin() * r) * h - 0.5,
                ));
            }
            let (x, y) = (u - 0.5, v - 0.5);
            let angle = y.atan2(x) + turn;
            let a = (angle / TAU + 0.5) * repeats;
            let r = (2.0 * (x * x + y * y).sqrt() - outer) / radial;
            let coverage = if outside == "transparent" {
                clamp01(r.min(1.0 - r) * radial.abs() * w / 2.0 + 0.5)
            } else {
                1.0
            };
            gray(if coverage > 0.0 {
                read(a * w - 0.5, clamp01(r) * h - 0.5) * coverage
            } else {
                0.0
            })
        })
    })
}

pub(super) fn distort(
    p: &Value,
    src: &Raster,
    field: Option<&Raster>,
    ctx: &Context,
    multi: bool,
) -> Result<Raster, String> {
    let generated;
    let field = if let Some(field) = field {
        field
    } else {
        generated = crate::generators::generate(
            "perlin",
            &json!({
                "mode": "fbm", "scale": num(p, "scale", 4.0), "scaleY": num(p, "scaleY", 0.0),
                "seed": num(p, "seed", 3.0), "octaves": num(p, "octaves", 5.0),
                "gain": num(p, "gain", 0.5), "fullRange": false
            }),
            &[],
            ctx,
        )?
        .ok_or("Perlin generator is unavailable.")?;
        &generated
    };
    let w = ctx.width as f64;
    let intensity = num(
        p,
        "intensity",
        num(p, "amount", if multi { 2.5 } else { 3.0 }),
    );
    let angle = num(p, "angle", if multi { 0.0 } else { -90.0 }) * PI / 180.0;
    let input_boundary = input_wrap(ctx, 0);
    let field_boundary = input_wrap(ctx, 1);
    let radius = intensity * w / 24.0;
    if multi {
        let dirs = num(p, "dirs", 4.0).trunc().clamp(1.0, 64.0) as usize;
        let mode = string(p, "mode", "max");
        if !matches!(mode, "min" | "max" | "avg") {
            ctx.warn("The selected multi-warp mode uses averaging.");
        }
        let directions: Vec<_> = (0..dirs)
            .map(|i| {
                const FULL_TURN: f64 = 6_283_185_307.0 / 1_000_000_000.0;
                let a = angle + i as f64 * FULL_TURN / dirs as f64;
                (fround(a.cos()), fround(a.sin()))
            })
            .collect();
        if intensity <= 0.001 {
            return Ok(if src.gray {
                src.clone()
            } else {
                render(ctx, true, |_, _, x, y| {
                    gray(luminance(src, y * ctx.width + x))
                })
            });
        }
        let read = scalar_sampler(src, input_boundary, false);
        return Ok(render(ctx, true, |_, _, x, y| {
            let strength = luminance(field, y * ctx.width + x) * radius;
            let mut combined = match mode {
                "min" => f64::INFINITY,
                "max" => f64::NEG_INFINITY,
                _ => 0.0,
            };
            for &(dx, dy) in &directions {
                let v = read(x as f64 + dx * strength, y as f64 + dy * strength);
                combined = match mode {
                    "min" => combined.min(v),
                    "max" => combined.max(v),
                    _ => combined + v,
                };
            }
            gray(if matches!(mode, "min" | "max") {
                combined
            } else {
                combined / dirs as f64
            })
        }));
    }
    let mode = string(p, "mode", "grad");
    if !matches!(mode, "dir" | "grad") {
        ctx.warn("The selected warp mode uses directional displacement.");
    }
    let (s, c) = angle.sin_cos();
    let gain = intensity * w * w / 1000.0;
    let level = |x, y| {
        luminance(
            field,
            address(y, ctx.height, field_boundary.1) * ctx.width
                + address(x, ctx.width, field_boundary.0),
        )
    };
    Ok(color_through(src, ctx, |plane| {
        if intensity <= 0.001 {
            return plane.clone();
        }
        let read = scalar_sampler(plane, input_boundary, false);
        render(ctx, true, |_, _, x, y| {
            let (a, b) = (x as isize, y as isize);
            let (dx, dy) = if mode == "grad" {
                (
                    0.5 * (level(a + 1, b) - level(a - 1, b)) * gain,
                    0.5 * (level(a, b + 1) - level(a, b - 1)) * gain,
                )
            } else {
                let strength = (level(a, b) - 0.5) * 2.0 * radius;
                (c * strength, s * strength)
            };
            gray(read(x as f64 + dx, y as f64 + dy))
        })
    }))
}

pub(super) fn halftone(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (w, h) = (ctx.width as f64, ctx.height as f64);
    let line = string(p, "pattern", "dot") == "line";
    let count = num(p, "count", 20.0).clamp(2.0, 1024.0);
    let scale = num(p, "scale", num(p, "size", 1.3)) / 2.0;
    let (sin, cos) = (num(p, "angle", 45.0) * PI / 180.0).sin_cos();
    let edge = (0.02 + num(p, "soft", 0.08) * 0.5).max(1e-6);
    let reach = scale + edge / 2.0;
    let pixel = count / w.max(h);
    let read = scalar_sampler(src, input_wrap(ctx, 0), false);
    let cover = |r, d| clamp01((r - d) / edge + 0.5) * clamp01(r / (edge * 0.5));
    let light = |x: f64, y: f64| {
        let (x, y) = (x / count, y / count);
        clamp01(read(
            (x * cos + y * sin + 0.5) * w - 0.5,
            (-x * sin + y * cos + 0.5) * h - 0.5,
        ))
    };
    let mut cells = HashMap::new();
    let adjacent = if reach > 0.5 { 1 } else { 0 };
    render(ctx, true, |u, v, _, _| {
        let x = ((u - 0.5) * cos - (v - 0.5) * sin) * count;
        let y = ((u - 0.5) * sin + (v - 0.5) * cos) * count;
        let (cx, cy) = (x.floor() as i32, y.floor() as i32);
        let mut best: f64 = 0.0;
        for dy in -adjacent..=adjacent {
            let row = f64::from(cy + dy) + 0.5;
            if line {
                let distance = (y - row).abs();
                if distance >= reach {
                    continue;
                }
                let total: f64 = (0..4)
                    .map(|k| {
                        cover(
                            scale * light(x + ((f64::from(k) + 0.5) / 4.0 - 0.5) * pixel, row),
                            distance,
                        )
                    })
                    .sum();
                best = best.max(total / 4.0);
                continue;
            }
            for dx in -adjacent..=adjacent {
                let col = f64::from(cx + dx) + 0.5;
                let (a, b) = (x - col, y - row);
                let d = (a * a + b * b).sqrt();
                if d >= reach {
                    continue;
                }
                let radius = *cells
                    .entry((cx + dx, cy + dy))
                    .or_insert_with(|| scale * light(col, row).sqrt());
                best = best.max(cover(radius, d));
            }
        }
        gray(best)
    })
}

pub(super) fn cross_profile(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let vertical = string(p, "axis", "h") == "v";
    let (along, across) = if vertical {
        (ctx.height, ctx.width)
    } else {
        (ctx.width, ctx.height)
    };
    let row =
        round(num(p, "row", 0.5) * (across - 1) as f64).clamp(0.0, (across - 1) as f64) as usize;
    let scale = num(p, "scale", 1.0);
    let base = num(p, "base", 0.0);
    let profile: Vec<_> = (0..along)
        .map(|i| {
            fround(clamp01(
                base + scale
                    * luminance(
                        src,
                        if vertical {
                            i * ctx.width + row
                        } else {
                            row * ctx.width + i
                        },
                    ),
            ))
        })
        .collect();
    let across = across as f64;
    let feather = num(p, "soft", 1.5) * across / 256.0;
    let half_width = num(p, "lineW", 3.0) * across / 512.0;
    let radius = ((half_width + feather / 2.0).ceil() + 1.0) as isize;
    let slope = across / feather.max(0.5);
    let style = string(p, "style", "solid");
    let flip = truthy(&p["flip"]);
    render(ctx, true, |u, v, x, y| {
        let i = if vertical { y } else { x };
        let mut height = if vertical { u } else { 1.0 - v };
        if flip {
            height = 1.0 - height;
        }
        if style != "line" {
            let fill = clamp01((profile[i] - height) * slope + 0.5);
            if style == "solid" {
                return gray(fill);
            }
            let t = if profile[i] > 1e-4 {
                clamp01(height / profile[i])
            } else {
                0.0
            };
            return gray(
                fill * if style == "gmirror" {
                    1.0 - (2.0 * t - 1.0).abs()
                } else {
                    t
                },
            );
        }
        let across_pixel = height * across;
        let mut nearest = if along == 1 {
            (profile[0] * across - across_pixel).abs()
        } else {
            f64::INFINITY
        };
        for j in 0.max((i as isize).saturating_sub(radius).saturating_sub(1))
            ..=(along as isize - 2).min((i as isize).saturating_add(radius))
        {
            let y0 = profile[j as usize] * across;
            let dy = profile[j as usize + 1] * across - y0;
            let t = clamp01(((i as isize - j) as f64 + (across_pixel - y0) * dy) / (1.0 + dy * dy));
            let (px, py) = (j as f64 + t - i as f64, y0 + dy * t - across_pixel);
            nearest = nearest.min((px * px + py * py).sqrt());
        }
        gray((half_width + feather * 0.5 - nearest) / feather.max(0.25))
    })
}

pub(super) fn shatter(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (width, height) = (ctx.width as f64, ctx.height as f64);
    let count = num(p, "cells", num(p, "count", 6.0))
        .trunc()
        .clamp(2.0, 24.0) as usize;
    let count_f = count as f64;
    let burst = num(p, "burst", num(p, "amount", 0.0));
    let spin = num(p, "spin", 0.0) * PI / 180.0;
    let gap = num(p, "gap", 0.004).max(0.0);
    let seed = num(p, "seed", 7.0);
    let brightness = num(p, "briRand", 0.0);
    let pixel = 1.0 / width.min(height);
    let (cx, cy) = (0.5 + num(p, "cx", 0.0), 0.5 - num(p, "cy", 0.0));
    let read = scalar_sampler(src, (false, false), false);
    let random = |x, y, delta: f64| {
        lattice_random(
            x as i32,
            y as i32,
            (seed + delta).trunc().rem_euclid(4_294_967_296.0) as u32 as i32,
        )
    };
    let cells: Vec<_> = (0..count * count)
        .map(|id| {
            let (col, row) = (id % count, id / count);
            (
                (col as f64 + 0.12 + 0.76 * random(col, row, 0.0)) / count_f,
                (row as f64 + 0.12 + 0.76 * random(col, row, 53.0)) / count_f,
            )
        })
        .collect();
    let neighborhoods: Vec<Vec<_>> = (0..cells.len())
        .map(|id| {
            let (col, row) = (id % count, id / count);
            (row.saturating_sub(1)..=(count - 1).min(row + 1))
                .flat_map(|y| {
                    (col.saturating_sub(1)..=(count - 1).min(col + 1)).map(move |x| y * count + x)
                })
                .collect()
        })
        .collect();
    let distance2 = |(cx, cy): (f64, f64), x: f64, y: f64| (x - cx).powi(2) + (y - cy).powi(2);
    let mut reach: Vec<f64> = vec![0.0; cells.len()];
    for y in 0..ctx.height {
        for x in 0..ctx.width {
            let (u, v) = ((x as f64 + 0.5) / width, (y as f64 + 0.5) / height);
            let (mut first, mut second, mut owner) = (f64::INFINITY, f64::INFINITY, 0);
            let neighbors = &neighborhoods[(v * count_f) as usize * count + (u * count_f) as usize];
            for &id in neighbors {
                let d = distance2(cells[id], u, v);
                if d < first {
                    second = first;
                    first = d;
                    owner = id;
                } else if d < second {
                    second = d;
                }
            }
            if second.sqrt() - first.sqrt() >= gap {
                reach[owner] = reach[owner].max(first);
            }
        }
    }
    let mut total = vec![0.0; ctx.width * ctx.height];
    let mut coverage: Vec<f64> = vec![0.0; total.len()];
    for (id, &(x0, y0)) in cells.iter().enumerate() {
        let (mut dx, mut dy) = (x0 - cx, y0 - cy);
        let mut length = (dx * dx + dy * dy).sqrt();
        if length < 1e-6 {
            (dx, dy, length) = (0.0, -1.0, 1.0);
        }
        let displacement = burst * (0.6 + 0.8 * random(id, 7, 101.0));
        let (tx, ty) = (dx / length * displacement, dy / length * displacement);
        let rotation = spin * (random(id, 19, 149.0) - 0.5) * 2.0 * (burst / 0.5).min(1.0);
        let (s, c) = rotation.sin_cos();
        let gain = 1.0 - brightness * random(id, 31, 197.0);
        let half = reach[id].sqrt() + pixel;
        let x_min = ((x0 + tx - half) * width).floor().max(0.0) as isize;
        let x_max = ((x0 + tx + half) * width).ceil().min(width - 1.0) as isize;
        let y_min = ((y0 + ty - half) * height).floor().max(0.0) as isize;
        let y_max = ((y0 + ty + half) * height).ceil().min(height - 1.0) as isize;
        let bisectors: Vec<_> = neighborhoods[id]
            .iter()
            .copied()
            .filter(|&i| i != id)
            .map(|i| {
                let pt = cells[i];
                (pt, 2.0 * distance2(pt, x0, y0).sqrt().max(1e-9))
            })
            .collect();
        for y in y_min..=y_max {
            for x in x_min..=x_max {
                let a = (x as f64 + 0.5) / width - tx - x0;
                let b = (y as f64 + 0.5) / height - ty - y0;
                let (u, v) = (x0 + a * c + b * s, y0 - a * s + b * c);
                if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                    continue;
                }
                let own = distance2(cells[id], u, v);
                let mut edge = f64::INFINITY;
                for &(neighbor, scale) in &bisectors {
                    edge = edge.min((distance2(neighbor, u, v) - own) / scale);
                }
                let opacity = clamp01((edge - gap * 0.5) / pixel + 0.5);
                if opacity == 0.0 {
                    continue;
                }
                let i = y as usize * ctx.width + x as usize;
                total[i] += read(u * width - 0.5, v * height - 0.5) * gain * opacity;
                coverage[i] += opacity;
            }
        }
    }
    render(ctx, true, |_, _, x, y| {
        let i = y * ctx.width + x;
        gray(total[i] / coverage[i].max(1.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_mirror_preserves_rgb_at_sub_byte_alpha() {
        let ctx = Context {
            width: 23,
            height: 23,
            ..Context::default()
        };
        let mut src = Raster::new(ctx.width, ctx.height, false);
        src.pixels[15 * ctx.width + 5] = [1.0, 0.5, 0.25, 1.0];

        let result = radial_mirror(
            &json!({ "rot": 87, "segments": 5, "mirror": false }),
            &src,
            &ctx,
        );

        // The V8 reference samples just above the transparent texel center.
        assert_eq!(
            result.pixels[16 * ctx.width + 5],
            [1.0, 0.5, 0.25, 2.0_f32.powi(-48)]
        );
    }
}
