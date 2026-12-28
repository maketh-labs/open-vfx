use super::output::{thin_coverage, Coverage};
use super::tiling::{configure, Traits};
use super::{clamp, mix};
use crate::recipe::{canonical as alias, id as as_id};
use crate::{
    definitions, filters, flag, generators, hash_unit, num, string, truthy, Context, Raster,
};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const RETAINED_PIXEL_LIMIT: usize = 16_777_216;
const WORK_LIMIT: usize = 250_000_000;
const STILL_PIXEL_LIMIT: usize = 16_777_216;
type Id = u64;
type Parameters = HashMap<Id, Map<String, Value>>;
type Driven = HashMap<Id, HashSet<String>>;

#[derive(Default)]
pub(super) struct Clock {
    pub driven: bool,
    pub reseed: bool,
}

#[derive(Clone, Copy)]
struct Link {
    from: Id,
    out: usize,
    min: f64,
    max: f64,
}

struct Node<'a> {
    kind: &'a str,
    params: Value,
    definition: &'static Value,
    bypass: bool,
    child: Option<Box<Graph<'a>>>,
}

pub(super) struct Graph<'a> {
    nodes: HashMap<Id, Node<'a>>,
    inputs: HashMap<Id, Vec<(usize, Link)>>,
    values: HashMap<Id, Vec<(&'a str, Link)>>,
    uses: HashMap<Id, usize>,
    ramps: Rc<Value>,
    exposed: &'a [Value],
    group_inputs: Vec<Id>,
    end: Option<Id>,
    pub steps: i32,
}

pub(super) fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn finite(value: &Value, default: f64) -> f64 {
    value.as_f64().filter(|n| n.is_finite()).unwrap_or(default)
}

fn port(value: &Value) -> Result<usize, String> {
    if value.is_null() {
        return Ok(0);
    }
    as_id(value)
        .filter(|&n| n <= 63)
        .map(|n| n as usize)
        .ok_or_else(|| "A connection refers to an invalid port.".into())
}

fn js_i32(n: f64) -> i32 {
    n.trunc().rem_euclid(4_294_967_296.0) as u32 as i32
}

fn js_round(n: f64) -> f64 {
    let floor = n.floor();
    floor + u8::from(n - floor >= 0.5) as f64
}

fn add_link<K: PartialEq>(
    links: &mut Vec<(K, Link)>,
    uses: &mut HashMap<Id, usize>,
    key: K,
    link: Link,
) {
    if let Some((_, previous)) = links.iter_mut().find(|(k, _)| *k == key) {
        *uses.get_mut(&previous.from).expect("existing link use") -= 1;
        *previous = link;
    } else {
        links.push((key, link));
    }
    *uses.entry(link.from).or_default() += 1;
}

impl<'a> Graph<'a> {
    pub fn build(graph: &'a Value, clock: &mut Clock) -> Result<Self, String> {
        Self::index(graph, &Rc::default(), clock, false)
    }

    fn sources(&self, id: Id) -> impl Iterator<Item = Id> + use<'_, 'a> {
        let images = self.inputs.get(&id).into_iter().flatten();
        let values = self.values.get(&id).into_iter().flatten();
        images
            .map(|(_, link)| link.from)
            .chain(values.map(|(_, link)| link.from))
    }

