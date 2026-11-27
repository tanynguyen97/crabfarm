# crabfarm native desktop companion

An optional **Rust-only UI** using egui/eframe. There is no HTML, CSS, JavaScript,
Tauri, browser engine, WebView2, npm dependency, or frontend build step. The CLI
and daemon do not depend on the GUI toolkit.

## Run

From the repository root, with the pinned Rust toolchain:

```sh
cargo build
cargo run --manifest-path ui/Cargo.toml
```

The app draws a native desktop window through eframe's OpenGL renderer. Linux
builds need the usual native windowing/OpenGL development dependencies for
eframe (X11/Wayland), not WebKitGTK. Windows does not require WebView2.

Put `crabfarm-ui` beside `crabfarmd` to use the node-start and sign-in startup
controls. Both manifests inherit the same machine-local target directory when
configured, so development binaries are normally already side by side. Release
installers do not yet include the companion.

### Development build location on the owner Windows PC

The machine-local `.cargo/config.toml` selects
`O:\CodingCache\cargo-target\crabfarm-selfhost` for this checkout and its
worktrees. Use that configured directory consistently; do not override it with
`--target-dir` just to work around a running UI's executable lock. Exit the UI
before rebuilding it instead.

The executable to open or use for shortcuts is:

```text
O:\CodingCache\cargo-target\crabfarm-selfhost\debug\crabfarm-ui.exe
```

The separate `cargo-target\crabfarm` directory contains farm runtime and compiler
wrapper binaries; it is not the companion's development build location. Other
machines should use their own machine-local Cargo configuration.

## Scope

- Overview: readiness, available remote capacity, one attention indicator.
- Machines: peer status, host compatibility, serving slots, toolchains/targets.
- Activity: aggregate node counters and reasons for local work, not build history.
- Cache: on-demand local usage, live hits, confirmed local cache clearing.
- Diagnostics: existing Doctor checks, explicitly triggered.
- Settings: read-only capacity/configuration, explicit startup enable/disable,
  light/dark/system theme controls.
- Setup: create/join, CA-holder invitations with a user-entered reachable address.
- Node controls: explicit start/stop and authenticated shutdown.
- Windows: closing or minimizing hides the app to a tray icon; its menu reopens
  or quits it. If the tray cannot be created, both buttons behave normally.
  On macOS/Linux closing exits normally; tray support there is not implemented.
  Exiting never stops the independent node.

Identity setup does not start a node or install startup entries automatically.
Project enablement, advanced configuration, Doctor repairs and diagnostic export
remain in the CLI. The UI has no remote administration API.

Blocking operations run in one background worker, not on the render thread.
Status refreshes every three seconds while focused. Credentials stay in Rust;
join codes are concealed, never logged and cleared on submission or dialog
closure. Generated codes expire from the UI after ten minutes. Code buffers use
zeroize on clearing/drop. Explicit copying places the code on the OS clipboard;
the app does not clear or overwrite the user's clipboard afterwards.

## Checks

The tray/window icon has a small-size crab source at `ui/icons/tray.svg`.
Its checked-in 32×32 RGBA bitmap is embedded directly by the Rust app. Regenerate
it with ImageMagick after editing the source:

```sh
magick -background none ui/icons/tray.svg -resize 32x32 -depth 8 rgba:ui/icons/tray.rgba
magick -background none -density 768 ui/icons/tray.svg -define icon:auto-resize=256,128,64,48,32,16 ui/icons/tray.ico
```

Windows builds embed `tray.ico` as the executable's Explorer/shortcut icon through
`build.rs`. Regenerate both icon files when changing the artwork.

```sh
cargo test --manifest-path ui/Cargo.toml
cargo clippy --manifest-path ui/Cargo.toml --all-targets -- -D warnings
```

The UI policy tests check stale/offline/refusing/incompatible/failing capacity,
empty farms and overcommitted slot reports. No node is started or farm joined
by launching these tests or merely opening the UI.
