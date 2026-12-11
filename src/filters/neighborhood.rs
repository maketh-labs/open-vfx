use super::*;

fn downsample(src: &Raster) -> Raster {
    let mut out = Raster::new(src.width / 2, src.height / 2, src.gray);
    let p = &src.pixels;
    for y in 0..out.height {
        for x in 0..out.width {
            let i = 2 * y * src.width + 2 * x;
            out.pixels[y * out.width + x] = std::array::from_fn(|c| {
                ((f64::from(p[i][c])
                    + f64::from(p[i + 1][c])
                    + f64::from(p[i + src.width][c])
                    + f64::from(p[i + src.width + 1][c]))
                    * 0.25) as f32
            });
        }
    }
    out
}

fn upsample(src: &Raster, width: usize, height: usize, wrap: Wrap) -> Raster {
    let mut out = Raster::new(width, height, src.gray);
    for y in 0..height {
        for x in 0..width {
            out.pixels[y * width + x] = src
                .sample(
                    (x as f64 + 0.5) / width as f64,
                    (y as f64 + 0.5) / height as f64,
                    wrap.0,
                    wrap.1,
                )
                .map(|x| x as f32);
        }
    }
    out
}

fn fast_gaussian(src: &Raster, wrap: Wrap, sigma: f64) -> Raster {
    let radius = round(sigma - 0.5).max(1.0) as isize;
    let window = (radius * 2 + 1) as f64;
    let pass = |input: &Raster, horizontal| {
        let (w, h) = (input.width, input.height);
        let mut out = Raster::new(w, h, input.gray);
        let (n, lines, repeat) = if horizontal {
            (w, h, wrap.0)
        } else {
            (h, w, wrap.1)
        };
        for line in 0..lines {
            let offset = |x| {
                if horizontal {
                    line * w + x
                } else {
                    x * w + line
                }
            };
            let input_at = |x| input.pixels[offset(address(x, n, repeat))].map(f64::from);
            let mut totals = [0.0; 4];
            for k in -radius..=radius {
                let p = input_at(k);
                for c in 0..4 {
                    totals[c] += p[c];
                }
            }
            for x in 0..n {
                let remove = input_at(x as isize - radius);
                let add = input_at(x as isize + radius + 1);
                out.pixels[offset(x)] = totals.map(|v| (v / window) as f32);
                for c in 0..4 {
                    totals[c] += add[c] - remove[c];
                }
            }
        }
        out
    };
    let mut out = pass(&pass(src, true), false);
    for _ in 1..3 {
        out = pass(&pass(&out, true), false);
    }
    out
}

pub(super) fn blur_image(src: &Raster, ctx: &Context, wrap: Wrap, sigma: f64) -> Raster {
    let (width, height) = (src.width, src.height);
    if sigma < 0.3 {
        return src.clone();
    }
    if sigma > 8.0 && width % 2 == 0 && height % 2 == 0 {
        return upsample(
            &blur_image(&downsample(src), ctx, wrap, sigma / 2.0),
            width,
            height,
            wrap,
        );
    }
    let rad = (sigma * 3.0).ceil().min((width.min(height) / 2) as f64) as isize;
    if rad == 0 {
        return src.clone();
    }
    let channels = if src.gray { 1 } else { 4 };
    let len = (2 * rad + 1) as usize;
    if width * height * len * channels > 70_000_000 {
        ctx.warn("Large blur uses a faster Gaussian approximation.");
        return fast_gaussian(src, wrap, sigma.min(rad as f64));
    }
    let mut sum = 0.0;
    let weights: Vec<_> = (-rad..=rad)
        .map(|i| {
            let value = (-((i * i) as f64) / (2.0 * sigma * sigma)).exp();
            sum += value;
            fround(value)
        })
        .collect();
    let weights: Vec<_> = weights.into_iter().map(|v| fround(v / sum)).collect();
    let convolve = |src: &Raster, horizontal| {
        let mut out = Raster::new(width, height, src.gray);
        let (n, stride, repeat) = if horizontal {
            (width, 1, wrap.0)
        } else {
            (height, width, wrap.1)
        };
        let offsets: Vec<_> = (0..n)
            .flat_map(|at| (-rad..=rad).map(move |k| stride * address(at as isize + k, n, repeat)))
            .collect();
        for y in 0..height {
            for x in 0..width {
                let origin = if horizontal { y * width } else { x };
                let start = (if horizontal { x } else { y }) * len;
                let dst = &mut out.pixels[y * width + x];
                for (c, v) in dst[..channels].iter_mut().enumerate() {
                    let mut total = 0.0;
                    for (k, &weight) in weights.iter().enumerate() {
                        total += f64::from(src.pixels[origin + offsets[start + k]][c]) * weight;
                    }
                    *v = total as f32;
                }
                if src.gray {
                    *dst = [dst[0], dst[0], dst[0], 1.0];
                }
            }
        }
        out
    };
    convolve(&convolve(src, true), false)
}

