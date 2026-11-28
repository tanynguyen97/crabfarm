# GPUI framework migration research (Windows; checked 2026-11-28)

## Which dependency family should crabfarm use?

### Takeaway
Recommended lowest-risk starting point for an **official published Zed GPUI** migration: exact-pin `gpui = "=0.2.2"` and `gpui-component = "=0.5.1"`. Latest GPUI Component is **0.11.0**, but it uses a different GPUI snapshot package; do not combine it with `gpui 0.2.2`. Choose one family before implementing.

### Cited Findings
- Crates.io currently reports stable/non-prerelease `gpui 0.2.2`, `gpui-component 0.11.0`, `gpui-kit 0.11.0`, and `gpui-pre 0.3.14`. “Stable” here is the registry version classification, not an API-stability guarantee for these pre-1.0 crates. — [GPUI registry](https://crates.io/api/v1/crates/gpui); [Component registry](https://crates.io/api/v1/crates/gpui-component); [Kit registry](https://crates.io/api/v1/crates/gpui-kit); [snapshot registry](https://crates.io/api/v1/crates/gpui-pre)
- Published Component **0.5.1** explicitly depends on `gpui 0.2.2`; its shipped README shows precisely this pairing. It provides the required buttons, inputs, theme, tabs, tables, etc. — [published manifest](https://docs.rs/crate/gpui-component/0.5.1/source/Cargo.toml); [README](https://docs.rs/crate/gpui-component/0.5.1/source/README.md)
- Published Component **0.11.0** normalizes its `gpui` dependency to `package = "gpui-pre", version = "=0.3.14"`, and uses `gpui-base`/`gpui-kit-assets 0.11.0`. This creates distinct Rust types from official registry GPUI. — [published manifest](https://docs.rs/crate/gpui-component/0.11.0/source/Cargo.toml)
- Latest Kit is the upstream component project's preferred facade: `use gpui_kit::*`, `gpui_kit::application()`, `gpui_kit::init(cx)`, `gpui_kit::open_window(...)`. It pins the matching snapshot/platform family. Snapshot 0.3.14 identifies Zed revision `f126950f9d3b62666f97437ae5d4ccac2272c4db`; its metadata repository is Zed, but this is not the official `gpui` crates.io release. — [Kit source](https://docs.rs/crate/gpui-kit/0.11.0/source/src/lib.rs); [platform snapshot metadata](https://docs.rs/crate/gpui-pre-platform/0.3.14/source/Cargo.toml)

**Recommended conservative manifest (retain existing backend dependencies):**
```toml
gpui = { version = "=0.2.2", default-features = false, features = ["windows-manifest"] }
gpui-component = { version = "=0.5.1", default-features = false }
# Component itself enables gpui's defaults; Cargo feature unification means
# default-features=false above does not remove features enabled transitively.

[target.'cfg(windows)'.dependencies]
raw-window-handle = "0.6"
tray-icon = "0.21" # keep existing lockfile selection
windows-sys = { version = "0.61", features = [
  "Win32_Foundation", "Win32_UI_Shell", "Win32_UI_WindowsAndMessaging"
] }
```
Pairing and features are from the [0.5.1 manifest](https://docs.rs/crate/gpui-component/0.5.1/source/Cargo.toml) and [0.2.2 manifest](https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml). Keep existing `winresource` and application icon build script; remove eframe only during implementation.

**Alternative if newest component functionality is wanted:**
```toml
gpui-kit = { version = "=0.11.0", default-features = false, features = ["component", "assets"] }
```
Do **not** add official `gpui` alongside it. Kit defaults also include `x11`; the explicit features avoid requesting that backend for a Windows-only build. Platform selects Windows and enables the GPUI Windows manifest transitively. Do not enable optional `gpui-fast`, speech, syntax highlighting, tree-sitter languages, or JS shell for this dashboard. — [Kit manifest](https://docs.rs/crate/gpui-kit/0.11.0/source/Cargo.toml); [platform manifest](https://docs.rs/crate/gpui-pre-platform/0.3.14/source/Cargo.toml)

### Inferences
- Conservative family minimizes migration complexity and stays on official published GPUI; latest Kit is reasonable if the parent agent explicitly chooses the newer snapshot ecosystem. Both have the needed primitives. Commit the lockfile and avoid floating Git `main`.
- `ui/src/backend.rs` worker/mpsc architecture need not become HTTP or a new runtime. Keep network/security behavior untouched.

### Gaps
- Neither registry family declares `rust_version` in the checked registry metadata. Rust 1.100 is newer than the edition-2024 baseline, but full dependency resolution/build compatibility was **not compiled or verified** in this research. Verify on the pinned toolchain before a broad UI rewrite.

## What are the exact launch, render, input, theme, async, and clipboard APIs?

### Takeaway
GPUI uses persistent `Entity<T>` state with `Render`, rather than eframe's polling `update`. Initialize the component library, mount the required Root, keep subscriptions/tasks alive, and call `cx.notify()` after applying worker events.

### Cited Findings
**Official GPUI 0.2.2 + Component 0.5.1 launch/render:** the following combines the official hello-world and the shipped component Root pattern. — [hello-world](https://docs.rs/crate/gpui/0.2.2/source/examples/hello_world.rs); [component example](https://docs.rs/crate/gpui-component/0.5.1/source/README.md)
```rust
use gpui::{prelude::*, *};
use gpui_component::{button::*, Root};

struct Dashboard;
impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().size_full()
            .child("crabfarm")
            .child(Button::new("start").primary().label("Start"))
    }
}
fn main() {
    Application::new().run(|cx: &mut App| {
        gpui_component::init(cx);
        let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
        cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        }, |window, cx| {
            let view = cx.new(|_| Dashboard);
            cx.new(|cx| Root::new(view, window, cx))
        }).expect("open dashboard");
        cx.activate(true); // on Windows prefer window.activate_window() for restoration
    });
}
```

**Latest Kit 0.11.0 launch differs:** `Application::new()` is no longer the platform entry point; use the facade. `open_window` returns **`Result<(AnyWindowHandle, Entity<V>)>`**, and automatically wraps content in **Base Root**; do not wrap a second Component Root. — [Kit source](https://docs.rs/crate/gpui-kit/0.11.0/source/src/lib.rs)
```rust
use gpui_kit::{component::button::*, *};
// same Dashboard/Render body, with Kit imports rather than gpui imports
gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .run(|cx| {
        gpui_kit::init(cx);
        let (window_handle, dashboard_entity) =
            gpui_kit::open_window(WindowOptions::default(), cx,
                |_, cx| cx.new(|_| Dashboard)).expect("open dashboard");
        // retain window_handle/dashboard_entity in application ownership as needed
    });
```
Assets are bundled Lucide SVGs; supplying the asset source is explicit. Latest facade's asset usage is documented in the [published README](https://docs.rs/crate/gpui-component/0.11.0/source/README.md).

**Single-line / masked input:** in conservative family import `gpui_component::input::{Input, InputState, InputEvent}`; latest family imports `gpui_kit::component::input::{Input, InputState, InputEvent}`. Both support the following shape. — [0.5.1 InputState](https://docs.rs/crate/gpui-component/0.5.1/source/src/input/state.rs); [0.11 base state](https://docs.rs/crate/gpui-base/0.11.0/source/src/input/base/state.rs); [latest Input](https://docs.rs/crate/gpui-component/0.11.0/source/src/input/input.rs)
```rust
// In a constructor receiving window and Context<Self>:
let join_code = cx.new(|cx| InputState::new(window, cx)
    .placeholder("Join code").masked(true));
let subscription = cx.subscribe_in(&join_code, window,
    |this, input, event, window, cx| {
        if matches!(event, InputEvent::Change) {
            // input.read(cx).value() returns real text, including when password-masked.
            // Only read on submit if possible; do not mirror/log secrets on each change.
            cx.notify();
        }
    });
// Store Entity<InputState> and Subscription in the view.
// In render:
Input::new(&self.join_code)
// Change existing input:
self.join_code.update(cx, |input, cx| input.set_value("", window, cx));
```
- `masked(true)` is password display masking, not secure storage/zeroization. `value()` materializes a `SharedString`; latest `AnyInputState::value(cx)` intentionally returns a presentation-masked value, unlike concrete `InputState::value()`. Use the concrete state for submitted join codes. Latest `InputEvent::PressEnter` has `{ secondary, shift }`; 0.5.1 has only `{ secondary }`, so match `{ .. }` if sharing code. — [latest state wrapper](https://docs.rs/crate/gpui-component/0.11.0/source/src/input/state.rs); [base engine](https://docs.rs/crate/gpui-base/0.11.0/source/src/input/base/state.rs); [older state](https://docs.rs/crate/gpui-component/0.5.1/source/src/input/state.rs)
- Themes in both families: `Theme::sync_system_appearance(Some(window), cx)`, `Theme::change(ThemeMode::Dark, Some(window), cx)`, and semantic colors through `ActiveTheme`/`cx.theme()`. Observe appearance changes with `window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))`; retain/detach its Subscription. Apply this callback only in the app's System mode, otherwise it will override the chosen Light/Dark mode. Latest `Theme::update(cx, |theme| ...)` synchronizes base tokens and refreshes all windows. — [older theme](https://docs.rs/crate/gpui-component/0.5.1/source/src/theme/mod.rs); [latest theme](https://docs.rs/crate/gpui-component/0.11.0/source/src/theme/mod.rs); [Window observer](https://docs.rs/crate/gpui/0.2.2/source/src/window.rs)

**Worker updates without blocking UI:** `Context::spawn` supplies `WeakEntity<Self>` and `&mut AsyncApp`; spawned Tasks must be held or detached. `background_executor().spawn` requires a Send future; UI entities must be updated on the foreground via async context. This API shape exists in both families. — [0.2.2 Context](https://docs.rs/crate/gpui/0.2.2/source/src/app/context.rs); [latest Context](https://docs.rs/crate/gpui-pre/0.3.14/source/src/app/context.rs); [executor](https://docs.rs/crate/gpui/0.2.2/source/src/executor.rs)
```rust
// Keep std::sync::mpsc receiver and existing worker; bounded periodic drain.
let executor = cx.background_executor().clone();
let task = cx.spawn(async move |this, cx| {
    loop {
        executor.timer(std::time::Duration::from_millis(100)).await;
        if this.update(cx, |this, cx| {
            // bounded try_recv loop over this.worker_events; apply Model changes
            // notify only when something changed
            cx.notify();
        }).is_err() { break; }
    }
});
// Store task: Task<()> in the entity (drop cancels); don't use on_next_frame
// for worker/tray polling because a hidden window may not render frames.
```
This is an adaptation pattern, not a compiled crabfarm patch. For event-driven wakeups, bridge worker/tray events into an async channel and await `recv()` in the foreground task instead of polling. Never call blocking `std::mpsc::recv` on GPUI's UI thread.

- Clipboard API: `cx.write_to_clipboard(ClipboardItem::new_string(text))`; `cx.read_from_clipboard() -> Option<ClipboardItem>`, then `item.text()`. No HTTP client needed for clipboard, channels, or app launch. — [App clipboard](https://docs.rs/crate/gpui/0.2.2/source/src/app.rs); [ClipboardItem](https://docs.rs/crate/gpui/0.2.2/source/src/platform.rs)

### Inferences
- Store UI-only selections/forms/entities separately from the existing backend model; keep backend commands/events as the boundary. Timer/async channel tasks continue even when rendering is suspended.
- Do not treat masked input as a replacement for the project's secret-handling policy; minimize allocations and clear state after use, while acknowledging library text buffers are not zeroizing.

### Gaps
- Examples were inspected against published sources but not compiled in crabfarm. Full IME, screen-reader, clipboard policy, and hidden-window wakeup behavior need Windows acceptance tests.

## How do tray lifecycle and Windows resources/build constraints work?

### Takeaway
Retain `tray-icon`, `raw-window-handle 0.6`, and the small `windows-sys` HWND adapter. **GPUI `App::hide()` is a Windows no-op in both checked release families**; hide-to-tray must call native `ShowWindow(hwnd, SW_HIDE)` and veto close. Test release builds early because HLSL shader compilation needs Windows SDK `fxc.exe`.

### Cited Findings
- `Window` implements `HasWindowHandle`; the inherent `window.window_handle()` returns GPUI `AnyWindowHandle`, **not** the raw HWND. Use `HasWindowHandle::window_handle(window)` explicitly, inspect `RawWindowHandle::Win32(handle)`, then `handle.hwnd.get() as windows_sys::Win32::Foundation::HWND`. Existing `minimize_to_tray::install(&impl HasWindowHandle)` is reusable when passed the actual GPUI Window on its owning thread. — [GPUI Window source](https://docs.rs/crate/gpui/0.2.2/source/src/window.rs); [latest Window](https://docs.rs/crate/gpui-pre/0.3.14/source/src/window.rs)
```rust
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{Foundation::HWND,
    UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_RESTORE}};
fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}
// Install once in window creation, not each render:
window.on_window_should_close(cx, |window, cx| {
    // If tray initialized and user has not explicitly requested Quit:
    if let Some(h) = hwnd(window) { unsafe { ShowWindow(h, SW_HIDE); } }
    false // veto destruction; gate this on successful tray availability
});
// Restore in a GPUI foreground callback:
if let Some(h) = hwnd(window) { unsafe { ShowWindow(h, SW_RESTORE); } }
window.activate_window();
```
Above combines verified public GPUI APIs with documented native [ShowWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-showwindow). Keep HWND usage narrowly scoped to UI thread/live window; do not put borrowed GPUI Window in worker state.
- `window.on_window_should_close(cx, Fn(&mut Window,&mut App)->bool)` returns false to cancel. Windows `WM_CLOSE` invokes this veto. Actual destruction notification is `cx.on_window_closed(...) -> Subscription`: **0.2.2 closure takes `|cx|`**, snapshot **0.3.14 takes `|cx, window_id|`**; at that point the Window is already inaccessible. Do not install unconditional quit-on-close for a tray app. Explicit tray Quit should run existing backend shutdown, permit close or call `cx.quit()` according to shutdown completion. — [older callbacks](https://docs.rs/crate/gpui/0.2.2/source/src/app.rs); [latest callbacks](https://docs.rs/crate/gpui-pre/0.3.14/source/src/app.rs); [Windows WM_CLOSE](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/events.rs)
- Windows `App::activate()` and `App::hide()` implementations are empty. `Window::activate_window()` restores minimized placement and focuses the native window, but explicitly unhide first using ShowWindow for SW_HIDE windows. — [0.2.2 platform](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/platform.rs); [latest platform](https://docs.rs/crate/gpui-pre-windows/0.3.14/source/src/platform.rs); [latest window activate](https://docs.rs/crate/gpui-pre-windows/0.3.14/source/src/window.rs)
- `tray-icon` Windows requires a Win32 message loop on the thread creating the tray icon; GPUI owns such a loop. Create/drop tray/menu on the foreground UI thread and retain the TrayIcon. Existing `MenuEvent::receiver().try_recv()` / `TrayIconEvent::receiver().try_recv()` work, but polling must not depend on render frames. `set_event_handler` can forward events to a wakeable channel. — [tray-icon 0.21.3 docs](https://docs.rs/tray-icon/0.21.3/tray_icon/)
- Existing minimize subclass pattern (`WM_SYSCOMMAND / SC_MINIMIZE` -> post `WM_CLOSE`, then veto/hide) can be retained. `SetWindowSubclass` must run on the owning thread; remove on `WM_NCDESTROY`, use `DefSubclassProc`, and do not swallow other messages. — [Microsoft subclass API](https://learn.microsoft.com/en-us/windows/win32/api/commctrl/nf-commctrl-setwindowsubclass)
- Official GPUI 0.2.2 and checked latest snapshot Windows backend use **DirectX/HLSL**, not the current Zed website's stated Vulkan backend. Website/current Git main is therefore not a reliable API/build guide for registry 0.2.2. — [0.2.2 DirectX devices](https://docs.rs/crate/gpui/0.2.2/source/src/platform/windows/directx_devices.rs); [snapshot DirectX renderer](https://docs.rs/crate/gpui-pre-windows/0.3.14/source/src/directx_renderer.rs); contrasted with [current Zed Windows docs](https://zed.dev/docs/development/windows)
- Both checked release families compile HLSL using **fxc.exe for release/non-debug-assertions builds**; debug uses runtime shader compilation. Set **process-local** `GPUI_FXC_PATH` to one SDK executable if needed. 0.2.2 searches override, PATH, then hard-coded SDK `10.0.26100.0`; latest snapshot additionally discovers the latest installed SDK. Thus a passing debug build does not prove release packaging works. — [0.2.2 build.rs](https://docs.rs/crate/gpui/0.2.2/source/build.rs); [latest Windows build.rs](https://docs.rs/crate/gpui-pre-windows/0.3.14/source/build.rs)
- GPUI Windows manifest resource compilation uses `embed-resource` and SDK resource tooling; includes the crate's XML manifest/RC, separate from crabfarm's existing winresource ICO. Keep the GPUI manifest and app icon, and verify final executable resources rather than disabling the manifest casually. — [older build script](https://docs.rs/crate/gpui/0.2.2/source/build.rs); [latest build script](https://docs.rs/crate/gpui-pre/0.3.14/source/build.rs); [manifest](https://docs.rs/crate/gpui/0.2.2/source/resources/windows/gpui.manifest.xml)
- Use Windows MSVC Rust target with VS C++ build tools/Windows SDK. Full Zed docs recommend Spectre libraries, SDK, and CMake, and flag rust-lld access violations. **CMake/Wasmtime/Postgres are full-editor requirements, not established requirements of this small GPUI UI**; do not copy full Zed setup blindly or change persistent environment/services. — [official Windows build guidance](https://zed.dev/docs/development/windows)

### Inferences
- First acceptance spike should cover: pinned Rust 1.100 debug + release launch; form keyboard/IME; system appearance switching; worker status updates while hidden; close/minimize -> tray; restore from tray; tray unavailable -> normal close; explicit quit -> worker shutdown; executable icon/manifest.
- Keep the repository's optional rust-lld configuration unless an actual GPUI linker/runtime issue appears; SDK tooling can be supplied through a developer shell or per-process variables without persistent changes.
- No new HTTP behavior is needed. GPUI may have transitive HTTP/image-support crates; that does not require installing a reqwest client or issuing network requests for this app.

### Gaps
- Actual hardware/driver support on this Windows host, MSVC/SDK/FXC availability, final icon/manifest coexistence, and release linkage were not tested. This research deliberately changed no implementation.
- Tray fallback and hidden-window restore must be verified in the real desktop environment; no official GPUI tray-specific example was found in inspected published sources.
