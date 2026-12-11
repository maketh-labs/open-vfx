use openvfx::{encode_png, extract_recipe, presets, read_png, recipe, render, Options};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn settings(case: &Value) -> Options {
    Options {
        size: case["size"].as_u64().unwrap() as usize,
        cols: case["cols"].as_u64().unwrap_or(1) as usize,
        rows: case["rows"].as_u64().unwrap_or(1) as usize,
        frame: case["frame"].as_u64().map(|n| n as usize),
        frames: case["frames"].as_u64().map(|n| n as usize),
        gray: case["gray"].as_bool().unwrap_or(false),
        square: case["square"].as_bool().unwrap_or(false),
        dilate: case["dilate"].as_bool().unwrap_or(true),
    }
}

#[test]
fn reference_pixels() {
    let mut failures = vec![];
    for fixture in [
        include_str!("fixtures/pixels.json"),
        include_str!("fixtures/operators.json"),
    ] {
        let cases: Value = serde_json::from_str(fixture).unwrap();
        for (i, c) in cases.as_array().unwrap().iter().enumerate() {
            let graph = if let Some(id) = c["id"].as_str() {
                presets::load(id).unwrap()
            } else {
                c["recipe"].clone()
            };
            let options = settings(c);
            let image = render(&graph, &options, "recipe").unwrap();
            let png = encode_png(&image, &graph, &options, "recipe").unwrap();
            let (width, height, pixels) = read_png(&png).unwrap();
            let hash = pixels.iter().fold(14695981039346656037u64, |h, &v| {
                (h ^ u64::from(v)).wrapping_mul(1099511628211)
            });
            if format!("{hash:016x}") != c["rgba"] || c["width"] != width || c["height"] != height {
                let nodes = graph["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|n| n["type"].as_str())
                    .collect::<Vec<_>>()
                    .join("/");
                failures.push(format!(
                    "case {i} ({nodes}, {} px) expected {} got {hash:016x}",
                    c["size"], c["rgba"]
                ));
            }
            assert_eq!(extract_recipe(&png).unwrap(), graph);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn cli_pipeline() {
    let bin = env!("CARGO_BIN_EXE_openvfx");
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("sprite.png");
    let preset = Command::new(bin)
        .args(["presets", "corona"])
        .output()
        .unwrap();
    assert!(preset.status.success());
    let mut child = Command::new(bin)
        .args([
            "render", "-", "--size", "24", "--cols", "3", "--rows", "2", "--out",
        ])
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&preset.stdout)
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["width"], 72);
    assert_eq!(report["height"], 48);
    let extracted = Command::new(bin)
        .arg("extract")
        .arg(&output)
        .output()
        .unwrap();
    assert!(extracted.status.success());
    assert_eq!(preset.stdout, extracted.stdout);
    let bad = dir.path().join("broken.json");
    fs::write(&bad, "{broken").unwrap();
    let previous = fs::read(&output).unwrap();
    assert!(!Command::new(bin)
        .arg("render")
        .arg(&bad)
        .arg("--out")
        .arg(&output)
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(fs::read(&output).unwrap(), previous);
    let check = Command::new(bin).arg("check").arg(&bad).output().unwrap();
    assert!(!check.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&check.stdout).unwrap()["errors"][0]["code"],
        "invalid_json"
    );
    assert!(Command::new(bin)
        .arg("compare")
        .arg(&output)
        .arg(&output)
        .output()
        .unwrap()
        .status
        .success());
    // Two transparent colors must compare differently even when they look identical.
    let mut transparent = openvfx::Rendered {
        width: 1,
        height: 1,
        pixels: vec![1, 0, 0, 0],
        warnings: vec![],
        linear: false,
    };
    let graph = presets::load("corona").unwrap();
    let options = Options {
        size: 1,
        ..Options::default()
    };
    let first = dir.path().join("a.png");
    let second = dir.path().join("b.png");
    fs::write(
        &first,
        encode_png(&transparent, &graph, &options, "recipe").unwrap(),
    )
    .unwrap();
    transparent.pixels[0] = 2;
    fs::write(
        &second,
        encode_png(&transparent, &graph, &options, "recipe").unwrap(),
    )
    .unwrap();
    let comparison = Command::new(bin)
        .arg("compare")
        .arg(first)
        .arg(second)
        .output()
        .unwrap();
    assert_eq!(comparison.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&comparison.stdout).unwrap()["differentPixels"],
        1
    );
}

#[test]
fn diagnostics() {
    let graph = json!({"version":4.6,"use":"sprite","nodes":[{"id":1,"type":"levels"},{"id":2,"type":"output"}],"links":[{"from":1,"to":2},{"from":1,"to":1}]});
    assert_eq!(
        recipe::validate(&graph)["errors"][0]["code"],
        "cyclic_graph"
    );
    assert_eq!(
        recipe::parse("// header\n{\"url\":\"https://example.test\"}//tail").unwrap()["url"],
        "https://example.test"
    );
    for record in presets::list().unwrap().as_array().unwrap() {
        let r = presets::load(record["id"].as_str().unwrap()).unwrap();
        assert_eq!(
            recipe::validate(&r)["errors"],
            json!([]),
            "{}",
            record["id"]
        );
    }
}

/// Supply a JSON array of {id,path,file,size,cols,rows,width,height}.
/// Paths are relative to the manifest or absolute and 'file' contains straight RGBA8.
#[test]
#[ignore = "requires OPENVFX_REFERENCE_MANIFEST pointing to external reference pixels"]
fn external_pixels() {
    let path = std::env::var("OPENVFX_REFERENCE_MANIFEST").expect("Set OPENVFX_REFERENCE_MANIFEST");
    let base = Path::new(&path).parent().unwrap();
    let rows: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let cases = rows.as_array().unwrap();
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for row in cases {
        let result = (|| -> Result<(), String> {
            let graph = recipe::parse(
                &fs::read_to_string(base.join(row["path"].as_str().unwrap()))
                    .map_err(|e| e.to_string())?,
            )?;
            let options = settings(row);
            let image = render(&graph, &options, "recipe")?;
            let png = encode_png(&image, &graph, &options, "recipe")?;
            let (w, h, pixels) = read_png(&png)?;
            let expected =
                fs::read(base.join(row["file"].as_str().unwrap())).map_err(|e| e.to_string())?;
            if Some(w as u64) != row["width"].as_u64() || Some(h as u64) != row["height"].as_u64() {
                return Err(format!("dimensions {w} × {h}"));
            }
            if pixels != expected {
                let diff = pixels
                    .chunks_exact(4)
                    .zip(expected.chunks_exact(4))
                    .filter(|(a, b)| a != b)
                    .count();
                return Err(format!("{diff} different pixels"));
            }
            Ok(())
        })();
        if let Err(e) = result {
            let message = format!(
                "{} @ {} ({}×{}): {e}",
                row["id"], row["size"], row["cols"], row["rows"]
            );
            eprintln!("{message}");
            failures.push(message)
        }
    }
    println!(
        "{} / {} exact RGBA images",
        cases.len() - failures.len(),
        cases.len()
    );
    assert!(
        failures.is_empty(),
        "{} reference images differ",
        failures.len()
    );
}

#[test]
fn inline_bitmap_formats() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let graph = presets::load("corona").unwrap();
    let source = openvfx::Rendered {
        width: 1,
        height: 1,
        pixels: vec![17, 42, 68, 255],
        warnings: vec![],
        linear: false,
    };
    let options = Options {
        size: 1,
        ..Options::default()
    };
    let png = encode_png(&source, &graph, &options, "recipe").unwrap();
    for (mime, bytes, pixel) in [
        ("png", png.as_slice(), [17, 42, 68, 255]),
        (
            "jpeg",
            include_bytes!("fixtures/gray.jpg").as_slice(),
            [128, 128, 128, 255],
        ),
    ] {
        let url = format!("data:image/{mime};base64,{}", STANDARD.encode(bytes));
        let recipe = json!({"version":4.6,"use":"sprite","nodes":[{"id":1,"type":"bitmap","params":{"image":url}},{"id":2,"type":"output"}],"links":[{"from":1,"to":2}]});
        assert_eq!(
            render(&recipe, &options, "recipe").unwrap().pixels,
            pixel,
            "{mime}"
        );
    }
}
