//! Work on the frames of a rendered clip: measure them, pack many clips into one atlas, lay them over a picture.
use crate::{flag, render, Options, Rendered};
use png::{BitDepth, ColorType, Encoder};
use serde_json::{json, Map, Value};

const ATLAS_SIDE: usize = 8192;
/// A frame's border counts as touched from this level on, 0 to 255: under it the cut cannot be seen.
const VISIBLE: u8 = 8;

/// The columns and rows for a number of frames: as square as it goes, and no wider than a sheet may be.
pub fn grid(frames: usize, cols: Option<usize>, rows: Option<usize>) -> (usize, usize) {
    let frames = frames.max(1);
    match (cols, rows) {
        (Some(cols), Some(rows)) => (cols, rows),
        (Some(cols), None) => (cols, frames.div_ceil(cols.max(1))),
        (None, Some(rows)) => (frames.div_ceil(rows.max(1)), rows),
        (None, None) => {
            let cols = (1..32).find(|n| n * n >= frames).unwrap_or(32);
            (cols, frames.div_ceil(cols))
        }
    }
}

/// A clip, rendered: a sheet whose first `count` cells are its frames.
pub struct Clip {
    image: Rendered,
    cols: usize,
    count: usize,
    width: usize,
    height: usize,
    /// Nothing in it is transparent, so what counts is how light a pixel is.
    opaque: bool,
    border: usize,
    looped: bool,
    sprite: bool,
}

impl Clip {
    pub fn render(
        recipe: &Value,
        size: usize,
        frames: usize,
        gray: bool,
        profile: &str,
    ) -> Result<Self, String> {
        let (cols, rows) = grid(frames, None, None);
        let options = Options {
            size,
            cols,
            rows,
            frames: Some(frames),
            gray,
            dilate: profile != "builtin-ramps",
            ..Options::default()
        };
        let image = render(recipe, &options, profile)?;
        let border = if frames > 1 {
            recipe["frameBorder"].as_f64().unwrap_or(2.).clamp(0., 16.) as usize
        } else {
            0
        };
        Ok(Self {
            cols,
            count: frames,
            width: image.width / cols,
            height: image.height / rows,
            opaque: gray || image.pixels.iter().skip(3).step_by(4).all(|&a| a == 255),
            border,
            looped: flag(recipe, "loop", false),
            sprite: recipe["use"] == "sprite",
            image,
        })
    }
    fn pixel(&self, frame: usize, x: usize, y: usize) -> &[u8] {
        let (left, top) = (
            frame % self.cols * self.width,
            frame / self.cols * self.height,
        );
        let at = ((top + y) * self.image.width + left + x) * 4;
        &self.image.pixels[at..at + 4]
    }
    fn level(&self, frame: usize, x: usize, y: usize) -> u8 {
        let p = self.pixel(frame, x, y);
        if self.opaque {
            p[0].max(p[1]).max(p[2])
        } else {
            p[3]
        }
    }
    fn levels(&self, frame: usize) -> impl Iterator<Item = u8> + '_ {
        (0..self.height).flat_map(move |y| (0..self.width).map(move |x| self.level(frame, x, y)))
    }
    /// The one part of the frame that any of the frames uses, as left, top, width and height, with a clear pixel round it.
    fn bounds(&self, quiet: u8) -> Option<[usize; 4]> {
        let (mut l, mut t, mut r, mut b) = (self.width, self.height, 0, 0);
        for frame in 0..self.count {
            for y in 0..self.height {
                for x in 0..self.width {
                    if self.level(frame, x, y) > quiet {
                        (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
                    }
                }
            }
        }
        (r > 0).then(|| {
            let (l, t) = (l.saturating_sub(1), t.saturating_sub(1));
            [
                l,
                t,
                (r + 1).min(self.width) - l,
                (b + 1).min(self.height) - t,
            ]
        })
    }
    /// The strongest level on the outermost pixels that a frame can draw on.
    fn edge(&self, frame: usize) -> u8 {
        let n = self.border.min((self.width.min(self.height) - 1) / 2);
        let (r, b) = (self.width - 1 - n, self.height - 1 - n);
        let across = (n..=r).flat_map(|x| [(x, n), (x, b)]);
        let down = (n..=b).flat_map(|y| [(n, y), (r, y)]);
        across
            .chain(down)
            .map(|(x, y)| self.level(frame, x, y))
            .max()
            .unwrap_or(0)
    }
    /// How much changes from one frame to another: the mean difference of a pixel.
    fn change(&self, a: usize, b: usize) -> f64 {
        let sum: u64 = self
            .levels(a)
            .zip(self.levels(b))
            .map(|(a, b)| u64::from(a.abs_diff(b)))
            .sum();
        sum as f64 / (self.width * self.height) as f64
    }
    /// What the eye checks first, as numbers from 0 to 1, and what is probably wrong, in words.
    pub fn measure(&self) -> Value {
        let round = |v: f64| (v / 255. * 10_000.).round() / 10_000.;
        let last = self.count - 1;
        let change: Vec<_> = (0..self.count)
            .map(|i| self.change(i, if i < last { i + 1 } else { 0 }))
            .collect();
        let peaks: Vec<_> = (0..self.count)
            .map(|i| self.levels(i).max().unwrap_or(0))
            .collect();
        let edges: Vec<_> = (0..self.count).map(|i| self.edge(i)).collect();
        let frames: Vec<_> = (0..self.count)
            .map(|i| {
                let sum: u64 = self.levels(i).map(u64::from).sum();
                json!({
                    "peak": round(peaks[i].into()),
                    "mean": round(sum as f64 / (self.width * self.height) as f64),
                    "edge": round(edges[i].into()),
                    "change": round(change[i]),
                })
            })
            .collect();
        let mut notes = self.image.warnings.clone();
        let cut: Vec<_> = (0..self.count)
            .filter(|&i| edges[i] >= VISIBLE)
            .map(|i| i.to_string())
            .collect();
        if self.sprite && !cut.is_empty() {
            notes.push(format!(
                "The edge of the frame cuts off what is drawn in frames {}.",
                cut.join(", ")
            ));
        }
        if self.looped && self.count > 2 {
            let steps = &change[..last];
            let largest = steps.iter().copied().fold(0., f64::max);
            if change[last] > 0.5 && change[last] > 1.5 * largest {
                notes.push(format!(
                    "The loop jumps: the last frame differs from the first by {}, neighbours by {} at most.",
                    round(change[last]),
                    round(largest)
                ));
            }
        } else if self.sprite && self.count > 1 && peaks[last] >= VISIBLE {
            notes.push("The last frame is not empty, so the clip ends with a cut.".into());
        }
        json!({
            "width": self.width,
            "height": self.height,
            "loop": self.looped,
            "box": self.bounds(2),
            "frames": frames,
            "warnings": notes,
        })
    }
}

