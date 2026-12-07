# Desktop toolkit decision: iced software rendering

Date: 2026-12-03. Status: **iced migration implemented following owner authorization**.
The desktop companion now uses exact-pinned iced 0.14.0 with tiny-skia and no
wgpu renderer. The measurements below remain historical framework-only results,
not measurements of the migrated production application. Native desktop and
cross-platform acceptance must not be inferred from compilation or unit tests.

## Decision and rationale

Choose **iced with default features disabled and the tiny-skia software renderer**.
The locally measured reference is iced 0.14.0. Its State/Message/View/Update model
provides an all-Rust declarative UI direction with a smaller selected graphics
build graph than the current GPUI Kit stack. The owner selected iced after
reviewing the three-way build comparison.

This is not a claim that iced wins every speed metric. **egui + Glow had the most
consistent and fastest edit rebuilds**, particularly in release. Iced had the
lowest observed median fresh-output release time and later debug edit times near
egui. Both alternatives substantially reduced the observed dependency-build cost
relative to GPUI. Visual quality and ease of development remain unvalidated;
the decision accepts future validation work, not proven production parity.

## Local method

- Windows x86_64-pc-windows-msvc, AMD Ryzen 7 5800H (8 cores/16 threads).
- Pinned Rust 1.100.0 (0ef1bc386, LLVM 23.1.5).
- Cargo default dev/release profiles, `--locked --jobs 2 --timings`.
- Existing crabfarm outer rustc wrapper, kache inner cache and rust-lld preserved.
  No persistent configuration changes or cache clearing.
- Standalone framework-only fixtures, not the full production GPUI app versus a
  smaller replacement. Each used summary labels, a 60-sample stacked bar chart,
  100 searchable activity rows, selectable activity text, masked dummy input,
  light/dark buttons and a 1080×760 window. No backend, tray, real secrets or farm
  operations. The fixtures were compiled but not launched or visually inspected.
- GPUI Kit =0.11.0, defaults off: component/assets/x11. GPUI fast 0.1.19 and
  pre 0.3.14 matched production's lockfile versions; fixture transitive resolution
  was separate. No production test-support dev dependency in the fixture.
- eframe =0.38.0, defaults off: glow/default_fonts/clipboard/accesskit/wayland/x11;
  runtime renderer explicitly Glow.
- iced =0.14.0, defaults off: tiny-skia/canvas/fira-sans/thread-pool/x11/wayland.
  The selected Windows normal/build graph omitted wgpu/naga. Ordinary iced labels
  are not selectable: activity used read-only text editors, retaining selection,
  navigation and copy while rejecting edits. This is a widget/styling difference,
  not a proposed production implementation.
- Selected unique dependency entries (including fixture): GPUI 403, egui 121,
  iced 103. Counts describe the graph, not compilation speed or quality.
- Builds ran serially, with a unique external target directory for each fresh
  sample. GPUI/egui order alternated across profiles and rounds. Iced ran later
  as a separate batch. Each fresh sample was followed by three builds changing
  an actual visible string literal; original sources were restored afterward.

## Primary results

Wall-clock seconds: **median (minimum–maximum)**. GPUI/egui: two fresh-output
samples and six edit samples per profile. Iced: three fresh-output samples and
nine edit samples per profile. All 56 primary builds exited successfully.

| Scenario | GPUI Kit | egui + Glow | iced + tiny-skia |
| --- | ---: | ---: | ---: |
| Fresh-output debug | 316.1 (273.4–358.8) | 88.6 (81.1–96.0) | 85.3 (56.5–268.1) |
| Debug UI edit | 6.6 (5.6–7.4) | 2.8 (2.3–3.5) | 3.4 (2.3–46.0) |
| Fresh-output release | 743.2 (461.2–1025.2) | 89.0 (87.3–90.7) | 70.1 (68.4–98.2) |
| Release UI edit | 14.9 (5.7–99.7) | 1.9 (1.7–2.1) | 9.8 (8.2–28.8) |

GPUI release and iced early debug samples were highly variable. Their medians
must not be presented as reliable expected times or precise migration speedups.

### Preserved individual samples

Values below are in execution order, in seconds. These retain the measured data
after disposable fixture sources, logs and external build output are cleaned up.

Batch `20261203-065244` (download-free GPUI/egui reruns):

| Framework/profile | Fresh-output samples | UI-edit samples |
| --- | --- | --- |
| GPUI debug | 358.810, 273.380 | 7.205, 5.604, 5.731, 7.244, 6.080, 7.421 |
| egui debug | 96.014, 81.101 | 3.492, 2.927, 2.833, 2.708, 2.334, 2.324 |
| GPUI release | 461.179, 1025.179 | 5.993, 5.860, 5.674, 99.697, 23.826, 66.774 |
| egui release | 90.741, 87.327 | 1.696, 1.721, 1.841, 2.067, 1.899, 2.110 |

Batch `20261203-073909` (iced, dependencies fetched before measurement):

