use super::noise::gradient_noise;
use super::*;

pub(super) const DEFAULT_PATH: &str = "0.18,0.62,0,0,0.2,-0.2;0.82,0.38,-0.2,0.2,0,0";
pub(super) const DEFAULT_STROKE: &str = "0.1,0.68,0,0,0.45,0;0.9,0.32,-0.45,0,0,0";
const DEFAULT_CONTOUR: &str = "0:0.26,0.23,0.02,0.06,0.26,-0.07;0:0.78,0.5,-0.04,-0.15,-0.02,0.16;0:0.26,0.77,0.22,0.07,-0.05,-0.06";

pub(super) type Anchor = [f64; 8];
type Path = Vec<Anchor>;
type Edge = [Anchor; 2];
type Cubic = [Point; 4];

pub(super) fn point(a: Anchor) -> Point {
    [a[0], a[1]]
}
fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
pub(super) fn control(a: Anchor, b: Anchor) -> Cubic {
    [
        point(a),
        [a[0] + a[4], a[1] + a[5]],
        [b[0] + b[2], b[1] + b[3]],
        point(b),
    ]
}

pub(super) fn window(image: &Raster, x0: f64, y0: f64, x1: f64, y1: f64) -> [usize; 4] {
    let (w, h) = (image.width as f64, image.height as f64);
    [
        (x0 * w).floor() as usize,
        (y0 * h).floor() as usize,
        image.width.min((x1 * w).ceil() as usize),
        image.height.min((y1 * h).ceil() as usize),
    ]
}

pub(super) struct SegmentInk {
    pub radii: [f64; 2],
    pub ink: [f64; 2],
    pub soft: f64,
    pub solid: bool,
    pub strand_radius: f64,
}
impl SegmentInk {
    pub fn solid(radii: [f64; 2], ink: f64) -> Self {
        Self {
            radii,
            ink: [ink; 2],
            soft: 0.0,
            solid: true,
            strand_radius: 0.0,
        }
    }
}

pub(super) fn draw_segment(image: &mut Raster, a: Point, b: Point, style: SegmentInk) {
    let SegmentInk {
        radii: [radius_a, radius_b],
        ink: [ink_a, ink_b],
        soft,
        solid,
        strand_radius,
    } = style;
    let (width, height) = (image.width, image.height);
    let pixel = pixel_size(width, height);
    let minimum_radius: f64 = if solid { 0.8326e-6 } else { 0.0 };
    let edge = soft.max(pixel * 0.6);
    let pad = radius_a.max(radius_b) + edge * 2.0;
    let [left, top, right, bottom] = window(
        image,
        a[0].min(b[0]) - pad,
        a[1].min(b[1]) - pad,
        a[0].max(b[0]) + pad,
        a[1].max(b[1]) + pad,
    );
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let denom = nonzero(dx * dx + dy * dy, 1.0);
    for y in top..bottom {
        let oy = (y as f64 + 0.5) / height as f64 - a[1];
        for x in left..right {
            let ox = (x as f64 + 0.5) / width as f64 - a[0];
            let t = c01((ox * dx + oy * dy) / denom);
            let distance = (ox - t * dx).hypot(oy - t * dy);
            let radius = minimum_radius.max(mix(radius_a, radius_b, t));
            let coverage = if solid && soft > 0.0 {
                let reach = radius.max(pixel / 2.0);
                let band = (pixel / 2.0).max(soft / 2.0 * (radius / strand_radius).min(1.0));
                let inner = (reach - band).max(0.0);
                let outer = reach + band;
                (2.0 * radius / pixel).min(1.0) * smooth(c01((outer - distance) / (outer - inner)))
            } else if solid {
                let pixels = 2.0 * radius / pixel;
                if pixels <= 1.0 {
                    (1.0 - distance / pixel).max(0.0) * pixels
                } else {
                    c01(0.5 + pixels / 2.0 - distance / pixel)
                }
            } else {
                1.0 - smooth(c01(0.5 + (distance - radius) / (2.0 * edge)))
            };
            let opacity = coverage * mix(ink_a, ink_b, t);
            let out = &mut image.pixels[y * width + x];
            if opacity > out[0] as f64 {
                *out = gray(opacity);
            }
        }
    }
}