/// An atlas: pixels of one channel (light) or four (straight RGBA), and where everything is.
pub struct Atlas {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub pixels: Vec<u8>,
    pub shots: Value,
    pub warnings: Vec<String>,
}

impl Atlas {
    /// Pack clips into one picture. Every clip is cut to the one box that all of its frames fit in; the clips lie on shelves,
    /// the tallest first. `load` turns the recipe name of a shot into the recipe.
    pub fn pack(
        manifest: &Value,
        load: impl Fn(&str) -> Result<Value, String>,
    ) -> Result<Self, String> {
        let whole = |v: &Value, key: &str, default: usize, max: usize| match &v[key] {
            Value::Null => Ok(default),
            n => n
                .as_u64()
                .map(|n| n as usize)
                .filter(|n| (1..=max).contains(n))
                .ok_or_else(|| format!("{key} must be a whole number from 1 to {max}.")),
        };
        let gray = flag(manifest, "gray", false);
        let width = whole(manifest, "width", 2048, ATLAS_SIDE)?;
        let quiet = match &manifest["quiet"] {
            Value::Null => 2,
            n => n
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or("quiet must be a whole number from 0 to 255.")?,
        };
        let asked = manifest["shots"]
            .as_object()
            .filter(|shots| !shots.is_empty())
            .ok_or("An atlas needs shots: {\"name\": {\"recipe\", \"size\", \"frames\"}}.")?;
        let mut warnings = Vec::new();
        let mut clips = Vec::new();
        for (name, shot) in asked {
            let clip = (|| {
                let file = match &shot["recipe"] {
                    Value::Null => format!("{name}.json"),
                    v => v.as_str().ok_or("recipe must be a filename.")?.to_owned(),
                };
                let (size, frames) = (
                    whole(shot, "size", 256, 2048)?,
                    whole(shot, "frames", 1, 1024)?,
                );
                Clip::render(&load(&file)?, size, frames, gray, "recipe")
            })()
            .map_err(|e| format!("{name}: {e}"))?;
            let notes = clip.measure();
            warnings.extend(
                notes["warnings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|note| format!("{name}: {}", note.as_str().unwrap_or_default())),
            );
            let bounds = clip.bounds(quiet).unwrap_or([0, 0, 1, 1]);
            if bounds[2] > width {
                return Err(format!(
                    "{name}: a frame is {} wide, the atlas {width}.",
                    bounds[2]
                ));
            }
            clips.push((name, clip, bounds));
        }
        let mut order: Vec<_> = (0..clips.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(clips[i].2[3]));
        let (mut x, mut y, mut shelf) = (0, 0, 0);
        let mut places = vec![Vec::new(); clips.len()];
        for i in order {
            let (_, clip, [_, _, w, h]) = &clips[i];
            for _ in 0..clip.count {
                if x + w > width {
                    (x, y, shelf) = (0, y + shelf, 0);
                }
                places[i].push([x, y]);
                x += w;
                shelf = shelf.max(*h);
            }
        }
        // block compression works on squares of four
        let height = (y + shelf).next_multiple_of(4);
        if height > ATLAS_SIDE {
            return Err(format!(
                "The atlas would be {width} × {height}: {ATLAS_SIDE} is the limit. Give it a larger width or the shots a smaller size."
            ));
        }
        let channels = if gray { 1 } else { 4 };
        let mut pixels = vec![0; width * height * channels];
        let mut shots = Map::new();
        for ((name, clip, bounds), places) in clips.iter().zip(places) {
            let [l, t, w, h] = *bounds;
            for (frame, [left, top]) in places.iter().enumerate() {
                for y in 0..h {
                    for x in 0..w {
                        if clip.level(frame, l + x, t + y) > quiet || !(gray || clip.opaque) {
                            let at = ((top + y) * width + left + x) * channels;
                            pixels[at..at + channels]
                                .copy_from_slice(&clip.pixel(frame, l + x, t + y)[..channels]);
                        }
                    }
                }
            }
            shots.insert(
                (*name).clone(),
                json!({"width":clip.width,"height":clip.height,"frames":clip.count,"loop":clip.looped,"box":bounds,"at":places}),
            );
        }
        Ok(Self {
            width,
            height,
            channels,
            pixels,
            shots: shots.into(),
            warnings,
        })
    }
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        plain_png(self.width, self.height, self.channels, &self.pixels)
    }
}

