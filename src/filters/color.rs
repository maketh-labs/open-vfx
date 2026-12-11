use super::*;

fn blend_channel(mode: &str, fg: f64, bg: f64, color: bool) -> f64 {
    match mode {
        "normal" => fg,
        "add" => bg + fg,
        "sub" => bg - fg,
        "mul" | "multiply" => bg * fg,
        "max" | "lighten" => bg.max(fg),
        "min" | "darken" => bg.min(fg),
        "screen" => 1.0 - (1.0 - bg) * (1.0 - fg),
        "diff" | "difference" => (bg - fg).abs(),
        "overlay" | "hardlight" => {
            if (if mode == "overlay" { bg } else { fg }) < 0.5 {
                2.0 * bg * fg
            } else {
                1.0 - 2.0 * (1.0 - bg) * (1.0 - fg)
            }
        }
        "softlight" => {
            let d = if bg <= 0.25 {
                ((16.0 * bg - 12.0) * bg + 4.0) * bg
            } else {
                bg.sqrt()
            };
            if fg <= 0.5 {
                bg - (1.0 - 2.0 * fg) * bg * (1.0 - bg)
            } else {
                bg + (2.0 * fg - 1.0) * (d - bg)
            }
        }
        "divide" => {
            if fg <= 1e-6 {
                1.0
            } else {
                clamp01(bg / fg)
            }
        }
        "dodge" => {
            if bg <= 0.0 {
                0.0
            } else if fg >= 1.0 - 1e-6 {
                1.0
            } else {
                clamp01(bg / (1.0 - fg))
            }
        }
        "burn" => {
            if bg >= 1.0 {
                1.0
            } else if fg <= 1e-6 {
                0.0
            } else {
                1.0 - clamp01((1.0 - bg) / fg)
            }
        }
        "exclusion" => bg + fg - 2.0 * bg * fg,
        _ => {
            if color {
                fg
            } else {
                bg
            }
        }
    }
}

pub(super) fn blend(p: &Value, [front, back, mask]: [Option<&Raster>; 3], ctx: &Context) -> Raster {
    let color = p["color"].as_bool() == Some(true);
    let mode = if !color && front.is_none() && mask.is_none() {
        "max"
    } else {
        string(p, "mode", "max")
    };
    let opacity = num(p, "opacity", 1.0);
    let mut out = Raster::new(ctx.width, ctx.height, !color);
    for (i, pixel) in out.pixels.iter_mut().enumerate() {
        let amount = opacity * mask.map_or(1.0, |mask| clamp01(luminance(mask, i)));
        if !color {
            let (f, b) = (gray_at(front, i), gray_at(back, i));
            *pixel = gray(clamp01(b + (blend_channel(mode, f, b, false) - b) * amount))
                .map(|x| x as f32);
            continue;
        }
        let fp = front.map_or([0.0; 4], |r| r.pixels[i].map(f64::from));
        let bp = back.map_or([0.0; 4], |r| r.pixels[i].map(f64::from));
        let fa = fp[if front.is_some_and(|r| r.gray) { 0 } else { 3 }] * clamp01(amount);
        let ba = bp[if back.is_some_and(|r| r.gray) { 0 } else { 3 }];
        let alpha = ba + fa - ba * fa;
        for c in 0..3 {
            let (f, b) = (fp[c], bp[c]);
            let mixed = (1.0 - ba) * f + ba * clamp01(blend_channel(mode, f, b, true));
            pixel[c] = if front.is_none() {
                b
            } else if alpha > 0.0 {
                clamp01((fa * mixed + ba * (1.0 - fa) * b) / alpha)
            } else {
                0.0
            } as f32;
        }
        pixel[3] = alpha as f32;
    }
    out
}

