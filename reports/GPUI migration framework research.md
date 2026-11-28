# Preserve companion behavior with official GPUI

> **Superseded dependency decision (2026-11-29):** The user selected GPUI Kit.
> The companion now targets `gpui-kit = "=0.11.0"` with defaults disabled and
> `component`, `assets`, and `x11` enabled. Kit owns the matching GPUI snapshot
> and component dependencies; no separate official GPUI dependency is used.
> Initialization uses `gpui_kit::application`, `init`, and `open_window`, which
> mounts Base Root automatically. GPUI Fast and JavaScript extensions remain
> disabled. The original research below is retained as historical rationale,
> not the current implementation prescription. The initial dependency unpack
> failed for insufficient C: space; after space was freed, compilation reached
> the companion and exposed two `window.blur(cx)` API adaptations, now applied.
> The locked debug build, all eight companion tests (four policy and four Kit
> headless layout/interaction checks), and Clippy for all companion targets with
> `-D warnings` now pass. The headless setup check first failed on a 540 px dialog
> overflowing the 520 px minimum window; height bounding and scrolling fixed it,
> including scroll reachability of the close control. Desktop acceptance and release
> validation are still outstanding; these checks do not establish full UI parity
> or a green root integration suite.

**Port the existing Rust egui companion to official `gpui = "=0.2.2"` plus `gpui-component = "=0.5.1"`, keeping the existing backend and Windows tray integration.** Component 0.5.1 explicitly depends on this GPUI release, making it a coherent published dependency pair rather than a mixture of incompatible framework snapshots. The migration should replace presentation and UI lifecycle management, not networking, backend commands, or security behavior. Windows hide-to-tray requires a small native adapter because GPUI's application-level hide and activate methods are no-ops in this release. Establish debug and release launch, hidden-window updates, tray restoration, and orderly shutdown before rewriting the full interface. This is a source-backed implementation decision, **not a verified build or feature-parity result**. ([Component manifest](https://docs.rs/crate/gpui-component/0.5.1/source/Cargo.toml); [Windows platform](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs))

## Pin one dependency family and avoid snapshot drift