/// The effect over a picture, frame by frame, so that it can be judged where it will play.
pub struct Preview<'a> {
    /// Width, height and straight RGBA of the picture behind the effect.
    pub over: Option<&'a (usize, usize, Vec<u8>)>,
    /// The middle of the effect in the picture. The middle of the picture if not given.
    pub at: Option<(f64, f64)>,
    /// How many pixels of the picture the side of a frame covers.
    pub cover: f64,
    /// Take the effect for heat and give it this colour: black, a deep shade, the colour, white.
    pub tint: Option<[f64; 3]>,
    /// One frame instead of all of them.
    pub frame: Option<usize>,
    /// The side of a picture in the preview.
    pub cell: usize,
    pub cols: Option<usize>,
}

impl Preview<'_> {
    /// Width, height and RGB.
    pub fn draw(&self, clip: &Clip) -> Result<(usize, usize, Vec<u8>), String> {
        const GAP: usize = 4;
        let frames = match self.frame {
            Some(f) if f >= clip.count => {
                return Err(format!("There are {} frames, from 0.", clip.count))
            }
            Some(f) => f..f + 1,
            None => 0..clip.count,
        };
        let (cols, rows) = grid(frames.len(), self.cols, None);
        let (width, height) = (
            cols * (self.cell + GAP) - GAP,
            rows * (self.cell + GAP) - GAP,
        );
        if !(16..=2048).contains(&self.cell) || width > 16_384 || width * height > 33_554_432 {
            return Err("The preview is too large.".into());
        }
        if !(self.cover.is_finite() && self.cover >= 1.) {
            return Err("The effect must cover a pixel of the picture at least.".into());
        }
        let (cx, cy) = self.at.unwrap_or_else(|| {
            self.over
                .map_or((0., 0.), |(w, h, _)| (*w as f64 / 2., *h as f64 / 2.))
        });
        // some of what is around it is in the picture too
        let step = self.cover * 1.3 / self.cell as f64;
        let mut out = vec![0; width * height * 3];
        for (i, frame) in frames.enumerate() {
            let (left, top) = (i % cols * (self.cell + GAP), i / cols * (self.cell + GAP));
            for y in 0..self.cell {
                for x in 0..self.cell {
                    let (dx, dy) = (
                        (x as f64 + 0.5 - self.cell as f64 / 2.) * step,
                        (y as f64 + 0.5 - self.cell as f64 / 2.) * step,
                    );
                    let back = self.back(cx + dx, cy + dy, step);
                    let longest = clip.width.max(clip.height) as f64;
                    let [r, g, b, a] = bilinear(
                        clip.width,
                        clip.height,
                        dx / self.cover * longest + clip.width as f64 / 2.,
                        dy / self.cover * longest + clip.height as f64 / 2.,
                        |x, y| {
                            let p = clip.pixel(frame, x, y);
                            let a = f64::from(p[3]) / 255.;
                            [
                                f64::from(p[0]) / 255. * a,
                                f64::from(p[1]) / 255. * a,
                                f64::from(p[2]) / 255. * a,
                                a,
                            ]
                        },
                    );
                    let at = ((top + y) * width + left + x) * 3;
                    let light = if clip.opaque { r.max(g).max(b) } else { a };
                    for c in 0..3 {
                        let value = if let Some(tint) = self.tint {
                            let deep = tint[c] * tint[c];
                            let color = deep + (tint[c] - deep) * smooth(0.12, 0.5, light);
                            let color = color + (1. - color) * smooth(0.6, 0.97, light);
                            back[c] * (1. - 0.5 * light) + color * light
                        } else if clip.opaque {
                            1. - (1. - back[c]) * (1. - [r, g, b][c])
                        } else {
                            back[c] * (1. - a) + [r, g, b][c]
                        };
                        out[at + c] = (value.clamp(0., 1.) * 255.).round() as u8;
                    }
                }
            }
        }
        Ok((width, height, out))
    }
    fn back(&self, x: f64, y: f64, step: f64) -> [f64; 4] {
        let Some((w, h, pixels)) = self.over else {
            return [0.07, 0.07, 0.09, 1.];
        };
        // a picture that is made smaller is averaged, or its thin lines would flicker from cell to cell
        let n = step.ceil().clamp(1., 4.) as usize;
        let mut sum = [0.; 4];
        for j in 0..n {
            for i in 0..n {
                let shift = |k: usize| ((k as f64 + 0.5) / n as f64 - 0.5) * step;
                let p = bilinear(*w, *h, x + shift(i), y + shift(j), |x, y| {
                    let p = &pixels[(y * w + x) * 4..][..4];
                    std::array::from_fn(|c| f64::from(p[c]) / 255.)
                });
                for (sum, v) in sum.iter_mut().zip(p) {
                    *sum += v / (n * n) as f64;
                }
            }
        }
        sum
    }
}

