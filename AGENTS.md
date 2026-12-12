# . — agent rules

A cross-platform Rune app (Windows, Linux, macOS, iOS, Android): plain Rust views, GPU-rendered,
checked headlessly. The framework is the sibling Rune checkout `../rune`; **Finding Rune
answers** below says which file answers what, so nobody explores twice. This file is about **this**
app.
`README.md` says what the app does, `ARCHITECTURE.md` maps the modules; keep both in sync with
the code.

## Languages

- Rust is the only language for code that ships: `src/`, `crates/*`, `build.rs`, and any tool that
  outgrows a shell.
- Everything else is a platform script — `*.sh`, `*.command`, `*.cmd`, `*.ps1` — driving the Rust
  toolchain and the platform tools the build already requires (Android: JDK, kotlinc, SDK/NDK).
- Nothing else, ever: no Python, Node, Ruby, Perl or any other interpreter — not as a repo file,
  not as an inline `python3 -c` / `node -e` inside a script, and not as a build or release
  dependency. A file in another language is a defect to port, not a precedent.
- A script that needs JSON, an archive or another library task uses what is already there
  (`cargo metadata`, the JDK's `jar`, `tar`, the shell) or moves the logic into Rust under
  `crates/`: a stdlib that made it a three-line job is not a reason to add a language.

## Commands

```sh
rune dev                                  # hot-patch function bodies, rebuild on structure changes
./scripts/乌班图-启动.sh                          # build + open the window (~0.2 s warm, no gates)
./scripts/乌班图-自动重启.sh                      # watch src/, rebuild + reopen the window on every save
./scripts/乌班图-自动重启.sh --check              # same watcher, but runs the gates on every save
./scripts/乌班图-启动.sh --check                  # the gates only: check --all-targets + test --workspace (~35 s)
./scripts/乌班图-启动.sh --quick                  # skip the build, run the binary as-is
./scripts/乌班图-启动.sh --build-only             # build without opening a window (the watcher uses this)
./scripts/双端-启动.command                       # macOS window + iOS Simulator together; --watch rebuilds both
./scripts/编译为苹果手机版本.command --simulator  # iOS Simulator only (booted device, else first iPhone)
./scripts/编译为视窗版本.sh                       # Windows: build + open dist/Windows/totp-vault.exe
.\scripts\视窗-启动.cmd                           # Windows: debug build + open the window (no Git Bash needed)
cargo run                                 # normal run
cargo check && cargo test                 # must pass before any handoff
cargo run -- --list-scenes                # named states
cargo run -- --snap out.png --scene NAME --settle --scale 2
cargo run -- --tree tree.json --scene NAME --settle
cargo run -- --script path/to/actions.json --frames 48 --every 6 --strip strip.png
```

Debug builds always have the headless flags; a release build needs `features = ["tooling"]`.
`on_ready` is skipped headless unless `--realtime`, so put fixture data in scenes.
More flags (`--at mark:NAME`, `--crop KEY`, `--tree-at`, `--trace`, `--video`) are in
`crates/rune/README.md` → "Agent tooling".

## Shape

```
src/lib.rs     AppSpec, App::new(..).on_ready(..).run(), poll/key/focus wiring
src/scenes.rs  named headless states: snapshot and test fixtures (hot-patchable)
src/tests/     Runtime tests, one module per area
src/main.rs    desktop binary: calls totp_vault::start()
src/view.rs    fn view(s: &S, cx: &mut Cx<S>) -> El   (hot-patchable)
src/ui/<page>/ subviews by page                      (in rune.toml patch globs)
src/cloud/     D1 transport, credential file, token import, one sync round
src/model/<area>.rs  state and pure logic: state/types/gate/vault/sync/scan/transfer/prefs
src/android_jni.rs  audited `unsafe`: JNI_OnLoad -> VM/Application -> ndk-context
src/gate.rs        gate + Apple biometric bridge (audited `unsafe`, LocalAuthentication)
src/camera.rs      camera capture; iOS AVFoundation bridge (audited `unsafe`, objc2)
android/       AndroidManifest.xml for the cdylib build
scripts/       launchers, build/install and reset scripts (.sh / .command / .cmd / .ps1);
               安卓-启动.sh builds + installs the APK (no Gradle)
```

The app is a library so the same code compiles as the Android `cdylib`; `main.rs` only calls
`start()`, and `android_jni` exports the `JNI_OnLoad` that hands the VM to Rune's host and to
Android's credential store. Unsafe code is denied crate-wide except the audited islands:
`android_jni`, `ios_host`, the iOS AVFoundation bridge in `camera::platform`, and the
LocalAuthentication calls in `gate::platform::apple` (objc2 methods are unsafe by construction) and
`CoInitializeEx`/`CoUninitialize` in `gate::platform::windows_hello`.

Keep iterated code in `src/view.rs` / `src/ui/` / `src/scenes.rs`. Signature, struct, static, import, trait-impl
and dependency edits force a restart; function bodies patch live.

## Compatibility

This app is pre-release: no build has ever been used by a real user. A code change must not
keep earlier development data or behaviour working. Do not add a migration, a legacy decoder,
an "older build" fallback, a `serde(default)` for a newly required preference, or a second
format that accepts the old shape. Change the format and delete the old path and its tests;
old development data is expected to fail and be reset. Compatibility starts only when a
release is declared — record the first supported version here at that point.

## Finding Rune answers

Rune is a path dependency on the sibling checkout `../rune` (`D:\web\rune` on this machine; upstream `dev`,
fast-forwarded every five hours by `files\scripts\refresh-rune.ps1`). That working tree **is** the
framework this code compiles against — read it, not the website or memory (which may describe a
different HEAD). Resolve it once per shell:

```sh
R=../rune
```

Then go straight to the file that answers the question:

| Question | Read |
|---|---|
| How the framework works: lifecycle, key routing, headless flags | `$R/crates/rune/README.md` |
| A component's options and variants | `$R/crates/rune-kit/README.md`, then `$R/crates/rune-kit/src/<area>/` |
| A builder method on `El`/`Cx`/`Tx` | `rg -n "pub fn <name>" $R/crates/rune/src/el` |
| What an element does to layout or paint | `$R/crates/rune/src/el/` — `layout/`, `visuals/`, `text/`, `scroll.rs`, `anchor.rs`, `sticky.rs` |
| `Runtime`'s test API | `$R/crates/rune/src/runtime/api/*.rs` and `runtime/input/api.rs` |
| A working example of a feature | `rg -n "\.<method>\(" $R/examples` |
| CLI and headless-run flags | `$R/crates/rune/src/tooling/args.rs` |
| Frame pipeline, commits, state ownership | `$R/ARCHITECTURE.md` |
| Why a decision was made | `$R/research/` |
| What a newer rev changed | `$R/CHANGELOG.md` and `$R/changelog/` |

What makes a lookup fast:

- Grep the implementation, not prose. `rg -n "fn <name>" <crate>/src` lands on the behaviour and
  its doc comment, which is the contract ("skips exiting elements", "takes no layout width").
  README prose lags and the docs site may describe another rev.
- A builder's default is the field initializer in the same module: `rg -n "<field>: " <file>`.
- Behaviour tests are the best examples: `rg -n "<thing>" $R/crates/rune/src --glob '*_tests.rs'`
  and `$R/crates/rune/src/**/tests/`.
- For anything about **this** app's tree, stop reading source and ask the binary:
  `cargo run -- --tree /tmp/t.json --scene NAME --settle` is ground truth for keys, roles,
  labels and rects.
- `$R/scripts/app-audit .` scans this repo for startup and frame-budget pitfalls (heuristics;
  `--strict` exits 1 on a finding). Run it before claiming a perf win — it was clean at
  `72f3097` (2026-12-07); re-run it after a refresh.

## Platforms

This project is cross-platform: Windows, Linux, macOS, iOS and Android are all first-class
targets. Desktop is not the default assumption.

- Design every feature for all five targets before writing it. Platform APIs sit behind a
  trait/`#[cfg(..)]` seam and the shared path compiles on every target; no target's code leaks
  into the common path.
- `src/lib.rs`, `src/model/`, `src/view.rs` and `src/ui/` are the shared core: they must
  build for desktop, the Android `cdylib` and iOS alike.
- OS-specific code gets its own module (the pattern is `src/android_jni.rs`): storage,
  biometrics, camera, clipboard and file pickers are one abstraction with per-platform
  implementations, never calls scattered through views.
- Assume platform differences: path separators and case sensitivity, line endings, locale,
  DPI/scale, safe-area insets and text input (hover/right-click are not mobile gestures).
- A target with no implementation yet is a gap to wire, not a reason to exclude it. Keep it
  compiling and fall back by capability (see "Hard rules"), never by claiming unwired behaviour.

## Views

- `view` is pure: no I/O, no locks, no `println!`, no sleeps, no global mutation.
- Every testable/animated element has a stable `.key("...")`; scope as `"parent/child"`; never
  use list indices as keys.
- Interactive elements declare `.role(..)`, `.label(..)` (icon-only too), `.focusable(true)`,
  and `checked`/`expanded`/`value` state.
- Handlers (`.on_press`, `.on_drag`, `.on_key`) mutate state; work belongs there, not in `view`.
- Use `tok::theme(dark)`, `tok::accent(..)`, `type_::*`, `motion::*`; no raw colours/durations.
- Spacing is `metrics::n(steps)`, a 2 pt grid: `metrics::UNIT` rescales every gap, `metrics::PAD`
  is the page inset and `ui::BODY_GAP` the gap between sections. No raw point gap or padding;
  widths, heights and radii stay in points.

## Hard rules for this app

These are app facts, not layout advice: a screen that violates one is wrong even when it looks
right.

- **One window per user.** `src/main.rs` claims `rune::single_instance("dev.totpvault.app")`
  before `start()` unless `rune::is_headless()`, so a second launch focuses the running window
  and exits while headless snapshots still run beside it. `scripts/乌班图-自动重启.sh` closes every
  running instance (script-started, manual, either profile) before starting the rebuilt one.

- **No secret before the gate.** Nothing derived from the vault (codes, account names,
  countdowns, QR pixels, sync progress) is rendered until the gate passed and `vault_key` is out
  of the platform store. Locking drops the vault, entries and transfer previews; "never lock"
  only disables the idle timer, never the gate.
- **The platform gate is the only gate.** There is no app password and no app PIN. When the
  device has an enrolled platform gate (Windows Hello, Touch ID / Face ID, or polkit on Linux),
  every cold start and every idle unlock re-verifies and a sensor/API failure refuses to open.
  With no platform gate, opening is left to the keystore's own at-rest protection and
  the UI must say so; never invent a second secret or imply a verification that did not happen.
  The platform prompt is a presence check, not a cryptographic binding of `vault_key` — do not
  claim one until per-platform key wrapping exists.
- **A phone platform gate locks immediately.** On iOS/Android, a platform gate fixes the
  auto-lock policy to "immediately" and Settings hides the auto-lock row entirely: the vault
  locks when the window leaves the screen (the app goes to the background), not after an idle
  delay. A device with no platform gate has no idle-lock timer: locking it would leave nothing
  to verify against.
- **Fail closed.** Bad header, AEAD, schema, `vault_id`, rollback or truncation is an error, not
  a best guess; a failed sync leaves local records byte-identical. Never show a partial vault.
- **Sync is ciphertext-only, not a secrecy boundary.** D1 holds no plaintext, but the record key
  ships in the binary: a stolen token or binary decrypts it. Never describe sync as protecting
  against that. The token is stored encrypted under `vault_key` and never echoed.
- **Tombstones are permanent.** Purge clears `nonce`/`ct` locally and in backups but keeps the
  tombstone; deleting it lets an old device or backup resurrect the secret. Deletion stays
  three-state: normal, trash (90 days), purge.
- **QR and camera stay local.** Frames and decode results never touch disk, the log or the
  network; a background thread lands through `Latest` and `poll`, never by mutating state.
  Leaving the scan, locking or closing the window releases the camera. Transfer QR payloads are
  plaintext seeds: never log, screenshot or persist them, and clear previews on leave.
- **No secret in a log or a lingering clipboard.** `diag` redacts before writing and callers
  pass failure categories, never tokens, vault keys, URIs or plaintext. Codes and URIs go through
  `tx.copy_secret` so the clipboard clears after 15 s.
- **Never render a state the code cannot reach.** "Synced", "backup done", "imported",
  "verified" must come from the real state machine; a scene or snapshot is a fixture, not proof.
- **Only wired capabilities are claimed.** macOS and iOS use a live AVFoundation camera
  (nokhwa and objc2 respectively); Android still uses the image path. Apple biometrics come
  from LocalAuthentication on macOS/iOS, Windows uses Windows Hello through
  `UserConsentVerifier` (face, fingerprint, security key or the Hello PIN — the OS chooses).
  Android takes the gate from Rune's `Tx::request_user_presence` (`BiometricPrompt`, API 26+,
  device credential allowed), so it has a gate step wherever the device has an enrolled biometric
  or lock credential; the APK already compiles Rune's `RuneUserPresence.kt`, so never add a second
  Android biometric bridge, and don't add an app PIN back to fill the gap. Don't advertise a
  target feature that has no code path.

