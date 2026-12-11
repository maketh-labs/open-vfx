use crate::{num, string, truthy, Context};
use serde_json::Value;
use std::f64::consts::PI;

#[derive(Clone, Copy)]
pub(super) struct Traits {
    tile: u8,
    periodic: u8,
    sprite: bool,
    pub gradient: i8,
}

impl Default for Traits {
    fn default() -> Self {
        Self {
            tile: 3,
            periodic: 3,
            sprite: false,
            gradient: 0,
        }
    }
}

fn transformed_axes(p: &Value, boundary: &str, source: u8, periodic: u8) -> u8 {
    let rotation = num(p, "rot", 0.0);
    let turns = rotation / 90.0;
    let nearest = turns.round();
    let aligned = (turns - nearest).abs() < 0.0001;
    let swapped = aligned && nearest.abs() % 2.0 == 1.0;
    let wrap = match boundary {
        "repeat" => 3,
        "graph" => periodic,
        _ => 0,
    };
    let scale = |v: f64| {
        if v.abs() >= 0.0001 {
            v
        } else if v < 0.0 {
            -0.0001
        } else {
            0.0001
        }
    };
    let sx = num(p, "sx", 1.0);
    let sy = num(p, "sy", 0.0);
    let sy = scale(if sy > 0.0 { sy } else { sx });
    let sx = scale(sx);
    let (s, c) = (-rotation * PI / 180.0).sin_cos();
    let (px, py) = (num(p, "px", 0.0), -num(p, "py", 0.0));
    let (ox, oy) = (num(p, "ox", 0.0), -num(p, "oy", 0.0));
    let (flip_x, flip_y) = (truthy(&p["flipX"]), truthy(&p["flipY"]));
    let inside = |u: f64, v: f64| {
        let x = u - 0.5 - ox - px;
        let y = v - 0.5 - oy - py;
        let a = (x * c - y * s) / sx + 0.5 + px;
        let b = (x * s + y * c) / sy + 0.5 + py;
        let a = if flip_x { 2.0 * (0.5 + px) - a } else { a };
        let b = if flip_y { 2.0 * (0.5 + py) - b } else { b };
        (wrap & 1 != 0 || (-0.01..=1.01).contains(&a))
            && (wrap & 2 != 0 || (-0.01..=1.01).contains(&b))
    };
    let mut result = 0;
    for axis in [1, 2] {
        let joins = if aligned {
            source & if swapped { 3 - axis } else { axis } != 0
        } else {
            source == 3
        };
        let suitable = if wrap == 3 {
            joins
        } else {
            (0..=64).all(|n| {
                let t = f64::from(n) / 64.0;
                let (a, b) = if axis == 1 {
                    (inside(0.0, t), inside(1.0, t))
                } else {
                    (inside(t, 0.0), inside(t, 1.0))
                };
                if a && b {
                    joins
                } else {
                    !a && !b && (boundary == "transparent" || (aligned && joins))
                }
            })
        };
        if suitable {
            result |= axis;
        }
    }
    result
}

pub(super) fn configure(
    kind: &str,
    params: &Value,
    inputs: &[Traits],
    context: &mut Context,
    source: bool,
) -> Traits {
    let requested = u8::from(context.wrap_x) | (u8::from(context.wrap_y) << 1);
    let src = inputs.first().copied().unwrap_or_default();
    let joined = inputs.iter().fold(requested, |mask, v| mask & v.tile);
    let per = inputs.iter().fold(3, |mask, v| mask & v.periodic);
    let auto_boundary = if kind == "polar" {
        if src.sprite {
            "transparent"
        } else {
            "clamp"
        }
    } else if !src.sprite {
        if src.gradient == 1 {
            "graph"
        } else {
            "repeat"
        }
    } else if src.periodic != 0 {
        "graph"
    } else if kind == "edgeDetect" {
        "clamp"
    } else {
        "transparent"
    };
    let boundary = match string(params, "boundary", "") {
        "graph" => auto_boundary,
        boundary => boundary,
    };
    let reader = matches!(
        kind,
        "transform"
            | "warp"
            | "multiWarp"
            | "swirl"
            | "blur"
            | "glow"
            | "sharpen"
            | "edgeDetect"
            | "distance"
            | "outline"
            | "colorize"
            | "celShade"
            | "halftone"
            | "meshWarp"
            | "polar"
            | "radialMirror"
            | "shapeMapper"
    );
    let input_axes = if reader { joined } else { requested };
    context.wrap_x = input_axes & 1 != 0;
    context.wrap_y = input_axes & 2 != 0;
    context.auto_wrap_x = src.periodic & 1 != 0;
    context.auto_wrap_y = src.periodic & 2 != 0;
    context.auto_boundary = auto_boundary.to_owned();
    context.input_wrap = inputs
        .iter()
        .map(|traits| {
            let tile = traits.tile & requested;
            (tile & 1 != 0, tile & 2 != 0)
        })
        .collect();
    let mut tile = joined;
    let mut periodic = if reader { per & joined } else { per };
    let stamp = matches!(
        kind,
        "tileSampler" | "splatterCircular" | "edgeScatter" | "pathScatter" | "particleEmitter"
    );
    if source || stamp {
        tile = requested;
        periodic = match kind {
            "uniformColor" => 3,
            "cells" | "perlin" => {
                let grain = kind == "cells" && params["mode"] == "grain";
                let integral_scale = params["scale"].as_f64().is_some_and(|n| n.fract() == 0.0);
                if grain || (!truthy(&params["angle"]) && integral_scale) {
                    3
                } else {
                    0
                }
            }
            "animatedNoise" => {
                if requested != 0 {
                    3
                } else {
                    0
                }
            }
            "ramp" => {
                let angle = num(params, "angle", 0.0) * PI / 180.0;
                u8::from(angle.cos().abs() <= 1e-9) | (u8::from(angle.sin().abs() <= 1e-9) << 1)
            }
            "angularRamp" => 0,
            _ => requested,
        };
    } else if kind == "transform" {
        tile = transformed_axes(params, boundary, src.tile, src.periodic) & requested;
        periodic = transformed_axes(params, boundary, src.periodic, src.periodic);
    } else if matches!(kind, "edgeDetect" | "meshWarp") {
        let intact = if kind == "edgeDetect" {
            boundary != "transparent"
        } else {
            matches!(boundary, "repeat" | "graph")
        };
        if !intact {
            tile = 0;
            periodic = 0;
        } else {
            periodic = per;
        }
    }
    let field = matches!(
        kind,
        "perlin"
            | "cells"
            | "animatedNoise"
            | "ramp"
            | "angularRamp"
            | "uniformColor"
            | "tileSampler"
    );
    let sprite = !field
        && (matches!(
            kind,
            "shape"
                | "bezierShape"
                | "glyph"
                | "segArray"
                | "stroke"
                | "bitmap"
                | "pathScatter"
                | "particleEmitter"
                | "splatterCircular"
                | "edgeScatter"
                | "shapeMapper"
                | "crossProfile"
                | "blobField"
        ) || source
            || src.sprite
            || (kind != "swirl" && inputs.get(1).is_some_and(|t| t.sprite)));
    let gradient = match kind {
        "ramp" | "angularRamp" => 1,
        "uniformColor" => 0,
        _ if source || field => -1,
        "swirl" => src.gradient,
        _ if inputs.iter().any(|v| v.gradient == -1) => -1,
        _ if inputs.iter().any(|v| v.gradient == 1) => 1,
        _ => 0,
    };
    Traits {
        tile,
        periodic,
        sprite,
        gradient,
    }
}
