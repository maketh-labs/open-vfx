use std::{
    cell::OnceCell,
    f64::consts::{PI, TAU},
};

use serde_json::{json, Value};

use crate::{lattice_random, num, string, truthy, Context, Raster};

mod color;
mod distance;
mod geometry;
mod neighborhood;

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn smooth(v: f64) -> f64 {
    let x = clamp01(v);
    x * x * (3.0 - 2.0 * x)
}

fn fract(v: f64) -> f64 {
    v - v.floor()
}

fn round(v: f64) -> f64 {
    let floor = v.floor();
    if v - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

fn fround(v: f64) -> f64 {
    v as f32 as f64
}

fn luma([r, g, b, _]: [f64; 4]) -> f64 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn luminance(src: &Raster, i: usize) -> f64 {
    let pixel = src.pixels[i];
    if src.gray {
        f64::from(pixel[0])
    } else {
        fround(luma(pixel.map(f64::from)))
    }
}

fn gray_at(src: Option<&Raster>, i: usize) -> f64 {
    src.map_or(0.0, |src| luminance(src, i))
}

fn gray(v: f64) -> [f64; 4] {
    [v, v, v, 1.0]
}

fn render(
    ctx: &Context,
    is_gray: bool,
    mut pixel: impl FnMut(f64, f64, usize, usize) -> [f64; 4],
) -> Raster {
    let mut out = Raster::new(ctx.width, ctx.height, is_gray);
    for y in 0..ctx.height {
        for x in 0..ctx.width {
            let (u, v) = (
                (x as f64 + 0.5) / ctx.width as f64,
                (y as f64 + 0.5) / ctx.height as f64,
            );
            let p = pixel(u, v, x, y);
            out.pixels[y * ctx.width + x] = if is_gray {
                gray(clamp01(p[0]))
            } else {
                p.map(clamp01)
            }
            .map(|x| x as f32);
        }
    }
    out
}

type Wrap = (bool, bool);

fn input_wrap(ctx: &Context, i: usize) -> Wrap {
    ctx.input_wrap
        .get(i)
        .copied()
        .unwrap_or((ctx.wrap_x, ctx.wrap_y))
}

fn address(i: isize, size: usize, wrap: bool) -> usize {
    if wrap {
        i.rem_euclid(size as isize) as usize
    } else {
        i.clamp(0, size as isize - 1) as usize
    }
}

fn scalar_sampler(src: &Raster, wrap: Wrap, transparent: bool) -> impl Fn(f64, f64) -> f64 + '_ {
    move |x, y| {
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let (left, top) = (left as isize, top as isize);
        let at = |x, y| {
            if transparent
                && (x < 0 || x >= src.width as isize || y < 0 || y >= src.height as isize)
            {
                return 0.0;
            }
            let i = address(y, src.height, wrap.1) * src.width + address(x, src.width, wrap.0);
            luminance(src, i)
        };
        let (right, bottom) = (left.saturating_add(1), top.saturating_add(1));
        let (a, c) = (at(left, top), at(left, bottom));
        let t = a + (at(right, top) - a) * fx;
        let b = c + (at(right, bottom) - c) * fx;
        t + (b - t) * fy
    }
}

fn color_through(src: &Raster, ctx: &Context, mut run: impl FnMut(&Raster) -> Raster) -> Raster {
    if src.gray {
        return run(src);
    }
    let mut out = Raster::new(ctx.width, ctx.height, false);
    let mut plane = Raster::new(ctx.width, ctx.height, true);
    for c in 0..4 {
        for (to, from) in plane.pixels.iter_mut().zip(&src.pixels) {
            let v = if c == 3 { from[3] } else { from[c] * from[3] };
            *to = [v, v, v, 1.0];
        }
        for (to, from) in out.pixels.iter_mut().zip(run(&plane).pixels) {
            to[c] = from[0];
        }
    }
    for p in &mut out.pixels {
        let alpha = f64::from(p[3]);
        for c in &mut p[..3] {
            *c = if alpha > 0.0 {
                clamp01(f64::from(*c) / alpha) as f32
            } else {
                0.0
            };
        }
        p[3] = clamp01(alpha) as f32;
    }
    out
}

pub fn filter(
    kind: &str,
    p: &Value,
    ins: &[Option<&Raster>],
    ctx: &Context,
) -> Result<Option<Raster>, String> {
    let get = |i: usize| ins.get(i).copied().flatten();
    let fallback = OnceCell::new();
    let src = || {
        get(0).unwrap_or_else(|| {
            fallback.get_or_init(|| {
                Raster::new(
                    ctx.width,
                    ctx.height,
                    matches!(kind, "transform" | "levels" | "meshWarp"),
                )
            })
        })
    };
    let second = get(1);
    Ok(Some(match kind {
        "transform" => geometry::transform(p, src(), ctx),
        "meshWarp" => geometry::mesh_warp(p, src(), ctx)?,
        "swirl" => geometry::swirl(p, src(), second, ctx),
        "polar" => geometry::polar(p, src(), ctx),
        "radialMirror" => geometry::radial_mirror(p, src(), ctx),
        "warp" | "multiWarp" => geometry::distort(p, src(), second, ctx, kind == "multiWarp")?,
        "halftone" => geometry::halftone(p, src(), ctx),
        "shatter" => geometry::shatter(p, src(), ctx),
        "crossProfile" => geometry::cross_profile(p, src(), ctx),
        "blur" => neighborhood::blur(p, src(), ctx),
        "sharpen" => neighborhood::sharpen(p, src(), ctx),
        "celShade" => neighborhood::cel_shade(p, src(), ctx),
        "edgeDetect" => neighborhood::edge_detect(p, src(), ctx),
        "glow" => neighborhood::glow(p, src(), ctx),
        "distance" => distance::distance(p, src(), ctx),
        "outline" => distance::outline(p, src(), ctx),
        "colorize" => distance::colorize(p, [get(0), second, get(2)], ctx),
        "blend" => color::blend(p, [get(0), second, get(2)], ctx),
        "levels" => color::levels(p, src(), ctx),
        "colorAdjust" => color::color_adjust(p, src(), ctx),
        "gradientMap" => color::gradient_map(p, get(0), ctx),
        "setAlpha" => color::set_alpha(p, get(0), second, ctx),
        "threshold" => color::threshold(p, src(), ctx),
        "histogramScan" => color::histogram_scan(p, src(), ctx),
        "autoLevels" => color::auto_levels(p, src(), ctx),
        "posterize" => color::posterize(p, src(), ctx)?,
        "invert" => render(ctx, true, |_, _, x, y| {
            gray(1.0 - luminance(src(), y * ctx.width + x))
        }),
        _ => return Ok(None),
    }))
}