fn ease_pose(t: f64, ease: &str) -> f64 {
    match ease {
        "linear" => t,
        "in" => t * t,
        "out" => 1.0 - sq(1.0 - t),
        "inOut" => {
            if t < 0.5 {
                2.0 * t * t
            } else {
                1.0 - 2.0 * sq(1.0 - t)
            }
        }
        "hold" | "step" => {
            if t >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        _ => smooth(t),
    }
}

pub(super) fn subdivide(
    cubic: Cubic,
    position: f64,
    length: f64,
    mut visit: impl FnMut(Point, f64),
) {
    fn split(
        [a, c, d, b]: Cubic,
        [lo, hi]: Point,
        depth: usize,
        position: f64,
        length: f64,
        visit: &mut impl FnMut(Point, f64),
    ) {
        let parameter_error = distance(c, [(2.0 * a[0] + b[0]) / 3.0, (2.0 * a[1] + b[1]) / 3.0])
            .max(distance(
                d,
                [(a[0] + 2.0 * b[0]) / 3.0, (a[1] + 2.0 * b[1]) / 3.0],
            ));
        let length_error = if length.is_infinite() {
            0.0
        } else {
            distance(a, c) + distance(c, d) + distance(d, b) - distance(a, b)
        };
        if depth >= 14 || (parameter_error <= position && length_error <= length) {
            visit(b, hi);
            return;
        }
        let mid = |p: Point, q: Point| [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
        let (ac, cd, db) = (mid(a, c), mid(c, d), mid(d, b));
        let (left, right) = (mid(ac, cd), mid(cd, db));
        let center = mid(left, right);
        let pivot = (lo + hi) / 2.0;
        split(
            [a, ac, left, center],
            [lo, pivot],
            depth + 1,
            position,
            length,
            visit,
        );
        split(
            [center, right, db, b],
            [pivot, hi],
            depth + 1,
            position,
            length,
            visit,
        );
    }
    split(cubic, [0.0, 1.0], 0, position, length, &mut visit);
}

fn parse_number(s: &str) -> Option<f64> {
    let s = s.trim();
    let n = if let Some(digits) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(digits, 16).ok()? as f64
    } else if let Some(digits) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        u64::from_str_radix(digits, 2).ok()? as f64
    } else if let Some(digits) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        u64::from_str_radix(digits, 8).ok()? as f64
    } else {
        s.parse::<f64>().ok()?
    };
    n.is_finite().then_some(n)
}

fn parse_geometry(text: &str, is_shape: bool) -> Result<Vec<(bool, Path)>, &'static str> {
    const INVALID: &str = "Invalid path or pose geometry.";
    if text.trim().is_empty() {
        return Err("Missing path data. Supply path geometry in the current format.");
    }
    let mut rows = Vec::new();
    let mut count = None;
    let mut row = |start, width, poses: Vec<&str>| {
        if poses.is_empty() || count.is_some_and(|n| n != poses.len()) {
            return Err(INVALID);
        }
        count = Some(poses.len());
        let poses = poses
            .into_iter()
            .map(|pose| {
                let nums = pose
                    .split(',')
                    .map(|s| parse_number(s).filter(|n| n.abs() <= 1000.0).ok_or(INVALID))
                    .collect::<Result<Vec<_>, _>>()?;
                if nums.len() < 6 {
                    return Err(INVALID);
                }
                Ok(std::array::from_fn(|i| {
                    nums.get(i)
                        .copied()
                        .unwrap_or(if i == 6 { width } else { 1.0 })
                }))
            })
            .collect::<Result<Path, _>>()?;
        rows.push((start, poses));
        Ok(())
    };
    if is_shape {
        for cell in text.split(';') {
            let (attr, poses) = cell.split_once(':').ok_or("Unsupported pose format.")?;
            let (start, width) = if let Some((flag, width)) = attr.split_once(',') {
                (flag, parse_number(width).ok_or(INVALID)?)
            } else {
                (attr, 1.0)
            };
            if !matches!(start, "0" | "1") {
                return Err(INVALID);
            }
            row(start == "1", width, poses.split(':').collect())?;
        }
    } else {
        for (group, part) in text.split('|').enumerate() {
            for (index, pose) in part.split(';').enumerate() {
                row(group > 0 && index == 0, 1.0, vec![pose])?;
            }
        }
    }
    Ok(rows)
}

