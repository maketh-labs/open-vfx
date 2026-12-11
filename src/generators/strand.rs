use super::geometry::{
    control, draw_segment, geometry_paths, point, subdivide, window, Measure, SegmentInk,
    DEFAULT_STROKE,
};
use super::stamp::PaintWork;
use super::*;

fn bounds(points: &[Point]) -> [f64; 4] {
    points.iter().fold(
        [f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY],
        |[l, t, r, b], &[x, y]| [l.min(x), t.min(y), r.max(x), b.max(y)],
    )
}

fn paint_sharp(
    image: &mut Raster,
    points: &[Point],
    radii: &[f64],
    ctx: &Context,
    soft: f64,
    work: &mut PaintWork,
) -> Result<(), String> {
    if points.len() < 2 {
        return Ok(());
    }
    let pixel = pixel_size(image.width, image.height);
    let n = points.len() - 1;
    let max_radius = radii.iter().copied().fold(1e-9, f64::max);
    let mut directions = Vec::with_capacity(n);
    let mut lengths = Vec::with_capacity(n);
    for pair in points.windows(2) {
        let (dx, dy) = (pair[1][0] - pair[0][0], pair[1][1] - pair[0][1]);
        let length = dx.hypot(dy);
        lengths.push(length);
        directions.push(if length >= 1e-9 {
            [dx / length, dy / length]
        } else {
            directions.last().copied().unwrap_or([1.0, 0.0])
        });
    }
    let closed = n >= 3
        && (points[n][0] - points[0][0]).abs() < 1e-9
        && (points[n][1] - points[0][1]).abs() < 1e-9;
    let mut joins = Vec::with_capacity(points.len());
    for (i, &[x, y]) in points.iter().enumerate() {
        if closed && i == n {
            joins.push(joins[0]);
            continue;
        }
        let prev = if i > 0 {
            i - 1
        } else if closed {
            n - 1
        } else {
            0
        };
        let next = i.min(n - 1);
        let ([ax, ay], [bx, by]) = (directions[prev], directions[next]);
        let (mut mx, mut my) = (-ay - by, ax + bx);
        let mut norm = mx.hypot(my);
        if norm < 1e-9 {
            mx = -ay;
            my = ax;
            norm = 1.0;
        }
        mx /= norm;
        my /= norm;
        let cos = (-mx * ay + my * ax).max(1.0 / 3.0);
        let sin = (1.0 - cos * cos).max(0.0).sqrt();
        let size = if prev == next {
            radii[i]
        } else {
            (radii[i] / cos).min(if sin > 1e-9 {
                lengths[prev].min(lengths[next]) / (2.0 * sin)
            } else {
                f64::INFINITY
            })
        };
        joins.push([
            [x + mx * size, y + my * size],
            [x - mx * size, y - my * size],
        ]);
    }
    let edge = (soft / 2.0).max(pixel / 2.0);
    let mut piece = |vertices: &[Point], a: Point, b: Point, r0: f64, r1: f64| {
        let [min_x, min_y, max_x, max_y] = bounds(vertices);
        let radius = r0.max(r1);
        let padding = edge + pixel + radius;
        let [x_offsets, y_offsets] = work.tiles(
            [(min_x + max_x) / 2.0, (min_y + max_y) / 2.0],
            [
                (max_x - min_x) / 2.0 + padding,
                (max_y - min_y) / 2.0 + padding,
            ],
            vertices.len(),
            ctx,
        )?;
        let outer_next = if vertices.len() == 4 { 2 } else { 1 };
        for dx in x_offsets {
            for dy in y_offsets.clone() {
                let (dx, dy) = (dx as f64, dy as f64);
                let [left, top, right, bottom] = window(
                    image,
                    min_x - padding + dx,
                    min_y - padding + dy,
                    max_x + padding + dx,
                    max_y + padding + dy,
                );
                for py in top..bottom {
                    for px in left..right {
                        let x = (px as f64 + 0.5) / image.width as f64 - dx;
                        let y = (py as f64 + 0.5) / image.height as f64 - dy;
                        let (mut all, mut side, mut inside) = (f64::INFINITY, f64::INFINITY, false);
                        for (i, &p) in vertices.iter().enumerate() {
                            let q = vertices[(i + 1) % vertices.len()];
                            if (p[1] > y) != (q[1] > y)
                                && x < p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1])
                            {
                                inside = !inside;
                            }
                            let t = project(x, y, p, q);
                            let ex = x - (p[0] + t * (q[0] - p[0]));
                            let ey = y - (p[1] + t * (q[1] - p[1]));
                            let d2 = ex * ex + ey * ey;
                            all = all.min(d2);
                            if i == 0 || i == outer_next {
                                side = side.min(d2);
                            }
                        }
                        let distance = if inside { side.sqrt() } else { -all.sqrt() };
                        let coverage = if soft == 0.0 {
                            c01(distance / pixel + 0.5)
                        } else {
                            let local = mix(r0, r1, project(x, y, a, b));
                            let band = (edge * (local / max_radius).min(1.0)).max(pixel / 2.0);
                            smooth(c01(
                                (distance + band) / (band + band.min(radius.max(pixel / 2.0)))
                            ))
                        };
                        let value = (2.0 * radius / pixel).min(1.0) * coverage;
                        let out = &mut image.pixels[py * image.width + px];
                        if value > out[0] as f64 {
                            *out = gray(value);
                        }
                    }
                }
            }
        }
        Ok::<_, String>(())
    };
    for i in 0..n {
        let ([left, right], [end_left, end_right]) = (joins[i], joins[i + 1]);
        piece(
            &[left, end_left, end_right, right],
            points[i],
            points[i + 1],
            radii[i],
            radii[i + 1],
        )?;
    }
    if !closed {
        for (i, direction) in [(0, -1.0), (n, 1.0)] {
            let [x, y] = points[i];
            let [dx, dy] = directions[if i == 0 { 0 } else { n - 1 }];
            let [left, right] = joins[i];
            let length = 2.0 * radii[i] * direction;
            let tip = [x + dx * length, y + dy * length];
            let vertices = if i == 0 {
                [right, tip, left]
            } else {
                [left, tip, right]
            };
            piece(&vertices, points[i], tip, radii[i], 0.0)?;
        }
    }
    Ok(())
}