fn smooth(from: f64, to: f64, v: f64) -> f64 {
    let t = ((v - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Nothing is there outside the picture.
fn bilinear(
    w: usize,
    h: usize,
    x: f64,
    y: f64,
    read: impl Fn(usize, usize) -> [f64; 4],
) -> [f64; 4] {
    let (x, y) = (x - 0.5, y - 0.5);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let mut out = [0.; 4];
    for (dx, dy, weight) in [
        (0., 0., (1. - fx) * (1. - fy)),
        (1., 0., fx * (1. - fy)),
        (0., 1., (1. - fx) * fy),
        (1., 1., fx * fy),
    ] {
        let (x, y) = (x.floor() + dx, y.floor() + dy);
        if x >= 0. && y >= 0. && x < w as f64 && y < h as f64 {
            for (out, v) in out.iter_mut().zip(read(x as usize, y as usize)) {
                *out += v * weight;
            }
        }
    }
    out
}

/// A PNG without a recipe in it: 1, 3 or 4 channels.
pub fn plain_png(
    width: usize,
    height: usize,
    channels: usize,
    pixels: &[u8],
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, width as u32, height as u32);
    encoder.set_color(match channels {
        1 => ColorType::Grayscale,
        3 => ColorType::Rgb,
        _ => ColorType::Rgba,
    });
    encoder.set_depth(BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(bytes)
}
