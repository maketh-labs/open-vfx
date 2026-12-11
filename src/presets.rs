//! Built-in recipes are embedded so the CLI can be copied as a single executable.
use serde_json::Value;
use std::{env, fs, path::Path};

const INDEX: &str = include_str!("../assets/presets/index.json");
macro_rules! recipes {
    ($($id:literal),*) => { &[$(($id, include_str!(concat!("../assets/presets/",$id,".json")))),*] };
}
const RECIPES: &[(&str, &str)] = recipes!(
    "beacon",
    "cinder",
    "corona",
    "ember",
    "layer-mix",
    "mist",
    "orbit",
    "outer-glow",
    "quartz",
    "signal",
    "silk"
);

pub fn list() -> Result<Value, String> {
    let Some(dir) = env::var_os("OPENVFX_LIBRARY").filter(|v| !v.is_empty()) else {
        return serde_json::from_str(INDEX).map_err(|e| e.to_string());
    };
    let index: Value = serde_json::from_slice(
        &fs::read(Path::new(&dir).join("index.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if !index
        .as_array()
        .is_some_and(|items| items.iter().all(|i| i["id"].as_str().is_some_and(valid_id)))
    {
        return Err("The preset index must be an array of records with valid IDs.".into());
    }
    Ok(index)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn load(id: &str) -> Result<Value, String> {
    if valid_id(id) {
        if let Some(dir) = env::var_os("OPENVFX_LIBRARY").filter(|v| !v.is_empty()) {
            if list()?.as_array().unwrap().iter().any(|v| v["id"] == id) {
                let path = Path::new(&dir).join(format!("{id}.json"));
                let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
                return crate::recipe::parse(&text);
            }
        } else if let Some((_, text)) = RECIPES.iter().find(|(name, _)| *name == id) {
            return crate::recipe::parse(text);
        }
    }
    Err(format!("Unknown preset: {id}"))
}