pub(super) fn seg_array(p: &Value, ctx: &Context) -> Result<Raster, String> {
    let mut work = PaintWork::new();
    let mode = string(p, "mode", "");
    let n = count(p, "count", 6.0, if mode == "rings" { 1 } else { 2 }, 64);
    let skipped = count(p, "skip", 2.0, 1, n - 1);
    let r0 = bounded(p, "r0", 0.18, 0.0, 2.0);
    let r1 = bounded(p, "r1", 0.42, 0.0, 2.0);
    let rotation = (num(p, "rot", 0.0) - 90.0) * DEG;
    let spread = bounded(p, "spread", 360.0, 0.0, 360.0) * DEG;
    let length = bounded(p, "len", 0.7, 0.0, 1.0);
    let thickness = bounded(p, "lineW", 1.0, 0.0, 24.0) * 0.0022 * 0.8326;
    let tip = thickness * bounded(p, "endW", 1.0, 0.0, 8.0);
    let intensity = bounded(p, "bri", 1.0, 0.0, 8.0);
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    let center = [0.5 + num(p, "cx", 0.0), 0.5 - num(p, "cy", 0.0)];
    let point = |r: f64, a: f64| [center[0] + r * a.cos(), center[1] + r * a.sin()];
    let mut image = blank(ctx);
    let visible = (n as f64 * reveal).ceil() as usize;
    if mode == "radial" {
        let fan = DEG.max(spread);
        let step = fan / (n as f64 - 1.0 + fan / TAU);
        for i in (0..n).take_while(|&i| i as f64 / (n as f64) < reveal) {
            let a = rotation
                + if fan >= TAU - 1e-9 {
                    i as f64 / n as f64 * TAU
                } else {
                    (i as f64 - (n - 1) as f64 / 2.0) * step
                };
            draw_segment(
                &mut image,
                point(r0, a),
                point(r1, a),
                SegmentInk::solid([thickness, tip], intensity),
            );
        }
    } else if matches!(mode, "chord" | "polygon") {
        let vertices: Vec<_> = (0..n)
            .map(|i| point(r1, rotation + i as f64 / n as f64 * TAU))
            .collect();
        let sharp = string(p, "corners", "") == "sharp";
        let diameters = 2 * skipped == n;
        let ends = if diameters { skipped } else { n };
        let mut visited = vec![false; n];
        let mut rank = 0;
        for start in 0..ends {
            if visited[start] {
                continue;
            }
            let mut points = vec![vertices[start]];
            let mut i = start;
            loop {
                visited[i] = true;
                let from = vertices[i];
                i = (i + skipped) % n;
                let to = vertices[i];
                if rank as f64 / (ends as f64) < reveal {
                    if sharp {
                        points.push(to);
                    } else {
                        draw_segment(
                            &mut image,
                            from,
                            to,
                            SegmentInk::solid([thickness; 2], intensity),
                        );
                    }
                }
                rank += 1;
                if diameters || i == start {
                    break;
                }
            }
            if sharp {
                paint_sharp(
                    &mut image,
                    &points,
                    &vec![thickness; points.len()],
                    ctx,
                    0.0,
                    &mut work,
                )?;
            }
        }
        if sharp && intensity != 1.0 {
            for pix in &mut image.pixels {
                let v = (pix[0] as f64 * intensity) as f32;
                *pix = [v, v, v, 1.0];
            }
        }
    } else if mode == "rings" {
        let sides = 60;
        for i in (0..n).take_while(|&i| i as f64 / (n as f64) < reveal) {
            let rate = if n > 1 {
                i as f64 / (n - 1) as f64
            } else {
                0.0
            };
            let radius = mix(r0, r1, rate);
            let stroke = mix(thickness, tip, rate);
            let mut from = point(radius, rotation);
            for segment in 1..=sides {
                let to = point(radius, rotation + segment as f64 * TAU / sides as f64);
                draw_segment(
                    &mut image,
                    from,
                    to,
                    SegmentInk::solid([stroke; 2], intensity),
                );
                from = to;
            }
        }
    } else {
        for i in 0..visible {
            let a = rotation + spread * i as f64 / n as f64;
            let fraction = c01(reveal * n as f64 - i as f64);
            match mode {
                "ring" | "arc" => {
                    let span = bounded(p, "arc", 16.0, 0.0, 360.0) * DEG * fraction;
                    let steps = (40.0 * span / TAU).ceil().max(2.0) as usize;
                    for j in 0..steps {
                        draw_segment(
                            &mut image,
                            point(r1, a + span * j as f64 / steps as f64),
                            point(r1, a + span * (j + 1) as f64 / steps as f64),
                            SegmentInk::solid([thickness; 2], intensity),
                        );
                    }
                }
                "line" | "zigzag" => {
                    let x = mix(0.5 - r1, 0.5 + r1, i as f64 / n as f64);
                    let y = 0.5
                        + if mode == "zigzag" && i % 2 != 0 {
                            r0
                        } else {
                            -r0
                        };
                    draw_segment(
                        &mut image,
                        [x, y],
                        [
                            x + 2.0 * r1 * length * fraction / n as f64,
                            0.5 + if y < 0.5 { r0 } else { -r0 },
                        ],
                        SegmentInk::solid([thickness, tip], intensity),
                    );
                }
                _ => draw_segment(
                    &mut image,
                    point(r0, a),
                    point(mix(r0, r1, fraction * length), a),
                    SegmentInk::solid([thickness, tip], intensity),
                ),
            }
        }
    }
    Ok(image)
}