    fn index(
        graph: &'a Value,
        inherited_ramps: &Rc<Value>,
        clock: &mut Clock,
        nested: bool,
    ) -> Result<Self, String> {
        let ramps = if let Some(local) = graph["vfxgenRamps"].as_object() {
            let mut ramps = inherited_ramps.as_object().cloned().unwrap_or_default();
            ramps.extend(local.clone());
            Rc::new(Value::Object(ramps))
        } else {
            inherited_ramps.clone()
        };
        let mut nodes = HashMap::new();
        let mut steps = None;
        let mut end = None;
        let mut group_inputs = Vec::new();
        for node in list(&graph["nodes"]) {
            let id =
                as_id(&node["id"]).ok_or("Recipe nodes require unique IDs and a node type.")?;
            let kind = alias(
                node["type"]
                    .as_str()
                    .ok_or("Recipe nodes require unique IDs and a node type.")?,
            );
            let definition = list(definitions())
                .iter()
                .find(|def| def["type"] == kind)
                .unwrap_or(&Value::Null);
            let mut params = Map::new();
            for field in list(&definition["params"]) {
                if let Some(key) = field["key"].as_str() {
                    params.insert(key.to_owned(), field["default"].clone());
                }
            }
            if let Some(authored) = node["params"].as_object() {
                params.extend(authored.clone());
            }
            let params = Value::Object(params);
            if kind == "time" {
                clock.reseed |= flag(&params, "reseed", false);
                steps.get_or_insert(js_i32(finite(&params["steps"], 0.0)));
            }
            let child = if truthy(&node["group"]) {
                let child = Self::index(&node["group"], &ramps, clock, true)?;
                if child.steps > 0 {
                    steps.get_or_insert(child.steps);
                }
                Some(Box::new(child))
            } else {
                None
            };
            if kind == if nested { "groupOut" } else { "output" } {
                end = Some(end.map_or(id, |n: Id| n.min(id)));
            }
            if kind == "groupIn" {
                group_inputs.push(id);
            }
            nodes.insert(
                id,
                Node {
                    kind,
                    params,
                    definition,
                    bypass: truthy(&node["bypass"]),
                    child,
                },
            );
        }
        group_inputs.sort_by(|a, b| {
            let difference =
                num(&nodes[a].params, "index", 0.0) - num(&nodes[b].params, "index", 0.0);
            difference
                .partial_cmp(&0.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.cmp(b))
        });
        let mut inputs = HashMap::new();
        let mut values = HashMap::new();
        let mut uses = HashMap::new();
        for (links, parameter) in [(&graph["links"], false), (&graph["paramLinks"], true)] {
            for raw in list(links) {
                let from = as_id(&raw["from"])
                    .filter(|id| nodes.contains_key(id))
                    .ok_or("A connection refers to a missing node.")?;
                let to = as_id(&raw["to"])
                    .filter(|id| nodes.contains_key(id))
                    .ok_or("A connection refers to a missing node.")?;
                let link = Link {
                    from,
                    out: port(&raw["fromPort"])?,
                    min: finite(&raw["pmin"], 0.0),
                    max: finite(&raw["pmax"], 1.0),
                };
                if parameter {
                    clock.driven |= nodes[&from].kind == "time";
                    let key = raw["param"]
                        .as_str()
                        .ok_or("A connection refers to an invalid port.")?;
                    add_link(values.entry(to).or_default(), &mut uses, key, link);
                } else {
                    add_link(
                        inputs.entry(to).or_default(),
                        &mut uses,
                        port(&raw["toPort"])?,
                        link,
                    );
                }
            }
        }
        Ok(Self {
            nodes,
            inputs,
            values,
            uses,
            ramps,
            exposed: list(&graph["exposed"]),
            group_inputs,
            end,
            steps: steps.unwrap_or(0),
        })
    }
}

impl Node<'_> {
    fn field(&self, key: &str) -> Option<&'static Value> {
        list(&self.definition["params"])
            .iter()
            .find(|field| field["key"] == key)
    }

    fn is_seed(&self, key: &str) -> bool {
        matches!(key, "seed" | "jitterSeed") && self.field(key).is_some()
    }

    fn map_field(&self, key: &str, value: Value) -> Value {
        let integer = self
            .field(key)
            .is_some_and(|field| field["kind"] == "integer")
            || self.is_seed(key)
            || self.child.as_ref().is_some_and(|group| {
                group
                    .exposed
                    .iter()
                    .any(|exposure| exposure["key"] == key && exposure["kind"] == "i")
            });
        if integer {
            if let Some(number) = value.as_f64() {
                return Value::from(js_round(number));
            }
        }
        value
    }

    fn seed_held(&self, driven: impl Fn(&str) -> bool) -> bool {
        let keys: &[&str] = match self.kind {
            "animatedNoise" | "pathScatter" | "particleEmitter" => &["t"],
            "pulse" => &["in"],
            "shatter" => &["burst", "spin"],
            "edgeScatter" => &["push", "reveal"],
            "splatterCircular" | "tileSampler" | "glyph" | "stroke" => &["reveal"],
            _ => &[],
        };
        keys.iter().any(|key| driven(key))
    }
}

struct BezierPorts {
    preview: Option<Arc<Raster>>,
    other: [OnceCell<Option<Arc<Raster>>>; 3],
    params: Value,
    context: Context,
    id: Id,
}

#[derive(Clone, Default)]
enum NodeValue {
    #[default]
    Missing,
    Scalar(f64),
    Image(Arc<Raster>),
    Bezier(Rc<BezierPorts>),
}

impl NodeValue {
    fn image(raster: Option<Raster>) -> Self {
        raster.map_or(Self::Missing, |raster| Self::Image(Arc::new(raster)))
    }

    fn raster(&self) -> Option<&Arc<Raster>> {
        match self {
            Self::Image(image) => Some(image),
            Self::Bezier(ports) => ports.preview.as_ref(),
            _ => None,
        }
    }

    fn pixel_count(&self) -> usize {
        self.raster().map_or(0, |raster| raster.pixels.len())
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Missing => false,
            Self::Scalar(value) => *value != 0.0 && !value.is_nan(),
            _ => true,
        }
    }
}

struct Evaluation<'a> {
    context: &'a Context,
    images: &'a HashMap<&'a str, Raster>,
    time: Option<f64>,
    seed_step: i32,
    depth: usize,
    work: usize,
    retained: usize,
    warnings: &'a mut Vec<String>,
    unknown: Vec<String>,
    tracing: bool,
    lost_at: Option<String>,
}

impl<'a> Evaluation<'a> {
    fn new(
        context: &'a Context,
        images: &'a HashMap<&'a str, Raster>,
        warnings: &'a mut Vec<String>,
    ) -> Self {
        Self {
            context,
            images,
            time: None,
            seed_step: 0,
            depth: 0,
            work: 0,
            retained: 0,
            warnings,
            unknown: Vec::new(),
            tracing: false,
            lost_at: None,
        }
    }