pub(super) fn levels(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let low = num(p, "inLo", 0.0);
    let width = num(p, "inHi", 1.0) - low;
    let span = if width.abs() < 1e-5 {
        if width < 0.0 {
            -1e-5
        } else {
            1e-5
        }
    } else {
        width
    };
    let gamma = num(p, "gamma", 1.0).max(0.001);
    let out_low = num(p, "outLo", 0.0);
    let out_span = num(p, "outHi", 1.0) - out_low;
    let remap =
        |v: f32| out_low + clamp01((f64::from(v) - low) / span).powf(1.0 / gamma) * out_span;
    let mut out = Raster::new(ctx.width, ctx.height, src.gray);
    for (out, pixel) in out.pixels.iter_mut().zip(&src.pixels) {
        *out = if src.gray {
            gray(remap(pixel[0])).map(|x| x as f32)
        } else {
            [
                clamp01(remap(pixel[0])) as f32,
                clamp01(remap(pixel[1])) as f32,
                clamp01(remap(pixel[2])) as f32,
                pixel[3],
            ]
        };
    }
    out
}

pub(super) fn threshold(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let t = num(p, "threshold", 0.5);
    let soft = num(p, "soft", 0.0).max(0.0);
    let mode = string(p, "mode", "ge");
    let lower = matches!(mode, "lt" | "le");
    if !matches!(mode, "lt" | "le" | "gt" | "ge") {
        ctx.warn("The selected threshold mode is not implemented.");
    }
    let low = (t - soft).max(0.0);
    let width = ((t + soft).min(1.0) - low).max(1e-6);
    render(ctx, true, |_, _, x, y| {
        let v = luminance(src, y * ctx.width + x);
        if soft > 1e-4 {
            let coverage = smooth((v - low) / width);
            return gray(if lower { 1.0 - coverage } else { coverage });
        }
        gray(match mode {
            "ge" => v >= t,
            "le" => v <= t,
            "lt" => v < t,
            _ => v > t,
        } as i32 as f64)
    })
}

pub(super) fn histogram_scan(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let width = (1.0 - num(p, "contrast", 0.5)).max(1e-4);
    let low = num(p, "pos", num(p, "position", 0.5)) - 0.5 * width;
    render(ctx, true, |_, _, x, y| {
        gray((luminance(src, y * ctx.width + x) - low) / width)
    })
}