fn sequence_random(seed: f64) -> impl FnMut() -> f64 {
    let mut state = int32(seed * 2654435761.0) as u32;
    if state == 0 {
        state = 1;
    }
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f64 / 4294967296.0
    };
    next();
    next();
    next
}

type GlyphStroke = [f64; 5];
fn rune(
    next: &mut impl FnMut() -> f64,
    branches: usize,
    stem: f64,
    aspect: f64,
    modern: bool,
) -> Vec<GlyphStroke> {
    let mut strokes = vec![[0.0, -0.5, 0.0, 0.5, 1.0]];
    let count = if branches > 0 {
        1 + (branches as f64 * next()).floor() as usize
    } else {
        0
    };
    for _ in 0..count {
        let from = next();
        let side = if next() < 0.5 { -1.0 } else { 1.0 };
        let length = next();
        let sense = next();
        if modern {
            let y = (from * 3.0).floor() / 2.0 - 0.5;
            let reach = 0.8 * aspect;
            let end = y + reach * if sense < 0.5 { 1.0 } else { -1.0 };
            let target = if !(-0.5..=0.5).contains(&end) {
                2.0 * y - end
            } else {
                end
            }
            .clamp(-0.5, 0.5);
            strokes.push([0.0, y, side * reach, target, 1.0]);
            if length < 0.3 {
                strokes.push([0.0, y, -side * reach, target, 1.0]);
            }
        } else {
            let y = -0.5 + from * 0.7;
            let reach = 0.25 + length * 0.5;
            strokes.push([
                0.0,
                y,
                side * 0.82 * aspect,
                (y + reach * if sense < 0.35 { -0.6 } else { 1.0 }).clamp(-0.55, 0.55),
                1.0,
            ]);
        }
    }
    let add_stem = next() < stem;
    let bridge = next() < 0.5;
    let a = next();
    let b = next();
    if add_stem {
        let x = 0.76 * aspect;
        strokes.push([x, -0.5, x, 0.5, 1.0]);
        if bridge && modern {
            let y = if a < 0.5 && x <= 0.5 { 0.0 } else { -0.5 };
            strokes.push([0.0, y, x, (y + x).min(0.5), 1.0]);
        } else if bridge {
            strokes.push([0.0, -0.1 + a * 0.2, x, -0.1 + b * 0.2, 1.0]);
        }
    }
    strokes
}