    fn spend(&mut self, work: usize) -> Result<(), String> {
        self.work += work;
        if self.work > WORK_LIMIT {
            return Err("This graph exceeds the per-frame rendering budget.".into());
        }
        Ok(())
    }

    fn warn(&mut self, message: String) {
        if !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    fn seed(&self, seed: f64) -> Value {
        Value::from(js_i32(seed).wrapping_add(self.seed_step.wrapping_mul(101)) % 99_991)
    }

    fn node_warnings(&mut self, kind: &str, id: Id, context: &Context) {
        for warning in context.warnings.borrow_mut().drain(..) {
            self.warn(format!("{kind} #{id}: {warning}"));
        }
    }

    fn select_port(&mut self, value: NodeValue, link: Link) -> Result<NodeValue, String> {
        match value {
            NodeValue::Bezier(ports) => {
                let raster = if link.out == 0 {
                    ports.preview.clone()
                } else if let Some(cell) = ports.other.get(link.out - 1) {
                    if let Some(raster) = cell.get() {
                        raster.clone()
                    } else {
                        let result = generators::generate_port(
                            "bezierShape",
                            &ports.params,
                            &[],
                            &ports.context,
                            link.out,
                        );
                        self.node_warnings("bezierShape", ports.id, &ports.context);
                        let raster = result?.map(Arc::new);
                        let _ = cell.set(raster.clone());
                        raster
                    }
                } else {
                    None
                };
                Ok(raster.map_or(NodeValue::Missing, NodeValue::Image))
            }
            value if link.out == 0 => Ok(value),
            _ => {
                self.warn(format!(
                    "Node #{} has no output at port {}.",
                    link.from, link.out
                ));
                Ok(NodeValue::Missing)
            }
        }
    }
}

type External<'handler, 'data> =
    dyn FnMut(usize, &mut Evaluation<'data>) -> Result<(NodeValue, Traits), String> + 'handler;

struct Scope<'a> {
    graph: &'a Graph<'a>,
    still: Option<&'a Still>,
    overrides: Parameters,
    inherited_driven: Driven,
    path: Vec<Id>,
    traits: HashMap<Id, Traits>,
    coverage: HashMap<Id, Coverage>,
    memo: HashMap<Id, NodeValue>,
    active: HashSet<Id>,
    uses: HashMap<Id, usize>,
}

impl<'a> Scope<'a> {
    fn new(graph: &'a Graph<'a>) -> Self {
        Self {
            graph,
            still: None,
            overrides: Parameters::new(),
            inherited_driven: Driven::new(),
            path: Vec::new(),
            traits: HashMap::new(),
            coverage: HashMap::new(),
            memo: HashMap::new(),
            active: HashSet::new(),
            uses: graph.uses.clone(),
        }
    }

    fn source_traits(&self, link: Option<Link>) -> Traits {
        link.and_then(|link| self.traits.get(&link.from).copied())
            .unwrap_or_default()
    }

    fn linked(&self, id: Id, key: &str) -> bool {
        self.graph
            .values
            .get(&id)
            .is_some_and(|links| links.iter().any(|(param, _)| *param == key))
    }

    fn driven(&self, id: Id, key: &str) -> bool {
        self.linked(id, key)
            || self
                .inherited_driven
                .get(&id)
                .is_some_and(|fields| fields.contains(key))
    }

    fn link(&self, id: Id, port: usize) -> Option<Link> {
        self.graph
            .inputs
            .get(&id)?
            .iter()
            .find(|(p, _)| *p == port)
            .map(|(_, link)| *link)
    }

    fn resolve<'data>(
        &mut self,
        link: Option<Link>,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<NodeValue, String> {
        let Some(link) = link else {
            return Ok(NodeValue::Missing);
        };
        let value = self.read(link.from, state, external)?;
        let remaining = self.uses.entry(link.from).or_default();
        *remaining = remaining.saturating_sub(1);
        if *remaining == 0 {
            if let Some(previous) = self.memo.remove(&link.from) {
                state.retained -= previous.pixel_count();
            }
        }
        state.select_port(value, link)
    }

    fn params_for<'data>(
        &mut self,
        id: Id,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<Cow<'a, Value>, String> {
        let node = &self.graph.nodes[&id];
        let mut params = Cow::Borrowed(&node.params);
        if let Some(exposed) = self.overrides.get(&id) {
            params
                .to_mut()
                .as_object_mut()
                .expect("node parameters")
                .extend(exposed.clone());
        }
        for &(key, link) in self.graph.values.get(&id).into_iter().flatten() {
            let source = self.resolve(Some(link), state, external)?;
            if let NodeValue::Scalar(source) = source {
                if source.is_finite() {
                    let t = clamp(source);
                    let value = mix(link.min, link.max, t);
                    let value = if value.is_finite() {
                        value
                    } else {
                        link.min * (1.0 - t) + link.max * t
                    };
                    params.to_mut()[key] = node.map_field(key, Value::from(value));
                    continue;
                }
            }
            state.warn(format!(
                "Node #{id} expects a numeric parameter link for {key}."
            ));
        }
        if state.seed_step > 0 && !node.seed_held(|key| self.driven(id, key)) {
            for key in ["seed", "jitterSeed"] {
                if node.is_seed(key)
                    && !self.linked(id, key)
                    && !self
                        .overrides
                        .get(&id)
                        .is_some_and(|values| values.contains_key(key))
                {
                    if let Some(seed) = params[key].as_f64() {
                        params.to_mut()[key] = state.seed(seed);
                    }
                }
            }
        }
        for field in list(&node.definition["params"]) {
            if let (Some(key), Some(limit)) = (field["key"].as_str(), field["hardLimit"].as_f64()) {
                if let Some(value) = params[key].as_f64().filter(|value| value.abs() > limit) {
                    params.to_mut()[key] = Value::from(value.clamp(-limit, limit));
                }
            }
        }
        Ok(params)
    }