| Profile | Fresh-output samples | UI-edit samples |
| --- | --- | --- |
| Debug | 268.088, 85.262, 56.489 | 45.980, 42.459, 9.182, 3.395, 10.072, 2.666, 2.490, 2.786, 2.294 |
| Release | 98.170, 68.404, 70.069 | 28.759, 14.049, 9.379, 9.158, 8.336, 8.160, 10.787, 9.800, 10.815 |

Exploratory batch `20261203-062548` is excluded from the primary table because
the initial GPUI debug build included crate downloads. Its builds also succeeded:

| Framework/profile | Fresh-output sample | UI-edit samples |
| --- | --- | --- |
| GPUI debug | 405.448 | 34.901, 71.500, 66.105 |
| egui debug | 128.483 | 3.475, 2.804, 14.525 |
| GPUI release | 512.941 | 6.919, 5.596, 5.532 |
| egui release | 105.027 | 2.300, 2.070, 2.045 |

## Interpretation limits

These are **fresh-output, warm/uncontrolled shared-cache measurements**, not
fully cold compiler-cache builds. Registry dependencies were fetched before the
primary batches. Compiler-cache warmth, farm routing, concurrent unrelated load
and thermals were uncontrolled. Iced's later batch could reuse shared dependency
cache entries. Repeated edit strings across rounds may also receive compiler-cache
hits; this is the normal cached workflow, not guaranteed uncached edit cost.
One egui edit and the second iced debug fresh build logged package-cache lock
waits; their wall times include those waits. The cause of other outliers was not
established. No samples were silently discarded from the primary batches.

No measurements were made of peak memory, runtime CPU/rendering speed, DPI/text
quality, accessibility, platform integration, or test-harness compilation.
The fixtures were not identical production applications. A prior full repository
verification attempt failed with an unexplained `BuildMode::Adaptive` diagnostic
in management; it was not a valid GPUI baseline and is not included here.

## Migration implementation and acceptance

The owner authorized implementation on 2026-12-03. The UI uses iced's
State/Message/View/Update model and daemon lifecycle to keep the independent
100 ms worker/tray timer alive when the window is hidden. Tokio supplies timers
instead of the fixture's thread-pool executor; the existing backend already uses
Tokio. `advanced` enables renderer-backed layout regression checks. Native folder
selection uses rfd (Windows/macOS native picker, Linux XDG portal). Neither change
enables wgpu, naga, a web frontend, or new management transport.

The management backend, state/worker tests, farm APIs, protocol, compiler wrappers,
version/channel metadata and executable artwork are retained. Read-only metadata
uses styled text editors that accept selection/navigation but reject every edit
action. Invitation display stays outside editable/selectable content. Entered
codes use secure text input and zeroizing application/message buffers; iced's
internal transient widget buffers do not guarantee zeroization. Close/submit
clears the application buffer and removes the editor from the view.

The UI backend retains an exhaustive request/reply dispatcher. Blocking operation
handlers live under `ui/src/backend/`, separated into observation, routing,
cache, diagnostics, lifecycle, settings, membership and appearance. These handlers
continue to call management APIs on the existing worker, including startup-home
guards and zeroizing invitation/join buffers.

Automated tests cover controller actions, dialog blocking, secret clearing,
read-only editing rejection, layout and existing state/worker policies. These
replace GPUI-specific tests, not an assertion that the old pointer/accessibility
suite has identical coverage. Windows desktop interaction, OS clipboard/IME,
screen readers, Linux/macOS runtime and fleet CPU/DPI quality remain separate
acceptance checks. Do not label the migration production-validated until those
checks are performed.

Keep the nine-package architecture, management-only UI dependency, authenticated
IPC, backend behavior, compiler-wrapper policy and persistent-setting opt-ins.
Do not replace node/management logic as part of a presentation migration.

Validate all current pages and operations, read-only text selection/copy, masked
secret input and existing zeroization boundaries, keyboard focus, confirmations,
theme/DPI behavior, scrolling, charts and accessibility. Validate Windows
hide-to-tray/restore/quit behavior and background replies/expiration while hidden;
also validate macOS/Linux behavior and software rendering CPU/quality on the
deployment fleet. Replace GPUI-specific UI tests and remeasure representative
production edit, release and test-compilation workflows. Audit licenses and
advisories for the final feature graph. A newer iced renderer/version requires a
fresh evaluation, not copying this 0.14 tiny-skia configuration blindly.

## References

- [iced 0.14 release source and MIT license](https://github.com/iced-rs/iced/tree/0.14.0)
- [iced 0.14 feature definitions](https://github.com/iced-rs/iced/blob/0.14.0/Cargo.toml)
- [iced renderer feature boundaries](https://github.com/iced-rs/iced/blob/0.14.0/renderer/Cargo.toml)
- [egui maintainer on Glow's lighter build graph](https://github.com/emilk/egui/issues/5889)
- [Cargo timing reports](https://doc.rust-lang.org/cargo/reference/timings.html)
- [Cargo build profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)
- [Project verification and cleanup](CONTRIBUTING.md)

Upstream statements explain candidate selection; the numeric results above are
local measurements, not extrapolated published benchmark ratios.