fn alchemy(next: &mut impl FnMut() -> f64, ratio: f64, height_pixels: f64) -> Vec<GlyphStroke> {
    let mut strokes = Vec::new();
    let mut add = |x0, y0, x1, y1, weight| strokes.push([x0 * ratio, y0, x1 * ratio, y1, weight]);
    let radius = 0.26;
    let y = if next() < 1.0 / 3.0 {
        -0.2
    } else if next() < 0.5 {
        0.2
    } else {
        0.0
    };
    let closed = next() < 0.6;
    let start = if closed {
        0.0
    } else {
        (next() * 4.0).floor() * PI / 2.0
    };
    let span = if closed { TAU } else { PI };
    let count = (span * radius * height_pixels / 3.0).ceil().max(6.0) as usize;
    let mut prev = [start.cos() * radius, start.sin() * radius + y];
    for i in 1..=count {
        let a = start + span * i as f64 / count as f64;
        let point = [a.cos() * radius, a.sin() * radius + y];
        add(prev[0], prev[1], point[0], point[1], 1.0);
        prev = point;
    }
    if next() < 0.7 {
        add(0.0, -0.5, 0.0, 0.5, 1.0);
    } else {
        add(0.0, -0.5, 0.0, y - radius, 1.0);
        add(0.0, y + radius, 0.0, 0.5, 1.0);
    }
    if next() < 0.5 {
        let bar = (y + (radius + 0.06) * if next() < 0.5 { 1.0 } else { -1.0 }).clamp(-0.45, 0.45);
        add(-0.22, bar, 0.22, bar, 1.0);
    }
    if next() < 0.4 {
        let tip = if next() < 0.5 { -0.5 } else { 0.5 };
        add(-0.2, tip * 0.6, 0.0, tip, 1.0);
        add(0.0, tip, 0.2, tip * 0.6, 1.0);
    }
    if next() < 0.35 {
        add(0.0, y, 0.0, y, 2.2);
    }
    strokes
}

fn grid_glyph(
    style: &str,
    index: usize,
    branches: usize,
    aspect: f64,
    seed: f64,
) -> Vec<GlyphStroke> {
    let dots = [
        [-0.42, -0.48],
        [0.0, -0.48],
        [0.42, -0.48],
        [-0.42, 0.0],
        [0.0, 0.0],
        [0.42, 0.0],
        [-0.42, 0.48],
        [0.0, 0.48],
        [0.42, 0.48],
    ];
    let mut edges = vec![[1, 7]];
    let stems = [1, 4, 7];
    let arms = [0, 2, 3, 5, 6, 8];
    for branch in 0..branches as i32 {
        let from =
            stems[(random(index as i32, branch + 19, seed) * stems.len() as f64).floor() as usize];
        let to =
            arms[(random(index as i32, branch + 71, seed) * arms.len() as f64).floor() as usize];
        edges.push([from, to]);
    }
    if matches!(style, "frame" | "box") {
        edges.extend([[0, 2], [0, 6], [2, 8], [6, 8]]);
    }
    if style == "circuit" {
        edges = edges
            .into_iter()
            .flat_map(|[a, b]| [[a, 4], [4, b]])
            .collect();
    }
    edges
        .into_iter()
        .map(|[a, b]| {
            [
                dots[a][0] * aspect,
                dots[a][1],
                dots[b][0] * aspect,
                dots[b][1],
                1.0,
            ]
        })
        .collect()
}