fn key_times(p: &Value, count: usize) -> Vec<f64> {
    let read = |key| {
        string(p, key, "")
            .split(',')
            .map(parse_number)
            .collect::<Option<Vec<_>>>()
    };
    if let Some(raw) = read("keyTimes").filter(|a| {
        a.len() == count
            && a.iter().all(|v| (0.0..=1.0).contains(v))
            && a.windows(2).all(|w| w[1] > w[0])
    }) {
        return raw;
    }
    let mut a = crate::num(p, "inEnd", 0.0);
    let mut b = if p["outStart"].is_null() {
        1.0
    } else {
        crate::num(p, "outStart", f64::NAN)
    };
    if !(a >= 0.0 && b <= 1.0 && b - a >= 0.001) {
        a = 0.0;
        b = 1.0;
    }
    if count == 1 {
        return vec![a];
    }
    let mut out: Vec<_> = (0..count)
        .map(|i| a + i as f64 * (b - a) / (count - 1) as f64)
        .collect();
    if let Some(mids) = read("poseTimes").filter(|v| v.len() == count - 2) {
        for i in 1..count - 1 {
            out[i] = (out[i - 1] + 0.0001)
                .max((b - (count - i - 1) as f64 * 0.0001).min(c01(mids[i - 1])));
        }
    }
    out
}

pub(super) fn geometry_paths(
    p: &Value,
    ctx: &Context,
    shape: bool,
    text: &str,
    closed: bool,
    anchors_only: bool,
) -> Vec<Path> {
    if text.is_empty() {
        return Vec::new();
    }
    let model = match parse_geometry(text, shape) {
        Ok(model) => model,
        Err(err) => {
            ctx.warn(err);
            return Vec::new();
        }
    };
    let times = key_times(p, model[0].1.len());
    let t = c01(num(p, "t", ctx.time));
    let before = times.partition_point(|time| *time <= t).saturating_sub(1);
    let after = (before + 1).min(times.len() - 1);
    let blend = if before == after {
        0.0
    } else {
        ease_pose(
            phase(t - times[before], times[after] - times[before]),
            string(p, "poseEase", "linear"),
        )
    };
    let mut paths = Vec::new();
    let mut anchors = Vec::new();
    let mut commit = |anchors: &mut Path| {
        if anchors.is_empty() {
            return;
        }
        if anchors_only {
            paths.push(std::mem::take(anchors));
            return;
        }
        let count = anchors.len() - usize::from(!closed);
        let mut points = vec![anchors[0]];
        for k in 0..count {
            let a = anchors[k];
            let b = anchors[(k + 1) % anchors.len()];
            let cubic = control(a, b);
            let mut add = |[x, y]: Point, t| {
                points.push([
                    x,
                    y,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    mix(a[6], b[6], t),
                    mix(a[7], b[7], t),
                ])
            };
            if shape {
                subdivide(cubic, 1.0 / 8192.0, f64::INFINITY, add);
            } else {
                let handles = a[4].hypot(a[5]) + b[2].hypot(b[3]);
                let detail = ((ctx.width.min(ctx.height) as f64 * handles).sqrt() * 1.4)
                    .ceil()
                    .clamp(1.0, 28.0) as usize;
                for j in 1..=detail {
                    let u = j as f64 / detail as f64;
                    let q = 1.0 - u;
                    let coord = |i: usize| {
                        q.powi(3) * a[i]
                            + 3.0 * q * q * u * cubic[1][i]
                            + 3.0 * q * u * u * cubic[2][i]
                            + u.powi(3) * b[i]
                    };
                    add([coord(0), coord(1)], u);
                }
            }
        }
        paths.push(points);
        anchors.clear();
    };
    for (start, poses) in model.into_iter().take(512) {
        if start {
            commit(&mut anchors);
        }
        anchors.push(std::array::from_fn(|i| {
            mix(poses[before][i], poses[after][i], blend)
        }));
    }
    commit(&mut anchors);
    paths
}

