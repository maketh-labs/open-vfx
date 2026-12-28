use openvfx::{
    encode_png, extract_recipe, presets, read_png, render,
    sheet::{grid, Atlas, Clip},
    Options,
};
use serde_json::{json, Value};
use std::{fs, process::Command};

fn corona() -> Value {
    let mut recipe = presets::load("corona").unwrap();
    recipe["frameBorder"] = 0.into();
    recipe
}

/// A sheet draws what does not change once for all its frames, a frame on its own draws everything.
#[test]
fn what_stands_still_is_drawn_once_and_looks_the_same() {
    for preset in presets::list().unwrap().as_array().unwrap() {
        let mut recipe = presets::load(preset["id"].as_str().unwrap()).unwrap();
        recipe["frameBorder"] = 0.into();
        let sheet = Options {
            size: 24,
            cols: 3,
            // it would take colour from the cells next to an empty pixel
            dilate: false,
            ..Options::default()
        };
        let image = render(&recipe, &sheet, "recipe").unwrap();
        for i in 0..3 {
            let one = Options {
                cols: 1,
                frame: Some(i),
                frames: Some(3),
                ..sheet
            };
            let one = render(&recipe, &one, "recipe").unwrap();
            for y in 0..24 {
                let at = (y * 72 + i * 24) * 4;
                assert_eq!(image.pixels[at..at + 96], one.pixels[y * 96..][..96]);
            }
        }
    }
}

/// A disc that grows with time: nothing at the start, wider than the frame at the end.
fn disc(looped: bool, to: f64) -> Value {
    json!({"version":4.6,"use":"sprite","frameBorder":0,"loop":looped,
        "nodes":[{"id":1,"type":"time"},{"id":2,"type":"shape"},{"id":3,"type":"output"}],
        "links":[{"from":2,"to":3}],
        "paramLinks":[{"from":1,"to":2,"param":"size","pmin":0,"pmax":to}]})
}

