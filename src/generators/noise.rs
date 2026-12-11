use super::*;
use std::collections::HashMap;

fn fade(t: f64) -> f64 {
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}
pub(super) fn gradient_noise(x: f64, y: f64, seed: f64, periods: Option<Point>) -> f64 {
    let ix = x.floor();
    let iy = y.floor();
    let fx = x - ix;
    let fy = y - iy;
    let grad = |mut cx: f64, mut cy: f64, dx, dy| {
        if let Some([px, py]) = periods {
            cx = ((cx % px) + px) % px;
            cy = ((cy % py) + py) % py;
        }
        let a = 6.283185307 * lattice(int32(cx), int32(cy), seed);
        a.cos() * dx + a.sin() * dy
    };
    mix(
        mix(
            grad(ix, iy, fx, fy),
            grad(ix + 1.0, iy, fx - 1.0, fy),
            fade(fx),
        ),
        mix(
            grad(ix, iy + 1.0, fx, fy - 1.0),
            grad(ix + 1.0, iy + 1.0, fx - 1.0, fy - 1.0),
            fade(fx),
        ),
        fade(fy),
    )
}

pub(super) fn blob_field(p: &Value, ctx: &Context) -> Raster {
    let count = num(p, "count", 7.0).trunc().max(1.0) as i32;
    let size = num(p, "size", 0.9).max(1e-6);
    let spread = num(p, "spread", 0.4);
    let spread_x = num(p, "spreadX", 1.0).max(0.0);
    let spread_y = num(p, "spreadY", 1.0).max(0.0);
    let taper = num(p, "taper", 0.5);
    let seed = num(p, "seed", 5.0);
    let base = size * 0.2;
    let mut blobs = vec![[0.5 + (lattice(0, 0, seed) - 0.5) * 0.06, 0.56, base]];
    for i in 1..count {
        let a = lattice(i, 1, seed) * 6.283185;
        let d = (0.10 + lattice(i, 2, seed) * 0.13) * (0.4 + spread);
        let x = 0.5 + a.cos() * d * spread_x;
        let y = 0.54 + a.sin() * d * 0.8 * spread_y;
        let top = c01(1.0 - (y - 0.3) / 0.5);
        let radius = (0.09 + lattice(i, 3, seed) * 0.09) * size * (1.0 - taper * 0.45 * top);
        blobs.push([x, y, (0.03 * size).max(radius)]);
    }
    let max_radius = blobs.iter().map(|b| b[2]).fold(0.0, f64::max);
    let amplitude = num(p, "wobble", 0.35) * 0.08;
    let k = num(p, "fuse", 0.4) * 0.06;
    let noise = |u: f64, v: f64, offset: f64| {
        let a = 1.414 * gradient_noise(u * 4.0, v * 4.0, seed + offset, Some([4.0; 2]));
        let b = 1.414 * gradient_noise(u * 8.0, v * 8.0, seed + offset + 131.0, Some([8.0; 2]));
        c01(0.5 + (a + 0.5 * b) / 3.0)
    };
    scalar_field(ctx, |u, v| {
        let (x, y) = if amplitude > 0.0 {
            (
                u + (noise(u, v, 91.0) - 0.5) * amplitude,
                v + (noise(u, v, 173.0) - 0.5) * amplitude,
            )
        } else {
            (u, v)
        };
        let mut height: f64 = 0.0;
        for &[bx, by, r] in &blobs {
            let d2 = sq(x - bx) + sq(y - by);
            if d2 >= r * r {
                continue;
            }
            let h = (r * r - d2).sqrt();
            if height == 0.0 || k <= 1e-6 {
                height = height.max(h);
            } else {
                let q = c01(0.5 + 0.5 * (h - height) / k);
                height = height * (1.0 - q) + h * q + k * q * (1.0 - q);
            }
        }
        if max_radius > 0.0 {
            c01(height / max_radius)
        } else {
            0.0
        }
    })
}