fn contour_contains(edges: &[Edge], x: f64, y: f64) -> bool {
    edges
        .iter()
        .filter(|[a, b]| {
            (a[1] > y) != (b[1] > y) && x < a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
        })
        .count()
        % 2
        != 0
}

fn contour_exterior(contours: &[Vec<Edge>]) -> Option<Vec<Edge>> {
    let bounds: Vec<_> = contours
        .iter()
        .map(|edges| {
            edges.iter().fold(
                [f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY],
                |[l, t, r, b], [a, _]| [l.min(a[0]), t.min(a[1]), r.max(a[0]), b.max(a[1])],
            )
        })
        .collect();
    let mut overlap = false;
    let mut exterior = Vec::new();
    for (i, contour) in contours.iter().enumerate() {
        let [l, t, r, b] = bounds[i];
        let neighbors: Vec<_> = contours
            .iter()
            .enumerate()
            .filter_map(|(j, edges)| {
                let [ll, tt, rr, bb] = bounds[j];
                (i != j && l <= rr && r >= ll && t <= bb && b >= tt).then_some(edges)
            })
            .collect();
        overlap |= !neighbors.is_empty();
        let area: f64 = contour.iter().map(|[a, b]| a[0] * b[1] - a[1] * b[0]).sum();
        if neighbors.is_empty() || area.abs() < 1e-18 {
            exterior.extend_from_slice(contour);
            continue;
        }
        for &[a, b] in contour {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length = (dx * dx + dy * dy).sqrt();
            if length < 1e-12 {
                continue;
            }
            let mut splits = vec![0.0, 1.0];
            for edges in &neighbors {
                for [from, to] in *edges {
                    let (ex, ey) = (to[0] - from[0], to[1] - from[1]);
                    let (rx, ry) = (from[0] - a[0], from[1] - a[1]);
                    let den = dx * ey - dy * ex;
                    if den.abs() >= 1e-18 {
                        let t = (rx * ey - ry * ex) / den;
                        let u = (rx * dy - ry * dx) / den;
                        if t > 1e-9 && t < 1.0 - 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&u) {
                            splits.push(t);
                        }
                    } else if (rx * dy - ry * dx).abs() <= 1e-9 * length {
                        for p in [from, to] {
                            let t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (length * length);
                            if t > 1e-9 && t < 1.0 - 1e-9 {
                                splits.push(t);
                            }
                        }
                    }
                }
            }
            splits.sort_by(f64::total_cmp);
            let nudge = area.signum() * 1e-7 / length;
            let at = |t| {
                let mut c = a;
                c[0] += dx * t;
                c[1] += dy * t;
                c
            };
            for pair in splits.windows(2) {
                let (first, last) = (pair[0], pair[1]);
                if last - first < 1e-12 {
                    continue;
                }
                let [x, y] = point(at((first + last) / 2.0));
                if !neighbors
                    .iter()
                    .any(|edges| contour_contains(edges, x + dy * nudge, y - dx * nudge))
                {
                    exterior.push([
                        if first == 0.0 { a } else { at(first) },
                        if last == 1.0 { b } else { at(last) },
                    ]);
                }
            }
        }
    }
    overlap.then_some(exterior)
}