    fn bind_group(&self, id: Id, params: &Value, state: &Evaluation<'_>) -> Result<Self, String> {
        let inner = self.graph.nodes[&id]
            .child
            .as_deref()
            .ok_or("Missing group graph.")?;
        let mut scope = Self::new(inner);
        if state.tracing {
            scope.path = self.path.clone();
            scope.path.push(id);
        }
        if state.seed_step > 0 {
            for exposure in inner.exposed {
                if exposure["key"]
                    .as_str()
                    .is_some_and(|key| self.driven(id, key))
                {
                    for target in list(&exposure["targets"]) {
                        if let (Some(id), Some(key)) =
                            (as_id(&target["id"]), target["param"].as_str())
                        {
                            scope
                                .inherited_driven
                                .entry(id)
                                .or_default()
                                .insert(key.to_owned());
                        }
                    }
                }
            }
        }
        for exposure in inner.exposed {
            let Some(key) = exposure["key"].as_str() else {
                continue;
            };
            let Some(value) = params.get(key).or_else(|| exposure.get("def")) else {
                continue;
            };
            let targets = list(&exposure["targets"]);
            let mut value = value.clone();
            if state.seed_step > 0
                && !self.driven(id, key)
                && !self
                    .overrides
                    .get(&id)
                    .is_some_and(|fields| fields.contains_key(key))
            {
                if let Some(seed) = value.as_f64() {
                    let mut seed_targets = targets
                        .iter()
                        .filter_map(|target| {
                            let id = as_id(&target["id"])?;
                            let destination = inner.nodes.get(&id)?;
                            let key = target["param"].as_str()?;
                            destination.is_seed(key).then_some((id, destination))
                        })
                        .peekable();
                    if seed_targets.peek().is_some()
                        && !seed_targets
                            .any(|(id, node)| node.seed_held(|key| scope.driven(id, key)))
                    {
                        value = state.seed(seed);
                    }
                }
            }
            for target in targets {
                if truthy(&target["ov"]) {
                    continue;
                }
                let Some(dest_id) = as_id(&target["id"]) else {
                    continue;
                };
                let Some(dest) = inner.nodes.get(&dest_id) else {
                    continue;
                };
                let Some(param) = target["param"].as_str() else {
                    continue;
                };
                let mut mapped = value.clone();
                if !matches!(exposure["kind"].as_str(), Some("b" | "s")) {
                    if let Some(number) = value.as_f64() {
                        let min = finite(&exposure["min"], 0.0);
                        let max = finite(&exposure["max"], 1.0);
                        let a = finite(&target["pmin"], min);
                        let b = finite(&target["pmax"], max);
                        let mapped_number = if a == min && b == max {
                            number
                        } else {
                            mix(
                                a,
                                b,
                                if max == min {
                                    0.0
                                } else {
                                    (number - min) / (max - min)
                                },
                            )
                        };
                        mapped = Value::from(if exposure["kind"] == "i" {
                            js_round(mapped_number)
                        } else {
                            mapped_number
                        });
                    }
                }
                scope
                    .overrides
                    .entry(dest_id)
                    .or_default()
                    .insert(param.to_owned(), dest.map_field(param, mapped));
            }
        }
        Ok(scope)
    }

