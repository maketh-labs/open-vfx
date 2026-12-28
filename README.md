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

Without `--frames`, a sheet has one frame in every cell. With it, a clip of any length gets the grid it needs: `--frames 14` renders 14 frames into a 4 × 4 sheet and leaves the last two cells empty. Frames render in parallel, one worker for each processor, and what does not change from frame to frame is drawn once.

`openvfx nodes <type>` says what a node does and what each of its parameters means, with units and what 0 stands for.

`check` returns `ok`, `errors`, and `warnings`. A successful `render` returns `out`, `width`, `height`, and `warnings`. Validation and rendering errors return exit code 1.

```sh
openvfx presets corona | openvfx render - --size 256 --out corona.png
openvfx render effect.json --size 128 --frame 3 --frames 16 --out frame.png
openvfx extract effect.png > recovered.json
openvfx compare effect.png reference.png
```

Frame indices start at zero. `extract` reads the editable recipe embedded in an exported PNG. `compare` checks image dimensions and every RGBA channel, including RGB values in fully transparent pixels. It exits with code 0 for an exact match and 1 for a difference. Run `openvfx --help` for grayscale export, square sheets, and other options.

## Judge an effect where it will play

An effect is made to be seen over something else and in motion. `preview` lays its frames over a picture, side by side, so that one image shows both.

```sh
openvfx preview effect.json --size 224 --frames 12 --over screenshot.jpg --at 640,382 --cover 560 --out look.png
```

`--at` is the middle of the effect in the screenshot and `--cover` the number of its pixels that the side of a frame covers. For effects that a game stores as grayscale and colors in a shader, `--tint '#e04bff'` reads the effect as heat: dark, that color, white.

`measure` reports the peak, the mean and the edge level of every frame and how much changes to the next one, all from 0 to 1. Its warnings name what an eye would find: content that the edge of the frame cuts off, a loop whose end jumps to its start, a clip that ends before its last frame is empty.

```sh
openvfx measure effect.json --size 128 --frames 14
```

## Pack effects into an atlas

`atlas` renders many effects into one picture. Every effect is cut to the one box that all of its frames fit in, which for a typical burst is about half of the frame.

```json
{
  "width": 2048,
  "gray": true,
  "shots": {
    "burst": { "recipe": "burst.json", "size": 256, "frames": 20 },
    "ring": { "size": 160, "frames": 16 }
  }
}
```

```sh
openvfx atlas shots.json --out atlas.png > atlas.json
```

Recipes are looked up beside the JSON file, by default as `<name>.json`. The report lists for each shot the size of the whole frame (`width`, `height`), `frames`, `loop`, the part of the frame that is kept (`box`: left, top, width, height), and where each frame lies in the atlas (`at`). To draw a frame at its full size, offset it by the left and top of its box. With `gray`, the atlas is a PNG of one channel. `quiet` (default 2) is the level, from 0 to 255, up to which a pixel counts as empty.

## Use in another project

To use OpenVFX as a Rust development dependency, set `REV` to the Git commit you want to pin and run the following command. Call `openvfx::render` and `openvfx::encode_png` to render multiple images in the same process, and `openvfx::sheet` for clips, atlases and previews.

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

## Release

`scripts/release.sh` builds the archives for macOS, Linux and Windows on a Mac and writes them with their checksums to `target/dist`. It needs the Rust targets it names and a MinGW linker for Windows. It does not tag or upload anything.

## Verify the renderer

```sh
cargo test --locked --release
```

The tests compare rendered pixels against reference fixtures and check that exported PNGs contain the original recipes.

To compare additional images, set `OPENVFX_REFERENCE_MANIFEST` to a JSON manifest and run the external pixel test. Each entry in the manifest array specifies `id`, `path` (recipe), `file` (raw RGBA8 reference), `size` (frame size), `cols`, `rows`, `width`, and `height`. Relative paths are resolved from the manifest's directory.

```sh
OPENVFX_REFERENCE_MANIFEST=/path/to/cases.json cargo test --release --locked --test render external_pixels -- --ignored --nocapture
```