fn contour_distances(
    width: usize,
    height: usize,
    edges: &[Edge],
    padding: f64,
    narrow: bool,
) -> Vec<f64> {
    let mut result = vec![f64::INFINITY; width * height];
    let (w, h) = (width as f64, height as f64);
    for &[a, b] in edges {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let denom = nonzero(dx * dx + dy * dy, 1.0);
        let left = ((a[0].min(b[0]) - padding) * w - 0.5).floor().max(0.0) as isize;
        let top = ((a[1].min(b[1]) - padding) * h - 0.5).floor().max(0.0) as isize;
        let right = ((a[0].max(b[0]) + padding) * w).ceil().min(w - 1.0) as isize;
        let bottom = ((a[1].max(b[1]) + padding) * h).ceil().min(h - 1.0) as isize;
        for y in top..=bottom {
            let py = (y as f64 + 0.5) / h;
            let (mut x0, mut x1) = (left, right);
            if narrow && dy.abs() > padding {
                let p0 = a[0] + dx * c01((py - a[1] - padding) / dy);
                let p1 = a[0] + dx * c01((py - a[1] + padding) / dy);
                x0 = left.max(((p0.min(p1) - padding) * w - 0.5).floor() as isize);
                x1 = right.min(((p0.max(p1) + padding) * w).ceil() as isize);
            }
            for x in x0..=x1 {
                let px = (x as f64 + 0.5) / w;
                let t = c01(((px - a[0]) * dx + (py - a[1]) * dy) / denom);
                let distance = sq(px - (a[0] + t * dx)) + sq(py - (a[1] + t * dy));
                let at = y as usize * width + x as usize;
                result[at] = result[at].min(distance);
            }
        }
    }
    result
}

fn contours_fill(
    ctx: &Context,
    paths: &[Path],
    cutoff: f64,
    feather: f64,
    erosion: f64,
    p: &Value,
) -> Raster {
    let (width, height) = (ctx.width, ctx.height);
    let mut image = blank(ctx);
    let contours: Vec<Vec<_>> = paths
        .iter()
        .filter(|points| points.len() >= 4)
        .map(|points| {
            points
                .windows(2)
                .filter_map(|q| (q[0][7] >= cutoff || q[1][7] >= cutoff).then_some([q[0], q[1]]))
                .collect::<Vec<_>>()
        })
        .filter(|edges| !edges.is_empty())
        .collect();
    let k = bounded(p, "smooth", 0.0, 0.0, 1.0);
    let strand = num(p, "strand", 0.0);
    let band = feather + 1.25 * k + erosion + strand.abs() * 0.02;
    let mut field = vec![-1e9; width * height];
    for edges in &contours {
        let distances = contour_distances(width, height, edges, band, k == 0.0);
        for row in 0..height {
            let y = (row as f64 + 0.5) / height as f64;
            let mut crossings: Vec<_> = edges
                .iter()
                .filter_map(|[a, b]| {
                    ((a[1] > y) != (b[1] > y))
                        .then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
                })
                .collect();
            crossings.sort_by(f64::total_cmp);
            let mut next = 0;
            for x in 0..width {
                while next < crossings.len() && crossings[next] <= (x as f64 + 0.5) / width as f64 {
                    next += 1;
                }
                let inside = (crossings.len() - next) % 2 != 0;
                let at = row * width + x;
                let distance = distances[at].sqrt();
                let sdf = (if inside { 1.0 } else { -1.0 })
                    * if distance.is_finite() { distance } else { 1e9 };
                if k > 1e-9 {
                    let previous = field[at];
                    let weight = c01(0.5 + 0.5 * (sdf - previous) / k);
                    field[at] = mix(previous, sdf, weight) + k * weight * (1.0 - weight);
                } else {
                    field[at] = sdf.max(field[at]);
                }
            }
        }
    }
    if k == 0.0 && contours.len() > 1 {
        if let Some(edges) = contour_exterior(&contours) {
            let distance = contour_distances(width, height, &edges, band, true);
            for (d, v) in distance.iter().zip(&mut field) {
                if *v > 0.0 {
                    *v = v.max(d.sqrt());
                }
            }
        }
    }
    let frequency = bounded(p, "erodeScale", 8.0, 0.25, 96.0);
    let seed = num(p, "seed", 3.0);
    let strand_reach = bounded(p, "strandReach", 0.3, 0.0, 2.0);
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let mut sdf = field[i];
            if sdf <= -5e8 {
                continue;
            }
            if sdf < 5e8 && erosion != 0.0 {
                let u = (x as f64 + 0.5) / width as f64 * frequency;
                let v = (y as f64 + 0.5) / height as f64 * frequency;
                sdf -= erosion * (0.65 + 0.45 * gradient_noise(u, v, seed, None));
            }
            if strand != 0.0 {
                sdf -= c01(strand) * 0.015 * (x as f64 * 0.5 + y as f64 * strand_reach).sin();
            }
            if k != 0.0 && sdf < 5e8 && x > 0 && x < width - 1 && y > 0 && y < height - 1 {
                let [left, right, up, down] = [
                    field[i - 1],
                    field[i + 1],
                    field[i - width],
                    field[i + width],
                ];
                if left.abs().max(right.abs()).max(up.abs()).max(down.abs()) < 5e8 {
                    let dx = (right - left) * width as f64 * 0.5;
                    let dy = (down - up) * height as f64 * 0.5;
                    let norm = (dx * dx + dy * dy).sqrt();
                    if norm > 1e-6 && norm < 1.0 {
                        sdf /= norm;
                    }
                }
            }
            image.pixels[i] = gray(sdf / feather + 0.5);
        }
    }
    image
}