## Localisation

- Localised text is `i18n::t("key")`. Views take `t: &AppTheme`, so call `i18n::t(..)` explicitly;
  an unqualified `t(..)` is shadowed by the theme parameter. A `t!` macro would live in a
  separate namespace; if you add one, keep a formatting variant for `{{placeholders}}`.
- `i18n::t` returns `&'static str` and substitutes nothing; `i18n::f(key, name, value)` fills
  `{{name}}`/`{{value}}`. A counted noun uses `i18n::plural!("key", n)`: the base key is the
  plural text and every table carries a `key.one` companion (the guard test checks both).
  English is the source and the fallback; ZH sits beside it in `src/i18n.rs`, DE/EL/ES/FR/IT/HI
  and ZH-Hant in `src/i18n_tables.rs`. Add a key to **all nine** — the
  `every_locale_covers_the_english_catalogue` test is the checker; there is no script.
- Counts shown to the user go through `i18n::plural!`/`i18n::number` (grouping and the CLDR
  singular); a relative timestamp goes through `i18n::relative_time`. Never `to_string()` a count.
- `prefs.json` saves the locale as its BCP-47 tag, not an index. System detection lives in
  `i18n::detect` (no separate crate).
- The locale is thread-local, not process-wide, so parallel tests may switch it without a guard.
  Building the state re-applies it: `State::new_at` calls `i18n::set_locale(prefs.locale)`,
  which is whatever the loaded `prefs.json` holds (system-detected unless picked by hand), so
  a test that asserts copy must pin the locale after the state is built and before the first
  frame — setting it first does nothing.