pub(super) fn auto_levels(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let amount = num(p, "amount", 1.0);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in 0..src.pixels.len() {
        let v = luminance(src, i);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    let span = hi - lo;
    render(ctx, true, |_, _, x, y| {
        let v = luminance(src, y * ctx.width + x);
        if span < 1e-5 {
            return gray(v);
        }
        let normalized = fround((v - lo) / span);
        gray(if amount >= 0.999 {
            normalized
        } else {
            v + (normalized - v) * amount
        })
    })
}

pub(super) fn posterize(p: &Value, src: &Raster, ctx: &Context) -> Result<Raster, String> {
    let count = num(p, "levels", 3.0).trunc().max(2.0);
    let soft = num(p, "soft", 0.0);
    let jitter = clamp01(num(p, "jitter", 0.0));
    let noise = if jitter > 0.0 {
        crate::generators::generate(
            "perlin",
            &json!({
                "mode": "fbm", "scale": round(num(p, "jitterScale", 6.0)).max(1.0),
                "octaves": 3, "gain": 0.5, "seed": num(p, "jitterSeed", 1.0)
            }),
            &[],
            ctx,
        )?
    } else {
        None
    };
    Ok(render(ctx, true, |_, _, x, y| {
        let i = y * ctx.width + x;
        let v = clamp01(luminance(src, i));
        let n = noise.as_ref().map_or(0.0, |n| {
            fround((f64::from(n.pixels[i][0]) - 0.5) * jitter / count)
        });
        let q = (clamp01(v + n) * count).floor().min(count - 1.0) / (count - 1.0);
        gray(q + (v - q) * soft)
    }))
}

pub(super) fn color_adjust(p: &Value, src: &Raster, ctx: &Context) -> Raster {
    let hue = num(p, "hue", 0.0) * PI / 180.0;
    let sat = num(p, "sat", num(p, "saturation", 1.0));
    let brightness = num(p, "brightness", 0.0);
    let contrast = num(p, "contrast", 1.0);
    let gamma = num(p, "gamma", 1.0);
    let gain = num(p, "alpha", 1.0);
    let cut = num(p, "alphaCut", 0.0);
    let (s, c) = hue.sin_cos();
    let matrix = [
        [
            0.213 + 0.787 * c - 0.213 * s,
            0.715 - 0.715 * c - 0.715 * s,
            0.072 - 0.072 * c + 0.928 * s,
        ],
        [
            0.213 - 0.213 * c + 0.143 * s,
            0.715 + 0.285 * c + 0.140 * s,
            0.072 - 0.072 * c - 0.283 * s,
        ],
        [
            0.213 - 0.213 * c - 0.787 * s,
            0.715 - 0.715 * c + 0.715 * s,
            0.072 + 0.928 * c + 0.072 * s,
        ],
    ];
    if num(p, "pixel", 0.0) >= 2.0 || truthy(&p["palette"]) {
        ctx.warn("Color Adjust pixelation and palette are not implemented.");
    }
    render(ctx, false, |u, v, _, _| {
        let [r, g, b, a] = src.sample(u, v, ctx.wrap_x, ctx.wrap_y);
        let [r1, g1, b1] = if hue != 0.0 {
            matrix.map(|[a, d, e]| r * a + g * d + b * e)
        } else {
            [r, g, b]
        };
        let lum = luma([r1, g1, b1, a]);
        let mix = |v| {
            let value = clamp01(((lum + (v - lum) * sat) - 0.5) * contrast + 0.5 + brightness);
            if gamma != 1.0 {
                value.powf(1.0 / gamma.max(0.05))
            } else {
                value
            }
        };
        let alpha = clamp01((if src.gray { r } else { a }) * gain);
        if cut > 0.0 && alpha < cut {
            return [0.0; 4];
        }
        [
            mix(r1),
            mix(g1),
            mix(b1),
            if cut > 0.0 { 1.0 } else { alpha },
        ]
    })
}

pub(super) fn parse_color(s: &str) -> [f64; 4] {
    let Some(hex) = s.strip_prefix('#') else {
        return [1.0; 4];
    };
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return [1.0; 4];
    }
    let channels = |i| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0;
    [
        channels(0),
        channels(2),
        channels(4),
        if hex.len() == 8 { channels(6) } else { 1.0 },
    ]
}

pub(super) fn set_alpha(
    p: &Value,
    src: Option<&Raster>,
    mask: Option<&Raster>,
    ctx: &Context,
) -> Raster {
    let mut out = Raster::new(ctx.width, ctx.height, false);
    if src.is_none() && mask.is_none() {
        return out;
    }
    let gain = num(p, "gain", 1.0);
    let multiply = string(p, "mode", "replace") == "mul";
    for (i, pixel) in out.pixels.iter_mut().enumerate() {
        *pixel = src.map_or([1.0; 4], |src| src.pixels[i]);
        let alpha = f64::from(
            pixel[if src.is_some_and(|src| src.gray) {
                0
            } else {
                3
            }],
        );
        pixel[3] = clamp01(match mask {
            Some(mask) => clamp01(luminance(mask, i)) * gain * (if multiply { alpha } else { 1.0 }),
            None => {
                if p["alpha"].is_null() {
                    num(p, "value", alpha)
                } else {
                    num(p, "alpha", alpha)
                }
            }
        }) as f32;
    }
    out
}

struct Stops<'a> {
    colors: Vec<[f64; 4]>,
    alphas: Vec<[f64; 2]>,
    space: &'a str,
    interp: &'a str,
}

fn parsed_stops<const N: usize>(s: &str) -> Option<Vec<[f64; N]>> {
    let mut stops = s
        .split(';')
        .map(|stop| {
            let values = stop
                .split(',')
                .map(|value| value.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
                .collect::<Option<Vec<_>>>()?;
            values.get(..N)?.try_into().ok()
        })
        .collect::<Option<Vec<[f64; N]>>>()?;
    stops.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap());
    Some(stops)
}

