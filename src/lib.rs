//! Native procedural texture rendering and sprite sheet export.
use serde_json::Value;
use std::{cell::RefCell, rc::Rc, sync::OnceLock};

mod engine;
mod filters;
mod generators;
mod image;
mod migration;
pub mod presets;
pub mod recipe;
pub mod sheet;

pub struct Options {
    pub size: usize,
    pub cols: usize,
    pub rows: usize,
    /// One frame out of `frames`, on its own.
    pub frame: Option<usize>,
    /// How many frames the clip has. In a sheet, `None` is one for every cell.
    pub frames: Option<usize>,
    pub square: bool,
    pub gray: bool,
    pub dilate: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            size: 256,
            cols: 1,
            rows: 1,
            frame: None,
            frames: None,
            square: false,
            gray: false,
            dilate: true,
        }
    }
}

pub struct Rendered {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    pub warnings: Vec<String>,
    pub linear: bool,
}

#[derive(Clone, Default)]
struct Context {
    width: usize,
    height: usize,
    time: f64,
    looped: bool,
    wrap_x: bool,
    wrap_y: bool,
    auto_wrap_x: bool,
    auto_wrap_y: bool,
    auto_boundary: String,
    input_wrap: Vec<(bool, bool)>,
    ramps: Rc<Value>,
    warnings: Rc<RefCell<Vec<String>>>,
}
impl Context {
    fn warn(&self, s: &str) {
        let mut warnings = self.warnings.borrow_mut();
        if !warnings.iter().any(|w| w == s) {
            warnings.push(s.to_owned())
        }
    }
}

#[derive(Clone)]
struct Raster {
    width: usize,
    height: usize,
    gray: bool,
    pixels: Vec<[f32; 4]>,
    points: Option<Vec<[f64; 2]>>,
}
impl Raster {
    fn new(width: usize, height: usize, gray: bool) -> Self {
        Self {
            width,
            height,
            gray,
            pixels: vec![[0.; 4]; width * height],
            points: None,
        }
    }
    fn sample(&self, u: f64, v: f64, wrap_x: bool, wrap_y: bool) -> [f64; 4] {
        let x = u * self.width as f64 - 0.5;
        let y = v * self.height as f64 - 0.5;
        let ix = x.floor() as i64;
        let iy = y.floor() as i64;
        let fx = x - x.floor();
        let fy = y - y.floor();
        let addr = |i: i64, n: usize, wrap: bool| {
            if wrap {
                i.rem_euclid(n as i64) as usize
            } else {
                i.clamp(0, n as i64 - 1) as usize
            }
        };
        let read = |i, j| {
            self.pixels[addr(i, self.width, wrap_x) + addr(j, self.height, wrap_y) * self.width]
        };
        let a = read(ix, iy);
        if fx == 0. && fy == 0. {
            return a.map(f64::from);
        }
        let b = read(ix.saturating_add(1), iy);
        let c = read(ix, iy.saturating_add(1));
        let d = read(ix.saturating_add(1), iy.saturating_add(1));
        std::array::from_fn(|k| {
            (f64::from(a[k]) * (1. - fx) + f64::from(b[k]) * fx) * (1. - fy)
                + (f64::from(c[k]) * (1. - fx) + f64::from(d[k]) * fx) * fy
        })
    }
    fn sample_rgba(&self, u: f64, v: f64, edge_x: &str, edge_y: &str) -> [f64; 4] {
        let x = u * self.width as f64 - 0.5;
        let y = v * self.height as f64 - 0.5;
        let (dx, dy) = (x - x.floor(), y - y.floor());
        let addr = |i: i64, n: usize, edge: &str| -> Option<usize> {
            if (0..n as i64).contains(&i) {
                Some(i as usize)
            } else {
                match edge {
                    "repeat" => Some(i.rem_euclid(n as i64) as usize),
                    "clamp" => Some(i.clamp(0, n as i64 - 1) as usize),
                    _ => None,
                }
            }
        };
        let mut out = [0.; 4];
        for j in 0..2 {
            for i in 0..2 {
                let (Some(sx), Some(sy)) = (
                    addr((x.floor() as i64).saturating_add(i), self.width, edge_x),
                    addr((y.floor() as i64).saturating_add(j), self.height, edge_y),
                ) else {
                    continue;
                };
                let pix = self.pixels[sy * self.width + sx];
                let weight = if i == 1 { dx } else { 1. - dx }
                    * if j == 1 { dy } else { 1. - dy }
                    * if self.gray { 1. } else { pix[3] as f64 };
                for k in 0..3 {
                    out[k] += pix[k] as f64 * weight
                }
                out[3] += weight;
            }
        }
        if self.gray {
            out[3] = 1.
        } else if out[3] > 0. {
            let norm = 1. / out[3];
            for v in &mut out[..3] {
                *v *= norm
            }
        }
        out
    }
}
fn num(p: &Value, key: &str, default: f64) -> f64 {
    match p.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        Some(Value::String(s)) if s.trim().is_empty() => 0.,
        Some(Value::String(s)) => s
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(default),
        Some(Value::Null) => 0.,
        Some(Value::Bool(b)) => u8::from(*b) as f64,
        _ => default,
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|n| n != 0.0),
        Value::String(value) => !value.is_empty(),
        _ => true,
    }
}
fn flag(p: &Value, key: &str, default: bool) -> bool {
    p[key].as_bool().unwrap_or(default)
}
fn string<'a>(p: &'a Value, key: &str, default: &'a str) -> &'a str {
    p[key].as_str().unwrap_or(default)
}
fn hash_unit(value: i32) -> f64 {
    let mut bits = value as u32;
    bits = (bits ^ (bits >> 16) ^ 61).wrapping_mul(9);
    bits = (bits ^ (bits >> 4)).wrapping_mul(0x27d4eb2d);
    (bits ^ (bits >> 15)) as f64 / 4294967296.
}
fn lattice_random(x: i32, y: i32, seed: i32) -> f64 {
    hash_unit(
        x.wrapping_mul(1597)
            .wrapping_add(y.wrapping_mul(51749))
            .wrapping_add(seed.wrapping_mul(7919))
            .wrapping_add(1013),
    )
}

pub fn definitions() -> &'static Value {
    static NODES: OnceLock<Value> = OnceLock::new();
    NODES.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/nodes.json")).expect("embedded node catalog")
    })
}
use image::decode_bitmap;
pub use image::encode_png;

pub fn render(graph: &Value, options: &Options, profile: &str) -> Result<Rendered, String> {
    if options.size == 0
        || options.size > 2048
        || !(1..=32).contains(&options.cols)
        || !(1..=32).contains(&options.rows)
    {
        return Err("Requested frame size or atlas exceeds the render limits.".into());
    }
    match (options.frame, options.frames) {
        (None, None) => (),
        (Some(f), Some(n)) if f < n && n <= 1024 && options.cols == 1 && options.rows == 1 => (),
        (None, Some(n)) if (1..=options.cols * options.rows).contains(&n) => (),
        (None, _) => return Err("The grid has fewer cells than frames.".into()),
        _ => return Err("Use a single cell and 0 ≤ frame < frames ≤ 1024.".into()),
    }
    recipe::check_structure(graph)
        .map_err(|e| e["message"].as_str().unwrap_or("Invalid recipe").to_owned())?;
    let mut graph = graph.clone();
    match profile {
        "recipe" => (),
        "builtin-ramps" => migration::strip_ramps(&mut graph),
        _ => return Err(format!("Unknown profile: {profile}")),
    }
    migration::migrate(&mut graph);
    engine::render(&graph, options)
}
pub use image::{extract_recipe, read_picture, read_png};