## rune-kit

- `TextInput::new(&s.field)` copies the `TextEdit`; `.on_edit(|s: &mut S| &mut s.field)` supplies
  the write path. A view only has `&S`, so a field helper needs both the `&TextEdit` to draw and
  the write closure to edit (`ui::input` is the local example). Call `.key(..)` on the `El`
  returned by `.build(&k)`, or the editor is unreachable from tests and a11y.
- `TextInput::label` / `TextArea::label` are accessibility-only and draw nothing. For a visible
  label wrap the built control in `Field::new().label("Host").control(input).build(&k)` and give
  the input `.width(None)` (default 280 pt) so it fills the field; keep `.label(..)` on the inner
  control too.
- `SegmentedControl::new(&labels, selected)` is 232 pt wide by default and truncates longer
  labels; use `.fit()` (segments as wide as the widest label) or `.width(Some(w)/None)`.
- Overlay builders (`Select`, menus) take `.build(&k, &mut layer)` and return their trigger;
  attach the collected `layer` at the root after the screen (see `view.rs`).
- A card that stacks children is a `col()`; a `row()` of grown cards needs `.items_start()` and
  `.min_w(0.0)` on each card, or flex sizing lets them overlap.
- `Shape::new().stroke(points, width, color)` is the 3-argument open polyline with round caps;
  `stroke_with(points, closed, width, cap, color)` is the 5-argument form. A chained
  `.stroke(pts, w, LineCap::Round, color)` is the wrong arity — the usual cause when a hand-drawn
  icon looks like a tick.