pub(super) fn glyph(p: &Value, ctx: &Context) -> Raster {
    let mut image = blank(ctx);
    let n = count(p, "count", 6.0, 1, 32);
    let seed = num(p, "seed", 7.0);
    let mut next = sequence_random(seed);
    let size = bounded(p, "size", 0.16, 0.0, 2.0);
    let aspect = bounded(p, "aspect", 0.6, 0.05, 4.0);
    let (sin, cos) = angle(p, "rot", 0.0).sin_cos();
    let width = bounded(p, "lineW", 1.0, 0.0, 24.0) * 0.003 * 0.8326;
    let style = string(p, "style", "rune");
    let version = num(p, "glyphVersion", 2.0);
    let modern = style != "rune" || version >= 2.0;
    let alpha = if version < 1.0 {
        bounded(p, "bri", 1.0, 0.0, 8.0)
    } else {
        1.0
    };
    let branches = count(p, "branch", 2.0, 0, 6);
    let stem = bounded(p, "stem", 0.3, 0.0, 1.0);
    let (cx, cy) = (0.5 + num(p, "cx", 0.0), 0.5 - num(p, "cy", 0.0));
    let natural_width = aspect
        * match style {
            "rune" => 1.4,
            "alchemy" => 0.52 / 0.6,
            _ => 0.56 / 0.6,
        };
    let room = 0.85 / n as f64;
    let height = if n > 1 && modern {
        size.min(room / natural_width)
    } else {
        size
    };
    let height_pixels = height * ctx.width.max(ctx.height) as f64;
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    for index in 0..n {
        let origin = (index as f64 + 0.5) / n as f64 - 0.5;
        let strokes = match style {
            "rune" => rune(&mut next, branches, stem, aspect, modern),
            "alchemy" => alchemy(&mut next, aspect / 0.6, height_pixels),
            _ => grid_glyph(style, index, branches, aspect, seed),
        };
        let rank = if string(p, "revealOrder", "") == "random" {
            lattice(index as i32, 911, seed + 257.0)
        } else {
            index as f64 / n as f64
        };
        if rank >= reveal {
            continue;
        }
        let (mut center_x, mut center_y, mut scale, mut fit) = (0.0, 0.0, height, 1.0);
        if modern {
            let [lo_x, lo_y, hi_x, hi_y] = strokes.iter().fold(
                [f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY],
                |[lx, ly, hx, hy], &[ax, ay, bx, by, _]| {
                    [
                        lx.min(ax).min(bx),
                        ly.min(ay).min(by),
                        hx.max(ax).max(bx),
                        hy.max(ay).max(by),
                    ]
                },
            );
            center_x = (lo_x + hi_x) / 2.0;
            center_y = (lo_y + hi_y) / 2.0;
            scale /= nonzero(hi_y - lo_y, 1.0);
            if n > 1 && (hi_x - lo_x) * scale > room {
                fit = room / ((hi_x - lo_x) * scale);
            }
        }
        let transform = |x, y| {
            let sx = origin + (x - center_x) * scale * fit;
            let sy = (y - center_y) * scale;
            [cx + sx * cos - sy * sin, cy + sx * sin + sy * cos]
        };
        for [ax, ay, bx, by, weight] in strokes {
            draw_segment(
                &mut image,
                transform(ax, ay),
                transform(bx, by),
                SegmentInk::solid([width * weight; 2], alpha),
            );
        }
    }
    image
}