    fn calculate<'data>(
        &mut self,
        id: Id,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<NodeValue, String> {
        let node = &self.graph.nodes[&id];
        if node.bypass && !matches!(node.kind, "group" | "groupIn") {
            let empty = list(&node.definition["inputs"]).is_empty()
                || matches!(
                    node.kind,
                    "particleEmitter" | "pathScatter" | "bezierShape" | "bitmap" | "uniformColor"
                );
            if !empty {
                let link = self.link(id, 0);
                let image = self.resolve(link, state, external)?;
                self.traits.insert(id, self.source_traits(link));
                return Ok(image);
            }
            let gray = !matches!(node.kind, "bitmap" | "uniformColor");
            return Ok(NodeValue::image(Some(solid(
                state.context,
                [0.0, 0.0, 0.0, if gray { 1.0 } else { 0.0 }],
                gray,
            ))));
        }
        let params = self.params_for(id, state, external)?;
        match node.kind {
            "output" | "groupOut" => {
                let link = self.link(id, 0);
                let image = self.resolve(link, state, external)?;
                self.traits.insert(id, self.source_traits(link));
                Ok(image)
            }
            "group" => self.nested_group(id, &params, state, external),
            "groupIn" => {
                let port = self
                    .graph
                    .group_inputs
                    .iter()
                    .position(|&candidate| candidate == id)
                    .expect("group input indexed");
                let (input, mut traits) = external(port, state)?;
                traits.gradient = -1;
                self.traits.insert(id, traits);
                if input.truthy() {
                    return Ok(input);
                }
                let fallback = match params["fallback"].as_str() {
                    Some("black") => 0.0,
                    Some("gray") => 0.5,
                    Some("white") => 1.0,
                    _ => return Ok(NodeValue::Missing),
                };
                Ok(NodeValue::image(Some(solid(
                    state.context,
                    [fallback, fallback, fallback, 1.0],
                    true,
                ))))
            }
            "time" => {
                let time = clamp(state.time.unwrap_or_else(|| finite(&params["t"], 0.0)));
                let steps = js_i32(finite(&params["steps"], 0.0));
                Ok(NodeValue::Scalar(if steps > 1 {
                    f64::from(time_step(time, steps))
                        / f64::from(if state.context.looped {
                            steps
                        } else {
                            steps - 1
                        })
                } else {
                    time
                }))
            }
            "mapRange" => Ok(NodeValue::Scalar(timing(&params))),
            "pulse" => Ok(NodeValue::Scalar(pulse(&params))),
            "valueMath" => Ok(NodeValue::Scalar(scalar_math(&params))),
            _ => self.operator(id, params, state, external),
        }
    }

