use openvfx::{
    definitions, encode_png, extract_recipe, presets, read_picture, read_png, recipe, render,
    sheet::{self, Atlas, Clip, Preview},
    Options,
};
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = r#"openvfx — render procedural effect graphs

  openvfx presets [id]                  List presets or print a recipe
  openvfx nodes [type]                  List node types or describe ports and parameters
  openvfx check <recipe.json|->         Validate an editable graph
  openvfx render <recipe.json|-> --out <image.png>
  openvfx measure <recipe.json|->       Report the levels of every frame, and what looks wrong
  openvfx preview <recipe.json|-> --out <image.png>
                                        Lay the frames over a picture, side by side
  openvfx atlas <shots.json|-> --out <image.png>
                                        Pack many effects into one trimmed picture
  openvfx extract <image.png>           Print the recipe embedded in a PNG
  openvfx compare <first.png> <second.png>  Compare all RGBA channels

Options of render, measure and preview
  --size N             Frame resolution (default 256, maximum 2048)
  --frames N           Frames in the clip. A sheet gets the grid they need
  --gray               Output grayscale

Render options
  --cols N --rows N    Sprite sheet grid (default 1 × 1). Without --frames, one frame a cell
  --frame I --frames N Render frame I from a sequence (zero-based)
  --square             Pack a rectangular sheet into a square
  --profile MODE       recipe (default) or builtin-ramps

Preview options
  --over FILE          PNG or JPEG to lay it over, such as a screenshot
  --at X,Y             The middle of the effect in that picture (default its middle)
  --cover N            Pixels of that picture the side of a frame covers (default --size)
  --tint COLOR         Read the effect as heat: dark, this color, white. Implies --gray
  --frame I            Only this frame
  --cell N --cols N    Side of each picture (default 256), and how many side by side

An atlas is described by JSON. recipe is <name>.json beside it unless given:
  {"width": 2048, "gray": false, "shots": {"spark": {"recipe": "spark.json", "size": 128, "frames": 14}}}
The report has each shot's box (left, top, width, height of the part of the frame that is kept) and at (where each
frame lies in the atlas).