pub(super) fn perlin(p: &Value, ctx: &Context) -> Raster {
    let mut sx = num(p, "scale", 4.0);
    if sx < 0.0 {
        sx = 1.0;
    }
    let sy = nonzero(num(p, "scaleY", 0.0).trunc().max(0.0), sx);
    if sy != sx && sx < 1.0 {
        sx = 1.0;
    }
    let octaves = num(p, "octaves", 3.0).ceil().max(1.0) as i32;
    let gain = bounded(p, "gain", 0.5, 0.0, 1.0);
    let lacunarity = bounded(p, "lacunarity", 2.0, 1.0, 4.0);
    let seed = num(p, "seed", 3.0);
    let mode = string(p, "mode", "fbm");
    let (s, c) = angle(p, "angle", 0.0).sin_cos();
    let layers: Vec<_> = (0..octaves)
        .map(|i| (lacunarity.powi(i), gain.powi(i), seed + i as f64 * 131.0))
        .collect();
    let weights: f64 = layers.iter().map(|l| l.1).sum();
    let spread = weights / layers.iter().map(|l| sq(l.1)).sum::<f64>().sqrt();
    let contrast = bounded(p, "contrast", 1.0, 0.0, 8.0);
    let full_range = p["fullRange"] != Value::Bool(false);
    let image = scalar_field(ctx, |u, v| {
        let mut x = ((u - 0.5) * c + (v - 0.5) * s + 0.5) * sx;
        let mut y = ((v - 0.5) * c - (u - 0.5) * s + 0.5) * sy;
        if mode == "flow" {
            let dx = gradient_noise(x + 1.7, y + 9.2, seed + 2131.0, Some([sx, sy]));
            let dy = gradient_noise(x + 8.3, y + 2.8, seed + 3719.0, Some([sx, sy]));
            x += 0.85 * 1.414 * dx;
            y += 0.85 * 1.414 * dy;
        }
        let mut sum = 0.0;
        let mut feedback: f64 = 1.0;
        for &(f, weight, seed) in &layers {
            let n = 1.414 * gradient_noise(x * f, y * f, seed, Some([sx * f, sy * f]));
            if mode == "hetero" {
                let signal = weight * (0.7 + n);
                feedback = feedback.min(1.0) * signal;
                sum += feedback;
            } else {
                let signal = match mode {
                    "billow" | "turb" | "marble" => n.abs(),
                    "ridged" => sq(1.0 - n.abs()),
                    _ => n * 0.5 + 0.5,
                };
                sum += weight * signal;
            }
        }
        let mut value = sum / weights;
        if mode == "hetero" {
            value = 0.42 * sum;
        }
        if mode == "marble" {
            value = 0.5 + 0.5 * (TAU * (x * round(sx / 2.0).max(1.0) + 1.6 * value)).sin();
        }
        value = c01(value) as f32 as f64;
        if full_range {
            let signed = (value - 0.5) * 2.0;
            match mode {
                "fbm" | "flow" => value = 0.5 + signed * spread / 1.391,
                "billow" => value = ((signed + 0.5012) * spread + 0.68) / 1.68,
                _ => (),
            }
        }
        0.5 + (value - 0.5) * contrast
    });
    noise_output(image, p, ctx)
}