    fn nested_group<'data>(
        &mut self,
        id: Id,
        params: &Value,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<NodeValue, String> {
        let mut child = self.bind_group(id, params, state)?;
        let end = child.graph.end.ok_or("Group Output is missing.")?;
        let mut cache = HashMap::<usize, (NodeValue, Traits)>::new();
        let mut input = |port, state: &mut Evaluation<'data>| {
            if let Some(value) = cache.get(&port) {
                return Ok(value.clone());
            }
            let link = self.link(id, port);
            let image = self.resolve(link, state, external)?;
            let traits = self.source_traits(link);
            cache.insert(port, (image.clone(), traits));
            Ok((image, traits))
        };
        let image = child.read(end, state, &mut input);
        state.retained -= child
            .memo
            .values()
            .map(NodeValue::pixel_count)
            .sum::<usize>();
        let mut traits = child.traits.get(&end).copied().unwrap_or_default();
        traits.gradient = -1;
        self.traits.insert(id, traits);
        image
    }

    fn operator<'data>(
        &mut self,
        id: Id,
        params: Cow<'a, Value>,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<NodeValue, String> {
        let node = &self.graph.nodes[&id];
        if node.definition.is_null() {
            if !state.unknown.iter().any(|kind| kind == node.kind) {
                state.unknown.push(node.kind.to_owned());
            }
            return Ok(NodeValue::Missing);
        }
        let (input_images, input_traits) = self.operator_inputs(id, state, external)?;
        self.invoke(id, params, state, &input_images, &input_traits)
    }

    fn operator_inputs<'data>(
        &mut self,
        id: Id,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<(Vec<NodeValue>, Vec<Traits>), String> {
        let mut input_images = Vec::new();
        let mut input_traits = Vec::new();
        for &(port, link) in self.graph.inputs.get(&id).into_iter().flatten() {
            let input = self.resolve(Some(link), state, external)?;
            if input_images.len() <= port {
                input_images.resize(port + 1, NodeValue::Missing);
                input_traits.resize(port + 1, Traits::default());
            }
            input_images[port] = input;
            input_traits[port] = self.source_traits(Some(link));
        }
        Ok((input_images, input_traits))
    }

    fn invoke(
        &mut self,
        id: Id,
        params: Cow<'a, Value>,
        state: &mut Evaluation<'_>,
        input_images: &[NodeValue],
        input_traits: &[Traits],
    ) -> Result<NodeValue, String> {
        let node = &self.graph.nodes[&id];
        state.spend(state.context.width * state.context.height)?;
        let mut context = state.context.clone();
        context.warnings = Default::default();
        context.time = state.time.unwrap_or_else(|| finite(&params["t"], 0.0));
        context.ramps = self.graph.ramps.clone();
        let traits = configure(
            node.kind,
            &params,
            input_traits,
            &mut context,
            list(&node.definition["inputs"]).is_empty(),
        );
        self.traits.insert(id, traits);
        let inputs: Vec<_> = input_images
            .iter()
            .map(|image| image.raster().map(Arc::as_ref))
            .collect();
        let result = match node.kind {
            "uniformColor" => Ok(Some(uniform_color(&params, &context))),
            "bitmap" => bitmap(&params, &context, state.images),
            _ if node.definition["category"] == "filter" => {
                filters::filter(node.kind, &params, &inputs, &context)
            }
            _ => generators::generate(node.kind, &params, &inputs, &context),
        };
        state.node_warnings(node.kind, id, &context);
        if node.kind == "bezierShape" {
            return Ok(NodeValue::Bezier(Rc::new(BezierPorts {
                preview: result?.map(Arc::new),
                other: Default::default(),
                params: params.into_owned(),
                context,
                id,
            })));
        }
        Ok(NodeValue::image(result?))
    }

    fn read<'data>(
        &mut self,
        id: Id,
        state: &mut Evaluation<'data>,
        external: &mut External<'_, 'data>,
    ) -> Result<NodeValue, String> {
        if let Some(value) = self.memo.get(&id) {
            return Ok(value.clone());
        }
        if self.active.contains(&id) {
            return Err(format!("Cycle at node #{id}."));
        }
        if state.depth >= 256 {
            return Err("A graph can evaluate at most 256 nested dependencies.".into());
        }
        let slot = self.still.and_then(|still| still.slots.get(&id));
        let mut slot = slot.map(lock);
        if let Some(kept) = slot.as_deref().and_then(Option::as_ref) {
            // It counts as if this frame had drawn it, so that a graph is within its budget in every frame or in none.
            state.spend(kept.work)?;
            for note in &kept.warnings {
                state.warn(note.clone());
            }
            let value = kept
                .raster
                .clone()
                .map_or(NodeValue::Missing, NodeValue::Image);
            self.traits.insert(id, kept.traits);
            self.skip_inputs(id, state);
            return self.record(id, value, state);
        }
        state.depth += 1;
        self.active.insert(id);
        let work = state.work;
        let before = slot.is_some().then(|| std::mem::take(state.warnings));
        let result = self.calculate(id, state, external);
        self.active.remove(&id);
        state.depth -= 1;
        let notes = before.map(|before| std::mem::replace(state.warnings, before));
        for note in notes.iter().flatten() {
            state.warn(note.clone());
        }
        let value = result?;
        if let Some(slot) = &mut slot {
            **slot = Some(Kept {
                raster: value.raster().cloned(),
                traits: self.traits.get(&id).copied().unwrap_or_default(),
                warnings: notes.unwrap_or_default(),
                work: state.work - work,
            });
        }
        drop(slot);
        self.record(id, value, state)
    }

    /// Counts the links into a node as used, as if the node had been calculated.
    fn skip_inputs(&mut self, id: Id, state: &mut Evaluation<'_>) {
        for from in self.graph.sources(id) {
            let remaining = self.uses.entry(from).or_default();
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                match self.memo.remove(&from) {
                    Some(previous) => state.retained -= previous.pixel_count(),
                    None => self.skip_inputs(from, state),
                }
            }
        }
    }

    fn record(
        &mut self,
        id: Id,
        value: NodeValue,
        state: &mut Evaluation<'_>,
    ) -> Result<NodeValue, String> {
        if state.tracing && state.lost_at.is_none() {
            if let Some(raster) = value.raster() {
                let coverage = thin_coverage(raster);
                self.coverage.insert(id, coverage);
                let node = &self.graph.nodes[&id];
                if coverage != Coverage::Sufficient
                    && !node.bypass
                    && !matches!(node.kind, "output" | "groupOut")
                    && self
                        .graph
                        .inputs
                        .get(&id)
                        .into_iter()
                        .flatten()
                        .any(|(_, link)| {
                            self.coverage.get(&link.from) == Some(&Coverage::Sufficient)
                        })
                {
                    let group = if self.path.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "group {}, ",
                            self.path
                                .iter()
                                .map(Id::to_string)
                                .collect::<Vec<_>>()
                                .join("/")
                        )
                    };
                    state.lost_at = Some(format!("{group}node #{id} ({})", node.kind));
                }
            }
        }
        if self.uses.get(&id).copied().unwrap_or_default() > 1 {
            state.retained += value.pixel_count();
            self.memo.insert(id, value.clone());
            if state.retained > RETAINED_PIXEL_LIMIT {
                return Err("Too many shared images at this resolution.".into());
            }
        }
        Ok(value)
    }
}

/// The images of a graph that are the same in every frame, drawn once for all of them. Only those that something moving
/// uses are kept, up to a number of pixels.
pub(super) struct Still {
    slots: HashMap<Id, Slot>,
}
type Slot = Mutex<Option<Kept>>;

struct Kept {
    raster: Option<Arc<Raster>>,
    traits: Traits,
    warnings: Vec<String>,
    work: usize,
}