- Build controls from `theme::kit(dark)` (a `Kit::from_palette`); don't hand-roll control colours.

## Fonts

- All fonts ship inside the binary (`src/lib.rs` `FONTS`, `include_bytes!`): Inter
  Regular/Medium/SemiBold for Latin, full Noto Sans CJK SC for Chinese text and punctuation,
  Noto Sans Devanagari for Hindi. Traditional Chinese reuses the SC face: every codepoint is
  covered, regional glyph variants are not (a TC face would add another ~16 MB). Never rely on
  system fonts or fontconfig — Windows in
  particular may pick a CJK face that clashes with the UI; a new script needs a face in that list.
- `AppSpec::fonts` **replaces** Rune's built-in Inter, it does not append, so all three Inter
  faces must stay listed. Keep `families` at `("Inter", "ui-monospace")`: Latin uses Inter and
  CJK falls back to the embedded SC face. Devanagari has no automatic app-font fallback like CJK,
  so `setup` calls `rune::text::set_script_fonts([(b"Deva", "Noto Sans Devanagari")])`; a new
  script needs the same registration, not just a face in `FONTS`.
- Sizes and weights only from `src/ui/mod.rs` (`BODY`, `LABEL`, `CAPTION`, `HEADING`, `MICRO`,
  `CODE`/`MONO`); no raw size/weight at call sites. A new weight needs its face added too.
