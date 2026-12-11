//! Parsing and diagnostics for an editable effect graph.
use crate::{definitions, num, string};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::OnceLock,
};

pub(crate) fn array<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn parse(text: &str) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut source = text.as_bytes().to_vec();
    let (mut i, mut quoted) = (0, false);
    while i < source.len() {
        if quoted && source[i] == b'\\' {
            i += 2;
            continue;
        }
        if source[i] == b'"' {
            quoted = !quoted
        }
        if !quoted && source.get(i..i + 2) == Some(b"//") {
            while i < source.len() && !matches!(source[i], b'\n' | b'\r') {
                source[i] = b' ';
                i += 1
            }
            continue;
        }
        i += 1;
    }
    serde_json::from_slice(&source).map_err(|e| e.to_string())
}
pub(crate) fn def(kind: &str) -> Option<&'static Value> {
    static DEFS: OnceLock<HashMap<&'static str, &'static Value>> = OnceLock::new();
    DEFS.get_or_init(|| {
        definitions()
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["type"].as_str().unwrap(), d))
            .collect()
    })
    .get(kind)
    .copied()
}
pub(crate) fn canonical(s: &str) -> &str {
    match s {
        "gaussianBlur" => "blur",
        "image" => "bitmap",
        "colorBlend" => "blend",
        _ => s,
    }
}
fn scalar(s: &str) -> bool {
    matches!(s, "time" | "valueMath" | "pulse" | "mapRange")
}
fn issue(code: &str, message: &str) -> Value {
    json!({"code":code,"message":message})
}
pub(crate) fn id(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| {
            v.as_f64()
                .filter(|n| *n >= 0. && n.fract() == 0.)
                .map(|n| n as u64)
        })
        .filter(|n| *n <= 9_007_199_254_740_991)
}

