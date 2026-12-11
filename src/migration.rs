//! Normalize stored recipes in a working copy before evaluation.
use crate::{
    flag, num,
    recipe::{array, def},
    string,
};
use serde_json::{json, Value};

pub(crate) fn strip_ramps(g: &mut Value) {
    if let Some(o) = g.as_object_mut() {
        o.remove("vfxgenRamps");
    }
    if let Some(ns) = g.get_mut("nodes").and_then(Value::as_array_mut) {
        for n in ns {
            if n["type"] == "group" {
                strip_ramps(&mut n["group"])
            }
        }
    }
}
pub(crate) fn emitter_key(key: &str) -> Option<(&'static str, Option<f64>)> {
    Some(match key {
        "count" => ("amount", None),
        "particleSize" => ("particleDiameter", Some(2.)),
        "size" => ("particleDiameter", Some(200.)),
        "lifetime" => ("life", Some(100.)),
        "angle" => ("flightAngle", Some(1.)),
        _ => return None,
    })
}
pub(crate) fn required_version(r: &Value) -> f64 {
    fn visit(g: &Value, mut v: f64) -> f64 {
        for n in array(g, "nodes") {
            let t = string(n, "type", "");
            let p = &n["params"];
            let driven = |k: &str| {
                array(g, "paramLinks")
                    .iter()
                    .any(|l| l["to"] == n["id"] && l["param"] == k)
            };
            let needs = match t {
                "cells" if matches!(p["mode"].as_str(), Some("border" | "facet" | "junction")) => {
                    4.6
                }
                "blobField"
                    if ["spreadX", "spreadY"]
                        .iter()
                        .any(|k| driven(k) || num(p, k, 1.) != 1.) =>
                {
                    4.6
                }
                "pathScatter" | "tileSampler" | "splatterCircular" | "particleEmitter"
                | "edgeScatter"
                    if matches!(p["combine"].as_str(), Some("add" | "screen")) =>
                {
                    4.4
                }
                "shape"
                    if p["roundStyle"] == "fillet"
                        && (num(p, "round", 0.) > 0. || driven("round")) =>
                {
                    4.3
                }
                "pulse" if p["shape"] == "noise" && p["noiseLoop"] == true => 4.2,
                "tileSampler"
                    if p["revealKept"] == true
                        && (num(p, "reveal", 1.) < 1. || driven("reveal")) =>
                {
                    4.2
                }
                "polar"
                    if matches!(p["outside"].as_str(), Some("graph" | "transparent"))
                        && string(p, "mode", "wrap") == "wrap" =>
                {
                    4.2
                }
                _ => 4.1,
            };
            v = v.max(needs);
            if n["group"].is_object() {
                v = visit(&n["group"], v)
            }
        }
        v
    }
    let base = if r["linearData"] == true {
        4.5
    } else if matches!(r["aspect"].as_str(), Some("2:1" | "1:2" | "4:1" | "1:4")) {
        4.4
    } else {
        4.1
    };
    visit(r, num(r, "version", 4.1).max(base))
}