- Font licences belong in `deny.toml` (Inter and Noto are `OFL`).

## State

- One enum per mode; no clusters of `bool`/`Option`/`Instant`.
- `poll` returns `true` only when visible state changed.
- Timers use `tx.wake_at(..)`; handle the wake in `poll`.
- Startup work (network, indexing, tray, windows) goes in `on_ready`; land it with `tx.instant()`.
- Off-thread: `Latest<T>`, `task::spawn`, `task::serve`, `machine`; high-frequency values use
  `Live<T>` + `Tx::live_only()`.

## Layout

- Flexbox/Grid defaults; `.grow` inside an auto-height column collapses a `.scroll` to 0 — bound
  the ancestor height and add `.min_h(0.0)` on intermediate columns.
- Read sizes with `cx.layout_size(key)` / `cx.layout_with(key, ..)`, not whole rects.
- **Text never wraps by itself.** A sentence/paragraph needs `.w_full().wrap()`; an unbroken
  string (address, hash, id) needs `.w_full().wrap_anywhere()`; a one-line row/label needs
  `.truncate()` or `.max_lines(n)`. A wrapping child inside a `row()` also needs `.min_w(0.0)`
  (or `.shrink()`): flex `min-width:auto` otherwise keeps it at max-content width and it
  overflows with no error and no ellipsis.
- Popovers use `.anchored*`, not `absolute`. A full-screen layer you own (sheet, scrim, toast)
  is `.absolute(0.0, 0.0).w_full().h_full()` as a sibling of the screen — a bare `el()` root
  stacks children at the origin.
- Builder names are not CSS names: `.px/.py/.pt/.pb` (no `.padding_top`), `.shadow(y, blur,
  color)` (3 args), `.radius(r)` only (no per-corner radius), `.align(Align::Center)` for text
  (there is no `.center_text`, `.line_height` or `.align_start`; line height lives on
  `TextStyle::lh`).
- Long lists use `El::virtual_rows`; stable subtrees use `memo`.
- Borders paint inside the box and take **no layout width**; `.border_layout()` opts into a
  device-pixel-snapped border that does. A padding calculation that adds the border is off by it.
- `.truncate_middle()`, `.truncate_head()` and `.truncate_fade()` pair with `.truncate()`; all four
  set `flex-shrink: 1` and zero an automatic `min-width`, and a text input ignores them.
- `.sticky_top/.sticky_bottom/.sticky_left` pin during paint and hit testing without re-laying out.
- `.anchored_fit(..)` clamps both axes; the viewport inside must `.shrink()` with `.min_h(0.0)` on
  it and the columns around it, or a long list still runs off the window.

## Motion

- Springs only: `.motion(..)`, `El::transition_motion`, `El::frame_motion`, `El::press_motion`,
  `Transition`. No hand-stepped animation loops.
- Frame 1 never animates: entrances start on the first commit. `Tx::instant()` lands an update
  without motion; a geometry test steps `frame(dt)` or calls `settle_all()` first.
- Reduce Motion is automatic; don't special-case it.

## Performance