pub fn check_structure(root: &Value) -> Result<(), Value> {
    if !root["nodes"].is_array() || !root["links"].is_array() {
        return Err(issue(
            "invalid_recipe",
            "A recipe needs nodes and links arrays.",
        ));
    }
    if !root["version"].is_null() && !root["version"].is_number() {
        return Err(issue("invalid_version", "Recipe version must be a number."));
    }
    if num(root, "version", 4.1) > 4.6 {
        return Err(issue(
            "newer_format",
            "This renderer supports recipe formats up to 4.6.",
        ));
    }
    fn visit(g: &Value, depth: usize, nodes: &mut usize, links: &mut usize) -> Result<(), Value> {
        if depth > 16
            || !g["nodes"].is_array()
            || ["links", "paramLinks", "macros", "exposed"]
                .iter()
                .any(|k| !g[k].is_null() && !g[k].is_array())
        {
            return Err(issue(
                "invalid_graph",
                "Invalid or excessively nested graph.",
            ));
        }
        for binding in array(g, "macros").iter().chain(array(g, "exposed")) {
            if !binding.is_object()
                || (!binding["targets"].is_null() && !binding["targets"].is_array())
                || array(binding, "targets").iter().any(|t| !t.is_object())
            {
                return Err(issue(
                    "invalid_graph",
                    "Bindings must be objects with an array of target objects.",
                ));
            }
        }
        let ns = array(g, "nodes");
        *nodes += ns.len();
        if *nodes > 1024 {
            return Err(issue("too_many_nodes", "Limit of 1024 nodes exceeded."));
        }
        let mut ids = HashSet::new();
        for n in ns {
            if !n["type"].is_string() || !id(&n["id"]).is_some_and(|i| ids.insert(i)) {
                return Err(issue(
                    "invalid_node",
                    "Each node needs a type and a unique nonnegative integer ID.",
                ));
            }
            if !n["params"].is_null() && !n["params"].is_object() {
                return Err(issue("invalid_params", "Node params must be an object."));
            }
            if !n["group"].is_null() {
                visit(&n["group"], depth + 1, nodes, links)?
            }
        }
        for l in array(g, "links").iter().chain(array(g, "paramLinks")) {
            *links += 1;
            if *links > 8192 {
                return Err(issue(
                    "too_many_links",
                    "Limit of 8192 connections exceeded.",
                ));
            }
            if ["from", "to"]
                .iter()
                .any(|k| !id(&l[k]).is_some_and(|i| ids.contains(&i)))
            {
                return Err(issue(
                    "missing_link_node",
                    "A connection references a missing node.",
                ));
            }
        }
        Ok(())
    }
    visit(root, 0, &mut 0, &mut 0)?;
    if !array(root, "nodes").iter().any(|n| n["type"] == "output") {
        return Err(issue(
            "missing_output",
            "The root graph needs an output node.",
        ));
    }
    Ok(())
}
fn diagnostic(
    code: &str,
    msg: &str,
    path: &[u64],
    node: Option<&Value>,
    param: Option<&str>,
) -> Value {
    let mut out = issue(code, msg);
    out["path"] = json!(path);
    if let Some(n) = node {
        out["nodeId"] = n["id"].clone();
        out["nodeType"] = n["type"].clone()
    }
    if let Some(p) = param {
        out["parameter"] = p.into()
    }
    out
}
pub fn validate(root: &Value) -> Value {
    if let Err(e) = check_structure(root) {
        return json!({"ok":false,"errors":[e],"warnings":[]});
    }
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    if root.get("use").is_none() && root.get("seamless").is_none() {
        warnings.push(issue("missing_use", "Missing use defaults to tiling."))
    }
    if root.get("use").is_some()
        && !matches!(root["use"].as_str(), Some("tiling" | "sprite" | "trail"))
    {
        errors.push(issue("invalid_use", "Use must be sprite, tiling or trail."))
    }
    if root.get("aspect").is_some()
        && !matches!(
            root["aspect"].as_str(),
            Some("1:1" | "1:2" | "2:1" | "4:1" | "1:4")
        )
    {
        errors.push(issue("invalid_aspect", "Unsupported output aspect."))
    }
    if root.get("linearData").is_some() && !root["linearData"].is_boolean() {
        errors.push(issue(
            "invalid_linear_data",
            "linearData must be a boolean.",
        ))
    }
    let version = crate::migration::required_version(root);
    if root["version"]
        .as_f64()
        .is_some_and(|v| version > v.max(4.1))
    {
        warnings.push(issue(
            "format_too_old",
            &format!("Features in use require format {version}."),
        ))
    }
    visit(
        root,
        root,
        &mut Vec::new(),
        &HashSet::new(),
        &mut errors,
        &mut warnings,
    );
    json!({"ok":errors.is_empty(),"errors":errors,"warnings":warnings})
}
fn visit(
    root: &Value,
    g: &Value,
    path: &mut Vec<u64>,
    parent_ramps: &HashSet<String>,
    errs: &mut Vec<Value>,
    warn: &mut Vec<Value>,
) {
    let mut ramps = parent_ramps.clone();
    if let Some(m) = g["vfxgenRamps"].as_object() {
        ramps.extend(m.keys().cloned())
    }
    let ns = array(g, "nodes");
    let nodes: HashMap<_, _> = ns.iter().map(|n| (id(&n["id"]).unwrap(), n)).collect();
    let terminals: Vec<_> = ns
        .iter()
        .filter(|n| {
            n["type"]
                == if path.is_empty() {
                    "output"
                } else {
                    "groupOut"
                }
        })
        .collect();
    if terminals.len() != 1 {
        errs.push(diagnostic(
            "output_count",
            "Include one output node.",
            path,
            None,
            None,
        ))
    } else if !array(g, "links")
        .iter()
        .any(|l| l["to"] == terminals[0]["id"] && num(l, "toPort", 0.) == 0.)
    {
        warn.push(diagnostic(
            "unconnected_output",
            "Connect artwork to the output.",
            path,
            Some(terminals[0]),
            None,
        ))
    }
    for n in ns {
        let typ = canonical(n["type"].as_str().unwrap());
        if def(typ).is_none() {
            errs.push(diagnostic(
                "unsupported_node",
                &format!("Unsupported node: {typ}"),
                path,
                Some(n),
                None,
            ))
        }
        if typ == "group" && n["group"].is_null() {
            errs.push(diagnostic(
                "missing_group",
                "Include the group's nodes and links.",
                path,
                Some(n),
                None,
            ))
        }
        if n["group"].is_object() {
            path.push(id(&n["id"]).unwrap());
            visit(root, &n["group"], path, &ramps, errs, warn);
            path.pop();
        }
        if !matches!(typ, "group" | "groupIn") && num(root, "version", 4.1) >= 4. {
            if let Some(d) = def(typ) {
                check_params(n, d, &ramps, path, errs, warn)
            }
        }
    }
    let mut parents: HashMap<u64, HashSet<u64>> =
        nodes.keys().map(|&v| (v, HashSet::new())).collect();
    let mut consumers: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut wired = HashSet::new();
    for (key, value_link) in [("links", false), ("paramLinks", true)] {
        for l in array(g, key) {
            let (a, b) = (id(&l["from"]).unwrap(), id(&l["to"]).unwrap());
            let (source, target) = (nodes[&a], nodes[&b]);
            let (from, to) = (
                canonical(source["type"].as_str().unwrap()),
                canonical(target["type"].as_str().unwrap()),
            );
            if parents.get_mut(&b).unwrap().insert(a) {
                consumers.entry(a).or_default().push(b)
            }
            let port = l.get("toPort").unwrap_or(&Value::Null);
            let out = l.get("fromPort").unwrap_or(&Value::Null);
            let port_index = |v: &Value| if v.is_null() { Some(0) } else { id(v) };
            let parameter = l["param"].as_str().unwrap_or("");
            let port_key = if value_link {
                parameter.to_owned()
            } else {
                port_index(port).map(|p| p.to_string()).unwrap_or_default()
            };
            if !wired.insert((b, value_link, port_key.clone())) {
                warn.push(diagnostic(
                    "duplicate_connection",
                    "Multiple connections to one input.",
                    path,
                    Some(target),
                    Some(&port_key),
                ))
            }
            if value_link {
                if !scalar(from) || port_index(out) != Some(0) {
                    errs.push(diagnostic(
                        "invalid_value_source",
                        "A parameter requires a scalar output.",
                        path,
                        Some(target),
                        Some(parameter),
                    ))
                }
                let name = if to == "pathScatter"
                    && matches!(root["app"].as_str(), Some("TexForge" | "VFXGen"))
                {
                    crate::migration::emitter_key(parameter)
                        .map(|p| p.0)
                        .unwrap_or(parameter)
                } else {
                    parameter
                };
                let f = def(to)
                    .and_then(|d| array(d, "params").iter().find(|p| p["key"] == name))
                    .or_else(|| stored()[to].get(name));
                let valid = if to == "group" {
                    array(&target["group"], "exposed")
                        .iter()
                        .any(|v| v["key"] == parameter)
                } else {
                    to != "time" && f.is_some_and(|v| v["default"].is_number())
                };
                if !valid {
                    errs.push(diagnostic(
                        "invalid_value_target",
                        "Choose a numeric parameter on the target.",
                        path,
                        Some(target),
                        Some(parameter),
                    ))
                }
                for k in ["pmin", "pmax"] {
                    if let Some(v) = l.get(k) {
                        if !v.is_number() {
                            errs.push(diagnostic(
                                "invalid_value_range",
                                "Parameter range must be numeric.",
                                path,
                                Some(target),
                                Some(parameter),
                            ))
                        } else if f
                            .and_then(|x| x["hardLimit"].as_f64())
                            .is_some_and(|limit| v.as_f64().unwrap().abs() > limit)
                        {
                            warn.push(diagnostic(
                                "hard_limit",
                                "Parameter range exceeds hard limit.",
                                path,
                                Some(target),
                                Some(parameter),
                            ))
                        }
                    }
                }
            } else {
                let ports = if to == "group" {
                    64
                } else {
                    def(to).map_or(0, |d| array(d, "inputs").len())
                } as u64;
                if !port_index(port).is_some_and(|p| p < ports) {
                    errs.push(diagnostic(
                        "invalid_input_port",
                        "Unavailable input port.",
                        path,
                        Some(target),
                        None,
                    ))
                }
                let outputs = def(from).map_or(0, |d| array(d, "outputs").len()) as u64;
                if scalar(from) || !port_index(out).is_some_and(|p| p < outputs) {
                    errs.push(diagnostic(
                        "invalid_output_port",
                        "Unavailable image output port.",
                        path,
                        Some(source),
                        None,
                    ))
                }
            }
        }
    }
    let mut ready: VecDeque<_> = parents
        .iter()
        .filter_map(|(&k, v)| v.is_empty().then_some(k))
        .collect();
    let mut visited = 0;
    while let Some(n) = ready.pop_front() {
        visited += 1;
        for b in consumers.get(&n).into_iter().flatten() {
            let deps = parents.get_mut(b).unwrap();
            deps.remove(&n);
            if deps.is_empty() {
                ready.push_back(*b)
            }
        }
    }
    if visited != nodes.len() {
        errs.push(diagnostic(
            "cyclic_graph",
            "Disconnect the cycle between nodes.",
            path,
            None,
            None,
        ))
    }
}
fn stored() -> &'static Value {
    static FIELDS: OnceLock<Value> = OnceLock::new();
    FIELDS.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/stored-parameters.json")).unwrap()
    })
}
fn check_params(
    n: &Value,
    d: &Value,
    ramps: &HashSet<String>,
    path: &[u64],
    errs: &mut Vec<Value>,
    warn: &mut Vec<Value>,
) {
    let typ = d["type"].as_str().unwrap();
    let params = &n["params"];
    let fields = array(d, "params");
    let field = |name: &str| {
        fields
            .iter()
            .find(|f| f["key"] == name)
            .or_else(|| stored()[typ].get(name))
    };
    let relevant = |f: &Value| {
        let Some(key) = f["showKey"].as_str() else {
            return true;
        };
        let actual = params
            .get(key)
            .or_else(|| field(key).and_then(|s| s.get("default")));
        actual.is_some_and(|a| array(f, "showVals").contains(a))
    };
    let msg = |code, text: &str, key: &str| diagnostic(code, text, path, Some(n), Some(key));
    for (key, v) in params.as_object().into_iter().flatten() {
        let Some(f) = field(key) else {
            warn.push(msg(
                "unknown_parameter",
                "Parameter is absent from the node catalog.",
                key,
            ));
            continue;
        };
        if std::mem::discriminant(&f["default"]) != std::mem::discriminant(v) {
            errs.push(msg(
                "invalid_parameter_type",
                "Parameter type differs from its default.",
                key,
            ));
            continue;
        }
        if !relevant(f) {
            continue;
        }
        let options = array(f, "options");
        let embedded = typ == "gradientMap"
            && key == "preset"
            && (params["ramp"].as_str().is_some_and(|s| !s.is_empty())
                || v.as_str().is_some_and(|s| ramps.contains(s)));
        let old =
            typ == "shape" && key == "type" && matches!(v.as_str(), Some("square" | "polygon"));
        if !options.is_empty()
            && !options.iter().any(|o| o["value"] == *v)
            && !embedded
            && !old
            && !array(f, "legacyOptions").contains(v)
        {
            errs.push(msg("invalid_option", "Unknown parameter option.", key))
        }
        let Some(x) = v.as_f64() else { continue };
        if f["hardLimit"].as_f64().is_some_and(|limit| x.abs() > limit) {
            warn.push(msg("hard_limit", "Value exceeds the renderer limit.", key));
            continue;
        }
        if let (Some(mut lo), Some(mut hi)) = (f["min"].as_f64(), f["max"].as_f64()) {
            if typ == "transform" && key == "sy" {
                lo = 0.01
            }
            if typ == "celShade" && key == "span" {
                let val = |k: &str| {
                    num(
                        params,
                        k,
                        field(k).and_then(|v| v["default"].as_f64()).unwrap_or(0.),
                    )
                };
                hi = hi.min(
                    ((2. * (1. - val("edge") - val("terminator").abs()) * 100. + 1e-9).floor()
                        / 100.)
                        .max(0.02),
                );
                lo = lo.min(hi / 2.)
            }
            if !(x == 0. && f["default"].as_f64() == Some(0.)) && (x < lo - 1e-9 || x > hi + 1e-9) {
                warn.push(msg(
                    "outside_editing_range",
                    &format!("{x} is outside the editing range {lo} to {hi}."),
                    key,
                ))
            }
        }
    }
    for f in fields {
        let key = f["key"].as_str().unwrap();
        if params.get(key).is_some() || !relevant(f) {
            continue;
        }
        if !array(f, "omittedChanges").is_empty() {
            warn.push(msg(
                "omitted_defaults",
                "Write this value explicitly to select current defaults.",
                key,
            ))
        } else if f
            .get("omittedValue")
            .is_some_and(|v| v != f.get("newDefault").unwrap_or(&f["default"]))
        {
            warn.push(msg(
                "omitted_value",
                "Omitting this parameter selects a legacy default.",
                key,
            ))
        }
    }
    for (t, a, b) in [
        ("levels", "inLo", "inHi"),
        ("ramp", "start", "end"),
        ("gradientMap", "offset", "inWhite"),
    ] {
        if t == typ && num(params, a, 0.) > num(params, b, 1.) {
            warn.push(msg("reversed_pair", "Write the lower value first.", a))
        }
    }
    if typ == "bezierShape" {
        if let Some(s) = params["shape"].as_str() {
            if s.trim().is_empty() {
                if string(params, "path", "").is_empty() {
                    warn.push(msg("empty_shape", "Add anchors to the path.", "shape"))
                }
                return;
            }
            let keys = s.split(';').next().unwrap_or("").matches(':').count();
            if s.split(';').any(|r| r.matches(':').count() != keys) {
                warn.push(msg(
                    "uneven_shape_keys",
                    "Each anchor needs the same number of poses.",
                    "shape",
                ))
            }
            if s.split(';').any(|row| {
                let mut cells = row.split(':');
                let mut attr = cells.next().unwrap_or("").split(',');
                !matches!(attr.next(), Some("0" | "1"))
                    || attr
                        .next()
                        .is_some_and(|s| s.trim().parse::<f64>().map_or(true, |v| !v.is_finite()))
                    || attr.next().is_some()
                    || cells.clone().next().is_none()
                    || cells.any(|pose| {
                        let items: Vec<_> = pose.split(',').collect();
                        items.len() < 6
                            || items.iter().any(|s| {
                                s.trim()
                                    .parse::<f64>()
                                    .map_or(true, |v| !v.is_finite() || v.abs() > 1000.)
                            })
                    })
            }) {
                errs.push(msg(
                    "invalid_shape",
                    "Each pose needs six or more numeric coordinates.",
                    "shape",
                ))
            }
            if let Some(times) = params["keyTimes"].as_str().filter(|s| !s.trim().is_empty()) {
                let t: Vec<_> = times
                    .split(',')
                    .map(|s| s.trim().parse::<f64>().unwrap_or(f64::NAN))
                    .collect();
                if t.len() != keys
                    || t.iter().any(|x| !(0.0..=1.0).contains(x))
                    || t.windows(2).any(|w| w[0] >= w[1])
                {
                    warn.push(msg(
                        "invalid_key_times",
                        "Provide increasing times for the key poses.",
                        "keyTimes",
                    ))
                }
            }
        }
    }
}