fn or(p: &mut Value, k: &str, v: Value) {
    if p.get(k).is_none() {
        p[k] = v
    }
}
fn get(p: &Value, t: &str, k: &str, d: f64) -> f64 {
    num(
        p,
        k,
        def(t)
            .and_then(|v| array(v, "params").iter().find(|f| f["key"] == k))
            .and_then(|f| f["default"].as_f64())
            .unwrap_or(d),
    )
}
fn target_id(t: &Value) -> &Value {
    t.get("to").unwrap_or(&t["id"])
}
fn driven(g: &Value, id: &Value, k: &str) -> bool {
    array(g, "paramLinks")
        .iter()
        .chain(
            ["macros", "exposed"]
                .into_iter()
                .flat_map(|s| array(g, s))
                .flat_map(|e| array(e, "targets")),
        )
        .any(|t| target_id(t) == id && t["param"] == k)
}
fn targets(g: &mut Value, id: &Value, mut edit: impl FnMut(&mut Value, f64, f64)) {
    if let Some(links) = g.get_mut("paramLinks").and_then(Value::as_array_mut) {
        for t in links {
            if target_id(t) == id {
                edit(t, 0., 1.)
            }
        }
    }
    for key in ["macros", "exposed"] {
        if let Some(entries) = g.get_mut(key).and_then(Value::as_array_mut) {
            for e in entries {
                let (lo, hi) = if key == "exposed" {
                    (num(e, "min", 0.), num(e, "max", 1.))
                } else {
                    (0., 1.)
                };
                if let Some(ts) = e.get_mut("targets").and_then(Value::as_array_mut) {
                    for t in ts {
                        if target_id(t) == id {
                            edit(t, lo, hi)
                        }
                    }
                }
            }
        }
    }
}
fn ranges(g: &mut Value, id: &Value, k: &str, f: impl Fn(f64) -> f64) {
    targets(g, id, |t, _, _| {
        if t["param"] == k {
            for k in ["pmin", "pmax"] {
                if let Some(x) = t[k].as_f64() {
                    t[k] = f(x).into()
                }
            }
        }
    })
}
fn map_value(g: &mut Value, id: &Value, p: &mut Value, k: &str, f: impl Fn(f64) -> f64) {
    if let Some(v) = p[k].as_f64() {
        p[k] = f(v).into()
    }
    ranges(g, id, k, f);
}
fn rotate(g: &mut Value, id: &Value, p: &mut Value, t: &str, k: &str) {
    let x = get(p, t, k, 0.) + 90.;
    p[k] = if x > 180. { x - 360. } else { x }.into();
    ranges(g, id, k, |x| x + 90.);
}
fn aspect(g: &mut Value, id: &Value, p: &mut Value) {
    let a = get(p, "shape", "aspect", 1.).max(0.05);
    if a == 1. || driven(g, id, "aspect") {
        return;
    }
    for (k, d) in [("size", 0.37), ("soft", 0.002), ("width", 0.18)] {
        if k == "width" && p["type"] != "arc" {
            continue;
        }
        let x = get(p, "shape", k, d) * a;
        p[k] = if k == "soft" { x.max(0.002) } else { x }.into();
        ranges(g, id, k, |v| v * a);
    }
    p["aspect"] = (1. / a).into();
}
fn glow_tail(octaves: f64, falloff: f64) -> f64 {
    let n = octaves.round().clamp(1., 6.) as i32;
    if n <= 1 {
        return 0.;
    }
    let target = 1. / (0..n).map(|i| falloff.powi(i)).sum::<f64>();
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..48 {
        let mid = (lo + hi) / 2.;
        let r: f64 = 0.75 * mid;
        let mut a = vec![1.];
        for i in 1..6 {
            a.push(a[i - 1] * r)
        }
        let mut total = a.iter().sum::<f64>();
        while a.len() > 1 && a.last().unwrap() / total < 0.02 {
            total -= a.pop().unwrap()
        }
        if 1. / total > target {
            lo = mid
        } else {
            hi = mid
        }
    }
    ((lo + hi) * 500.).round() / 1000.
}
fn normalize_ramp(p: &mut Value) {
    let Some(s) = p["ramp"].as_str() else { return };
    let parts: Vec<_> = s.split('|').collect();
    if parts.len() != 3
        || parts[0].split(',').any(|s| {
            !matches!(
                s,
                "" | "rgb" | "hsv" | "oklab" | "linear" | "smooth" | "none"
            )
        })
    {
        return;
    }
    let rows = |s: &str, cols: usize| -> Option<Vec<Vec<f64>>> {
        s.split(';')
            .map(|r| {
                let row = r
                    .split(',')
                    .map(|x| x.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
                    .collect::<Option<Vec<_>>>()?;
                (row.len() >= cols).then_some(row)
            })
            .collect()
    };
    let Some(a) = rows(parts[2], 2) else { return };
    if rows(parts[1], 4).is_none()
        || a.len() < 2
        || a[0][0] != 0.
        || a[0][1] != 0.
        || a[1][0] <= 0.
        || (a.len() == 2 && a[1][0] == 1.)
        || a[1..].iter().any(|r| r[1] != 1.)
    {
        return;
    }
    let ramp = parts[..2].join("|");
    p["alphaGain"] = (num(p, "alphaGain", 1.) / a[1][0]).into();
    p["ramp"] = ramp.into();
}
fn migrate_graph(g: &mut Value, v: f64, legacy_app: bool, seamless: bool) {
    let mut ns = g["nodes"].take();
    let Some(nodes) = ns.as_array_mut() else {
        return;
    };
    let boundary = if seamless { "repeat" } else { "clamp" };
    for n in nodes {
        let id = n["id"].clone();
        let kind = match n["type"].as_str().unwrap_or("") {
            "colorBlend" => "blend",
            "image" => "bitmap",
            "gaussianBlur" => "blur",
            s => s,
        }
        .to_owned();
        if !n["params"].is_object() {
            n["params"] = json!({})
        }
        if n["type"] == "colorBlend" {
            n["params"]["color"] = true.into()
        }
        n["type"] = kind.as_str().into();
        let t = kind.as_str();
        let p = &mut n["params"];
        if v < 3.9 {
            let defaults = match t {
                "perlin" => json!({"octaves":5}),
                "distance" => json!({"side":"outer","output":"glow"}),
                "pathScatter" => json!({"evenBirth":false}),
                "edgeDetect" => json!({"width":0.003}),
                "outline" => json!({"width":0.02}),
                "celShade" => json!({"litTone":0.95}),
                "cells" => json!({"scale":8}),
                _ => Value::Null,
            };
            for (k, val) in defaults.as_object().into_iter().flatten() {
                or(p, k, val.clone())
            }
        }
        if v < 3.2 && matches!(t, "particleEmitter" | "pathScatter") {
            or(p, "fadeIn", 0.1.into());
            or(p, "fadeOut", 0.35.into())
        }
        match t {
            "shape" => {
                if v < 1.4 {
                    or(p, "rot", (-90).into())
                }
                if v < 3.6 {
                    or(p, "span", 90.into())
                }
                if p["type"] == "square" {
                    p["type"] = "poly".into();
                    p["sides"] = 4.into();
                    p["rot"] = (get(p, t, "rot", 0.) + 45.).into();
                    p["size"] = (get(p, t, "size", 0.) * 0.75 / 0.82).into()
                }
            }
            "glyph" => or(p, "glyphVersion", 0.into()),
            "meshWarp" => {
                let a = string(p, "grid", "");
                let b = string(p, "grid2", "");
                if !a.is_empty()
                    && !b.is_empty()
                    && !a.contains(':')
                    && a.split(';').count() == b.split(';').count()
                {
                    p["grid"] = a
                        .split(';')
                        .zip(b.split(';'))
                        .map(|(a, b)| format!("{}:{}", a.trim(), b.trim()))
                        .collect::<Vec<_>>()
                        .join(";")
                        .into();
                    p["t"] = num(p, "morph", 0.).clamp(0., 1.).into()
                }
            }
            "transform" => {
                if p.get("tiling").is_some() {
                    or(
                        p,
                        "boundary",
                        if flag(p, "tiling", false) {
                            "graph"
                        } else {
                            "transparent"
                        }
                        .into(),
                    )
                }
                if v < 3.2 {
                    or(p, "boundary", "transparent".into())
                }
            }
            "bezierShape" if v < 4. => or(p, "corners", "round".into()),
            "pathScatter" if legacy_app => {
                let legacy = !matches!(p["emissionMode"].as_str(), Some("stream" | "burst"));
                or(
                    p,
                    "path",
                    "0.2,0.6,0,0,0.2,-0.35;0.8,0.6,-0.2,-0.35,0,0".into(),
                );
                or(p, "count", 24.into());
                let pieces = string(p, "path", "")
                    .split('|')
                    .filter(|s| s.split(';').filter(|r| r.split(',').count() >= 6).count() >= 2)
                    .count()
                    .max(1) as f64;
                if legacy || p.get("amount").is_none() {
                    p["amount"] = (num(p, "count", 24.).trunc() * pieces).min(1024.).into()
                }
                if legacy {
                    p["emissionMode"] = "stream".into();
                    p["particleDiameter"] = (num(p, "size", 0.025) * 200.).into();
                    p["life"] = (num(p, "lifetime", 0.65) * 100.).into()
                } else {
                    or(
                        p,
                        "particleDiameter",
                        (num(p, "particleSize", 2.5) * 2.).into(),
                    )
                }
                p["pathMode"] = "follow".into();
                targets(g, &id, |l, lo, hi| {
                    if let Some((key, scale)) = emitter_key(string(l, "param", "")) {
                        let offset = if l["param"] == "angle" {
                            num(p, "flightAngle", 0.) - num(p, "angle", 0.)
                        } else {
                            0.
                        };
                        let k = scale.unwrap_or(pieces);
                        l["pmin"] = (num(l, "pmin", lo) * k + offset).into();
                        l["pmax"] = (num(l, "pmax", hi) * k + offset).into();
                        l["param"] = key.into()
                    }
                })
            }
            "splatterCircular" => {
                if v < 2.3 {
                    or(p, "width", 0.3.into())
                }
                if v < 2.4 {
                    or(p, "radius", 0.28.into());
                    or(p, "size", 0.22.into())
                }
            }
            "tileSampler" if v < 3.1 => or(p, "sizeY", 0.into()),
            "glow"
                if p.get("tail").is_none()
                    && (p["octaves"].is_number() || p["falloff"].is_number()) =>
            {
                let (oct, fall) = (num(p, "octaves", 1.), num(p, "falloff", 0.5));
                if p["octaves"].is_number() {
                    p["tail"] = glow_tail(oct, fall).into()
                }
                targets(g, &id, |l, _, _| {
                    let is_oct = l["param"] == "octaves";
                    if is_oct || l["param"] == "falloff" {
                        for key in ["pmin", "pmax"] {
                            if let Some(x) = l[key].as_f64() {
                                l[key] = if is_oct {
                                    glow_tail(x, fall)
                                } else {
                                    glow_tail(oct, x)
                                }
                                .into()
                            }
                        }
                        l["param"] = "tail".into()
                    }
                })
            }
            "gradientMap" => {
                if v < 2.9 {
                    or(p, "preset", "celFire".into())
                }
                normalize_ramp(p);
                if p.get("inWhite").is_none() && p["range"].is_number() {
                    let (off, r) = (num(p, "offset", 0.), num(p, "range", 1.));
                    p["inWhite"] = ((1e6 * (off + r)).round() / 1e6).into();
                    ranges(g, &id, "range", |x| x + off);
                    targets(g, &id, |l, _, _| {
                        if l["param"] == "range" {
                            l["param"] = "inWhite".into()
                        }
                    });
                    if let Some(ls) = g.get_mut("paramLinks").and_then(Value::as_array_mut) {
                        if !ls.iter().any(|l| l["to"] == id && l["param"] == "inWhite") {
                            if let Some(mut l) = ls
                                .iter()
                                .find(|l| l["to"] == id && l["param"] == "offset")
                                .cloned()
                            {
                                l["param"] = "inWhite".into();
                                for key in ["pmin", "pmax"] {
                                    if let Some(x) = l[key].as_f64() {
                                        l[key] = (x + r).into()
                                    }
                                }
                                ls.push(l)
                            }
                        }
                    }
                }
            }
            "colorize" => {
                if v < 2.9 {
                    for (k, c) in [
                        ("core", "#fff1c4"),
                        ("body", "#ff8a2a"),
                        ("edge", "#7a1c14"),
                    ] {
                        or(p, k, c.into())
                    }
                }
                if p.get("bodyWidth").is_none() && p["coreInset"].is_number() {
                    let edge = num(p, "edgeWidth", 0.02);
                    or(p, "edgeWidth", 0.02.into());
                    p["bodyWidth"] =
                        (((num(p, "coreInset", 0.) - edge) * 1e6).round().max(0.) / 1e6).into();
                    ranges(g, &id, "coreInset", |x| (x - edge).max(0.));
                    targets(g, &id, |l, _, _| {
                        if l["param"] == "coreInset" {
                            l["param"] = "bodyWidth".into()
                        }
                    })
                }
                if let Some(ls) = g.get_mut("links").and_then(Value::as_array_mut) {
                    let at = |port: f64| {
                        ls.iter()
                            .position(|l| l["to"] == id && num(l, "toPort", 0.) == port)
                    };
                    let (a, b, c) = (at(0.), at(1.), at(2.));
                    if p["mode"] == "masks" {
                        if let (Some(i), None, None) = (a, b, c) {
                            ls[i]["toPort"] = 1.into()
                        }
                    } else if let Some(keep) = b.or(a).or(c) {
                        ls[keep]["toPort"] = 0.into();
                        for idx in (0..ls.len()).rev() {
                            if idx != keep
                                && ls[idx]["to"] == id
                                && num(&ls[idx], "toPort", 0.) <= 2.
                            {
                                ls.remove(idx);
                            }
                        }
                    }
                }
            }
            _ => (),
        }
        if v < 1.6 && matches!(t, "perlin" | "animatedNoise") {
            p["fullRange"] = false.into()
        }
        if v < 1.9 && matches!(t, "warp" | "multiWarp") && p["source"] != "noise" {
            if let Some(ls) = g.get_mut("links").and_then(Value::as_array_mut) {
                if !ls.iter().any(|l| l["to"] == id && l["toPort"] == 1) {
                    if let Some(first) = ls
                        .iter()
                        .find(|l| l["to"] == id && num(l, "toPort", 0.) == 0.)
                    {
                        ls.push(json!({"from":first["from"],"to":id,"toPort":1}))
                    }
                }
            }
        }
        if v < 1.3 {
            if let Some(k) = match t {
                "shape" | "transform" => Some("oy"),
                "stroke" | "swirl" | "blur" => Some("cy"),
                _ => None,
            } {
                map_value(g, &id, p, k, |x| -x)
            }
        }
        if v < 1.5 {
            if let Some(k) = match t {
                "perlin" | "cells" => Some("angle"),
                "polar" => Some("rot"),
                _ => None,
            } {
                map_value(g, &id, p, k, |x| -x)
            }
        }
        if v < 1.7 && t == "stroke" {
            for k in ["x0", "x1", "y0", "y1"] {
                map_value(g, &id, p, k, |v| {
                    if k.starts_with('x') {
                        v - 0.5
                    } else {
                        0.5 - v
                    }
                })
            }
        }
        if v < 1.8 && t == "shapeMapper" {
            map_value(g, &id, p, "phase", |x| -x)
        }
        if v < 2. && t == "radialMirror" {
            let mut seg = get(p, t, "segments", 3.).trunc().max(2.);
            if flag(p, "mirror", true) && seg % 2. == 0. {
                seg /= 2.;
                ranges(g, &id, "segments", |x| x / 2.)
            }
            p["segments"] = seg.into()
        }
        let poly = t == "shape" && matches!(p["type"].as_str(), Some("triangle" | "poly"));
        let sides = if p["type"] == "triangle" {
            3.
        } else {
            get(p, t, "sides", 4.).trunc().max(3.)
        };
        if v < 2.1 && poly {
            let ratio = get(p, t, "starRatio", 1.);
            if ratio < 0.999 && !driven(g, &id, "starRatio") {
                let k = (std::f64::consts::PI / sides).cos();
                p["size"] = (get(p, t, "size", 0.37) * k).into();
                p["starRatio"] = (ratio / k).into();
                ranges(g, &id, "size", |v| v * k)
            }
        }
        if v < 2.2
            && t == "splatterCircular"
            && !array(g, "paramLinks")
                .iter()
                .any(|l| l["to"] == id && l["param"] == "count")
        {
            let count = get(p, t, "count", 12.);
            map_value(g, &id, p, "spread", |x| {
                let step = x / (count - 1.).max(1.);
                let next = step * (count - 1.) / (1. - step / 360.);
                if x < 359.5 && count > 1. && next < 359.5 {
                    next
                } else {
                    x
                }
            })
        }
        if v < 2.5
            && t == "segArray"
            && matches!(
                p["mode"].as_str(),
                Some("chord" | "radial" | "ring" | "rings" | "zigzag")
            )
        {
            rotate(g, &id, p, t, "rot")
        }
        if v < 2.6 && t == "splatterCircular" {
            rotate(g, &id, p, t, "rotOff")
        }
        if v < 2.7 && t == "shape" && p["type"] == "triangle" {
            rotate(g, &id, p, t, "rot")
        }
        if v < 2.8 && t == "polar" {
            rotate(g, &id, p, t, "rot");
            let (a, b) = (get(p, t, "rInner", 0.), get(p, t, "rOuter", 1.));
            p["rInner"] = b.into();
            p["rOuter"] = a.into();
            targets(g, &id, |l, _, _| {
                if l["param"] == "rInner" {
                    l["param"] = "rOuter".into()
                } else if l["param"] == "rOuter" {
                    l["param"] = "rInner".into()
                }
            })
        }
        if v < 3. && t == "shape" && p["type"] == "triangle" {
            aspect(g, &id, p)
        }
        if v < 3.1 && t == "tileSampler" && !driven(g, &id, "sizeY") {
            let (x, y) = (get(p, t, "sizeX", 1.), get(p, t, "sizeY", 0.));
            if y > 0. || !driven(g, &id, "sizeX") {
                let k = if y > 0. { y } else { x };
                if k != 1. && k != 0. {
                    p["size"] = (get(p, t, "size", 0.8) * k).into();
                    p["sizeX"] = (x / k).into();
                    ranges(g, &id, "size", |v| v * k);
                    ranges(g, &id, "sizeX", |v| v / k)
                }
                p["sizeY"] = 1.into()
            }
        }
        if v < 3.2
            && matches!(t, "transform" | "meshWarp" | "edgeDetect")
            && p["boundary"] == "graph"
        {
            p["boundary"] = boundary.into()
        }
        if t == "shape"
            && ((v < 3.4 && p["type"] == "poly")
                || (v < 3.5 && matches!(p["type"].as_str(), Some("capsule" | "arc"))))
        {
            rotate(g, &id, p, t, "rot");
            aspect(g, &id, p)
        }
        if v < 3.7 && poly {
            let flat = p["type"] == "poly" && p["orient"] == "flat";
            let c = (std::f64::consts::PI / sides).cos();
            let f = c + (1. - c) * get(p, t, "round", 0.).clamp(0., 1.);
            let top = if flat { 1. } else { 1. / f };
            let bottom = if sides % 2. == 1. {
                if flat {
                    1. / f
                } else {
                    1.
                }
            } else {
                top
            };
            let ap = 2. / (top + bottom);
            let k = 0.82 / ap;
            let size = get(p, t, "size", 0.37) * k;
            let dy = ap * (top - bottom) / 2. * size * get(p, t, "aspect", 1.).max(0.05) / 2.;
            p["size"] = size.into();
            if dy != 0. {
                p["oy"] = (get(p, t, "oy", 0.) + dy).into()
            }
            ranges(g, &id, "size", |v| v * k);
            ranges(g, &id, "oy", |v| v + dy)
        }
        if v < 3.8 && t == "celShade" {
            rotate(g, &id, p, t, "lightAngle")
        }
        if n["group"].is_object() {
            if v < 3.2 {
                let keys: Vec<_> = array(&n["group"], "exposed")
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| {
                        (e["kind"] == "s"
                            && array(e, "targets").iter().any(|a| {
                                a["param"] == "boundary"
                                    && array(&n["group"], "nodes").iter().any(|child| {
                                        child["id"] == a["id"]
                                            && matches!(
                                                child["type"].as_str(),
                                                Some("transform" | "meshWarp" | "edgeDetect")
                                            )
                                    })
                            }))
                        .then(|| (i, string(e, "key", "").to_owned()))
                    })
                    .collect();
                for (i, k) in keys {
                    if n["params"][&k] == "graph" {
                        n["params"][&k] = boundary.into()
                    }
                    if n["group"]["exposed"][i]["def"] == "graph" {
                        n["group"]["exposed"][i]["def"] = boundary.into()
                    }
                }
            }
            migrate_graph(&mut n["group"], v, legacy_app, seamless)
        }
    }
    g["nodes"] = ns;
}
pub(crate) fn migrate(g: &mut Value) {
    let v = num(g, "version", 4.1);
    let old = matches!(g["app"].as_str(), Some("TexForge" | "VFXGen"));
    let seamless = if g["use"].is_string() {
        g["use"] != "sprite"
    } else {
        g["seamless"] != false
    };
    migrate_graph(g, v, old, seamless);
    let required = required_version(g);
    if v < required {
        g["version"] = required.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Stored integers and decimals share one numeric meaning in an effect document.
    fn equivalent(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(a), Value::Number(b)) => {
                (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-12
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equivalent(x, y))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.get(k).is_some_and(|x| equivalent(v, x)))
            }
            _ => a == b,
        }
    }
    #[test]
    fn legacy_graphs() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/migrations.json")).unwrap();
        for (i, c) in cases.as_array().unwrap().iter().enumerate() {
            let mut graph = c["recipe"].clone();
            migrate(&mut graph);
            assert!(
                equivalent(&graph, &c["expected"]),
                "Migration {i}: {graph}, expected {}",
                c["expected"]
            );
        }
    }
}
