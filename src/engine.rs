mod graph;
mod output;
mod tiling;

use crate::{decode_bitmap, flag, truthy, Context, Options, Raster, Rendered};
use graph::{render_frame, Clock, Graph, Still};
use output::{crop, mixed_alpha, repeat_axes, thin_coverage, write_cell, Bounds, Cell, Coverage};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{mpsc::sync_channel, Arc},
    thread,
};

const ATLAS_PIXEL_LIMIT: usize = 33_554_432;
const IMAGE_PIXEL_LIMIT: usize = 4_194_304;
const WORKER_STACK: usize = 8 * 1024 * 1024;

type Images<'a> = HashMap<&'a str, Raster>;

pub fn render(recipe: &Value, options: &Options) -> Result<Rendered, String> {
    let mut clock = Clock::default();
    let root = Graph::build(recipe, &mut clock)?;
    let images = read_images(recipe)?;
    let Options {
        size,
        cols,
        rows,
        frame,
        frames,
        gray,
        square,
        dilate,
    } = *options;
    if !(1..=2048).contains(&size)
        || !(1..=32).contains(&cols)
        || !(1..=32).contains(&rows)
        || !(1..=1024).contains(&frames.unwrap_or(1))
        || frame.is_some_and(|i| i >= frames.unwrap_or(1))
    {
        return Err("Invalid resolution, frame grid, or preview target.".into());
    }
    let cells = cols * rows;
    let sheet = cells > 1;
    // A sheet has a frame in every cell unless it is told how many there are: the cells after them stay empty.
    let count = if sheet { frames.unwrap_or(cells) } else { 1 };
    let packed = square && cols != rows;
    let (width, height) = if sheet {
        if square {
            let side = size * cols.min(rows);
            (side, side)
        } else {
            (size * cols, size * rows)
        }
    } else {
        match recipe["aspect"].as_str() {
            Some("2:1") => (size, (size / 2).max(1)),
            Some("4:1") => (size, (size / 4).max(1)),
            Some("1:2") => ((size / 2).max(1), size),
            Some("1:4") => ((size / 4).max(1), size),
            _ => (size, size),
        }
    };
    if width * height > ATLAS_PIXEL_LIMIT || cells * size * size > ATLAS_PIXEL_LIMIT * 2 {
        return Err("The requested sprite sheet exceeds the rendering pixel budget.".into());
    }
    if width < cols || height < rows {
        return Err("The sprite-sheet cells are smaller than one pixel.".into());
    }
    let mode = match recipe["use"].as_str() {
        Some(mode @ ("sprite" | "trail" | "tiling")) => mode,
        _ if recipe["seamless"].as_bool() == Some(false) => "sprite",
        _ => "tiling",
    };
    let range = recipe["range"]
        .as_array()
        .filter(|values| values.len() == 2)
        .and_then(|values| Some((values[0].as_f64()?, values[1].as_f64()?)))
        .filter(|(a, b)| *a >= 0.0 && *b <= 1.0 && b - a >= 0.01)
        .unwrap_or((0.0, 1.0));
    let looped = flag(recipe, "loop", false);
    let reseed = flag(recipe, "clipReseed", clock.reseed || !clock.driven);
    let mut linear = gray || flag(recipe, "linearData", false);
    let mut all_thin = !linear;
    let mut any_visible = false;
    let mut pixels = vec![0; width * height * 4];
    if gray {
        for alpha in pixels.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }
    let mut warnings = Vec::new();
    if truthy(&recipe["seq"]) {
        warnings.push("Legacy sequence data is preserved but is not evaluated.".into());
    }
    if truthy(&recipe["motion"]["preset"]) {
        warnings.push(
            "Legacy motion preset metadata is preserved. Playback uses the node graph.".into(),
        );
    }
    let context = |resolution: usize| Context {
        width: resolution,
        height: resolution,
        looped,
        wrap_x: mode != "sprite",
        wrap_y: mode == "tiling",
        ..Default::default()
    };
    let render = |root: &Graph,
                  still: Option<&Still>,
                  images: &Images,
                  i: usize,
                  resolution: usize,
                  warnings: &mut Vec<String>,
                  trace: Option<&mut Option<String>>| {
        let sample_frame = if sheet { Some(i) } else { frame };
        let sample_frames = if sheet { count } else { frames.unwrap_or(1) };
        let time = sample_frame.map(|i| {
            let denominator = if looped {
                sample_frames
            } else {
                sample_frames - 1
            }
            .max(1);
            range.0 + (range.1 - range.0) * (i as f64 / denominator as f64)
        });
        let step = if clock.driven && root.steps >= 2 && time.is_some() {
            graph::time_step(time.unwrap_or_default(), root.steps)
        } else {
            sample_frame.unwrap_or(0) as i32
        };
        let raster = render_frame(
            root,
            still,
            images,
            &context(resolution),
            time,
            if reseed { step } else { 0 },
            warnings,
            trace,
        )?;
        Ok::<_, String>(raster.map(|raster| {
            if gray && !raster.gray {
                let mut data = Raster::new(raster.width, raster.height, true);
                for (out, [r, g, b, a]) in data.pixels.iter_mut().zip(&raster.pixels) {
                    let value =
                        ((0.299 * f64::from(*r) + 0.587 * f64::from(*g) + 0.114 * f64::from(*b))
                            * f64::from(*a)) as f32;
                    *out = [value, value, value, 1.0];
                }
                Arc::new(data)
            } else {
                raster
            }
        }))
    };
    let workers = thread::available_parallelism().map_or(1, |n| n.get().min(count));
    // What is the same in every frame is drawn once. Apart from that frames do not depend on each other, so each worker
    // renders every nth of them with a graph of its own. They are taken in order and wait for that in a queue of one, which
    // keeps two frames a worker in memory and the output as it would be from one thread.
    let each =
        |resolution: usize,
         warnings: &mut Vec<String>,
         take: &mut dyn FnMut(usize, Option<&Raster>)|
         -> Result<(), String> {
            let still = (count > 1 && !reseed).then(|| Still::new(&root, resolution));
            let still = still.as_ref();
            if workers == 1 {
                for i in 0..count {
                    let raster = render(&root, still, &images, i, resolution, warnings, None)?;
                    take(i, raster.as_deref());
                }
                return Ok(());
            }
            let (render, context) = (&render, &context);
            thread::scope(|scope| {
                let mut queues = Vec::new();
                for worker in 0..workers {
                    let (send, receive) = sync_channel(1);
                    queues.push(receive);
                    thread::Builder::new()
                        .stack_size(WORKER_STACK)
                        .spawn_scoped(scope, move || {
                            let ready = Graph::build(recipe, &mut Clock::default())
                                .and_then(|root| Ok((root, read_images(recipe)?)));
                            if let (Some(still), Ok((root, images))) = (still, &ready) {
                                still.draw(root, images, &context(resolution), worker, workers);
                            }
                            for i in (worker..count).step_by(workers) {
                                let mut notes = Vec::new();
                                let frame = ready.as_ref().map_err(Clone::clone).and_then(
                                    |(root, images)| {
                                        render(root, still, images, i, resolution, &mut notes, None)
                                    },
                                );
                                let last = frame.is_err();
                                let frame = frame.map(|raster| raster.map(Arc::unwrap_or_clone));
                                if send.send((frame, notes)).is_err() || last {
                                    break;
                                }
                            }
                        })
                        .map_err(|e| e.to_string())?;
                }
                for i in 0..count {
                    let (frame, notes) = queues[i % workers]
                        .recv()
                        .map_err(|_| "A render worker stopped.")?;
                    for note in notes {
                        if !warnings.contains(&note) {
                            warnings.push(note);
                        }
                    }
                    take(i, frame?.as_ref());
                }
                Ok(())
            })
        };

    let crop_bounds = if packed {
        let probe = (size / 4).max(64);
        let (mut left, mut top, mut right, mut bottom) = (probe, probe, 0, 0);
        each(probe, &mut warnings, &mut |_, raster| {
            let Some(raster) = raster else {
                return;
            };
            let channel = if raster.gray { 0 } else { 3 };
            for (at, pixel) in raster.pixels.iter().enumerate() {
                if pixel[channel] > 1.0 / 510.0 {
                    let (x, y) = (at % probe, at / probe);
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x + 1);
                    bottom = bottom.max(y + 1);
                }
            }
        })?;
        if right == 0 {
            None
        } else {
            left = left.saturating_sub(1);
            top = top.saturating_sub(1);
            right = (right + 1).min(probe);
            bottom = (bottom + 1).min(probe);
            if (right - left) as f64 >= 0.98 * probe as f64
                && (bottom - top) as f64 >= 0.98 * probe as f64
            {
                None
            } else {
                let x = left * size / probe;
                let y = top * size / probe;
                Some(Bounds {
                    x,
                    y,
                    w: (right * size).div_ceil(probe) - x,
                    h: (bottom * size).div_ceil(probe) - y,
                })
            }
        }
    } else if !sheet && (width != size || height != size) {
        Some(Bounds {
            x: (size - width) / 2,
            y: (size - height) / 2,
            w: width,
            h: height,
        })
    } else {
        None
    };
    let border = if sheet {
        recipe["frameBorder"]
            .as_f64()
            .unwrap_or(2.0)
            .clamp(0.0, 16.0) as usize
    } else {
        0
    };
    each(size, &mut warnings, &mut |i, raster| {
        let cropped = raster
            .zip(crop_bounds)
            .map(|(raster, bounds)| crop(raster, bounds));
        let raster = cropped.as_ref().or(raster);
        if all_thin {
            let coverage = raster.map(thin_coverage);
            all_thin = matches!(coverage, Some(Coverage::Empty | Coverage::Thin));
            any_visible |= coverage == Some(Coverage::Thin);
        }
        if let Some(raster) = raster {
            linear |= raster.gray;
            let should_dilate = dilate && !linear && (sheet || mixed_alpha(raster));
            let repeat = if should_dilate && !sheet {
                repeat_axes(raster, mode == "trail")
            } else {
                (false, false)
            };
            let (x, y) = (i % cols, i / cols);
            let x0 = x * width / cols;
            let y0 = y * height / rows;
            let bounds = Bounds {
                x: x0,
                y: y0,
                w: (x + 1) * width / cols - x0,
                h: (y + 1) * height / rows - y0,
            };
            write_cell(
                &mut pixels,
                width,
                raster,
                Cell {
                    bounds,
                    gray,
                    border,
                    area_resize: packed,
                    dilate: should_dilate,
                    repeat,
                },
            );
        }
    })?;
    if all_thin {
        let mut lost_at = None;
        let _ = render(
            &root,
            None,
            &images,
            0,
            size.min(128),
            &mut Vec::new(),
            Some(&mut lost_at),
        );
        let state = if any_visible {
            "Nearly empty output"
        } else {
            "Empty output"
        };
        let source = lost_at.map_or_else(String::new, |location| format!(" after {location}"));
        warnings.push(format!("{state}{source}."));
    }
    Ok(Rendered {
        width,
        height,
        pixels,
        warnings,
        linear,
    })
}