fn boundary_distance(image: &Raster) -> Vec<f32> {
    let (width, height) = (image.width, image.height);
    let mut near = vec![0.0f32; width * height];
    let diag = std::f64::consts::SQRT_2;
    let inside = |i: usize| image.pixels[i][0] > 0.5;
    let neighbor = |near: &[f32], i, stride| near[i] as f64 + stride;
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            let edge = (x > 0 && inside(i - 1) != inside(i))
                || (y > 0 && inside(i - width) != inside(i))
                || (x + 1 < width && inside(i + 1) != inside(i))
                || (y + 1 < height && inside(i + width) != inside(i));
            if edge {
                near[i] = 0.5;
            } else {
                let mut d = f64::INFINITY;
                if x > 0 {
                    d = d.min(neighbor(&near, i - 1, 1.0));
                }
                if y > 0 {
                    d = d.min(neighbor(&near, i - width, 1.0));
                }
                if x > 0 && y > 0 {
                    d = d.min(neighbor(&near, i - width - 1, diag));
                }
                if x + 1 < width && y > 0 {
                    d = d.min(neighbor(&near, i - width + 1, diag));
                }
                near[i] = d as f32;
            }
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            let i = y * width + x;
            let mut d = near[i] as f64;
            if x + 1 < width {
                d = d.min(neighbor(&near, i + 1, 1.0));
            }
            if y + 1 < height {
                d = d.min(neighbor(&near, i + width, 1.0));
            }
            if x + 1 < width && y + 1 < height {
                d = d.min(neighbor(&near, i + width + 1, diag));
            }
            if x > 0 && y + 1 < height {
                d = d.min(neighbor(&near, i + width - 1, diag));
            }
            near[i] = d as f32;
        }
    }
    near
}

fn wrapped(paths: Vec<Path>, ctx: &Context, margin: f64) -> Vec<Path> {
    if !ctx.wrap_x && !ctx.wrap_y {
        return paths;
    }
    let [left, top, right, bottom] = paths.iter().flatten().fold(
        [f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY],
        |[l, t, r, b], a| [l.min(a[0]), t.min(a[1]), r.max(a[0]), b.max(a[1])],
    );
    let mut xs = vec![0.0];
    let mut ys = vec![0.0];
    if ctx.wrap_x && left - margin < 0.0 {
        xs.push(1.0);
    }
    if ctx.wrap_x && right + margin > 1.0 {
        xs.push(-1.0);
    }
    if ctx.wrap_y && top - margin < 0.0 {
        ys.push(1.0);
    }
    if ctx.wrap_y && bottom + margin > 1.0 {
        ys.push(-1.0);
    }
    let copies = xs.len() * ys.len();
    if copies == 1 || copies * paths.iter().map(Vec::len).sum::<usize>() > 262144 {
        return paths;
    }
    let mut out = Vec::new();
    for dy in ys {
        for &dx in &xs {
            out.extend(paths.iter().map(|path| {
                path.iter()
                    .copied()
                    .map(|mut a| {
                        a[0] += dx;
                        a[1] += dy;
                        a
                    })
                    .collect()
            }));
        }
    }
    out
}