fn json_stops<const N: usize>(v: &Value) -> Vec<[f64; N]> {
    let mut stops: Vec<[f64; N]> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let values = value
                .as_array()?
                .iter()
                .map(Value::as_f64)
                .collect::<Option<Vec<_>>>()?;
            values.get(..N)?.try_into().ok()
        })
        .collect();
    stops.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap());
    stops
}

fn decode_ramp(s: &str) -> Option<Stops<'_>> {
    let mut parts = s.split('|');
    let header = parts.next()?;
    let colors = parsed_stops(parts.next()?)?;
    let alphas = match parts.next() {
        Some(s) if !s.is_empty() => parsed_stops(s)?,
        _ => vec![],
    };
    let space = header
        .split(',')
        .find(|s| matches!(*s, "hsv" | "oklab"))
        .unwrap_or("");
    let interp = header
        .split(',')
        .find(|s| matches!(*s, "smooth" | "none"))
        .unwrap_or("linear");
    Some(Stops {
        colors,
        alphas,
        space,
        interp,
    })
}

fn gradient_stops<'a>(p: &'a Value, ctx: &'a Context) -> Stops<'a> {
    let inline = string(p, "ramp", "");
    if let Some(stops) = decode_ramp(inline) {
        return stops;
    }
    if truthy(&p["ramp"]) {
        ctx.warn("Invalid inline gradient. Using the selected preset.");
    }
    let preset = string(p, "preset", "vividFire");
    let entry = &ctx.ramps[preset];
    if let Some(stops) = decode_ramp(string(entry, "ramp", "")) {
        return stops;
    }
    let colors = json_stops(&entry["stops"]);
    if !colors.is_empty() {
        return Stops {
            colors,
            alphas: json_stops(&entry["alphas"]),
            space: string(entry, "space", ""),
            interp: string(entry, "interp", "linear"),
        };
    }
    let colors: &[(f64, u32)] = match preset {
        "vividFire" => &[(0.0, 0x6a0014), (0.55, 0xff4a00), (1.0, 0xffe94a)],
        "celFire" => &[(0.0, 0x1a0526), (0.79, 0xffc133), (1.0, 0xffeeb0)],
        "celIce" => &[(0.0, 0x080d28), (0.73, 0x5fcef6), (1.0, 0xddf6ff)],
        "celMagic" => &[(0.0, 0x10032a), (0.45, 0x8a3ade), (1.0, 0xf2d8ff)],
        "celToxic" => &[(0.0, 0x031610), (0.55, 0x44a838), (1.0, 0xe6f8b8)],
        "celGold" => &[(0.0, 0x1a0a02), (0.64, 0xeda328), (1.0, 0xfff0c8)],
        "celSmoke" => &[(0.0, 0x080b12), (0.55, 0x6d7d96), (1.0, 0xe8eef6)],
        "celBlood" => &[(0.0, 0x110208), (0.55, 0xce3040), (1.0, 0xffd6d8)],
        "celWater" => &[(0.0, 0x011019), (0.64, 0x2ebccb), (1.0, 0xcdf6fb)],
        "electric" => &[
            (0.0, 0x000006),
            (0.3, 0x0a1a5c),
            (0.55, 0x2455ff),
            (0.75, 0x6db8ff),
            (0.9, 0xc9ecff),
            (1.0, 0xffffff),
        ],
        "toxic" => &[
            (0.0, 0x000400),
            (0.35, 0x0c3a10),
            (0.6, 0x35a12b),
            (0.82, 0xa6e83c),
            (1.0, 0xf2ffd9),
        ],
        "ember" => &[
            (0.0, 0x000000),
            (0.45, 0x571106),
            (0.72, 0xe8410c),
            (0.9, 0xff9a3d),
            (1.0, 0xffd9a0),
        ],
        "grayscale" => &[(0.0, 0x000000), (1.0, 0xffffff)],
        _ => {
            if preset != "fire" {
                ctx.warn(&format!(
                    "Gradient preset {preset} is unavailable. Using the fire ramp."
                ));
            }
            &[
                (0.0, 0x000000),
                (0.18, 0x2b0300),
                (0.42, 0xa32100),
                (0.62, 0xff6a00),
                (0.8, 0xffc22e),
                (1.0, 0xffffff),
            ]
        }
    };
    let colors = colors
        .iter()
        .map(|&(t, hex)| {
            let [_, r, g, b] = hex.to_be_bytes();
            [
                t,
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            ]
        })
        .collect();
    Stops {
        colors,
        alphas: vec![],
        space: "",
        interp: "linear",
    }
}