fn lock(slot: &Slot) -> MutexGuard<'_, Option<Kept>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Still {
    pub fn new(graph: &Graph<'_>, resolution: usize) -> Self {
        let mut reached = HashSet::new();
        let mut open: Vec<_> = graph.end.into_iter().collect();
        while let Some(id) = open.pop() {
            if reached.insert(id) {
                open.extend(graph.sources(id));
            }
        }
        // From the sources on: a node is still when all that it reads is. Nodes in a cycle never get their turn.
        let mut waiting: HashMap<Id, usize> = HashMap::new();
        let mut readers: HashMap<Id, Vec<Id>> = HashMap::new();
        for &id in &reached {
            for from in graph.sources(id) {
                *waiting.entry(id).or_default() += 1;
                readers.entry(from).or_default().push(id);
            }
        }
        let mut ready: Vec<_> = reached
            .iter()
            .copied()
            .filter(|id| !waiting.contains_key(id))
            .collect();
        let mut still = HashSet::new();
        while let Some(id) = ready.pop() {
            let node = &graph.nodes[&id];
            if node.child.is_none()
                && node.kind != "time"
                && !node.definition.is_null()
                && node.field("t").is_none()
                && graph.sources(id).all(|from| still.contains(&from))
            {
                still.insert(id);
            }
            for &reader in readers.get(&id).into_iter().flatten() {
                let left = waiting.get_mut(&reader).expect("counted link");
                *left -= 1;
                if *left == 0 {
                    ready.push(reader);
                }
            }
        }
        let mut kept: Vec<_> = still
            .iter()
            .copied()
            .filter(|id| {
                !matches!(
                    graph.nodes[id].kind,
                    "bezierShape" | "mapRange" | "pulse" | "valueMath" | "output"
                ) && readers
                    .get(id)
                    .is_some_and(|readers| readers.iter().any(|reader| !still.contains(reader)))
            })
            .collect();
        kept.sort_unstable();
        kept.truncate(STILL_PIXEL_LIMIT / (resolution * resolution));
        Self {
            slots: kept.into_iter().map(|id| (id, Slot::default())).collect(),
        }
    }

    /// Draws what nobody else is drawing yet. The workers start at different images, so that they share the work.
    pub fn draw(
        &self,
        graph: &Graph<'_>,
        images: &HashMap<&str, Raster>,
        context: &Context,
        worker: usize,
        workers: usize,
    ) {
        let mut ids: Vec<_> = self.slots.keys().copied().collect();
        ids.sort_unstable();
        let start = worker * ids.len() / workers;
        ids.rotate_left(start);
        for id in ids {
            let free = self.slots[&id].try_lock().is_ok_and(|slot| slot.is_none());
            if free {
                // An error comes back in the frame that reads the image, where it is reported.
                let mut warnings = Vec::new();
                let mut state = Evaluation::new(context, images, &mut warnings);
                let _ = evaluate(graph, Some(self), id, &mut state);
            }
        }
    }
}

fn evaluate<'data>(
    graph: &Graph<'_>,
    still: Option<&Still>,
    target: Id,
    state: &mut Evaluation<'data>,
) -> Result<NodeValue, String> {
    let mut scope = Scope::new(graph);
    scope.still = still;
    scope.read(target, state, &mut |_, _| {
        Ok((NodeValue::Missing, Traits::default()))
    })
}

pub(super) fn render_frame(
    graph: &Graph<'_>,
    still: Option<&Still>,
    images: &HashMap<&str, Raster>,
    context: &Context,
    time: Option<f64>,
    seed_step: i32,
    warnings: &mut Vec<String>,
    trace: Option<&mut Option<String>>,
) -> Result<Option<Arc<Raster>>, String> {
    let target = graph.end.ok_or("Output node is missing.")?;
    let mut state = Evaluation::new(context, images, warnings);
    state.time = time;
    state.seed_step = seed_step;
    state.tracing = trace.is_some();
    let result = evaluate(graph, still, target, &mut state);
    let mut errors: Vec<_> = result.as_ref().err().cloned().into_iter().collect();
    errors.extend(
        state
            .unknown
            .iter()
            .map(|kind| format!("Unsupported node: {kind}")),
    );
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    let result = result?;
    if let Some(trace) = trace {
        *trace = state.lost_at.take();
    }
    match result {
        NodeValue::Missing => state.warn("The preview target has no connected image.".into()),
        NodeValue::Scalar(_) => state.warn("The selected port produces non-image data.".into()),
        _ => {}
    }
    Ok(result.raster().cloned())
}

fn solid(context: &Context, color: [f32; 4], gray: bool) -> Raster {
    Raster {
        width: context.width,
        height: context.height,
        gray,
        pixels: vec![color; context.width * context.height],
        points: None,
    }
}

fn uniform_color(params: &Value, context: &Context) -> Raster {
    let color = params["color"]
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .filter(|s| matches!(s.len(), 6 | 8) && s.bytes().all(|c| c.is_ascii_hexdigit()));
    if color.is_none() {
        context.warn("Invalid color. Expected #RRGGBB or #RRGGBBAA.");
    }
    let mut bytes = [255; 4];
    if let Some(color) = color {
        for (c, target) in bytes.iter_mut().enumerate().take(color.len() / 2) {
            *target =
                u8::from_str_radix(&color[c * 2..c * 2 + 2], 16).expect("validated hex color");
        }
    }
    let mut color = bytes.map(|channel| f64::from(channel) / 255.0);
    color[3] *= clamp(finite(&params["alpha"], 1.0));
    solid(context, color.map(|channel| channel as f32), false)
}