fn read_images(recipe: &Value) -> Result<Images<'_>, String> {
    fn visit<'a>(recipe: &'a Value, seen: &mut HashSet<&'a str>, keys: &mut Vec<&'a str>) {
        for node in graph::list(&recipe["nodes"]) {
            if matches!(node["type"].as_str(), Some("bitmap" | "image")) {
                if let Some(key) = node["params"]["image"].as_str() {
                    if key
                        .get(..5)
                        .is_some_and(|head| head.eq_ignore_ascii_case("data:"))
                        && seen.insert(key)
                    {
                        keys.push(key);
                    }
                }
            }
            if truthy(&node["group"]) {
                visit(&node["group"], seen, keys);
            }
        }
    }

    let mut keys = Vec::new();
    visit(recipe, &mut HashSet::new(), &mut keys);
    let mut remaining = IMAGE_PIXEL_LIMIT * 2;
    let mut images = HashMap::new();
    for key in keys {
        let image = decode_bitmap(key)?;
        let pixels = image.width * image.height;
        if pixels > IMAGE_PIXEL_LIMIT.min(remaining) {
            return Err("The image exceeds the renderer’s pixel budget.".into());
        }
        remaining -= pixels;
        images.insert(key, image);
    }
    Ok(images)
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn clamp(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dependency_limit_returns_an_error_on_the_calling_thread() {
        let nodes: Vec<_> = (0..257)
            .map(|id| {
                let kind = match id {
                    0 => "output",
                    256 => "uniformColor",
                    _ => "transform",
                };
                json!({"id": id, "type": kind})
            })
            .collect();
        let links: Vec<_> = (1..257)
            .map(|id| json!({"from": id, "to": id - 1}))
            .collect();
        let recipe = json!({"nodes": nodes, "links": links, "version": 4.6});
        let options = Options {
            size: 1,
            ..Options::default()
        };
        assert_eq!(
            crate::render(&recipe, &options, "recipe").err().as_deref(),
            Some("A graph can evaluate at most 256 nested dependencies.")
        );
    }
}