fn ramp_channel<'a, const N: usize>(
    stops: &'a [[f64; N]],
    channel: usize,
    easing: &str,
) -> impl Fn(f64) -> f64 + 'a {
    let mut slopes = Vec::new();
    if easing == "smooth" && stops.len() > 1 {
        let secants: Vec<_> = stops
            .windows(2)
            .map(|w| (w[1][channel] - w[0][channel]) / (w[1][0] - w[0][0]).max(1e-9))
            .collect();
        slopes.push(secants[0]);
        slopes.extend(secants.windows(2).map(|w| {
            if w[0] * w[1] > 0.0 {
                (w[0] + w[1]) / 2.0
            } else {
                0.0
            }
        }));
        slopes.push(*secants.last().unwrap());
        for (i, d) in secants.into_iter().enumerate() {
            if d == 0.0 {
                slopes[i] = 0.0;
                slopes[i + 1] = 0.0;
                continue;
            }
            let (left, right) = (slopes[i] / d, slopes[i + 1] / d);
            let magnitude = (left * left + right * right).sqrt();
            if magnitude > 3.0 {
                slopes[i] = (3.0 / magnitude) * left * d;
                slopes[i + 1] = (3.0 / magnitude) * right * d;
            }
        }
    }
    let step = easing == "none";
    move |t| {
        if stops.is_empty() {
            return t;
        }
        let i = stops.partition_point(|stop| t >= stop[0]).saturating_sub(1);
        let av = stops[i][channel];
        if i == stops.len() - 1 || t <= stops[0][0] || step {
            return av;
        }
        let bv = stops[i + 1][channel];
        let span = (stops[i + 1][0] - stops[i][0]).max(1e-9);
        let u = (t - stops[i][0]) / span;
        if slopes.is_empty() {
            return av + (bv - av) * u;
        }
        let u2 = u * u;
        let u3 = u2 * u;
        (2.0 * u3 - 3.0 * u2 + 1.0) * av
            + (u3 - 2.0 * u2 + u) * span * slopes[i]
            + (-2.0 * u3 + 3.0 * u2) * bv
            + (u3 - u2) * span * slopes[i + 1]
    }
}

fn hsv_coords([r, g, b]: [f64; 3]) -> [f64; 3] {
    let v = r.max(g).max(b);
    let d = v - r.min(g).min(b);
    if d == 0.0 {
        return [0.0, 0.0, v];
    }
    let h = if v == r {
        (g - b) / d
    } else if v == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [fract(h / 6.0), d / v, v]
}

fn hsv_color([h, s, v]: [f64; 3]) -> [f64; 3] {
    let x = fract(h) * 6.0;
    let i = x.floor();
    let f = x - i;
    let (a, b, c) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    [
        [v, c, a],
        [b, v, a],
        [a, v, c],
        [a, b, v],
        [c, a, v],
        [v, a, b],
    ][i as usize % 6]
}

fn oklab_coords(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    ]
}

fn oklab_color([light, a, b]: [f64; 3]) -> [f64; 3] {
    let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (light - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ]
    .map(clamp01)
    .map(|v| {
        if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    })
}