- Idle = zero work: no always-on frame loop, no unconditional `poll` returning `true`.
- No file I/O / `stat` / `sync` / rename in `view`, `poll`, input or animation.
- Every cache bounded in entries and bytes (count decoded pixels).
- If `scripts/app-audit` exists in the Rune checkout, run it against this repo.

## Accessibility

`.label(..)` on icon-only controls, `.role(..)` on custom widgets, `.checked`/`.expanded`,
`.focusable(true)`, and a keyboard path for every pointer action. A canvas icon inside a
labelled control is `.a11y_hidden().role("presentation")`, so the control is what a reader
announces.

## Tests

- `Runtime` drives frames, pointer, keys, IME and a11y without a window:
  `Runtime::new(state, view, (w, h), Env { system_dark, scale })`, then `rt.frame(dt)`,
  `rt.find(key)`, `rt.presented(key)`, `rt.pointer_down/up`, `rt.key(..)`, `rt.paste(..)`.
- If the app's timers live in `poll`, set `rt.poll = Some(poll);` — `Runtime::new` does not take
  it, and without it the clock advances but timers never fire.
- After a direct `rt.state` write call `rt.invalidate()` before `rt.frame(..)`, or assert on a
  stale tree.
- `rt.paste("...")` needs focus and one frame: tap the field key, paste, then `rt.frame(1.0/60.0)`
  before reading the `TextEdit`.
- Guard any process-wide global (cache, session) with a `Mutex`; parallel tests share it. The
  locale is thread-local and needs no guard.
- `rt.elements()` is flat and keyed; there is no `rt.tree()`. Text-input values are not exposed
  as accessibility names; read a rendered `--tree` JSON for names/roles.
- `find(key)` is the layout centre and treats an exiting element as gone; `presented(key)` is the
  drawn `[x, y, w, h]` plus effective opacity and still resolves it (`--tree` follows `find`).
  Aim pointers with `find`, assert geometry with `presented`.
- The test surface is `crates/rune/src/runtime/api/` (`frame`, `elements`, `a11y`, `update`) plus
  `runtime/input/api.rs` (pointer, key, paste); read the doc comment before assuming a helper.
- `rt.set_viewport((w, h), scale)` resizes without rebuilding: a responsive assertion is a second
  frame, not a second runtime.
- One test per behaviour: input → state change → presented geometry.
- Step frames; never `sleep`. `rt.settle_all()` before asserting final layout and before
  `rt.find(key)` when the screen just changed: `find` returns the layout position, the pointer
  picks the presented one, and during an enter transition they differ.
- Every screen has a scene and a headless snapshot that was actually viewed. Crop it and scan
  for text reaching or crossing the right edge; unwrapped text passes `cargo check` and tests.
- Testing must not leave junk behind: delete any files it produced that you don't need
  (snapshots, strips, `--tree` dumps, logs, scratch dirs) before you finish.

## Learnings

Rune is newly released: docs lag, APIs shift. When something costs real research to figure out
(a misdocumented API, surprising behaviour, a pattern that finally works), write the conclusion
down **in the same session** as one line in the log below, naming the file that proves it. Never
write into `~/.cargo/git/checkouts/`: it is a Cargo cache and a rev bump deletes it. If a skill or
workflow doc for Rune exists, update it too.

Checked against `../rune` @ `dd91cc3` (2026-12-07). The tree follows upstream `dev` and is
fast-forwarded every five hours, so re-verify these facts against the current head — one outlives
a single rev only if it still matches that tree.
Rules that belong to one area live in that area's section — this log is for framework facts that
do not, plus the evidence that they are true.

- **Key routing has a fixed 13-step order.** A focused field with `on_submit` claims `Enter`
  before `default_button()`, `Escape` closes the topmost `on_escape` surface unless a modal is
  above it, and `key_layer`/`on_key_preview` see a key before the focused control. Read "Key
  routing" in `crates/rune/README.md` before adding a handler to a sheet. (`crates/rune/README.md`)
- **Scaling does not clip.** `El::live_scale` paints past the element's box; clip the unscaled
  parent with `.clip_soft(r)` or `.clip_rounded(r)`. (`el.rs`, `el/visuals/paint.rs`)