pub(super) fn blur(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let amount = num(p, "amount", 2.0);
    let mode = string(p, "mode", "gauss");
    let wrap = input_wrap(ctx, 0);
    let (width, height) = (ctx.width as f64, ctx.height as f64);
    if amount <= 0.001 {
        return color_through(src, ctx, Raster::clone);
    }
    if mode == "gauss" {
        return color_through(src, ctx, |plane| {
            blur_image(plane, ctx, wrap, amount / 100.0 * width)
        });
    }

    let count = num(p, "samples", 24.0).trunc().clamp(2.0, 96.0) as usize;
    let bias = num(p, "bias", 0.0).clamp(-1.0, 1.0) / 2.0;
    let falloff = num(p, "falloff", 0.0).max(0.0);
    let center_x = width / 2.0 + num(p, "cx", 0.0) * width;
    let center_y = height / 2.0 - num(p, "cy", 0.0) * height;
    let angle = num(p, "angle", 0.0) * PI / 180.0;
    let dx = angle.cos() * (amount / 100.0 * width);
    let dy = angle.sin() * (amount / 100.0 * width);
    let mut weight_sum = 0.0;
    let taps: Vec<_> = (0..count)
        .map(|i| {
            let offset = if mode == "zoom" { 0.0 } else { 0.5 };
            let t = i as f64 / (count - 1) as f64 - offset + bias;
            let max = if mode == "zoom" {
                1.0 + bias
            } else {
                0.5 + bias.abs()
            };
            let weight = if falloff != 0.0 {
                (1.0 - clamp01(t.abs() / max)).powf(falloff)
            } else {
                1.0
            };
            let rotation = t * (amount / 20.0 * PI * 0.5);
            weight_sum += weight;
            (
                dx * t,
                dy * t,
                1.0 - t * (amount / 40.0),
                rotation.cos(),
                rotation.sin(),
                weight,
            )
        })
        .collect();
    color_through(src, ctx, |plane| {
        let read = scalar_sampler(plane, wrap, false);
        render(ctx, true, |_, _, x, y| {
            let (x, y) = (x as f64, y as f64);
            let (a, b) = (x + 0.5 - center_x, y + 0.5 - center_y);
            let mut sum = 0.0;
            for &(dx, dy, scale, cos, sin, weight) in &taps {
                let (sx, sy) = match mode {
                    "dir" => (x + dx, y + dy),
                    "zoom" => (center_x + a * scale - 0.5, center_y + b * scale - 0.5),
                    _ => (
                        center_x + a * cos - b * sin - 0.5,
                        center_y + a * sin + b * cos - 0.5,
                    ),
                };
                sum += read(sx, sy) * weight;
            }
            gray(if weight_sum > 0.0 {
                sum / weight_sum
            } else {
                0.0
            })
        })
    })
}

pub(super) fn sharpen(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let amount = num(p, "amount", 1.0);
    let sigma = num(p, "radius", 1.0) / 100.0 * ctx.width as f64;
    color_through(src, ctx, |plane| {
        if amount <= 0.0 {
            return plane.clone();
        }
        let blurred = blur_image(plane, ctx, input_wrap(ctx, 0), sigma);
        let mut out = Raster::new(ctx.width, ctx.height, true);
        for ((out, pixel), b) in out.pixels.iter_mut().zip(&plane.pixels).zip(blurred.pixels) {
            let v = f64::from(pixel[0]);
            let sharpened = v + amount * (v - f64::from(b[0]));
            *out = gray(if src.gray {
                clamp01(sharpened)
            } else {
                sharpened
            })
            .map(|x| x as f32);
        }
        out
    })
}