fn bitmap(
    params: &Value,
    context: &Context,
    images: &HashMap<&str, Raster>,
) -> Result<Option<Raster>, String> {
    let key = string(params, "image", "");
    if key.is_empty() {
        return Ok(None);
    }
    let image = images
        .get(key)
        .ok_or_else(|| format!("Image attachment is missing: {key}"))?;
    let mut result = Raster::new(context.width, context.height, false);
    if (image.width, image.height) == (context.width, context.height) {
        for (out, input) in result.pixels.iter_mut().zip(&image.pixels) {
            if input[3] != 0.0 {
                *out = *input;
            }
        }
        return Ok(Some(result));
    }
    let mut premultiplied = image.clone();
    for pixel in &mut premultiplied.pixels {
        let alpha = f64::from(pixel[3]);
        for color in &mut pixel[..3] {
            let byte = (f64::from(*color) * 255.0).round();
            *color = (byte / 255.0 * alpha) as f32;
        }
    }
    let (mut w, mut h) = (context.width as f64, context.height as f64);
    let (iw, ih) = (image.width as f64, image.height as f64);
    if let Some(fit @ ("contain" | "cover")) = params["fit"].as_str() {
        let scale = if fit == "contain" {
            (w / iw).min(h / ih)
        } else {
            (w / iw).max(h / ih)
        };
        w = iw * scale;
        h = ih * scale;
    }
    let x_offset = (context.width as f64 - w) / 2.0;
    let y_offset = (context.height as f64 - h) / 2.0;
    let nx = js_round(iw / w).max(1.0) as usize;
    let ny = js_round(ih / h).max(1.0) as usize;
    for y in 0..context.height {
        let v = (y as f64 + 0.5 - y_offset) / h;
        if !(0.0..=1.0).contains(&v) {
            continue;
        }
        for x in 0..context.width {
            let u = (x as f64 + 0.5 - x_offset) / w;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let mut sum = [0.0; 4];
            for sy in 0..ny {
                for sx in 0..nx {
                    let sample = premultiplied.sample(
                        u + ((sx as f64 + 0.5) / nx as f64 - 0.5) / w,
                        v + ((sy as f64 + 0.5) / ny as f64 - 0.5) / h,
                        false,
                        false,
                    );
                    for (accumulator, channel) in sum.iter_mut().zip(sample) {
                        *accumulator += channel;
                    }
                }
            }
            let pixel = &mut result.pixels[y * context.width + x];
            let alpha = sum[3];
            pixel[3] = (alpha / (nx * ny) as f64) as f32;
            if alpha > 0.0 {
                for c in 0..3 {
                    pixel[c] = (sum[c] / alpha) as f32;
                }
            }
        }
    }
    Ok(Some(result))
}

pub(super) fn time_step(time: f64, steps: i32) -> i32 {
    (steps - 1).min((clamp(time) * f64::from(steps)).floor() as i32)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn timing(p: &Value) -> f64 {
    let input = num(p, "in", 0.0);
    let min = num(p, "inMin", 0.0);
    let d = num(p, "inMax", 1.0) - min;
    let t = clamp(if d == 0.0 {
        u8::from(input >= min) as f64
    } else {
        (input - min) / d
    });
    match string(p, "ease", "linear") {
        "in" => t * t,
        "out" => t * (2.0 - t),
        "inOut" if t < 0.5 => 2.0 * t * t,
        "inOut" => 1.0 - 2.0 * (1.0 - t).powi(2),
        "custom" => {
            let n = js_round(num(p, "points", 3.0)).clamp(2.0, 8.0) as usize;
            let scaled = t * (n - 1) as f64;
            let i = ((n - 2) as f64).min(scaled.floor()) as usize;
            let x = scaled - i as f64;
            let point = |i| num(p, &format!("p{i}"), 0.0);
            let (a, b) = (point(i), point(i + 1));
            if !truthy(&p["smooth"]) {
                return clamp(mix(a, b, x));
            }
            let before = if i == 0 { a + a - b } else { point(i - 1) };
            let after = if i + 2 == n { b + b - a } else { point(i + 2) };
            clamp(
                mix(a, b, smooth(x))
                    + x * (1.0 - x) * ((1.0 - x) * (b - before) - x * (after - a)) / 2.0,
            )
        }
        _ => t,
    }
}

fn pulse(p: &Value) -> f64 {
    let cycles = num(p, "cycles", 3.0);
    let position = clamp(num(p, "in", 0.0)) * cycles + num(p, "phase", 0.0);
    let x = position.floor();
    let t = position - x;
    match string(p, "shape", "sin") {
        "tri" => 1.0 - (2.0 * t - 1.0).abs(),
        "square" => u8::from(t >= 1.0 - clamp(num(p, "duty", 0.5))) as f64,
        "saw" => t,
        "noise" => {
            let period = js_round(cycles).max(1.0);
            let rand = |i: f64| {
                let i = if flag(p, "noiseLoop", false) {
                    i - (i / period).floor() * period
                } else {
                    i
                };
                hash_unit(js_i32(i * 1013.0 + num(p, "seed", 1.0) * 7919.0))
            };
            mix(rand(x), rand(x + 1.0), smooth(t))
        }
        _ => 0.5 - 0.5 * (t * std::f64::consts::TAU).cos(),
    }
}

fn scalar_math(p: &Value) -> f64 {
    let a = num(p, "a", 0.0);
    let b = num(p, "b", 1.0);
    clamp(match string(p, "op", "mul") {
        "add" => a + b,
        "sub" => a - b,
        "min" => a.min(b),
        "max" => a.max(b),
        "avg" => (a + b) / 2.0,
        "diff" => (a - b).abs(),
        _ => a * b,
    })
}