fn noise_output(image: Raster, p: &Value, ctx: &Context) -> Raster {
    if string(p, "output", "") != "line" {
        return image;
    }
    let w = image.width;
    let h = image.height;
    let count = round(num(p, "lineCount", 1.0)).max(1.0);
    let level = c01(num(p, "lineLevel", 0.5));
    let half = (num(p, "lineWidth", 0.006) * w as f64 / 2.0).max(1e-6);
    let inner = half * (1.0 - c01(num(p, "lineSoft", 0.3)));
    let mut result = blank(ctx);
    let v = |x: usize, y: usize| image.pixels[y * w + x][0] as f64;
    for y in 0..h {
        let up = if y > 0 {
            y - 1
        } else if ctx.wrap_y {
            h - 1
        } else {
            y
        };
        let down = if y + 1 < h {
            y + 1
        } else if ctx.wrap_y {
            0
        } else {
            y
        };
        for x in 0..w {
            let left = if x > 0 {
                x - 1
            } else if ctx.wrap_x {
                w - 1
            } else {
                x
            };
            let right = if x + 1 < w {
                x + 1
            } else if ctx.wrap_x {
                0
            } else {
                x
            };
            let gx = (v(right, y) - v(left, y)) / if left == x || right == x { 1.0 } else { 2.0 };
            let gy = (v(x, down) - v(x, up)) / if up == y || down == y { 1.0 } else { 2.0 };
            let bands = v(x, y) * count - level;
            let d = (bands - round(bands)).abs() / (count * gx.hypot(gy).max(1e-6));
            result.pixels[y * w + x] = gray(if d <= inner {
                1.0
            } else if d >= half {
                0.0
            } else {
                1.0 - smooth((d - inner) / (half - inner))
            });
        }
    }
    result
}

fn hash2(seed: u32, x: i32, y: i32) -> f64 {
    (avalanche(
        seed.wrapping_mul(0x9e3779b1)
            ^ (x as u32).wrapping_mul(0x85ebca77)
            ^ (y as u32).wrapping_mul(0xc2b2ae3d),
    ) >> 8) as f64
        / 16777216.0
}