pub(super) fn cel_shade(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let (width, height) = (ctx.width, ctx.height);
    let wrap = input_wrap(ctx, 0);
    let floor = 0.004;
    let cliff = 32.0 / width.max(height) as f64;
    let at = |x, y| {
        let valid = (wrap.0 || (0..width as isize).contains(&x))
            && (wrap.1 || (0..height as isize).contains(&y));
        valid.then(|| address(y, height, wrap.1) * width + address(x, width, wrap.0))
    };
    let values: Vec<_> = (0..width * height).map(|i| luminance(src, i)).collect();
    let neighbors = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    let usable: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let (x, y) = ((i % width) as isize, (i / width) as isize);
            v > floor
                && neighbors.iter().all(|(dx, dy)| {
                    at(x + dx, y + dy)
                        .is_none_or(|j| values[j] > floor && (values[j] - v).abs() <= cliff)
                })
        })
        .collect();
    let gradients = |x, y, i: usize| {
        if !usable[i] {
            return None;
        }
        let value = |x, y| at(x, y).filter(|&j| usable[j]).map(|j| values[j]);
        let v = values[i];
        let slope = |a, b| match (a, b) {
            (Some(a), Some(b)) => Some((b - a) / 2.0),
            (Some(a), None) => Some(v - a),
            (None, Some(b)) => Some(b - v),
            (None, None) => None,
        };
        let dy = slope(value(x, y - 1), value(x, y + 1))?;
        let dx = slope(value(x - 1, y), value(x + 1, y))?;
        Some((dx, dy))
    };
    let mut angle = num(p, "lightAngle", -25.0) - 90.0;
    if angle < -180.0 {
        angle += 360.0;
    }
    angle *= PI / 180.0;
    let z = num(p, "lightZ", 0.58);
    let (light_y, light_x) = angle.sin_cos();
    let length = (light_x * light_x + light_y * light_y + z * z).sqrt();
    let (lx, ly, lz) = (light_x / length, light_y / length, z / length);
    let relief = num(p, "relief", 0.5) * width as f64 * 0.35;
    let tones = num(p, "tones", 2.0).trunc().clamp(2.0, 64.0) as usize;
    let terminator = num(p, "terminator", 0.55);
    let span = num(p, "span", 0.42).max(0.02);
    let edge = num(p, "edge", 0.05);
    let shadow = num(p, "shadowTone", 0.5);
    let lit = num(p, "litTone", 1.0);
    let stops: Vec<_> = (0..tones - 1)
        .map(|i| {
            if tones == 2 {
                terminator
            } else {
                terminator - span / 2.0 + span / (tones - 2) as f64 * i as f64
            }
        })
        .collect();
    render(ctx, true, |_, _, x, y| {
        let i = y * width + x;
        let v = values[i];
        if v <= floor {
            return gray(0.0);
        }
        let (x, y) = (x as isize, y as isize);
        let mut pair = gradients(x, y, i);
        if pair.is_none() {
            let mut high = -1.0;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let Some(j) = at(x + dx, y + dy) else {
                        continue;
                    };
                    if !usable[j] || values[j] <= high {
                        continue;
                    }
                    if let Some(next) = gradients(x + dx, y + dy, j) {
                        high = values[j];
                        pair = Some(next);
                    }
                }
            }
        }
        let (dx, dy) = pair.unwrap_or((0.0, 0.0));
        let (gx, gy) = (dx * relief, dy * relief);
        let light = (lz - gx * lx - gy * ly) / (gx * gx + gy * gy + 1.0).sqrt();
        let coverage: f64 = stops
            .iter()
            .map(|stop| smooth((light - (stop - edge)) / ((stop + edge) - (stop - edge)).max(1e-6)))
            .sum();
        gray((shadow + (lit - shadow) * coverage / stops.len() as f64) * (v / 0.02).min(1.0))
    })
}

pub(super) fn edge_detect(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let radius = num(p, "width", 0.006).clamp(0.0, 0.25) / 2.0;
    if radius == 0.0 {
        return render(ctx, true, |_, _, _, _| gray(0.0));
    }
    let mode = string(p, "boundary", "graph");
    let boundary = if mode == "graph" {
        ctx.auto_boundary.as_str()
    } else {
        mode
    };
    let wrap = if boundary == "graph" {
        (ctx.auto_wrap_x, ctx.auto_wrap_y)
    } else {
        (boundary == "repeat", boundary == "repeat")
    };
    let read = scalar_sampler(src, wrap, boundary == "transparent");
    let offsets: [_; 8] = std::array::from_fn(|i| {
        let angle = PI * i as f64 / 8.0;
        (
            angle.cos() * radius * ctx.width as f64,
            angle.sin() * radius * ctx.height as f64,
        )
    });
    render(ctx, true, |_, _, x, y| {
        let (x, y) = (x as f64, y as f64);
        let mut peak: f64 = 0.0;
        for (dx, dy) in offsets {
            let front = fround(read(x + dx, y + dy));
            let back = fround(read(x - dx, y - dy));
            peak = peak.max((front - back).abs());
        }
        gray(peak)
    })
}