fn fracture_line(
    a: Point,
    b: Point,
    levels: usize,
    jaggedness: f64,
    next: &mut impl FnMut() -> f64,
) -> Vec<Point> {
    let mut points = vec![a, b];
    for _ in 0..levels {
        let mut refined = Vec::with_capacity(points.len() * 2 - 1);
        refined.push(points[0]);
        for q in points.windows(2) {
            let (left, right) = (q[0], q[1]);
            let (dx, dy) = (right[0] - left[0], right[1] - left[1]);
            let length = nonzero((dx * dx + dy * dy).sqrt(), 1e-6);
            let offset = (next() - 0.5) * jaggedness * length * 2.0;
            refined.push([
                (left[0] + right[0]) / 2.0 - dy / length * offset,
                (left[1] + right[1]) / 2.0 + dx / length * offset,
            ]);
            refined.push(right);
        }
        points = refined;
    }
    points
}

fn width_variation(
    points: &[Point],
    seed: f64,
    strand: usize,
    strength: f64,
    closed: bool,
) -> Vec<f64> {
    if strength == 0.0 {
        return vec![1.0; points.len()];
    }
    let mut distances = vec![0.0];
    for q in points.windows(2) {
        distances
            .push(distances[distances.len() - 1] + (q[1][0] - q[0][0]).hypot(q[1][1] - q[0][1]));
    }
    let total = distances[distances.len() - 1].max(1e-9);
    let count = round(total / 0.12).max(1.0);
    let salt =
        (int32(seed) as u32).wrapping_mul(0x9e3779b1) ^ (strand as u32).wrapping_mul(0x85ebca77);
    let sample_width = |n| {
        let index = if closed { n % count } else { n };
        (avalanche(salt ^ (int32(index) as u32).wrapping_mul(0xc2b2ae3d)) >> 8) as f64 / 16777216.0
    };
    distances
        .into_iter()
        .map(|distance| {
            let at = distance / total * count;
            let knot = at.floor();
            let variation = mix(
                sample_width(knot),
                sample_width(knot + 1.0),
                smooth(at - knot),
            );
            1.0 - 0.8 * strength * variation * variation
        })
        .collect()
}

fn move_point([x, y]: Point, [dx, dy]: Point, advance: f64, offset: f64) -> Point {
    [
        x + dx * advance - dy * offset,
        y + dy * advance + dx * offset,
    ]
}
fn axis(a: Point, b: Point) -> Point {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dy).max(1e-6);
    [dx / length, dy / length]
}
struct Strand {
    points: Vec<Point>,
    radii: Vec<f64>,
    radius: f64,
}
struct Stroke<'a, F> {
    params: &'a Value,
    next: F,
    seed: f64,
    level: usize,
    jaggedness: f64,
    width: f64,
    width_rand: f64,
    branch_length: f64,
    strands: Vec<Strand>,
}
impl<F: FnMut() -> f64> Stroke<'_, F> {
    fn add(&mut self, points: Vec<Point>, profile: impl Fn(f64) -> f64, closed: bool) {
        for _ in usize::from(closed)..points.len() {
            (self.next)();
        }
        let scales = width_variation(
            &points,
            self.seed,
            self.strands.len(),
            self.width_rand,
            closed,
        );
        let radii: Vec<_> = scales
            .into_iter()
            .enumerate()
            .map(|(i, scale)| {
                let w = self.width * profile(i as f64 / (points.len() - 1) as f64) * scale;
                w.max(1e-4) * 0.8326
            })
            .collect();
        let radius = radii.iter().copied().fold(0.0, f64::max);
        self.strands.push(Strand {
            points,
            radii,
            radius,
        });
    }
    fn fracture(&mut self, a: Point, b: Point, level: usize, jaggedness: f64) -> Vec<Point> {
        fracture_line(a, b, level, jaggedness, &mut self.next)
    }
    fn branches(&mut self, points: &[Point], axis_at: impl Fn(f64) -> Point) {
        let count = count(self.params, "branches", 1.0, 0, 24);
        let last = points.len() - 1;
        for _ in 0..count {
            let spread = (self.next)();
            let step = if last >= 16 {
                ((last - 1) as f64)
                    .min(3.0 + (spread * points.len().saturating_sub(8).max(1) as f64).floor())
            } else {
                (0.2 + 0.5 * spread) * last as f64
            };
            let j = (last - 1).min(step.floor() as usize);
            let (a, b) = (points[j], points[j + 1]);
            let position = [
                mix(a[0], b[0], step - j as f64),
                mix(a[1], b[1], step - j as f64),
            ];
            let heading = axis_at(step / last as f64);
            let side = if (self.next)() < 0.5 { -1.0 } else { 1.0 };
            let forward = (0.12 + (self.next)() * 0.18) * self.branch_length;
            let outward = side * (0.08 + (self.next)() * 0.16) * self.branch_length;
            let end = move_point(position, heading, forward, outward);
            let branch = self.fracture(
                position,
                end,
                (self.level - 1).max(1),
                self.jaggedness * 0.9,
            );
            let mut saved = branch.clone();
            self.add(branch, |t| mix(0.45, 0.08, t), false);
            if (self.next)() > 1.0 - bounded(self.params, "subBranch", 0.4, 0.0, 1.0) {
                let i = (saved.len() - 1).min(
                    2 + ((self.next)() * saved.len().saturating_sub(4).max(1) as f64).floor()
                        as usize,
                );
                let from = saved[i];
                let to = move_point(
                    from,
                    heading,
                    (0.1 + (self.next)() * 0.12) * self.branch_length,
                    side * (0.06 + (self.next)() * 0.12) * self.branch_length,
                );
                saved = self.fracture(from, to, (self.level - 2).max(1), self.jaggedness * 0.9);
                self.add(saved, |t| mix(0.25, 0.05, t), false);
            }
        }
    }
}

