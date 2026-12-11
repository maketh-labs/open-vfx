use super::{clamp, mix, Raster};

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub(super) struct Cell {
    pub bounds: Bounds,
    pub gray: bool,
    pub border: usize,
    pub area_resize: bool,
    pub dilate: bool,
    pub repeat: (bool, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Coverage {
    Empty,
    Thin,
    Sufficient,
}

fn has_visible_alpha(pixel: &[f32; 4]) -> bool {
    pixel[3] >= 1.0 / 510.0
}

pub(super) fn mixed_alpha(raster: &Raster) -> bool {
    raster.pixels.split_first().is_some_and(|(first, rest)| {
        let visible = has_visible_alpha(first);
        rest.iter().any(|pixel| has_visible_alpha(pixel) != visible)
    })
}

pub(super) fn thin_coverage(raster: &Raster) -> Coverage {
    let minimum = 0.003 * raster.pixels.len() as f64;
    let channel = if raster.gray { 0 } else { 3 };
    let mut visible = 0;
    for pixel in &raster.pixels {
        if pixel[channel] > 0.02 {
            visible += 1;
            if visible as f64 >= minimum {
                return Coverage::Sufficient;
            }
        }
    }
    if visible == 0 {
        Coverage::Empty
    } else {
        Coverage::Thin
    }
}

pub(super) fn crop(raster: &Raster, bounds: Bounds) -> Raster {
    let Bounds { x, y, w, h } = bounds;
    let mut result = Raster::new(w, h, raster.gray);
    for row in 0..h {
        let start = (y + row) * raster.width + x;
        result.pixels[row * w..(row + 1) * w].copy_from_slice(&raster.pixels[start..start + w]);
    }
    result
}

fn pixel_area(raster: &Raster, x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    let width = raster.width as f64;
    let height = raster.height as f64;
    let left = x as f64 * width / w as f64;
    let right = (x + 1) as f64 * width / w as f64;
    let top = y as f64 * height / h as f64;
    let bottom = (y + 1) as f64 * height / h as f64;
    let area = (right - left) * (bottom - top);
    let mut sum = [0.0; 4];
    for sy in top.floor() as usize..bottom.ceil() as usize {
        let coverage_y = ((sy + 1) as f64).min(bottom) - (sy as f64).max(top);
        for sx in left.floor() as usize..right.ceil() as usize {
            let coverage_x = ((sx + 1) as f64).min(right) - (sx as f64).max(left);
            let weight = coverage_x * coverage_y;
            for (channel, amount) in sum.iter_mut().zip(raster.pixels[sy * raster.width + sx]) {
                *channel += f64::from(amount) * weight;
            }
        }
    }
    sum.map(|channel| (channel / area) as f32)
}

fn resized_pixel(raster: &Raster, x: usize, y: usize, w: usize, h: usize) -> [f32; 4] {
    let px = (x as f64 + 0.5) / w as f64 * raster.width as f64 - 0.5;
    let py = (y as f64 + 0.5) / h as f64 * raster.height as f64 - 0.5;
    let (x0, y0) = (px.floor(), py.floor());
    let (fx, fy) = (px - x0, py - y0);
    let at = |sx, sy, channel: usize| {
        let sx = (sx as isize).clamp(0, raster.width as isize - 1) as usize;
        let sy = (sy as isize).clamp(0, raster.height as isize - 1) as usize;
        let pixel = raster.pixels[sy * raster.width + sx];
        f64::from(if !raster.gray && channel < 3 {
            pixel[channel] * pixel[3]
        } else {
            pixel[channel]
        })
    };
    let channel = |c| {
        mix(
            mix(at(x0, y0, c), at(x0 + 1.0, y0, c), fx),
            mix(at(x0, y0 + 1.0, c), at(x0 + 1.0, y0 + 1.0, c), fx),
            fy,
        )
    };
    let alpha = if raster.gray { 1.0 } else { channel(3) };
    let mut color = [0.0; 4];
    for (c, value) in color.iter_mut().take(3).enumerate() {
        *value = if raster.gray {
            channel(c)
        } else if alpha > 0.0 {
            clamp(channel(c) / alpha)
        } else {
            0.0
        } as f32;
    }
    color[3] = alpha as f32;
    color
}

fn to_byte(value: f64) -> u8 {
    (clamp(value) * 255.0).round() as u8
}

pub(super) fn write_cell(bytes: &mut [u8], width: usize, raster: &Raster, cell: Cell) {
    let Bounds { x: x0, y: y0, w, h } = cell.bounds;
    let padding = cell.border.min((w.min(h) - 1) / 2);
    let inner_w = w - padding * 2;
    let inner_h = h - padding * 2;
    let dst = |x, y| ((y0 + y) * width + x0 + x) * 4;
    if raster.gray && padding > 0 && !cell.gray {
        for y in 0..h {
            for x in 0..w {
                bytes[dst(x, y) + 3] = 255;
            }
        }
    }
    let mut floats = cell.dilate.then(|| vec![[0.0; 4]; w * h]);
    for y in 0..inner_h {
        for x in 0..inner_w {
            let pixel = if (inner_w, inner_h) == (raster.width, raster.height) {
                raster.pixels[y * inner_w + x]
            } else if cell.area_resize {
                pixel_area(raster, x, y, inner_w, inner_h)
            } else {
                resized_pixel(raster, x, y, inner_w, inner_h)
            };
            let out = dst(x + padding, y + padding);
            if cell.gray {
                let [r, g, b, a] = pixel.map(f64::from);
                let value = to_byte(if raster.gray {
                    r
                } else {
                    (0.299 * r + 0.587 * g + 0.114 * b) * a
                });
                bytes[out..out + 4].copy_from_slice(&[value, value, value, 255]);
            } else if let Some(floats) = &mut floats {
                floats[(y + padding) * w + x + padding] = pixel;
            } else {
                bytes[out..out + 4].copy_from_slice(&pixel.map(|value| to_byte(f64::from(value))));
            }
        }
    }
    if let Some(mut floats) = floats {
        dilate(&mut floats, w, h, cell.repeat);
        for (i, pixel) in floats.iter().enumerate() {
            let out = dst(i % w, i / w);
            bytes[out..out + 4].copy_from_slice(&pixel.map(|value| to_byte(f64::from(value))));
        }
    }
}

pub(super) fn repeat_axes(raster: &Raster, trail: bool) -> (bool, bool) {
    let (w, h) = (raster.width, raster.height);
    if w <= 2 || h <= 2 {
        return (true, !trail);
    }
    let difference = |a: usize, b: usize| {
        let a = raster.pixels[a].map(f64::from);
        let b = raster.pixels[b].map(f64::from);
        if raster.gray {
            return (a[0] - b[0]).abs();
        }
        let aa = clamp(a[3]);
        let ba = clamp(b[3]);
        ((a[0] * aa - b[0] * ba).abs()
            + (a[1] * aa - b[1] * ba).abs()
            + (a[2] * aa - b[2] * ba).abs()
            + (aa - ba).abs())
            / 4.0
    };
    let (mut sx, mut sy, mut ix, mut iy) = (0.0, 0.0, 0.0, 0.0);
    for y in 0..h {
        sx += difference(y * w + w - 1, y * w);
        for x in 1..w {
            ix += difference(y * w + x, y * w + x - 1);
        }
    }
    for x in 0..w {
        sy += difference((h - 1) * w + x, x);
        for y in 1..h {
            iy += difference(y * w + x, (y - 1) * w + x);
        }
    }
    sx /= h as f64;
    sy /= w as f64;
    ix /= (h * (w - 1)) as f64;
    iy /= (w * (h - 1)) as f64;
    (
        !(sx > 0.06 && sx > 2.0 * ix),
        !trail && !(sy > 0.06 && sy > 2.0 * iy),
    )
}

fn dilate(pixels: &mut [[f32; 4]], width: usize, height: usize, repeat: (bool, bool)) {
    let mut known: Vec<_> = pixels.iter().map(has_visible_alpha).collect();
    let visible = known.iter().filter(|&&value| value).count();
    if visible == 0 || visible == pixels.len() {
        return;
    }
    let (w, h) = (width as isize, height as isize);
    let neighbor_indices = |i: usize| {
        let (x, y) = ((i % width) as isize, (i / width) as isize);
        (-1..=1).flat_map(move |dy| {
            (-1..=1).filter_map(move |dx| {
                if dx == 0 && dy == 0 {
                    return None;
                }
                let mut nx = x + dx;
                let mut ny = y + dy;
                if repeat.0 {
                    nx = nx.rem_euclid(w);
                }
                if repeat.1 {
                    ny = ny.rem_euclid(h);
                }
                (nx >= 0 && nx < w && ny >= 0 && ny < h).then_some((ny * w + nx) as usize)
            })
        })
    };
    let mut queued = vec![false; pixels.len()];
    let mut candidates = Vec::new();
    for i in 0..pixels.len() {
        if !known[i] && neighbor_indices(i).any(|j| known[j]) {
            candidates.push(i);
            queued[i] = true;
        }
    }
    for _ in 0..8 {
        if candidates.is_empty() {
            break;
        }
        for &i in &candidates {
            let mut color = [0.0; 3];
            let mut n = 0;
            for j in neighbor_indices(i).filter(|&j| known[j]) {
                for (channel, value) in color.iter_mut().zip(pixels[j]) {
                    *channel += value;
                }
                n += 1;
            }
            for (to, value) in pixels[i][..3].iter_mut().zip(color) {
                *to = value / n as f32;
            }
        }
        for &i in &candidates {
            known[i] = true;
        }
        let mut next = Vec::new();
        for i in candidates {
            for j in neighbor_indices(i) {
                if !known[j] && !queued[j] {
                    queued[j] = true;
                    next.push(j);
                }
            }
        }
        candidates = next;
    }
}