struct NoiseSlice {
    cells: usize,
    z: f64,
    w: f64,
    tile: bool,
    seed: u32,
    rows: [Vec<[f64; 3]>; 2],
    keys: [usize; 2],
}
impl NoiseSlice {
    fn new(cells: usize, z: f64, w: f64, tile: bool, seed: u32) -> Self {
        Self {
            cells,
            z,
            w,
            tile,
            seed,
            rows: std::array::from_fn(|_| vec![[0.0; 3]; cells + 1]),
            keys: [usize::MAX; 2],
        }
    }
    fn horizontal(&mut self, y: usize, i: usize, fx: f64, fy: f64, ax: f64) -> f64 {
        let slot = y % 2;
        let data = &mut self.rows[slot];
        if self.keys[slot] != y {
            self.keys[slot] = y;
            let z0 = self.z.floor();
            let w0 = self.w.floor();
            let fz = self.z - z0;
            let fw = self.w - w0;
            let az = fade(fz);
            let aw = fade(fw);
            let hy = if self.tile { y % self.cells } else { y } as u32;
            for (x, item) in data.iter_mut().enumerate() {
                let hx = if self.tile { x % self.cells } else { x } as u32;
                let (mut gx, mut gy, mut intercept) = (0.0, 0.0, 0.0);
                for dw in 0..2 {
                    for dz in 0..2 {
                        let h = avalanche(
                            self.seed
                                ^ hx.wrapping_mul(0x9e3779b9)
                                ^ hy.wrapping_mul(0x85ebca6b)
                                ^ (int32(z0 + dz as f64) as u32).wrapping_mul(0xc2b2ae35)
                                ^ (int32(w0 + dw as f64) as u32).wrapping_mul(0x27d4eb2f),
                        );
                        let missing = h & 3;
                        let weight = (if dw == 1 { aw } else { 1.0 - aw })
                            * (if dz == 1 { az } else { 1.0 - az })
                            / 3.0f64.sqrt();
                        let sign = |bit: u32| if h & bit != 0 { -weight } else { weight };
                        if missing != 0 {
                            gx += sign(4);
                        }
                        if missing != 1 {
                            gy += sign(8);
                        }
                        if missing != 2 {
                            intercept += sign(16) * (fz - dz as f64);
                        }
                        if missing != 3 {
                            intercept += sign(32) * (fw - dw as f64);
                        }
                    }
                }
                *item = [gx, gy, intercept];
            }
        }
        let dot = |[gx, gy, intercept]: [f64; 3], x| gx * x + gy * fy + intercept;
        let left = dot(data[i], fx);
        let right = dot(data[i + 1], fx - 1.0);
        left + ax * (right - left)
    }
    fn sample(&mut self, u: f64, v: f64) -> f64 {
        let x = u * self.cells as f64;
        let y = v * self.cells as f64;
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let fx = x - x0 as f64;
        let fy = y - y0 as f64;
        let ax = fade(fx);
        let a = self.horizontal(y0, x0, fx, fy, ax);
        let b = self.horizontal(y0 + 1, x0, fx, fy - 1.0, ax);
        a + fade(fy) * (b - a)
    }
}
pub(super) fn animated(p: &Value, ctx: &Context) -> Raster {
    let scale = num(p, "scale", 4.0).trunc().clamp(1.0, 32.0) as usize;
    let octaves = num(p, "octaves", 3.0).trunc().clamp(1.0, 6.0) as i32;
    let gain = bounded(p, "gain", 0.5, 0.1, 0.9);
    let speed = bounded(p, "speed", 2.0, 0.01, 16.0);
    let t = num(p, "t", 0.0);
    let seed = int32(num(p, "seed", 7.0)) as u32;
    let looped = flag(p, "loop", true);
    let phase = fract(t) * TAU;
    let (z, w) = if looped {
        (
            5.25 + phase.cos() * speed / TAU,
            8.5 + phase.sin() * speed / TAU,
        )
    } else {
        (5.25 + t * speed, 8.5)
    };
    let mut weights = 0.0;
    let mut squares = 0.0;
    let mut layers: Vec<_> = (0..octaves)
        .map(|i| {
            let frequency = 1usize << i;
            let weight = gain.powi(i);
            weights += weight;
            squares += weight * weight;
            (
                weight,
                NoiseSlice::new(
                    scale * frequency,
                    z * frequency as f64,
                    w * frequency as f64,
                    ctx.wrap_x || ctx.wrap_y,
                    seed.wrapping_add(131 * i as u32),
                ),
            )
        })
        .collect();
    let spread = weights / squares.sqrt();
    scalar_field(ctx, |u, v| {
        let sum: f64 = layers
            .iter_mut()
            .map(|(weight, f)| *weight * f.sample(u, v))
            .sum();
        let value = c01(0.5 + sum / weights) as f32 as f64;
        if flag(p, "fullRange", true) {
            (spread * (value - 0.5) + 0.4028) / 0.8056
        } else {
            value
        }
    })
}

fn grain(p: &Value, ctx: &Context) -> Raster {
    let grid = count(p, "grainScale", 512.0, 1, 2048);
    let density = c01(num(p, "density", 1.0));
    let contrast = num(p, "contrast", 1.0);
    let seed = int32(num(p, "seed", 5.0)) as u32;
    let (width, height) = (ctx.width, ctx.height);
    let mut image = blank(ctx);
    for y in 0..height {
        let top = y * grid;
        let bottom = (y + 1) * grid;
        for x in 0..width {
            let left = x * grid;
            let right = (x + 1) * grid;
            let mut sum = 0.0;
            for j in top / height..bottom.div_ceil(height) {
                let dy = bottom.min((j + 1) * height) - top.max(j * height);
                let jj = (j % grid) as i32;
                for i in left / width..right.div_ceil(width) {
                    let ii = (i % grid) as i32;
                    if hash2(seed, ii, jj) >= density {
                        continue;
                    }
                    let dx = right.min((i + 1) * width) - left.max(i * width);
                    sum += (dx * dy) as f64
                        * hash2(seed.wrapping_add(0x68e31da4), ii, jj).powf(contrast);
                }
            }
            image.pixels[y * width + x] = gray(sum / (grid * grid) as f64);
        }
    }
    image
}

