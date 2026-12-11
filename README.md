# OpenVFX

OpenVFX is a Rust command-line tool that renders JSON effect graphs to PNG textures and sprite sheets. It includes 11 presets and a catalog of 55 node types. Agents can pass recipes on standard input and read JSON results from standard output.

## Install

From the repository root, use Rust 1.95 or later to build and install the CLI.

```sh
cargo install --locked --path .
openvfx --version
```

For a standalone binary, run `cargo build --release --locked`. Copy `target/release/openvfx` (or `openvfx.exe` on Windows) to a machine with the same operating system and CPU architecture. The binary includes the renderer and presets and runs on its own.

## Render a recipe

```sh
openvfx presets
openvfx presets corona > effect.json
openvfx nodes shape
openvfx check effect.json
openvfx render effect.json --size 128 --cols 4 --rows 4 --out effect.png
```

This renders 16 frames of 128 × 128 pixels into a 512 × 512 sprite sheet. Edit the recipe and rerun the last two commands to try a different effect. Recipes support `//` line comments.

`check` returns `ok`, `errors`, and `warnings`. A successful `render` returns `out`, `width`, `height`, and `warnings`. Validation and rendering errors return exit code 1.

```sh
openvfx presets corona | openvfx render - --size 256 --out corona.png
openvfx render effect.json --size 128 --frame 3 --frames 16 --out frame.png
openvfx extract effect.png > recovered.json
openvfx compare effect.png reference.png
```

Frame indices start at zero. `extract` reads the editable recipe embedded in an exported PNG. `compare` checks image dimensions and every RGBA channel, including RGB values in fully transparent pixels. It exits with code 0 for an exact match and 1 for a difference. Run `openvfx --help` for grayscale export, square sheets, and other options.

## Use in another project

To use OpenVFX as a Rust development dependency, set `REV` to the Git commit you want to pin and run the following command. Call `openvfx::render` and `openvfx::encode_png` to render multiple images in the same process.

```sh
cargo add --dev --git https://github.com/maketh-labs/open-vfx.git --rev "$REV" openvfx
```

An npm project can install the same revision as a dev dependency. The install script uses Cargo to build the native CLI on the host, so installation requires the Rust toolchain and enabled npm lifecycle scripts.

```sh
npm install --save-dev "git+https://github.com/maketh-labs/open-vfx.git#$REV"
npm exec -- openvfx presets corona > effect.json
npm exec -- openvfx render effect.json --size 128 --out effect.png
```

To use your own preset catalog, set `OPENVFX_LIBRARY` to a directory containing `index.json` and one `<id>.json` recipe per preset. See the [built-in preset index](assets/presets/index.json) for the format.

## Verify the renderer

```sh
cargo test --locked --release
```

The tests compare rendered pixels against reference fixtures and check that exported PNGs contain the original recipes.

To compare additional images, set `OPENVFX_REFERENCE_MANIFEST` to a JSON manifest and run the external pixel test. Each entry in the manifest array specifies `id`, `path` (recipe), `file` (raw RGBA8 reference), `size` (frame size), `cols`, `rows`, `width`, and `height`. Relative paths are resolved from the manifest's directory.

```sh
OPENVFX_REFERENCE_MANIFEST=/path/to/cases.json cargo test --release --locked --test render external_pixels -- --ignored --nocapture
```
