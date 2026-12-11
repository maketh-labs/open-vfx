use openvfx::{
    definitions, encode_png, extract_recipe, presets, read_png, recipe, render, Options,
};
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "openvfx — render procedural effect graphs

  openvfx presets [id]                  List presets or print a recipe
  openvfx nodes [type]                  List node types or describe ports and parameters
  openvfx check <recipe.json|->         Validate an editable graph
  openvfx render <recipe.json|-> --out <image.png>
  openvfx extract <image.png>           Print the recipe embedded in a PNG
  openvfx compare <first.png> <second.png>  Compare all RGBA channels

Render options
  --size N             Frame resolution (default 256, maximum 2048)
  --cols N --rows N    Sprite sheet grid (default 1 × 1)
  --frame I --frames N Render frame I from a sequence (zero-based)
  --gray               Output grayscale
  --square             Pack a rectangular sheet into a square
  --profile MODE       recipe (default) or builtin-ramps

Commands produce JSON. check and compare return 1 on validation errors or pixel differences.
Use - for recipe input from stdin. Set OPENVFX_LIBRARY to a directory with a preset index.json.";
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
fn render_command(args: &[String]) -> Result<Value, String> {
    let mut opts = Options::default();
    let (mut source, mut dest, mut profile) = (None, None, "recipe");
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg {
            "--gray" => opts.gray = true,
            "--square" => opts.square = true,
            "--out" => dest = Some(iter.next().ok_or("--out requires an output filename.")?),
            "--profile" => profile = iter.next().ok_or("--profile requires a profile name.")?,
            "--size" | "--cols" | "--rows" | "--frame" | "--frames" => {
                let v = iter
                    .next()
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(|| format!("{arg} requires a nonnegative integer."))?;
                match arg {
                    "--size" => opts.size = v,
                    "--cols" => opts.cols = v,
                    "--rows" => opts.rows = v,
                    "--frame" => opts.frame = Some(v),
                    _ => opts.frames = Some(v),
                }
            }
            _ if arg != "-" && arg.starts_with('-') => {
                return Err(format!("Unknown option: {arg}"))
            }
            _ if source.replace(arg).is_some() => return Err("Expected one recipe input.".into()),
            _ => (),
        }
    }
    let (source, dest) = (
        source.ok_or("Expected a recipe filename or -.")?,
        dest.filter(|s| !s.is_empty())
            .ok_or("Supply --out <file.png>.")?,
    );
    if source != "-"
        && (Path::new(source) == Path::new(dest)
            || fs::canonicalize(source)
                .ok()
                .zip(fs::canonicalize(dest).ok())
                .is_some_and(|(a, b)| a == b))
    {
        return Err("Choose a separate PNG output path.".into());
    }
    let graph = read_recipe(source).map_err(|e| e["message"].as_str().unwrap().to_owned())?;
    opts.dilate = profile != "builtin-ramps";
    let result = render(&graph, &opts, profile)?;
    let png = encode_png(&result, &graph, &opts, profile)?;
    output(Path::new(dest), &png)?;
    Ok(json!({"out":dest,"width":result.width,"height":result.height,"warnings":result.warnings}))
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
                .map(|d| json!({"type":d["type"],"label":d["label"]}))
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