- **`poll` runs before input and again after any non-`live_only` handler** (up to four follow-up
  rounds), so a handler's write lands in the same frame's view; a `live_only` handler runs none,
  and one that still needs a poll calls `Tx::request_poll()`. (`runtime.rs`, `el/tx.rs`)
- **`El::test_id` is a second selector.** `.key` is retained identity; `test_id` is the automation
  id on `ElementInfo` (and the web DOM), so a test can survive a key rename. (`el/a11y.rs`)
- **nokhwa cannot build for iOS; talk to AVFoundation through objc2.** Its macOS bindings pull
  core-video-sys's `display_link`, so the iOS backend is a `define_class!` sample-buffer
  delegate behind a one-slot channel. Use `videoOrientation` (not `videoRotationAngle`, iOS 17)
  because the deployment target is iOS 15. Rune's winit also brings objc2 0.5 while these
  bindings use 0.6, so import only the direct `objc2`/`objc2-foundation` crates. (`src/camera.rs`,
  `Cargo.toml`)
- **LocalAuthentication's reply runs on a private framework queue.** `evaluatePolicy` never
  blocks and its completion is not tied to the app run loop, so a synchronous gate may wait
  on a channel; use `DeviceOwnerAuthenticationWithBiometrics`, never
  `DeviceOwnerAuthentication` (that variant adds the password downgrade). (`LAContext.h`)
- **Bash 3.2 swallows a multibyte char after `$VAR`.** Writing `$NAME）` tries to expand a
  variable whose name includes the first byte of `）` and dies under `set -u`; use `${NAME}`
  before Chinese punctuation. (`scripts/编译为苹果电脑版本.command`)
- **Accessibility is built from the tree, not from wrappers.** Unlabelled layout wrappers are
  omitted, an icon-only control needs `.label(..)` or `.help(..)`, and a test can read
  `Runtime::accessibility_json()` or fire `accessibility_action(..)`. (`el/a11y.rs`,
  `runtime/api/a11y.rs`)
- **A row with `on_drag` swallows every touch direction unless `.touch_drag_axis(true)`
  says which one it owns.** `claims_drag_axis` only decides presses that begin on a
  descendant; a finger on the row itself becomes `Mode::Drag` past the touch slop and the list
  never pans. Use both: `touch_drag_axis(true)` for the row, `claims_drag_axis(true)` for the
  children. (`runtime/input/touch.rs` `press_drags`, `src/ui/codes/list.rs`)
- **A scroll viewport's offset dies with its node.** `scroll.scrolls` is keyed by
  `NodeId` and pruned on unmount (`runtime/commit/prune.rs`), so a page reached by another
  screen (Settings → About/Trash/Cloud/Backup) comes back at the top. `on_scroll_offset` can
  only set a `Live`, not state; keep that `Live` in state and restore it from `on_mount` with
  `tx.scroll_to_instant` — the mount request lands before the watcher reports the new node's
  offset, so the saved value is not clobbered. (`src/ui/mod.rs` `status_body`)
- **A WinRT async `join` on the UI thread deadlocks Windows Hello.** `IAsyncOperation::join`
  is an event wait that pumps no messages (`windows-future/src/waiter.rs`); on an STA the
  completion is queued to that same blocked thread, so the window shows "Not responding" and
  `UserConsentVerifier` never finishes. Run gate calls on a worker in an MTA apartment and land
  the verdict through `Latest` + `poll`; raise the prompt with
  `RequestVerificationForWindowAsync` and the app HWND, or it can open behind the window.
  (`src/gate.rs`, `src/model/gate.rs`)
- **On iOS the display link rests between frames, and a lifecycle callback's commit does not
  restart it.** `FrameDone` stops the link when nothing animates; `Effect::SetActive` runs
  `window_focus` (and thus `on_focus`) without a wake, so an unlock or state change made there
  stays undrawn until the next touch. Call `AppHandle::wake()` after a focus-driven change
  (`src/lib.rs` `on_focus`). (`platform/ios/machine.rs` `Event::FrameDone`,
  `platform/ios/view/step.rs`)