fn layered_blur(src: &Raster, ctx: &Context, wrap: Wrap, sigma: f64, weights: &[f64]) -> Raster {
    let (w, h) = (src.width, src.height);
    let can_halve = w % 2 == 0 && h % 2 == 0;
    if sigma > 8.0 && can_halve {
        return upsample(
            &layered_blur(&downsample(src), ctx, wrap, sigma / 2.0, weights),
            w,
            h,
            wrap,
        );
    }
    let mut out = Raster::new(w, h, false);
    let mut sigma = sigma;
    for (j, &weight) in weights.iter().enumerate() {
        if sigma > 8.0 && can_halve {
            let rest = upsample(
                &layered_blur(&downsample(src), ctx, wrap, sigma / 2.0, &weights[j..]),
                w,
                h,
                wrap,
            );
            for (out, rest) in out.pixels.iter_mut().zip(rest.pixels) {
                for c in 0..4 {
                    out[c] += rest[c];
                }
            }
            break;
        }
        let image = blur_image(src, ctx, wrap, sigma);
        for (out, image) in out.pixels.iter_mut().zip(image.pixels) {
            for c in 0..4 {
                out[c] += (f64::from(image[c]) * weight) as f32;
            }
        }
        sigma *= 2.0;
    }
    out
}

pub(super) fn glow(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let wrap = input_wrap(ctx, 0);
    let radius = num(p, "radius", 5.0);
    let intensity = num(p, "intensity", 1.2);
    let threshold = num(p, "threshold", 0.45);
    let inv = 1.0 / (1.0 - threshold).max(0.0001);
    let saturation = num(p, "saturate", 1.0);
    let whiten = clamp01(num(p, "whiten", 1.0));
    let only = truthy(&p["glowOnly"]);
    let mut bright = Raster::new(ctx.width, ctx.height, false);
    for (out, from) in bright.pixels.iter_mut().zip(&src.pixels) {
        let [r, g, b, a] = from.map(f64::from);
        let mut light = (r.max(g).max(b) - threshold).max(0.0) * inv;
        if !src.gray {
            light *= a;
        }
        *out = [r * light, g * light, b * light, light].map(|x| x as f32);
    }
    let ratio = 0.75 * clamp01(num(p, "tail", 0.0));
    let mut weights = vec![];
    let (mut value, mut total) = (1.0, 0.0);
    for _ in 0..6 {
        weights.push(value);
        total += value;
        value *= ratio;
    }
    while weights.len() > 1 && weights.last().unwrap() / total < 0.02 {
        total -= weights.pop().unwrap();
    }
    for weight in &mut weights {
        *weight /= total;
    }
    let sigma = radius / 100.0 * ctx.width as f64;
    let blurred = if weights.len() == 1 {
        blur_image(&bright, ctx, wrap, sigma)
    } else {
        layered_blur(&bright, ctx, wrap, sigma, &weights)
    };
    let mut out = Raster::new(ctx.width, ctx.height, false);
    for ((out, blurred), from) in out.pixels.iter_mut().zip(blurred.pixels).zip(&src.pixels) {
        let [r, g, b, a] = blurred.map(f64::from);
        let mut rgb = [r, g, b];
        if saturation != 1.0 {
            let l = luma([r, g, b, a]);
            rgb = rgb.map(|v| (l + (v - l) * saturation).max(0.0));
        }
        for (c, v) in rgb.iter_mut().enumerate() {
            let base = if only { 0.0 } else { f64::from(from[c]) };
            *v = base + *v * intensity;
        }
        let peak = rgb[0].max(rgb[1]).max(rgb[2]);
        if peak > 1.0 {
            rgb = rgb.map(|v| v.min(1.0) * whiten + v / peak * (1.0 - whiten));
        }
        let alpha = if only {
            0.0
        } else {
            f64::from(from[if src.gray { 0 } else { 3 }])
        };
        *out = [rgb[0], rgb[1], rgb[2], alpha + a * intensity].map(|x| clamp01(x) as f32);
    }
    out
}