Commands produce JSON. check and compare return 1 on validation errors or pixel differences.
Use - for recipe input from stdin. Set OPENVFX_LIBRARY to a directory with a preset index.json."#;
fn input(path: &str, limit: usize) -> Result<Vec<u8>, String> {
    let read: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(File::open(path).map_err(|e| format!("{path}: {e}"))?)
    };
    let mut bytes = Vec::new();
    read.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(format!("Input exceeds {} MiB.", limit / 1024 / 1024));
    }
    Ok(bytes)
}
fn read_recipe(path: &str) -> Result<Value, Value> {
    let data =
        input(path, 16 * 1024 * 1024).map_err(|e| json!({"code":"read_error","message":e}))?;
    let text = std::str::from_utf8(&data)
        .map_err(|e| json!({"code":"invalid_json","message":e.to_string()}))?;
    recipe::parse(text).map_err(|e| json!({"code":"invalid_json","message":e}))
}
fn output(path: &Path, png: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut file = builder.tempfile_in(dir).map_err(|e| e.to_string())?;
    file.write_all(png).map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
/// What stands after a command. Every command names the options it knows.
#[derive(Default)]
struct Asked<'a> {
    source: &'a str,
    values: Vec<(&'a str, &'a str)>,
}
impl<'a> Asked<'a> {
    fn read(args: &'a [String], switches: &[&str], options: &[&str]) -> Result<Self, String> {
        let mut asked = Self::default();
        let mut iter = args.iter().map(String::as_str);
        while let Some(arg) = iter.next() {
            if switches.contains(&arg) {
                asked.values.push((arg, ""));
            } else if options.contains(&arg) {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("{arg} requires a value."))?;
                asked.values.push((arg, value));
            } else if arg != "-" && arg.starts_with('-') {
                return Err(format!("Unknown option: {arg}"));
            } else if !asked.source.is_empty() {
                return Err("Expected one input.".into());
            } else {
                asked.source = arg;
            }
        }
        if asked.source.is_empty() {
            return Err("Expected a JSON filename or -.".into());
        }
        Ok(asked)
    }
    fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    fn get(&self, name: &str) -> Option<&'a str> {
        let found = self.values.iter().rev().find(|(key, _)| *key == name);
        found.map(|(_, value)| *value)
    }
    fn whole(&self, name: &str) -> Result<Option<usize>, String> {
        self.get(name)
            .map(|v| {
                Some(v)
                    .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| format!("{name} requires a nonnegative integer."))
            })
            .transpose()
    }
    fn number(&self, name: &str) -> Result<Option<f64>, String> {
        self.get(name).map(|v| number(name, v)).transpose()
    }
    /// The file to write. It is never the file that is read.
    fn out(&self) -> Result<&'a str, String> {
        let dest = self
            .get("--out")
            .filter(|s| !s.is_empty())
            .ok_or("Supply --out <file.png>.")?;
        let real = |path| fs::canonicalize(path).ok();
        if self.source != "-"
            && (Path::new(self.source) == Path::new(dest)
                || real(self.source)
                    .zip(real(dest))
                    .is_some_and(|(a, b)| a == b))
        {
            return Err("Choose a separate PNG output path.".into());
        }
        Ok(dest)
    }
    fn json(&self) -> Result<Value, String> {
        read_recipe(self.source).map_err(|e| e["message"].as_str().unwrap().to_owned())
    }
    fn clip(&self) -> Result<Clip, String> {
        Clip::render(
            &self.json()?,
            self.whole("--size")?.unwrap_or(256),
            self.whole("--frames")?.unwrap_or(1),
            self.has("--gray") || self.has("--tint"),
            "recipe",
        )
    }
}
fn number(name: &str, value: &str) -> Result<f64, String> {
    value
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
        .ok_or_else(|| format!("{name} requires a number."))
}
fn render_command(args: &[String]) -> Result<Value, String> {
    let asked = Asked::read(
        args,
        &["--gray", "--square"],
        &[
            "--out",
            "--profile",
            "--size",
            "--cols",
            "--rows",
            "--frame",
            "--frames",
        ],
    )?;
    let dest = asked.out()?;
    let profile = asked.get("--profile").unwrap_or("recipe");
    let (frame, frames) = (asked.whole("--frame")?, asked.whole("--frames")?);
    let (cols, rows) = (asked.whole("--cols")?, asked.whole("--rows")?);
    let (cols, rows) = match frames {
        Some(n) if frame.is_none() => sheet::grid(n, cols, rows),
        _ => (cols.unwrap_or(1), rows.unwrap_or(1)),
    };
    let opts = Options {
        size: asked.whole("--size")?.unwrap_or(256),
        cols,
        rows,
        frame,
        frames,
        gray: asked.has("--gray"),
        square: asked.has("--square"),
        dilate: profile != "builtin-ramps",
    };
    let graph = asked.json()?;
    let result = render(&graph, &opts, profile)?;
    let png = encode_png(&result, &graph, &opts, profile)?;
    output(Path::new(dest), &png)?;
    Ok(json!({"out":dest,"width":result.width,"height":result.height,"warnings":result.warnings}))
}
fn atlas_command(args: &[String]) -> Result<Value, String> {
    let asked = Asked::read(args, &[], &["--out"])?;
    let dest = asked.out()?;
    let folder = Path::new(asked.source).parent().unwrap_or(Path::new(""));
    let atlas = Atlas::pack(&asked.json()?, |file| {
        let path = folder.join(file);
        read_recipe(&path.to_string_lossy()).map_err(|e| e["message"].as_str().unwrap().to_owned())
    })?;
    output(Path::new(dest), &atlas.encode_png()?)?;
    Ok(
        json!({"out":dest,"width":atlas.width,"height":atlas.height,"shots":atlas.shots,"warnings":atlas.warnings}),
    )
}
fn preview_command(args: &[String]) -> Result<Value, String> {
    let asked = Asked::read(
        args,
        &["--gray"],
        &[
            "--out", "--size", "--frame", "--frames", "--cols", "--over", "--at", "--cover",
            "--tint", "--cell",
        ],
    )?;
    let dest = asked.out()?;
    let over = asked
        .get("--over")
        .map(|path| {
            if path == dest {
                return Err("Choose a separate PNG output path.".to_owned());
            }
            read_picture(&input(path, 160 * 1024 * 1024)?).map_err(|e| format!("{path}: {e}"))
        })
        .transpose()?;
    let at = asked
        .get("--at")
        .map(|v| {
            let (x, y) = v.split_once(',').ok_or("--at requires X,Y.")?;
            Ok::<_, String>((number("--at", x)?, number("--at", y)?))
        })
        .transpose()?;
    let tint = asked
        .get("--tint")
        .map(|v| {
            let hex = v.strip_prefix('#').unwrap_or(v);
            u32::from_str_radix(hex, 16)
                .ok()
                .filter(|_| hex.len() == 6)
                .map(|n| [16, 8, 0].map(|shift| f64::from(n >> shift & 255) / 255.))
                .ok_or("--tint requires a color like #ff8a1c.")
        })
        .transpose()?;
    let clip = asked.clip()?;
    let preview = Preview {
        over: over.as_ref(),
        at,
        cover: asked
            .number("--cover")?
            .unwrap_or(asked.whole("--size")?.unwrap_or(256) as f64),
        tint,
        frame: asked.whole("--frame")?,
        cell: asked.whole("--cell")?.unwrap_or(256),
        cols: asked.whole("--cols")?,
    };
    let (width, height, pixels) = preview.draw(&clip)?;
    output(
        Path::new(dest),
        &sheet::plain_png(width, height, 3, &pixels)?,
    )?;
    let mut report = clip.measure();
    let warnings = report["warnings"].take();
    Ok(json!({"out":dest,"width":width,"height":height,"warnings":warnings}))
}
fn measure_command(args: &[String]) -> Result<Value, String> {
    Ok(Asked::read(args, &["--gray"], &["--size", "--frames"])?
        .clip()?
        .measure())
}
fn run(args: &[String]) -> Result<(Value, bool), String> {
    let (command, rest) = args.split_first().ok_or("Expected a command.")?;
    Ok(match command.as_str() {
        "presets" if rest.is_empty() => (presets::list()?, true),
        "presets" if rest.len() == 1 => (presets::load(&rest[0])?, true),
        "nodes" if rest.is_empty() => (
            definitions()
                .as_array()
                .unwrap()
                .iter()
                .map(|d| json!({"type":d["type"],"label":d["label"],"about":d["about"]}))
                .collect(),
            true,
        ),
        "nodes" if rest.len() == 1 => (
            definitions()
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["type"] == rest[0])
                .cloned()
                .ok_or_else(|| format!("Unknown node: {}", rest[0]))?,
            true,
        ),
        "check" if rest.len() == 1 => {
            let result = match read_recipe(&rest[0]) {
                Ok(g) => recipe::validate(&g),
                Err(e) => json!({"ok":false,"errors":[e],"warnings":[]}),
            };
            let ok = result["ok"] == true;
            (result, ok)
        }
        "render" => (render_command(rest)?, true),
        "measure" => (measure_command(rest)?, true),
        "preview" => (preview_command(rest)?, true),
        "atlas" => (atlas_command(rest)?, true),
        "extract" if rest.len() == 1 => {
            (extract_recipe(&input(&rest[0], 160 * 1024 * 1024)?)?, true)
        }
        "compare" if rest.len() == 2 => {
            let (aw, ah, a) = read_png(&input(&rest[0], 160 * 1024 * 1024)?)?;
            let (bw, bh, b) = read_png(&input(&rest[1], 160 * 1024 * 1024)?)?;
            let differences = ((aw, ah) == (bw, bh)).then(|| {
                a.chunks_exact(4)
                    .zip(b.chunks_exact(4))
                    .filter(|(a, b)| a != b)
                    .count()
            });
            let exact = differences == Some(0);
            (
                json!({"exact":exact,"dimensions":[[aw,ah],[bw,bh]],"differentPixels":differences}),
                exact,
            )
        }
        _ => {
            return Err(format!(
                "Invalid command or arguments: {command}. Run openvfx --help."
            ))
        }
    })
}
fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if matches!(args[0].as_str(), "--version" | "-V") {
        println!("openvfx {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok((value, ok)) => {
            let mut stdout = io::stdout().lock();
            if let Err(e) = writeln!(stdout, "{}", serde_json::to_string_pretty(&value).unwrap()) {
                if e.kind() != io::ErrorKind::BrokenPipe {
                    return ExitCode::FAILURE;
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
