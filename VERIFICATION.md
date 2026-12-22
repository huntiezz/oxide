# Verification

The [native build](.github/workflows/build.yml) and [Workbench build](.github/workflows/workbench.yml) run on demand. Check the [run history](https://github.com/huntiezz/oxide/actions) for the exact commit, OS and outcome of each job. A successful build on one platform says nothing about a different architecture.

## Native release checks

The release pipeline uses a temporary home and a fresh extension profile. It verifies the platform-specific Node runtime, npm, npx, TypeScript completion and hover. It runs the JavaScript host tests, the standard Rust suite and additional integration tests against the staged runtime. The latter include completions and parameter hints in an unsaved file, switching between web languages, multi-root TypeScript imports and undo, hover, definition, extension snippets, document updates, saves and Quick Input.

The packaging step checks the architecture and executable headers. It extracts the archive into a new temporary directory and compares the included runtime files. The macOS step creates the icon set, signs the bundle ad hoc and verifies the signature after extraction.

To run the same checks from a fresh checkout, use the appropriate Rust host triple and binary path. For example, on a Linux x64 host with the native prerequisites installed:

```sh
host=x86_64-unknown-linux-gnu
cargo check --release --locked --all-targets --target "$host"
python3 -B release/check.py "$host" target/downloads
cargo build --frozen --release --target "$host"
python3 -B release/package.py "$host" "target/$host/release/oxide" \
  --runtime-cache target/downloads --output dist/Oxide-Linux-x64.tar.gz
```

See the [extension test guide](tests/extension-host.md) for additional upstream API and integration checks. The [compatibility build](compatibility/README.md) runs its own gallery, offline VSIX, privacy and two-launch profile tests in the separate upstream desktop.

## UI comparisons

The included [Aurora](examples/aurora) sample was opened in the native editor and Code – OSS 1.151.1 with the Material Icon Theme at 1440 × 900. Screenshots from the running applications were compared for the text grid, Explorer, minimap, tabs, breadcrumbs, Quick Open, Command Palette, theme chooser, Find and workspace search. The site's gallery uses native frames, exported as lossless WebP. Browser checks cover the hero, gallery, theme switcher, agent navigation and the platform picker at phone and desktop widths.

The comparisons target familiar geometry and interactions. The renderers have different glyph rasterizers and accessibility implementations. High-refresh settings control the animation scheduler. Timing on one CPU does not measure display refresh, end-to-end keyboard latency or the GPU on another device.

## Interpreting results

The tests use disposable files, local protocol peers and a small set of real tools. They cannot establish compatibility with every VS Code extension, user configuration, language server, OS font, display scale or hardware driver. Consult [PORT.md](PORT.md) for the division between the native editor and the optional desktop.