- **A coarse headless `frame(dt)` polls at every timer deadline inside that step.** `frame_split`
  walks the step's `tx.wake_at` deadlines, so `rt.frame(60.0)` runs ~60 polls and a worker
  verdict can land in the extra one, clearing `gate_job` before the assertion. Advance to
  exactly the deadline and assert before the next frame. A test cannot inject `on_focus`:
  `Runtime::hooks` is private in this rev, so drive the callback's model method directly.
  (`crates/rune/src/runtime/frame.rs` `frame_split`)
- **A window manager's snap/tile/zoom path bypasses min/max size hints.** The same-width
  `min_size`/`max_size` only governs user dragging (Win32 `WM_GETMINMAXINFO`, X11 size hints,
  macOS zoom); Snap Layouts/Win+arrow, tiling compositors and any direct rect assignment still
  widen the window. Re-assert the width from the root's `El::on_layout_tx` with
  `tx.resize_window_instant`, not `App::on_window_geometry`, which samples the native window on
  every idle turn (an X11 server round trip). (`vendor/winit/src/platform_impl/windows/event_loop.rs`
  `WM_GETMINMAXINFO`, `src/view.rs`)

- **Rune's user-presence API is Android-only in v1, and a cancelled request drops its callback.**
  `Tx::request_user_presence` answers `Unavailable` on desktop, iOS, web and default embedded
  views, so an app gating Windows Hello / Touch ID / polkit keeps its own worker; on Android,
  `cancel_user_presence` (activity pause/teardown) drains the pending callback without running it,
  so the app must fence by its own generation and never rely on the callback to clear prompt state.
  (`crates/rune/src/user_presence.rs`, `platform/android/stack.rs`)

- **ureq 的"复用连接已死就重连重发"不覆盖带 body 的 POST。** `Unit::is_retryable` 只放行幂等方法（GET/PUT/…）+ 空 body，且 `connection_closed()` 只认 `ConnectionReset/Aborted`；D1 的 `/query` 是 POST+JSON，于是一条被边缘关掉的 keep-alive 直接以 `Socket is not connected (os error 57)`（macOS/iOS 的 ENOTCONN；Windows 是 10057）失败整轮。重发必须用空连接池的新 agent，共享池里下一把连接同样可能是死的。
  (`crates/d1/src/lib.rs` `connection_was_dead` / `UreqHttp::request`)

## Pins

- `rune`, `rune-kit` and every `[patch.crates-io]` entry are path dependencies on the sibling
  checkout `../rune` (`D:\web\rune` here): the crates under `crates/`, the patched crates under
  `vendor/`. No `rev`, no `version` requirement, never two sources for one Rune crate.
- The relative path is the whole pin and it is not reproducible: `Cargo.lock` records a path
  package without a source, so it cannot tell two checkouts apart. Quote
  `git -C ../rune rev-parse --short HEAD` when recording what a result was tested against.
- There is no hosted CI: every build runs from this checkout with the sibling `../rune` in
  place. A fresh machine clones `https://github.com/anomalyco/rune` (`dev`) into `../rune`
  first, and that clone recompiles every Rune crate — the price of following `dev` instead of
  a rev. Nothing bumps Rune but the refresh job: it is a path dependency.
- The checkout is shared with other apps and fast-forwarded every five hours, so an upstream break
  hits every app at once and none can stay on an older rev.
- Keep every `[patch.crates-io]` entry identical to `../rune/Cargo.toml`'s own
  `[patch.crates-io]`; Cargo does not inherit a dependency's patches. (The AccessKit adapters are
  now internal path dependencies of `rune`, renamed `rune-accesskit-*`, so they are not patched
  here.)
- After the checkout moves run `cargo test` and `rune check`; no "Patch ... was not used"
  warnings.
- Never hand-edit `Cargo.lock`; a path change updates the Rune entries on the next cargo run.
  Never add private patches for Rune's forks.
- Web: match `wasm-bindgen-cli` to the locked `wasm-bindgen`.

## Git

- 每次修改完代码都要提交到本地 git 仓库（`git add -A && git commit`），不要把改完的代码留在未提交状态。

## Don't

- Don't put app code in the Rune checkout, leave `../rune` dirty (the refresh job skips a dirty
  tree), or patch Rune crates inside this repo.
- Don't commit `target/`, snapshots, videos or logs unless a doc links to them.
- Don't commit secrets, machine paths, session IDs or private links.