pub(super) fn gradient_map(p: &Value, src: Option<&Raster>, ctx: &Context) -> Raster {
    let stops = gradient_stops(p, ctx);
    let interp = match string(p, "interp", "") {
        "" | "linear" => stops.interp,
        interp => interp,
    };
    let hsv = stops.space == "hsv";
    let convert = matches!(stops.space, "hsv" | "oklab") && interp != "none";
    let mut rows = stops.colors.clone();
    if convert {
        let transform = if hsv { hsv_coords } else { oklab_coords };
        for row in &mut rows {
            let [t, r, g, b] = *row;
            let [a, b, c] = transform([r, g, b]);
            *row = [t, a, b, c];
        }
    }
    if hsv && interp == "smooth" {
        let mut last: Option<f64> = None;
        for row in &mut rows {
            if let Some(v) = last {
                if row[2] < 1e-9 {
                    row[1] = v;
                } else if row[1] - v > 0.5 {
                    row[1] -= 1.0;
                } else if row[1] - v < -0.5 {
                    row[1] += 1.0;
                }
            }
            if row[2] > 1e-9 || last.is_some() {
                last = Some(row[1]);
            }
        }
        if let Some(index) = rows.iter().position(|row| row[2] > 1e-9) {
            let hue = rows[index][1];
            for row in &mut rows[..index] {
                row[1] = hue;
            }
        }
    }
    let channels = [1, 2, 3].map(|c| ramp_channel(&rows, c, interp));
    let rgb = |t: f64| {
        if t.is_nan() {
            return [f64::NAN; 3];
        }
        let first = stops.colors[0];
        let last = *stops.colors.last().unwrap();
        if t <= first[0] {
            return [first[1], first[2], first[3]];
        }
        if t >= last[0] {
            return [last[1], last[2], last[3]];
        }
        if hsv && interp == "linear" {
            let j = rows.partition_point(|row| row[0] < t);
            let (a, b) = (rows[j - 1], rows[j]);
            let u = (t - a[0]) / (b[0] - a[0]).max(1e-6);
            let ha = if a[2] > 1e-9 { a[1] } else { b[1] };
            let hb = if b[2] > 1e-9 { b[1] } else { ha };
            let mut d = hb - ha;
            if d > 0.5 {
                d -= 1.0;
            } else if d < -0.5 {
                d += 1.0;
            }
            return hsv_color([
                ha + d * u,
                a[2] + (b[2] - a[2]) * u,
                a[3] + (b[3] - a[3]) * u,
            ]);
        }
        let sampled = [channels[0](t), channels[1](t), channels[2](t)];
        if convert {
            if hsv {
                hsv_color(sampled)
            } else {
                oklab_color(sampled)
            }
        } else {
            sampled
        }
    };
    let linear_alpha = stops.alphas == [[0.0, 0.0], [1.0, 1.0]];
    let alpha = ramp_channel(
        &stops.alphas,
        1,
        if linear_alpha { "linear" } else { interp },
    );
    let black = num(p, "offset", 0.0);
    let range = (num(p, "inWhite", 1.0) - black).max(0.0001);
    let steps = round(num(p, "steps", 0.0));
    let gain = num(p, "alphaGain", 1.0).max(0.0);
    let repeat = truthy(&p["repeat"]);
    let opaque = truthy(&p["opaque"]);
    let mut out = Raster::new(ctx.width, ctx.height, false);
    for (i, pixel) in out.pixels.iter_mut().enumerate() {
        let mut t = gray_at(src, i);
        if black != 0.0 || range != 1.0 {
            t = (t - black) / range;
            t = if repeat { fract(t) } else { clamp01(t) };
        }
        if steps >= 2.0 {
            t = (steps - 1.0).min((clamp01(t) * steps).floor()) / (steps - 1.0);
        }
        let [r, g, b] = rgb(t);
        *pixel = [
            r,
            g,
            b,
            if opaque {
                1.0
            } else {
                clamp01(alpha(t) * gain)
            },
        ]
        .map(|x| x as f32);
    }
    out
}