Use exact version pins for both crates and commit the resolved lockfile. Request GPUI's `windows-manifest` feature; retain the existing `tray-icon`, `raw-window-handle 0.6`, `windows-sys`, application icon, and `winresource` build integration. Disabling default features on the direct GPUI dependency does **not** disable defaults enabled transitively by Component 0.5.1, so inspect Cargo's resolved feature graph rather than assuming a minimal build. ([GPUI manifest](https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml); [Component manifest](https://docs.rs/crate/gpui-component/0.5.1/source/Cargo.toml))

The newer Component 0.11.0 is not a drop-in upgrade: its dependency named `gpui` actually selects **`gpui-pre = "=0.3.14"`**, producing distinct Rust types from official GPUI 0.2.2. Its matching `gpui-kit` facade offers a coherent alternative, but choosing that ecosystem would change the decision to a snapshot-based framework and introduce different initialization and window-root APIs. Avoid mixing the families or following current Git-main examples for the pinned release. “Stable” registry classification does not promise API stability for these pre-1.0 crates. ([Newer Component manifest](https://docs.rs/crate/gpui-component/0.11.0/source/Cargo.toml); [Kit entry points](https://docs.rs/crate/gpui-kit/0.11.0/source/src/lib.rs))

## Replace polling renders without replacing the backend

Represent the dashboard as a persistent **`Entity<T>` implementing `Render`**, initialize `gpui_component::init(cx)`, and wrap the dashboard in Component's `Root` when opening its window. Keep UI selections, form entities, subscriptions, and tasks separate from the existing backend model. This confines the migration to a presentation adapter and preserves the established command/event boundary. Component 0.5.1 supplies standard dashboard controls, including buttons and inputs, without requiring custom text-entry infrastructure. ([Official hello-world](https://docs.rs/crate/gpui/0.2.2/source/examples/hello_world.rs); [Component setup](https://docs.rs/crate/gpui-component/0.5.1/source/README.md))

Bridge existing worker events into a retained foreground task, using either bounded periodic `try_recv()` drains or an async channel. Apply updates through the entity's context and call `cx.notify()` only when state changes. **Never block the UI thread on `std::mpsc::recv()` or tie worker/tray polling to rendered frames**: a hidden window must still process updates and restoration requests. Retain tasks and subscriptions for their intended lifetime; dropping a task cancels it. The channel/timer bridge is a proposed adaptation, not compiled crabfarm code. ([Context task API](https://docs.rs/crate/gpui/0.2.2/source/src/app/context.rs); [Executor](https://docs.rs/crate/gpui/0.2.2/source/src/executor.rs))

Use persistent `InputState` entities for forms and concrete `InputState::value()` when submitting a masked join code. Password masking is display protection, **not zeroizing secret storage**; avoid unnecessary copies and logs, and clear submitted input. Preserve explicit Light/Dark/System choices by applying appearance-observer updates only in System mode. Clipboard operations use GPUI's native `ClipboardItem` APIs; neither clipboard nor event delivery needs a new HTTP client. ([Input state](https://docs.rs/crate/gpui-component/0.5.1/source/src/input/state.rs); [Theme](https://docs.rs/crate/gpui-component/0.5.1/source/src/theme/mod.rs); [Clipboard APIs](https://docs.rs/crate/gpui/0.2.2/source/src/app.rs))

## Keep tray ownership and native window lifecycle explicit

Create and retain the tray icon and menus on GPUI's foreground thread, whose Windows event loop satisfies `tray-icon`'s message-loop requirement. Obtain the native HWND with **`HasWindowHandle::window_handle(window)`**, not GPUI's inherent `window.window_handle()`, which returns a framework handle. Install the existing minimize-to-tray subclass once on the owning thread, preserving normal message forwarding and cleanup at native destruction. ([Tray requirements](https://docs.rs/tray-icon/0.21.3/tray_icon/); [GPUI Window](https://docs.rs/crate/gpui/0.2.2/source/src/window.rs); [Subclass rules](https://learn.microsoft.com/en-us/windows/win32/api/commctrl/nf-commctrl-setwindowsubclass))

For ordinary close/minimize, call native `ShowWindow(hwnd, SW_HIDE)` and return `false` from `on_window_should_close` **only when the tray is available and Quit has not been requested**. Tray failure must leave a normal close path rather than strand an invisible process. Restore with `ShowWindow(hwnd, SW_RESTORE)` followed by `window.activate_window()`. Explicit Quit must execute existing backend shutdown before final application termination; do not add unconditional quit-on-window-close behavior. Keep HWND access restricted to a live window on its owning thread. ([Close callbacks](https://docs.rs/crate/gpui/0.2.2/source/src/app.rs); [Windows close dispatch](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/events.rs); [ShowWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow))

## Gate the rewrite on release and desktop acceptance

The pinned Windows backend uses **DirectX/HLSL**, not the Vulkan backend described by current Zed development documentation. Release/non-debug-assertions builds compile shaders with **Windows SDK `fxc.exe`**, whereas debug builds compile shaders at runtime. GPUI 0.2.2 searches `GPUI_FXC_PATH`, PATH, then a fixed SDK location; supply an override per process if necessary, without changing persistent environment settings. Verify GPUI's embedded manifest and crabfarm's existing executable icon together. ([DirectX implementation](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs); [Build script](https://docs.rs/crate/gpui/0.2.2/source/build.rs); [Manifest](https://docs.rs/crate/gpui/0.2.2/source/resources/windows/gpui.manifest.xml))

Before removing eframe, require a small launch spike on the repository's pinned toolchain in debug and release, followed by parity checks for existing screens and commands, keyboard/IME input, clipboard, theme switching, worker updates while hidden, minimize/close-to-tray, restoration, tray-unavailable fallback, and Quit shutdown. Full dependency compatibility, installed SDK/FXC availability, GPU/driver behavior, resource coexistence, accessibility, and hidden-window wakeups remain **unverified**. Treat those as acceptance gates, not inferred guarantees from published examples; full Zed editor setup requirements are not automatically requirements of this companion. ([Release tooling](https://docs.rs/crate/gpui/0.2.2/source/build.rs); [Zed Windows guidance](https://zed.dev/docs/development/windows))

## Conclusion

The critical migration boundary is not widget styling but application lifetime: backend work and tray interaction must continue independently of visible rendering. A narrow UI adapter with explicit task ownership and native lifecycle handling makes that boundary testable. If the initial desktop spike fails, resolve the concrete dependency, tooling, or lifecycle failure before expanding the rewrite; adopting a newer snapshot family should be a separate decision, not an accidental dependency upgrade.