#[test]
fn a_sheet_may_have_fewer_frames_than_cells() {
    let recipe = corona();
    let sheet = Options {
        size: 40,
        cols: 3,
        rows: 2,
        frames: Some(5),
        gray: true,
        ..Options::default()
    };
    let image = render(&recipe, &sheet, "recipe").unwrap();
    let cell = |i: usize| -> Vec<u8> {
        (0..40)
            .flat_map(|y| {
                let at = ((i / 3 * 40 + y) * 120 + i % 3 * 40) * 4;
                image.pixels[at..at + 160].to_vec()
            })
            .collect()
    };
    for i in 0..5 {
        let one = Options {
            cols: 1,
            rows: 1,
            frame: Some(i),
            ..sheet
        };
        assert_eq!(
            cell(i),
            render(&recipe, &one, "recipe").unwrap().pixels,
            "frame {i}"
        );
    }
    assert!(cell(5).chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
    let png = encode_png(&image, &recipe, &sheet, "recipe").unwrap();
    assert_eq!(extract_recipe(&png).unwrap(), recipe);
    let crowded = Options {
        frames: Some(7),
        ..sheet
    };
    assert!(render(&recipe, &crowded, "recipe").is_err());
    assert_eq!(grid(14, None, None), (4, 4));
    assert_eq!(grid(14, Some(5), None), (5, 3));
    assert_eq!(grid(1024, None, None), (32, 32));
}

#[test]
fn an_atlas_gives_every_frame_back() {
    for gray in [true, false] {
        let recipe = corona();
        let manifest = json!({"width":200,"gray":gray,"quiet":0,"shots":{
            "small":{"size":24,"frames":3},
            "large":{"recipe":"other.json","size":48,"frames":5}}});
        let atlas = Atlas::pack(&manifest, |file| {
            assert!(["small.json", "other.json"].contains(&file));
            Ok(recipe.clone())
        })
        .unwrap();
        assert_eq!(atlas.height % 4, 0);
        let mut taken = vec![false; atlas.width * atlas.height];
        for (name, size, frames) in [("small", 24, 3), ("large", 48, 5)] {
            let (cols, rows) = grid(frames, None, None);
            let options = Options {
                size,
                cols,
                rows,
                frames: Some(frames),
                gray,
                ..Options::default()
            };
            let sheet = render(&recipe, &options, "recipe").unwrap();
            let shot = &atlas.shots[name];
            let number = |v: &Value| v.as_u64().unwrap() as usize;
            let [l, t, w, h] = [0, 1, 2, 3].map(|i| number(&shot["box"][i]));
            assert_eq!(shot["at"].as_array().unwrap().len(), frames);
            for f in 0..frames {
                let (left, top) = (number(&shot["at"][f][0]), number(&shot["at"][f][1]));
                for y in 0..size {
                    for x in 0..size {
                        let from = ((f / cols * size + y) * sheet.width + f % cols * size + x) * 4;
                        let pixel = &sheet.pixels[from..from + atlas.channels];
                        if (l..l + w).contains(&x) && (t..t + h).contains(&y) {
                            let at = (top + y - t) * atlas.width + left + x - l;
                            assert!(!std::mem::replace(&mut taken[at], true), "frames overlap");
                            assert_eq!(
                                &atlas.pixels[at * atlas.channels..][..atlas.channels],
                                pixel
                            );
                        } else {
                            assert_eq!(pixel[atlas.channels - 1], 0, "{name} {f}: cut off");
                        }
                    }
                }
            }
        }
        let (width, height, _) = read_png(&atlas.encode_png().unwrap()).unwrap();
        assert_eq!((width, height), (atlas.width, atlas.height));
    }
    let narrow = json!({"width":10,"shots":{"corona":{"size":64}}});
    assert!(Atlas::pack(&narrow, |_| Ok(corona())).is_err());
}

#[test]
fn measure_names_what_the_eye_would_find() {
    let notes = |looped, to| {
        let report = Clip::render(&disc(looped, to), 32, 6, true, "recipe")
            .unwrap()
            .measure();
        assert_eq!(report["frames"].as_array().unwrap().len(), 6);
        report["warnings"].to_string()
    };
    let grows = notes(false, 1.6);
    assert!(
        grows.contains("cuts off what is drawn in frames"),
        "{grows}"
    );
    assert!(grows.contains("last frame is not empty"), "{grows}");
    let small = notes(false, 0.5);
    assert!(!small.contains("cuts off"), "{small}");
    // a disc that is gone at once at the end of every round is a jump; one that stands still is not
    assert!(notes(true, 0.8).contains("loop jumps"));
    let mut still = disc(true, 0.8);
    still["paramLinks"] = json!([]);
    let report = Clip::render(&still, 32, 6, true, "recipe")
        .unwrap()
        .measure();
    assert_eq!(report["warnings"], json!([]));
}

#[test]
fn commands() {
    let bin = env!("CARGO_BIN_EXE_openvfx");
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let run = |args: &[&str]| {
        let out = Command::new(bin).args(args).output().unwrap();
        let text = String::from_utf8(if out.status.success() {
            out.stdout
        } else {
            out.stderr
        });
        (out.status.success(), text.unwrap())
    };
    let report = |args: &[&str]| -> Value {
        let (ok, text) = run(args);
        assert!(ok, "{text}");
        serde_json::from_str(&text).unwrap()
    };
    fs::write(path("spark.json"), corona().to_string()).unwrap();
    fs::write(
        path("shots.json"),
        json!({"width":256,"shots":{"spark":{"size":32,"frames":7}}}).to_string(),
    )
    .unwrap();
    let (spark, sheet, atlas, look) = (
        path("spark.json"),
        path("sheet.png"),
        path("atlas.png"),
        path("look.png"),
    );
    let sized = report(&[
        "render", &spark, "--size", "20", "--frames", "7", "--out", &sheet,
    ]);
    assert_eq!(
        (&sized["width"], &sized["height"]),
        (&json!(60), &json!(60))
    );
    let packed = report(&["atlas", &path("shots.json"), "--out", &atlas]);
    assert_eq!(packed["shots"]["spark"]["at"].as_array().unwrap().len(), 7);
    let shown = report(&[
        "preview", &spark, "--size", "32", "--frames", "7", "--over", &sheet, "--at", "30,30",
        "--cover", "40", "--tint", "#ff8a1c", "--cell", "50", "--cols", "4", "--out", &look,
    ]);
    assert_eq!(
        (&shown["width"], &shown["height"]),
        (&json!(212), &json!(104))
    );
    // on nothing, heat is orange
    report(&[
        "preview", &spark, "--tint", "#ff8a1c", "--size", "32", "--out", &look,
    ]);
    let (_, _, pixels) = read_png(&fs::read(&look).unwrap()).unwrap();
    assert!(pixels
        .chunks_exact(4)
        .any(|p| p[0] > p[1] && p[1] > p[2].saturating_add(20)));
    assert_eq!(
        report(&["measure", &spark, "--frames", "3"])["frames"][2]["edge"],
        0.0
    );
    for wrong in [
        &[
            "preview", &spark, "--frame", "4", "--frames", "4", "--out", &look,
        ][..],
        &["preview", &spark, "--tint", "red", "--out", &look],
        &["preview", &spark, "--over", &look, "--out", &look],
        &["measure", &spark, "--out", &look],
        &["render", &spark, "--out", &spark],
        &["atlas", &spark, "--out", &atlas],
    ] {
        assert!(!run(wrong).0, "{wrong:?}");
    }
}