fn round_outline(mut image: Raster, paths: &[Path], radius: f64, feather: f64) -> Raster {
    let (width, height) = (image.width, image.height);
    let mut distances = vec![-f64::INFINITY; width * height];
    let mut half_widths = vec![0.0; distances.len()];
    for path in paths {
        for q in path.windows(2) {
            let (a, b) = (q[0], q[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length_sq = dx * dx + dy * dy;
            let wa = if a[6] > 0.0 { a[6] } else { 1.0 };
            let wb = if b[6] > 0.0 { b[6] } else { 1.0 };
            let reach = radius * wa.max(wb) + feather / 2.0;
            let [left, top, right, bottom] = window(
                &image,
                a[0].min(b[0]) - reach,
                a[1].min(b[1]) - reach,
                a[0].max(b[0]) + reach,
                a[1].max(b[1]) + reach,
            );
            for y in top..bottom {
                for x in left..right {
                    let px = (x as f64 + 0.5) / width as f64 - a[0];
                    let py = (y as f64 + 0.5) / height as f64 - a[1];
                    let t = if length_sq > 1e-20 {
                        c01((px * dx + py * dy) / length_sq)
                    } else {
                        0.0
                    };
                    let r = radius * mix(wa, wb, t);
                    let field = r - (sq(px - t * dx) + sq(py - t * dy)).sqrt();
                    let at = y * width + x;
                    if field > distances[at] {
                        distances[at] = field;
                        half_widths[at] = r;
                    }
                }
            }
        }
    }
    for (i, out) in image.pixels.iter_mut().enumerate() {
        let r = half_widths[i];
        let thin = if r < feather / 2.0 {
            2.0 * r * feather / sq(r + feather / 2.0)
        } else {
            1.0
        };
        *out = gray(c01(distances[i] / feather + 0.5) * thin);
    }
    image
}

pub(super) fn bezier_shape(p: &Value, ctx: &Context, port: usize) -> Raster {
    let bevel = pixel_size(ctx.width, ctx.height);
    let soft = num(p, "soft", 0.004).max(0.0);
    let feather = bevel + soft;
    let erosion = bounded(p, "erode", 0.0, 0.0, 1.0);
    let liquid_margin =
        1.25 * num(p, "smooth", 0.0).max(0.0) + erosion + num(p, "strand", 0.0).max(0.0);
    let cutoff = bounded(p, "visCut", 0.5, 0.0, 1.0);
    let text = string(p, "shape", DEFAULT_CONTOUR);
    let mode = string(p, "mode", "");
    if port == 2 || (port == 0 && matches!(mode, "outline" | "stroke")) {
        let mut image = blank(ctx);
        let width = bounded(p, "width", 0.02, 0.0, 1.0) / 2.0;
        if width == 0.0 {
            return image;
        }
        let gaussian = string(p, "profile", "") == "gaussian";
        let geometry = geometry_paths(p, ctx, true, text, flag(p, "closed", true), false);
        let max_width = geometry.iter().flatten().map(|a| a[6]).fold(1.0, f64::max);
        let paths = wrapped(geometry, ctx, feather + width * max_width + liquid_margin);
        if !gaussian
            && string(p, "corners", "") != "sharp"
            && liquid_margin == 0.0
            && paths.iter().flatten().all(|a| a[7] == 1.0)
        {
            return round_outline(image, &paths, width, feather);
        }
        for points in &paths {
            for q in points.windows(2) {
                let (a, b) = (q[0], q[1]);
                if a[7] < cutoff && b[7] < cutoff {
                    continue;
                }
                draw_segment(
                    &mut image,
                    point(a),
                    point(b),
                    SegmentInk {
                        radii: [width * a[6].clamp(0.0, 10.0), width * b[6].clamp(0.0, 10.0)],
                        ink: [c01(a[7]), c01(b[7])],
                        soft: if gaussian {
                            soft.max(width * 0.7)
                        } else {
                            soft
                        },
                        solid: false,
                        strand_radius: 0.0,
                    },
                );
            }
        }
        return image;
    }
    let geometry = geometry_paths(p, ctx, true, text, true, false);
    let paths = wrapped(geometry, ctx, feather + liquid_margin);
    let mut fill = contours_fill(ctx, &paths, cutoff, feather, erosion, p);
    if port == 3 || (port == 0 && mode == "distance") {
        let near = boundary_distance(&fill);
        for (out, d) in fill.pixels.iter_mut().zip(near) {
            let sign = if out[0] > 0.5 { 1.0 } else { -1.0 };
            *out = gray(0.5 + sign * d as f64 * bevel * 3.0);
        }
    }
    fill
}

struct Measured {
    start: f64,
    end: f64,
    angle: f64,
    shape: Section,
}
enum Section {
    Line(Point, Point),
    Curve(Cubic, f64, f64),
}
#[derive(Default)]
pub(super) struct Measure {
    pub length: f64,
    segments: Vec<Measured>,
}
impl Measure {
    fn add(&mut self, a: Point, b: Point, shape: Section) {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let distance = dx.hypot(dy);
        if distance > 0.0 {
            self.segments.push(Measured {
                start: self.length,
                end: self.length + distance,
                angle: dy.atan2(dx),
                shape,
            });
            self.length += distance;
        }
    }
    pub fn line(paths: impl IntoIterator<Item = impl AsRef<[Point]>>) -> Self {
        let mut m = Self::default();
        for path in paths {
            for q in path.as_ref().windows(2) {
                m.add(q[0], q[1], Section::Line(q[0], q[1]));
            }
        }
        m
    }
    pub fn cubic(anchors: &[Anchor], closed: bool) -> Self {
        let mut m = Self::default();
        if anchors.len() < 2 {
            return m;
        }
        for i in 0..anchors.len() - usize::from(!closed) {
            let a = anchors[i];
            let b = anchors[(i + 1) % anchors.len()];
            let cubic = control(a, b);
            let mut previous = point(a);
            let mut from = 0.0;
            subdivide(cubic, 1e-5, 1e-7, |at, to| {
                m.add(previous, at, Section::Curve(cubic, from, to));
                previous = at;
                from = to;
            });
        }
        m
    }
    pub fn sample(&self, fraction: f64) -> [f64; 3] {
        if self.length == 0.0 {
            return [0.5, 0.5, 0.0];
        }
        let target = c01(fraction) * self.length;
        let seg = &self.segments[self
            .segments
            .partition_point(|seg| seg.end < target)
            .min(self.segments.len() - 1)];
        match seg.shape {
            Section::Line(a, b) => {
                let t = phase(target - seg.start, seg.end - seg.start);
                [mix(a[0], b[0], t), mix(a[1], b[1], t), seg.angle]
            }
            Section::Curve([a, b, c, d], from, to) => {
                let t = mix(
                    from,
                    to,
                    (target - seg.start) / (seg.end - seg.start).max(1e-15),
                );
                let s = 1.0 - t;
                let pos = |i: usize| {
                    s * s * s * a[i]
                        + 3.0 * s * s * t * b[i]
                        + 3.0 * s * t * t * c[i]
                        + t * t * t * d[i]
                };
                let tangent = |i: usize| {
                    3.0 * s * s * (b[i] - a[i])
                        + 6.0 * s * t * (c[i] - b[i])
                        + 3.0 * t * t * (d[i] - c[i])
                };
                let (dx, dy) = (tangent(0), tangent(1));
                [
                    pos(0),
                    pos(1),
                    if dx.hypot(dy) >= 1e-12 {
                        dy.atan2(dx)
                    } else {
                        seg.angle
                    },
                ]
            }
        }
    }
    pub fn position(&self, fraction: f64) -> Point {
        let [x, y, _] = self.sample(fraction);
        [x, y]
    }
}