pub(super) fn cells(p: &Value, ctx: &Context) -> Raster {
    let mode = string(p, "mode", "f1");
    if mode == "grain" {
        return noise_output(grain(p, ctx), p, ctx);
    }
    let scale = num(p, "scale", 6.0);
    let sx = if scale < 0.0 && mode != "voronoise" {
        1.0
    } else {
        scale
    };
    let sy = nonzero(num(p, "scaleY", 0.0).trunc().max(0.0), sx);
    let seed = num(p, "seed", 5.0);
    let jitter = bounded(p, "jitter", 1.0, 0.0, 1.0);
    let contrast = num(p, "contrast", 1.0);
    let softness = bounded(p, "smooth", 0.25, 0.0, 2.0);
    let (s, c) = angle(p, "angle", 0.0).sin_cos();
    let mut geometry = matches!(mode, "border" | "facet" | "junction")
        .then(|| CellGeometry::new(p, sx, sy, jitter, seed));
    let mut points: HashMap<i64, [f64; 3]> = HashMap::new();
    let k = 1.0 / softness.max(0.001);
    let span = if mode == "voronoise" {
        ((3.912 / k).sqrt() + 0.5 - 1e-9).ceil().clamp(1.0, 3.0) as i32
    } else {
        1
    };
    let image = scalar_field(ctx, |u, v| {
        let x = ((u - 0.5) * c + (v - 0.5) * s + 0.5) * sx;
        let y = ((v - 0.5) * c - (u - 0.5) * s + 0.5) * sy;
        if let Some(geo) = &mut geometry {
            return geo.value(x, y).powf(contrast);
        }
        let ax = x.floor() as i32;
        let ay = y.floor() as i32;
        let (mut near, mut next, mut tint, mut mixed, mut total) =
            (f64::INFINITY, f64::INFINITY, 0.0, 0.0, 0.0);
        for yy in ay - span..=ay + span {
            for xx in ax - span..=ax + span {
                let rx = int32(((xx as f64 % sx) + sx) % sx);
                let ry = int32(((yy as f64 % sy) + sy) % sy);
                let key = rx as i64 * 131071 + ry as i64;
                let [dx, dy, value] = *points.entry(key).or_insert_with(|| {
                    [
                        lattice(rx, ry, seed),
                        lattice(rx, ry, seed + 777.0),
                        lattice(rx, ry, seed + 555.0),
                    ]
                });
                let d2 = sq(x - xx as f64 - 0.5 - (dx - 0.5) * jitter)
                    + sq(y - yy as f64 - 0.5 - (dy - 0.5) * jitter);
                if mode == "voronoise" && d2 < near {
                    let rescale = (-k * (near - d2)).exp();
                    total *= rescale;
                    mixed *= rescale;
                }
                if d2 < near {
                    next = near;
                    near = d2;
                    tint = value;
                } else if d2 < next {
                    next = d2;
                }
                if mode == "voronoise" {
                    let weight = (-k * (d2 - near)).exp();
                    total += weight;
                    mixed += value * weight;
                }
            }
        }
        let d1 = near.sqrt();
        let d2 = next.sqrt();
        let gap = d2 - d1;
        let value = match mode {
            "edge" | "crackle" => 1.0 - gap * 2.2,
            "crystal" => gap * 1.5,
            "value" => tint,
            "voronoise" => {
                if total == 0.0 {
                    tint
                } else {
                    mixed / total
                }
            }
            "f2" => d2,
            _ => 1.0 - d1 * 1.25,
        };
        c01(value).powf(contrast)
    });
    noise_output(image, p, ctx)
}