pub(super) fn stroke(p: &Value, ctx: &Context) -> Result<Raster, String> {
    let mut work = PaintWork::new();
    let mut image = blank(ctx);
    let seed = num(p, "seed", 3109.0);
    let level = count(p, "detail", 4.0, 2, 8);
    let jaggedness = bounded(p, "jag", 0.41, 0.0, 2.0);
    let soft = bounded(p, "edgeSoft", 0.007, 0.0, 0.2);
    let branch_length = bounded(p, "branchLen", 1.0, 0.0, 3.0);
    let mut builder = Stroke {
        params: p,
        next: sequence_random(seed),
        seed,
        level,
        jaggedness,
        branch_length,
        width: bounded(p, "width", 0.95, 0.0, 50.0) * 0.0075,
        width_rand: bounded(p, "widthRand", 0.0, 0.0, 1.0),
        strands: Vec::new(),
    };
    let taper = bounded(p, "taperLen", 0.5, 0.02, 0.5);
    let head = bounded(p, "headW", 0.14, 0.0, 8.0);
    let tail = bounded(p, "tailW", 0.23, 0.0, 8.0);
    let profile = |t: f64| match string(p, "widthProfile", "") {
        "uniform" => 1.0,
        "spindle" => mix(head, 1.0, (PI * t).sin()),
        _ if t < taper => mix(head, 1.0, smooth(t / taper)),
        _ if t > 1.0 - taper => mix(1.0, tail, smooth((t - (1.0 - taper)) / taper)),
        _ => 1.0,
    };
    match string(p, "mode", "") {
        "ring" => {
            let mut deviations = vec![0.0, 0.0];
            for i in 0..level {
                let mut refined = vec![deviations[0]];
                let scale = jaggedness * 0.5 / 1.8f64.powi(i as i32);
                for q in deviations.windows(2) {
                    refined.push((q[0] + q[1]) / 2.0 + ((builder.next)() - 0.5) * scale);
                    refined.push(q[1]);
                }
                deviations = refined;
            }
            let center = [0.5 + num(p, "cx", 0.0), 0.5 - num(p, "cy", 0.0)];
            let radius = bounded(p, "radius", 0.32, 0.0, 2.0);
            let points = deviations
                .iter()
                .enumerate()
                .map(|(i, amount)| {
                    let a = i as f64 / (deviations.len() - 1) as f64 * TAU;
                    let r = radius * (1.0 + amount);
                    [center[0] + r * a.cos(), center[1] + r * a.sin()]
                })
                .collect();
            builder.add(points, |_| 1.0, true);
            for _ in 0..count(p, "sparks", 0.0, 0, 128) {
                let a = (builder.next)() * TAU;
                let heading = [a.cos(), a.sin()];
                let from = [
                    center[0] + radius * heading[0],
                    center[1] + radius * heading[1],
                ];
                let to = move_point(
                    from,
                    heading,
                    (0.06 + (builder.next)() * 0.1) * branch_length,
                    ((builder.next)() - 0.5) * 0.1 * branch_length,
                );
                let points = builder.fracture(from, to, (level - 1).max(1), jaggedness * 0.9);
                builder.add(points, |t| 0.5 - 0.42 * t, false);
            }
        }
        "path" => {
            let curves = geometry_paths(
                p,
                ctx,
                false,
                string(p, "path", DEFAULT_STROKE),
                false,
                true,
            );
            let mut remaining_points = 262_144usize;
            for anchors in curves {
                let mut points = vec![point(anchors[0])];
                for u in anchors.windows(2) {
                    subdivide(
                        control(u[0], u[1]),
                        1.0 / 8192.0,
                        f64::INFINITY,
                        |point, _| points.push(point),
                    );
                }
                let measure = Measure::line([points]);
                if measure.length < 1e-4 {
                    continue;
                }
                let pieces = round(measure.length / 0.15).max(1.0) as usize;
                let mut detail = 1;
                let error = |d: usize| (pieces * (1usize << d)).abs_diff(1usize << level);
                while detail < level && error(detail + 1) < error(detail) {
                    detail += 1;
                }
                let point_count = pieces.saturating_mul(1usize << detail).saturating_add(1);
                remaining_points = remaining_points
                    .checked_sub(point_count)
                    .ok_or(WORK_ERROR)?;
                let mut path = Vec::with_capacity(point_count);
                for i in 0..pieces {
                    let from = measure.position(i as f64 / pieces as f64);
                    let to = measure.position((i + 1) as f64 / pieces as f64);
                    path.extend(
                        builder
                            .fracture(from, to, detail, jaggedness)
                            .into_iter()
                            .skip(usize::from(i > 0)),
                    );
                }
                builder.add(path.clone(), profile, false);
                let reach = (0.03 / measure.length).min(0.05);
                builder.branches(&path, |at| {
                    axis(measure.position(at - reach), measure.position(at + reach))
                });
            }
        }
        _ => {
            let from = [0.5 + num(p, "x0", -0.045), 0.5 - num(p, "y0", 0.5)];
            let to = [0.5 + num(p, "x1", -0.04), 0.5 - num(p, "y1", -0.5)];
            let heading = axis(from, to);
            let length = (to[0] - from[0]).hypot(to[1] - from[1]).max(1e-6);
            let bow = num(p, "bow", -0.01);
            let points: Vec<Point> = builder
                .fracture(from, to, level, jaggedness)
                .into_iter()
                .map(|point| {
                    let along = ((point[0] - from[0]) * heading[0]
                        + (point[1] - from[1]) * heading[1])
                        / length;
                    move_point(point, heading, 0.0, bow * (PI * c01(along)).sin())
                })
                .collect();
            builder.add(points.clone(), profile, false);
            builder.branches(&points, |_| heading);
        }
    }
    let reveal = bounded(p, "reveal", 1.0, 0.0, 1.0);
    let count = builder.strands.len();
    for (
        i,
        Strand {
            points,
            radii,
            radius,
        },
    ) in builder.strands.into_iter().enumerate()
    {
        let rank = if string(p, "revealOrder", "") == "random" {
            lattice(i as i32, 911, seed + 257.0)
        } else {
            i as f64 / count as f64
        };
        if rank >= reveal {
            continue;
        }
        if string(p, "corners", "") == "sharp" {
            paint_sharp(&mut image, &points, &radii, ctx, soft, &mut work)?;
            continue;
        }
        for (j, q) in points.windows(2).enumerate() {
            let (a, b) = (q[0], q[1]);
            let margin = radius + soft + pixel_size(ctx.width, ctx.height) * 2.0;
            let [x_offsets, y_offsets] = work.tiles(
                [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
                [
                    (a[0] - b[0]).abs() / 2.0 + margin,
                    (a[1] - b[1]).abs() / 2.0 + margin,
                ],
                1,
                ctx,
            )?;
            for dx in x_offsets {
                for dy in y_offsets.clone() {
                    let (dx, dy) = (dx as f64, dy as f64);
                    draw_segment(
                        &mut image,
                        [a[0] + dx, a[1] + dy],
                        [b[0] + dx, b[1] + dy],
                        SegmentInk {
                            radii: [radii[j], radii[j + 1]],
                            ink: [1.0; 2],
                            soft,
                            solid: true,
                            strand_radius: radius,
                        },
                    );
                }
            }
        }
    }
    Ok(image)
}