#[derive(Clone, Copy)]
struct Site {
    index: i32,
    x: i32,
    y: i32,
    dx: f64,
    dy: f64,
    id: f64,
}
#[derive(Default)]
struct Features {
    points: Vec<Point>,
    segments: Vec<[Point; 2]>,
    rays: Vec<[f64; 6]>,
}
struct CellGeometry<'a> {
    sx: f64,
    sy: f64,
    jitter: f64,
    seed: f64,
    mode: &'a str,
    side: &'a str,
    vary: f64,
    breaks: f64,
    extend: f64,
    share: f64,
    range: f64,
    stride: i32,
    sites: HashMap<i32, Site>,
    features: HashMap<i32, Features>,
}
impl<'a> CellGeometry<'a> {
    fn new(p: &'a Value, sx: f64, sy: f64, jitter: f64, seed: f64) -> Self {
        let mode = string(p, "mode", "");
        let side = string(p, "edgeSide", "both");
        let side = if mode == "border" && matches!(side, "stack" | "light") {
            side
        } else {
            "both"
        };
        let uneven = mode == "border" && side == "both";
        let edge = |key| if uneven { c01(num(p, key, 0.0)) } else { 0.0 };
        Self {
            sx,
            sy,
            jitter,
            seed,
            mode,
            side,
            vary: edge("edgeVary"),
            breaks: edge("edgeBreak"),
            extend: edge("edgeExtend"),
            share: if mode == "junction" {
                c01(num(p, "spotShare", 0.4))
            } else {
                0.0
            },
            range: if mode == "junction" {
                num(p, "spotSize", 0.08)
            } else {
                num(p, "edgeWidth", 0.05)
            }
            .max(1e-6),
            stride: (sx.ceil() + 1.0) as i32,
            sites: HashMap::new(),
            features: HashMap::new(),
        }
    }
    fn site(&mut self, x: i32, y: i32) -> Site {
        let cell_index = |position: i32, period: f64| {
            if position >= 0 && (position as f64) < period {
                position
            } else {
                int32(((position as f64 % period) + period) % period)
            }
        };
        let (x, y) = (cell_index(x, self.sx), cell_index(y, self.sy));
        let index = y.wrapping_mul(self.stride).wrapping_add(x);
        let centered = (1.0 - self.jitter) * 0.5;
        *self.sites.entry(index).or_insert_with(|| Site {
            index,
            x,
            y,
            dx: lattice(x, y, self.seed) * self.jitter + centered,
            dy: lattice(x, y, self.seed + 777.0) * self.jitter + centered,
            id: lattice(x, y, self.seed + 555.0),
        })
    }
    fn edge_seed(&self) -> u32 {
        int32(self.seed) as u32
    }
    fn width_at(&self, a: i32, b: i32) -> f64 {
        if self.vary > 0.0 {
            1.0 - 0.9 * self.vary * sq(hash2(self.edge_seed(), a, b))
        } else {
            1.0
        }
    }
    fn broken(&self, a: i32, b: i32) -> bool {
        self.breaks > 0.0 && hash2(self.edge_seed().wrapping_add(0x51ed270b), a, b) < self.breaks
    }
    fn features(&mut self, cell: Site) -> &Features {
        if !self.features.contains_key(&cell.index) {
            let value = self.cell_features(cell);
            self.features.insert(cell.index, value);
        }
        &self.features[&cell.index]
    }
    fn cell_features(&mut self, cell: Site) -> Features {
        let mut sites = Vec::with_capacity(25);
        for y in cell.y - 2..=cell.y + 2 {
            for x in cell.x - 2..=cell.x + 2 {
                let site = self.site(x, y);
                sites.push((site, x as f64 + site.dx, y as f64 + site.dy));
            }
        }
        let (_, cx, cy) = sites[12];
        let distinct = |list: &[Point], x: f64, y: f64| {
            !list.iter().any(|[a, b]| sq(x - a) + sq(y - b) < 1e-12)
        };
        let mut f = Features::default();
        let mut ends: [Vec<Point>; 25] = std::array::from_fn(|_| Vec::new());
        let seed = self.edge_seed();
        for (i, &(a, x0, y0)) in sites.iter().enumerate() {
            if i == 12 {
                continue;
            }
            let (ax, ay) = (x0 - cx, y0 - cy);
            let aa = ax * ax + ay * ay;
            for (j, &(b, x1, y1)) in sites.iter().enumerate().skip(i + 1) {
                if j == 12 {
                    continue;
                }
                let (bx, by) = (x1 - cx, y1 - cy);
                let det = 2.0 * (ax * by - ay * bx);
                if det.abs() < 1e-9 {
                    continue;
                }
                let bb = bx * bx + by * by;
                let x = (by * aa - ay * bb) / det;
                let y = (ax * bb - bx * aa) / det;
                let radius2 = x * x + y * y;
                if radius2 > 2.25
                    || sites.iter().enumerate().any(|(k, &(_, sx, sy))| {
                        k != 12
                            && k != i
                            && k != j
                            && sq(sx - cx - x) + sq(sy - cy - y) < radius2 - 1e-9
                    })
                {
                    continue;
                }
                if self.side != "both" {
                    if distinct(&ends[i], x, y) {
                        ends[i].push([x, y]);
                    }
                    if distinct(&ends[j], x, y) {
                        ends[j].push([x, y]);
                    }
                }
                let low = a.index.min(b.index);
                let high = a.index.max(b.index);
                let vx = cx + x - cell.x as f64;
                let vy = cy + y - cell.y as f64;
                if self.share > 0.0 && low != high && low != cell.index && high != cell.index {
                    let first = low.min(cell.index);
                    let last = high.max(cell.index);
                    let mid = low
                        .wrapping_add(high)
                        .wrapping_add(cell.index)
                        .wrapping_sub(first)
                        .wrapping_sub(last);
                    if hash2(
                        seed.wrapping_add(0x3c6ef372)
                            .wrapping_add((first as u32).wrapping_mul(0x9e3779b1)),
                        mid,
                        last,
                    ) < self.share
                        && distinct(&f.points, vx, vy)
                    {
                        f.points.push([vx, vy]);
                    }
                }
                if self.extend <= 0.0 || low == high || self.broken(low, high) {
                    continue;
                }
                let ray_seed = seed.wrapping_add((cell.index as u32).wrapping_mul(0x9e3779b1));
                if hash2(ray_seed.wrapping_add(0x68e31da4), low, high) > 0.45 {
                    continue;
                }
                let (mut dx, mut dy) = (-(y1 - y0), x1 - x0);
                if dx * x + dy * y > 0.0 {
                    dx = -dx;
                    dy = -dy;
                }
                dx /= self.sx;
                dy /= self.sy;
                let length = (dx * dx + dy * dy).sqrt();
                if length > 0.0 {
                    f.rays.push([
                        vx,
                        vy,
                        dx / length,
                        dy / length,
                        2.0 * self.extend / (self.sx * self.sy).sqrt()
                            * (0.3 + 0.7 * hash2(ray_seed.wrapping_add(0x1b873593), low, high)),
                        self.width_at(low, high),
                    ]);
                }
            }
        }
        if self.side != "both" {
            for (i, &(neighbor, x, y)) in sites.iter().enumerate() {
                if let [a, b] = ends[i].as_slice() {
                    let lit = if self.side == "stack" {
                        cell.id > neighbor.id
                    } else {
                        (x - cx) / self.sx * -0.6 + (y - cy) / self.sy * -0.8 > 0.0
                    };
                    if lit {
                        f.segments.push([*a, *b]);
                    }
                }
            }
        }
        f
    }
    fn value(&mut self, u: f64, v: f64) -> f64 {
        if self.mode == "junction" && self.share == 0.0 {
            return 0.0;
        }
        let (x0, y0) = (u.floor() as i32, v.floor() as i32);
        let (mut best, mut cell, mut cx, mut cy, mut wx, mut wy) =
            (f64::INFINITY, self.site(x0, y0), x0, y0, 0.0, 0.0);
        for y in y0 - 1..=y0 + 1 {
            for x in x0 - 1..=x0 + 1 {
                let site = self.site(x, y);
                let dx = u - (x as f64 + site.dx);
                let dy = v - (y as f64 + site.dy);
                let q = dx * dx + dy * dy;
                if q < best {
                    best = q;
                    cell = site;
                    cx = x;
                    cy = y;
                    wx = dx;
                    wy = dy;
                }
            }
        }
        if self.mode == "facet" {
            let a = lattice(cell.x, cell.y, self.seed + 333.0) * TAU;
            return c01(0.5 + (wx * a.cos() + wy * a.sin()) * 0.8);
        }
        let mut distance = f64::INFINITY;
        let (sx, sy) = (self.sx, self.sy);
        if self.side != "both" {
            let (qx, qy) = (wx / sx, wy / sy);
            for &[[x0, y0], [x1, y1]] in &self.features(cell).segments {
                let (ax, ay) = (x0 / sx, y0 / sy);
                let (dx, dy) = (x1 / sx - ax, y1 / sy - ay);
                let length2 = dx * dx + dy * dy;
                let t = if length2 > 0.0 {
                    c01(((qx - ax) * dx + (qy - ay) * dy) / length2)
                } else {
                    0.0
                };
                distance = distance.min(sq(qx - ax - t * dx) + sq(qy - ay - t * dy));
            }
            return c01(distance.sqrt() / self.range);
        }
        for y in cy - 2..=cy + 2 {
            for x in cx - 2..=cx + 2 {
                let site = self.site(x, y);
                if self.mode == "junction" {
                    for &[px, py] in &self.features(site).points {
                        distance = distance
                            .min(sq((u - x as f64 - px) / sx) + sq((v - y as f64 - py) / sy));
                    }
                    continue;
                }
                if self.extend > 0.0 {
                    for &[px, py, dx, dy, length, width] in &self.features(site).rays {
                        let ox = (u - x as f64 - px) / sx;
                        let oy = (v - y as f64 - py) / sy;
                        let t = ox * dx + oy * dy;
                        if t < 0.0 || t >= length {
                            continue;
                        }
                        let d = (sq(ox - t * dx) + sq(oy - t * dy)).sqrt()
                            / (width * (1.0 - sq(t / length)));
                        distance = distance.min(d);
                    }
                }
                if x == cx && y == cy {
                    continue;
                }
                let dx = u - (x as f64 + site.dx);
                let dy = v - (y as f64 + site.dy);
                let (nx, ny) = (wx - dx, wy - dy);
                let length = (sq(nx * sx) + sq(ny * sy)).sqrt();
                if length <= 0.0 {
                    continue;
                }
                let lo = cell.index.min(site.index);
                let hi = cell.index.max(site.index);
                let mut width = self.width_at(lo, hi);
                if self.broken(lo, hi) {
                    let stop = hash2(self.edge_seed().wrapping_add(0x2545f491), lo, hi);
                    if stop < 0.3 {
                        continue;
                    }
                    let sign = if cell.index < site.index { 1.0 } else { -1.0 };
                    let mut along = -0.5 * ((wx + dx) * (-ny * sign) + (wy + dy) * (nx * sign))
                        / (nx * nx + ny * ny);
                    if stop > 0.65 {
                        along = -along;
                    }
                    let fade = 0.5 + along * 2.2 + (stop - 0.65) * 0.6;
                    if fade <= 0.0 {
                        continue;
                    }
                    if fade < 1.0 {
                        width *= smooth(fade);
                    }
                }
                distance = distance.min((0.5 * (dx * dx + dy * dy - best) / length) / width);
            }
        }
        if self.mode == "junction" {
            1.0 - c01(distance.sqrt() / self.range)
        } else {
            c01(distance / self.range)
        }
    }
}
