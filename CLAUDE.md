# CLAUDE.md — Tessera Shell

> **Tessera** is a working name. Rename it with a project-wide find & replace (`Tessera`, `tessera`) before the first public release.

Tessera is an open-source, skinnable **shell layer for Windows 10 and Windows 11**. It runs *alongside* `explorer.exe`, hides the stock taskbar, and replaces it with:

1. **Taskbar** (per monitor, any edge, Win10-style or Win11-style)
2. **Start menu** (same core features as the Windows one, multiple layouts)
3. **Desktop widgets** (draggable, configurable, scriptable)
4. **Notification island**: a floating pill at the top of the screen showing app icons with unread counts (email, WhatsApp, Telegram, Viber, etc.)
5. **Skins** for all of the above
6. **Extensions**: sandboxed Luau scripts (and optional external programs) that add widgets, taskbar items, search providers, notification sources and commands

### Core values (in priority order)
1. **Stability**: the shell must never leave the user without a taskbar. Crashes are the worst possible bug.
2. **RAM efficiency**: strict budgets (see "Performance budgets").
3. **Fast and not bloated**: 0% CPU at idle, instant menus, small binaries, few dependencies.
4. **Deep native integration**: Win32 / COM / WinRT directly, no web views, no heavy runtimes.
5. **Skinnable**: everything visible can be themed without recompiling.

---

## 0. Instructions for Claude (read first, every session)

The project owner **does not know Rust or Windows internals**. They direct the work and test the results. That means:

- **Ask, don't decide.** Before starting any task, present the plan in plain language: what will be built, which files change, and every choice involved (with a recommendation and the alternatives). Wait for the owner's OK before writing code. If a new choice comes up mid-task, stop and ask. The owner must always know what is being done and why.
- **Session diary**: at the start of every session, read `diary.md` to recall where work left off. At the end of every session (or after a significant milestone), add a short entry at the top: date, what was done, decisions, where we left off, next step. The diary is a working log; CLAUDE.md stays the source of truth for rules and decisions.

- **Explain in plain language** what you changed and why, in 2–5 sentences, after every task. No jargon without a one-line explanation.
- **Always leave the project compiling.** Before saying a task is done, run:
  ```
  cargo build --workspace
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```
  Fix every error and warning yourself. Never hand over broken code.
- **Give exact commands** for the owner to run or test (copy-pasteable PowerShell), and say exactly what they should see.
- **Small steps.** One feature or sub-feature per task. After each working step, suggest a git commit with a clear message.
- **Follow the phase plan** (section 12). Don't start a later phase until the current phase's acceptance checklist passes. If the owner asks for something out of order, do it, but say what it depends on.
- **Ask before** adding a dependency that isn't in the approved list (section 4), changing the architecture, or using an undocumented Windows API that isn't already listed here.
- **Update this file** when a decision changes (new dependency, new adapter, new budget). Keep it the single source of truth.
- **Testing happens on the owner's main machine** (no VM, see section 11.1). Before any test that touches explorer, the tray, keyboard hooks or the desktop layer, remind the owner of the recovery steps and make sure the safety net works first.
- When Windows 10 and Windows 11 behave differently, **implement both paths** and note it in section 8.
- If something can only be verified on real Windows (rendering, hooks, tray), write a short **manual test script** ("1. Open Notepad. 2. Hover its taskbar icon. Expect: thumbnail appears within 300 ms.").

### Hard rules for code
- `unsafe` code is allowed **only in the `tessera-win` crate**. Every `unsafe` block gets a `// SAFETY:` comment explaining why it's sound.
- **No `unwrap()` / `expect()` / `panic!()` outside tests.** Use `Result` and `anyhow::Context`. The UI thread must never panic.
- Every Win32 handle (HWND hooks, HICON, HBITMAP, GDI objects, COM pointers, event hooks) is wrapped in an RAII type that releases it in `Drop`. No leaks.
- **No polling loops.** React to Windows events/messages. Allowed timers: the clock (aligned to the next second or minute), animations (only while running), and debounce timers.
- **No blocking work on the UI thread**: icon extraction, file I/O, search, WinRT async calls and network all run on worker threads.
- Undocumented APIs live **only inside adapters** (section 7), behind a Windows build check and a config feature flag, with a graceful fallback when they fail.
- Logging via `tracing`. Log errors with context; never log notification *content* at levels above `debug` (privacy).
- Code and comments in English. Keep functions short and named clearly. The owner reads the explanations, not necessarily the code.

### Documentation and code quality
- **Everything is documented.** Every crate has a crate-level `//!` doc explaining its purpose and how it fits the architecture. Every module has a `//!` header. Every public item (fn, struct, enum, trait, const, field when not obvious) has a `///` doc comment. Enable `#![warn(missing_docs)]` in every library crate (clippy `-D warnings` turns it into an error).
- Doc comments say **what** the item does and **why** it exists or works this way. Add `# Errors` for functions returning `Result`, `# Safety` for `unsafe fn`, `# Panics` never (we don't panic), and a short `# Examples` where usage isn't obvious (doc tests are welcome in `tessera-model`, `tessera-config`, `tessera-skin`).
- Inline `//` comments explain non-obvious reasoning: Windows quirks, ordering requirements, why a workaround exists, links to Microsoft docs or the reference project that inspired it. Don't comment what the code already says plainly.
- **Comments describe the code, never the project history or the people.** No "the owner wants…", "decided on <date>", "changed per request", "TODO from chat", author names or dates. History belongs in git commit messages, not in source. `TODO`/`FIXME` are allowed only with a concrete description of what's missing.
- Follow idiomatic, current Rust practice: the Rust API Guidelines, `rustfmt` defaults, clippy clean (consider `clippy::pedantic` per crate where it helps), strong types instead of raw integers/strings (newtypes for IDs, enums for states), `thiserror` error enums in libraries with meaningful variants, minimal `pub` surface, no global mutable state except the documented `WinVersion` and the one-way `explorer::block_hiding` switch (set by emergency restore paths so nothing hides the taskbar again afterwards), no premature abstraction.
- Tests are documentation too: name them after the behaviour they check (`grouping_merges_windows_with_same_aumid`).

### Testing rule
- **Test-first (TDD) for pure logic** (`tessera-model`, `tessera-config`, `tessera-skin`, `tessera-ipc`, `tessera-ext`, and any decision-making code in the apps): write the failing test, then the code that makes it pass.
- **Windows-touching code**: keep the decisions out of the Windows calls. Put the Windows operations behind a small trait (as `apps/tessera/src/takeover.rs` does with `Taskbar`) so the rules are tested with a fake; test the thin Windows layer with `#[ignore]` real-Windows tests and written manual steps.
- Every task report tells the owner which tests were added and the new total.

---

## 1. Supported platforms

| | Minimum | Notes |
|---|---|---|
| Windows 10 | **22H2 (build 19045)** | Many users stay on 10 by choice. A first-class target, not an afterthought. |
| Windows 11 | **22H2 (build 22621)** and later (23H2, 24H2, 25H2…) | 24H2 changed several internals (desktop window hierarchy, some explorer behaviour). Test on the newest build. |
| Architectures | x86_64 (primary), ARM64 (build in CI, test when possible) | |

Detect the version with `RtlGetVersion` (ntdll), **not** `GetVersionEx` (which lies). Store it once at startup in a global `WinVersion { major, minor, build }` and expose helpers like `is_win11()`, `build_at_least(22621)`.

---

## 2. Architecture

### 2.1 Big decisions (already made, don't revisit without asking)

1. **Run alongside explorer.exe, don't replace it.** Explorer keeps providing File Explorer, the desktop icons, Win+X, UWP plumbing, etc. We hide its taskbar(s) and draw our own. We do **not** touch the `Winlogon\Shell` registry key.
2. **Manage windows directly with Win32 APIs.** We never simulate clicks on the hidden explorer taskbar. (UI Automation on explorer is allowed only as a documented last-resort fallback inside an adapter.)
3. **Rust + `windows-rs`**, custom lightweight UI renderer on **Direct2D + DirectWrite + DirectComposition**. No WebView2, no WinUI 3, no XAML, no .NET, no Electron.
4. **Three processes:**
   - `tessera.exe`: the core shell (taskbar, Start, island). Lean and trusted.
   - `tessera-extensions.exe`: extension host (built-in widgets + third-party Luau extensions, see 6.6). Isolated so a bad widget or extension can't kill the taskbar.
   - `tessera-watchdog.exe`: tiny supervisor. Starts the other two, restarts them on crash, and **restores the stock explorer taskbar** if the shell can't be kept alive.
5. **Single UI thread per process** with a classic Win32 message loop. Workers communicate back via a channel and wake the UI thread with `PostMessageW(hwnd, WM_APP_WAKE, …)`.

### 2.2 Workspace layout

```
tessera/
├─ CLAUDE.md
├─ diary.md                   # Claude's session log (where work left off)
├─ LICENSE                    # GPL-3.0
├─ restore-taskbar.cmd        # one-click recovery of the stock taskbar
├─ Cargo.toml                 # [workspace], shared lints (no unwrap/expect/panic, SAFETY comments, missing docs)
├─ rust-toolchain.toml        # pinned compiler version
├─ clippy.toml                # re-allows unwrap/expect/panic inside tests only
├─ .github/workflows/ci.yml   # fmt, clippy, tests, x64 + ARM64 release builds
├─ crates/
│  ├─ tessera-win/            # ALL unsafe/Win32/COM/WinRT code + adapters
│  │  ├─ src/version.rs       # RtlGetVersion + UBR, build checks, minimum-version gate
│  │  ├─ src/dialog.rs        # native message boxes for errors shown before any UI exists
│  │  ├─ src/message_loop.rs  # GetMessage loop, RAII thread hotkeys and timers
│  │  ├─ src/console.rs       # console close / Ctrl+C handler
│  │  ├─ src/instance.rs      # single-instance named mutex (RAII)
│  │  ├─ src/monitor.rs       # monitor rect + DPI
│  │  ├─ src/window.rs        # shell surface + flyout windows, window procedure, session end
│  │  ├─ src/datetime.rs      # local time, dates and weekday names in the user's regional format
│  │  ├─ src/gfx.rs           # D3D11 → D2D → DirectComposition device, surfaces, Canvas
│  │  ├─ src/handles.rs       # RAII wrappers (Hwnd hooks, HIcon, ComPtr helpers…)
│  │  ├─ src/com.rs           # per-thread COM apartment (RAII)
│  │  ├─ src/top_windows.rs   # enumerate top-level windows, facts for the filter, AUMID/app identity
│  │  ├─ src/shellhook.rs     # RegisterShellHookWindow, SetWinEventHook → ShellEvent
│  │  ├─ src/window_actions.rs # activate (with Alt-tap fallback for the foreground lock), minimize
│  │  ├─ src/icons.rs         # app icons → Pixels (shell image factory, WM_GETICON fallback, WIC)
│  │  ├─ src/explorer.rs      # find/hide/restore Shell_TrayWnd + Shell_SecondaryTrayWnd
│  │  ├─ src/appbar.rs        # SHAppBarMessage (reserve screen space)
│  │  ├─ src/tray/            # system tray host (see 6.1.4)
│  │  ├─ src/apps.rs          # shell:AppsFolder enumeration, launching
│  │  ├─ src/jumplist.rs      # AutomaticDestinations / CustomDestinations parsing
│  │  ├─ src/keyboard.rs      # low-level keyboard hook (Win key)
│  │  ├─ src/notifications.rs # UserNotificationListener (WinRT)
│  │  ├─ src/media.rs         # GlobalSystemMediaTransportControls
│  │  ├─ src/audio.rs         # IAudioEndpointVolume
│  │  ├─ src/network.rs       # network state watcher (NetworkInformation + WLAN signal events)
│  │  ├─ src/backdrop.rs      # Mica / Acrylic / blur, per OS version
│  │  ├─ src/desktop_layer.rs # WorkerW/Progman placement for widgets
│  │  └─ src/adapters/        # undocumented-API adapters (section 7)
│  ├─ tessera-ui/             # renderer + element tree + layout + animation
│  ├─ tessera-skin/           # skin loading, tokens, layout files, hot reload
│  ├─ tessera-config/         # data folder paths, logging setup, config/pins/layout persistence (TOML)
│  ├─ tessera-model/          # pure logic: window grouping, pins merge, search ranking,
│  │                          # notification counting. NO Windows calls → fully unit-testable
│  ├─ tessera-ipc/            # named-pipe JSON-lines protocol between processes
│  └─ tessera-ext/            # extension manifest parsing, permissions, Luau sandbox + API
├─ apps/
│  ├─ tessera/                # main shell exe: taskbar/, startmenu/, island/, tray UI
│  ├─ tessera-extensions/     # extension host exe: built-in widgets + Luau runtime
│  └─ tessera-watchdog/       # supervisor exe (keep < 2 MB RAM, minimal deps)
├─ sdk/
│  ├─ tessera.d.luau          # Luau type definitions of the extension API (editor autocomplete)
│  └─ examples/               # example extensions, one per extension point
├─ skins/
│  ├─ windows11/
│  ├─ windows10/
│  ├─ classic7/
│  └─ minimal/
├─ packaging/
│  ├─ app.manifest            # embedded exe manifest
│  ├─ app.rc                  # resource script that embeds app.manifest (used by each app's build.rs)
│  ├─ sparse/AppxManifest.xml # sparse package for identity (notifications)
│  └─ installer/              # Inno Setup script
└─ docs/
   ├─ manual-tests.md
   ├─ architecture.md         # how the codebase works (Phase 7)
   ├─ skin-authoring.md       # skins + icon packs (Phase 7)
   └─ extension-authoring.md  # widgets + extensions (Phase 7)
```

### 2.3 Threading model (shell process)
- **UI thread**: COM initialized as STA (`CoInitializeEx(COINIT_APARTMENTTHREADED)`). Owns all windows, the renderer and the shell hooks. Never blocks.
- **Worker pool** (2–4 threads, plain `std::thread` + `crossbeam-channel`): COM initialized as MTA. Icon extraction, app enumeration, search, jump list parsing, file I/O.
- **WinRT async** (notifications, media): run on a worker, block with `.get()` there, send results to the UI thread.
- **No tokio in the core shell.** (An optional email extension may use its own runtime as an external extension, see 6.6.)

### 2.4 Startup sequence (`tessera.exe`)
1. Set the panic hook (log, restore explorer taskbar, exit with code 101).
2. Single-instance check (named mutex `Local\TesseraShell`).
3. Load config + skin (fall back to the built-in default skin on any error).
4. Create taskbar window(s) and paint the first frame (target < 300 ms).
5. **Then** hide the explorer taskbar(s). Never hide before ours is visible.
6. Start shell hooks, tray host, keyboard hook.
7. Lazy-start background work: app index, icon cache warmup, notification listener.

### 2.5 Shutdown and failure (all paths must restore explorer's taskbar)
- Normal exit, `WM_ENDSESSION`, Ctrl+C in console, panic hook, watchdog on repeated crashes.
- **Panic hotkey**: `Ctrl+Alt+Shift+F12` exits Tessera immediately and restores the stock taskbar. Registered with `RegisterHotKey` in Phase 0 and never removed.
- `tessera.exe --safe-mode`: default skin, no plugins, no widgets, no undocumented adapters.
- `tessera.exe --restore-explorer`: just restores explorer's taskbar and exits (a recovery tool, also in the Start menu folder).
- Save explorer's original taskbar state (e.g., its auto-hide setting) to `state.toml` before changing it, and restore it exactly.

---

## 3. Toolchain setup (for the owner, on Windows)

Development **must** happen on Windows. Cross-compiling from Linux/macOS isn't supported for this project.

1. Install **Visual Studio 2022 Build Tools** → workload "Desktop development with C++" (includes MSVC and the Windows SDK). The latest Windows 11 SDK still builds programs that run on Windows 10.
2. Install **Rust**: https://rustup.rs → default host `x86_64-pc-windows-msvc`.
3. `rustup component add clippy rustfmt`
4. Optional: `rustup target add aarch64-pc-windows-msvc`
5. Editor: VS Code + the **rust-analyzer** extension.
6. Install **Git**, and **Claude Code** for Windows.
7. Before the first run that hides the taskbar, read the recovery steps in section 11.1.

Daily commands:
```powershell
cargo build --workspace                 # debug build
cargo run -p tessera                    # run the shell (know the recovery steps in 11.1 first)
cargo run -p tessera -- --safe-mode
cargo build --workspace --release       # optimized build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

---

## 4. Dependencies (approved list)

Use `cargo add` to get the latest versions. **Anything not on this list needs the owner's OK.** Prefer what Windows already provides over a crate.

| Crate | Purpose | Where |
|---|---|---|
| `windows` | Official Microsoft bindings for Win32, COM, WinRT | tessera-win |
| `windows-core` | COM/WinRT core types (`implement` macro for COM callbacks) | tessera-win |
| `windows-registry` | Registry access (official, safe) | tessera-win |
| `taffy` | Flexbox/grid layout engine for the UI tree | tessera-ui |
| `resvg` (+ `usvg`, `tiny-skia`) | Render skin SVGs to bitmaps once, then cache as D2D bitmaps | tessera-ui / tessera-skin |
| `serde`, `toml`, `serde_json` | Config, skins, IPC | config, skin, ipc |
| `notify` | Watch skin/config files for hot reload | tessera-skin |
| `nucleo-matcher` | Fast fuzzy matching for Start search | tessera-model |
| `crossbeam-channel` | Worker ↔ UI thread messaging | everywhere |
| `tracing`, `tracing-subscriber`, `tracing-appender` | Logging to rotating files | everywhere |
| `anyhow`, `thiserror` | Error handling (`anyhow` in apps, `thiserror` in libraries) | everywhere |
| `mlua` (features `luau`, `send`) | Luau scripting for extensions and custom widgets (built-in sandbox, memory limit, interrupt callback for CPU limits) | tessera-ext / tessera-extensions only |
| `embed-resource` | Embed the manifest and icon at build time (`build.rs`) | apps/* |
| `cfb` | Read OLE compound files (jump list `AutomaticDestinations`) | tessera-win |

**Explicitly not allowed:** tokio (core shell), any webview, egui/iced/slint/winit (we own the window and message loop), image crates (Windows Imaging Component does that), giant "utility" crates.

### `windows` crate features (starting set)
Add features as needed. If the build says a function is missing, it names the feature to add.
```toml
[dependencies.windows]
features = [
  "Win32_Foundation",
  "Win32_System_Com",
  "Win32_System_Threading",
  "Win32_System_LibraryLoader",
  "Win32_System_Registry",
  "Win32_System_Power",
  "Win32_System_Shutdown",
  "Win32_System_Performance",
  "Win32_System_RemoteDesktop",
  "Win32_System_Pipes",
  "Win32_System_Ole",
  "Win32_Security",
  "Win32_Storage_FileSystem",
  "Win32_UI_WindowsAndMessaging",
  "Win32_UI_Shell",
  "Win32_UI_Shell_Common",
  "Win32_UI_Shell_PropertiesSystem",
  "Win32_UI_Accessibility",          # SetWinEventHook
  "Win32_UI_Input_KeyboardAndMouse",
  "Win32_UI_HiDpi",
  "Win32_UI_Controls",
  "Win32_Graphics_Gdi",
  "Win32_Graphics_Dwm",
  "Win32_Graphics_Direct2D",
  "Win32_Graphics_Direct2D_Common",
  "Win32_Graphics_DirectWrite",
  "Win32_Graphics_DirectComposition",
  "Win32_Graphics_Direct3D",
  "Win32_Graphics_Direct3D11",
  "Win32_Graphics_Dxgi",
  "Win32_Graphics_Dxgi_Common",
  "Win32_Graphics_Imaging",          # WIC
  "Win32_System_Com_StructuredStorage", # PROPVARIANT helpers
  "Win32_System_Variant",
  "Win32_Storage_EnhancedStorage",   # PKEY_AppUserModel_ID
  "Win32_Storage_Packaging_Appx",    # GetApplicationUserModelId (packaged processes)
  "Win32_Media_Audio",
  "Win32_Media_Audio_Endpoints",
  "Win32_Devices_FunctionDiscovery", # PKEY_Device_FriendlyName for audio
  "Win32_NetworkManagement_WiFi",    # Wi-Fi signal quality notifications (network indicator)
  "Networking_Connectivity",         # NetworkInformation: connection state, signal bars
  "Foundation",
  "Foundation_Collections",
  "UI_Notifications",
  "UI_Notifications_Management",     # UserNotificationListener
  "Media_Control",                   # media session widget
  "ApplicationModel",
]
```

### Release profile
```toml
[profile.release]
opt-level = 3
lto = true
codegen-units = 1
strip = true
panic = "unwind"   # keep unwind: we use catch_unwind at plugin/callback boundaries
```

### Exe manifest (`packaging/app.manifest`, embedded in every exe)
- `dpiAwareness`: **PerMonitorV2**
- Common Controls v6
- `supportedOS` GUIDs for Windows 10/11 (so version APIs and DPI work correctly)
- `activeCodePage`: UTF-8
- For `tessera.exe` only, once the sparse package exists: `<msix>` identity element (see 6.3.2)

---

## 5. UI engine (`tessera-ui`)

A small **retained-mode** UI toolkit built for this shell only. Keep it simple; it doesn't need to be a general-purpose framework.

**Split (because `unsafe` is only allowed in `tessera-win`):** the GPU and window code lives in `tessera-win` (`window.rs`: surface windows and their window procedure; `gfx.rs`: `GraphicsDevice`, `WindowSurface`, `Canvas`; `monitor.rs`: monitor rect and DPI). `tessera-ui` is safe Rust on top: `geometry` (DIP→pixel `Scale`, `Color`), `scene` (a frame as a list of `DrawCommand`s, unit-testable), and `presenter` (`Presenter<B: Backend>` with device-loss recovery, tested with a fake backend; `DirectBackend` is the real one). Window procedures never run app code: they queue `LoopEvent::Window` events that `message_loop::run` delivers after dispatch (session end is the one synchronous exception).

### 5.1 Rendering pipeline
- Each shell surface (taskbar per monitor, Start menu, island, flyouts, each widget) is a top-level window created with `WS_EX_NOREDIRECTIONBITMAP` (plus `WS_EX_TOOLWINDOW`, `WS_EX_TOPMOST` where needed, `WS_EX_NOACTIVATE` for the island).
- One shared **D3D11 device** (`D3D11_CREATE_DEVICE_BGRA_SUPPORT`) → **D2D device** → per-window **DirectComposition** target + visual tree.
- Content is drawn with `ID2D1DeviceContext` into `IDCompositionSurface` (BeginDraw/EndDraw), only for **dirty regions**.
- Animations (island expand, menu fade/slide, hover highlight) use **DirectComposition animations** on visual properties (offset, opacity, scale, clip). The compositor runs them, with zero CPU per frame.
- Handle **device loss** (`D2DERR_RECREATE_TARGET`, DXGI device removed): recreate devices and redraw. Must not crash.
- Text: DirectWrite with a shared `IDWriteFactory`. Cache `IDWriteTextLayout` per element until text/size/style changes.
- Icons: received as `HBITMAP`/`HICON` from the shell → convert once to `ID2D1Bitmap1` via WIC → cache by (path/AUMID, size, DPI).

### 5.2 Element tree
- Elements: `Box` (background, border, radius, shadow), `Text`, `Image` (bitmap/SVG), `Icon`, `Stack`, `Row`, `Column`, `Grid`, `Scroll`, `Spacer`.
- Layout via `taffy` (flexbox + grid). Measure text with DirectWrite.
- Style properties come from the skin (section 9) via tokens; elements reference tokens, not raw values.
- Input: hit-testing on the tree; hover/press/focus states; mouse wheel; drag & drop (internal reorder plus files dropped onto taskbar icons, which opens them with that app).
- **Keyboard navigation and accessibility**: Tab/arrow navigation in Start and menus. Expose a basic UI Automation provider (names/roles for buttons and list items) in a later phase. Screen reader support matters for a shell.

### 5.3 DPI and monitors
- PerMonitorV2: handle `WM_DPICHANGED`, re-layout and re-rasterize SVG/icons at the new scale.
- Listen to `WM_DISPLAYCHANGE` and `WM_SETTINGCHANGE` (work area, theme, accent color) and rebuild per-monitor taskbars.

### 5.4 Backdrops (OS-specific, in `tessera-win/backdrop.rs`)
| Effect | Windows 11 (22621+) | Windows 10 |
|---|---|---|
| Mica / Acrylic | `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE)` | n/a → fall back to Acrylic/blur |
| Acrylic / blur | same as above | `SetWindowCompositionAttribute` (undocumented, adapter) with `ACCENT_ENABLE_ACRYLICBLURBEHIND`; known drag lag on some builds → switch to `ACCENT_ENABLE_BLURBEHIND` while moving/resizing |
| Rounded corners | `DWMWA_WINDOW_CORNER_PREFERENCE` | drawn by our renderer (clip + radius) |
| Fallback | solid color from skin | solid color from skin |

Respect "Transparency effects" off, high contrast mode, and the battery saver setting.

---

## 6. Feature specifications

### 6.1 Taskbar

#### 6.1.1 Explorer integration (`tessera-win/explorer.rs`)
- Find `Shell_TrayWnd` (primary) and all `Shell_SecondaryTrayWnd` (other monitors).
- Hide with `ShowWindow(SW_HIDE)`. Set explorer's appbar to auto-hide (`SHAppBarMessage(ABM_SETSTATE, ABS_AUTOHIDE)`) so it frees the work area; remember the original state.
- Explorer sometimes re-shows its taskbar (auto-hide slides it in when the mouse touches the edge, Start button, Win key, display changes, explorer restart). `explorer::TaskbarWatch` hooks `EVENT_OBJECT_SHOW` on explorer's process only (filtered to the two taskbar classes) and `HiddenTaskbar::hide_again` re-hides; the watch is dropped before any restore. Emergency restore paths (panic, console close, session end) call `explorer::block_hiding()` first. Done in Phase 1; the watch doesn't follow a restarted explorer (that's `TaskbarCreated`, Phase 2).
- Register for the `TaskbarCreated` message: explorer restarted → re-hide, re-register tray, rebuild.
- Reserve our own space with the AppBar API (`ABM_NEW`, `ABM_SETPOS`) per monitor, any edge.

#### 6.1.2 Window tracking (`tessera-win/windows.rs`, `shellhook.rs`)
- Initial list: `EnumWindows`, filtered to "taskbar-worthy" windows: visible, not `WS_EX_TOOLWINDOW` unless `WS_EX_APPWINDOW`, no owner (or owner hidden), not cloaked (`DWMWA_CLOAKED` → hides windows on other virtual desktops and suspended UWP), not a stand-alone top-level `Windows.UI.Core.CoreWindow` (Windows' own surfaces: Start, Search, notification center, Quick Settings…; Store apps are `ApplicationFrameWindow`s containing one), non-empty title or app window.
- Live updates: `RegisterShellHookWindow` (`HSHELL_WINDOWCREATED`, `WINDOWDESTROYED`, `WINDOWACTIVATED`/`RUDEAPPACTIVATED`, `REDRAW` for title changes, `WINDOWREPLACED/REPLACING` for hung-window ghosts; `FLASH` comes with the attention indicator), plus out-of-context `SetWinEventHook` for `EVENT_SYSTEM_FOREGROUND` and `EVENT_OBJECT_CLOAKED/UNCLOAKED`. `EVENT_OBJECT_NAMECHANGE` is deliberately not hooked: it fires system-wide for every accessible object and would wake the shell constantly; `HSHELL_REDRAW` covers taskbar window titles. Add `EVENT_SYSTEM_MINIMIZESTART/END` only when a feature needs them. WinEvent callbacks run while the loop waits, so they queue the event and post a thread wake-up message (`post_event_and_wake`).
- Store app frames (`ApplicationFrameHost.exe`) lose their `CoreWindow` child while minimized; the identity is then reported as provisional and the tracker keeps the previously known app.
- **App identity (grouping key)**: `SHGetPropertyStoreForWindow` → `PKEY_AppUserModel_ID`. If missing, use the process image path (`QueryFullProcessImageNameW`). UWP apps hosted in `ApplicationFrameHost.exe`: find the child `Windows.UI.Core.CoreWindow` and use its process/AUMID.
- Icons (on the icon worker thread, one icon per app at the exact pixel size): shell icon of the AUMID (`shell:AppsFolder`) via `IShellItemImageFactory`, then the shell icon of the exe, then `WM_GETICON` (with `SendMessageTimeoutW`, 50 ms, `SMTO_ABORTIFHUNG`, never hang on a frozen app), then the class icon. Sharp shell icons come first because window icons are often 32 px and blur at 150%+. Converted with WIC to premultiplied BGRA `Pixels`; the UI keeps the pixels and re-uploads them to the GPU after device loss. Apps that change their icon at runtime (badges) are refreshed in Phase 2.
- Worker → UI wake-ups use `LoopWaker` (a thread message); `LoopWaker::current()` also forces the UI thread's message queue to exist, since posts to a queue-less thread are silently lost.
- Hung windows: show them, never block on them (`IsHungAppWindow`).

#### 6.1.3 Taskbar UI and behaviour
- Position: bottom/top/left/right; per-monitor taskbars (option: all monitors / primary only; on each monitor show all windows or only that monitor's windows).
- Modes: **Win11 style** (centered or left icons), **Win10 style** (left aligned, optional labels), **Classic** (labels, never combine).
- Combine: always / when full / never (with labels). Small icons option. Auto-hide option.
- Pinned + running merged (pin order from `pins.toml`). Running indicator, active indicator, attention flash.
- Click: activate; click active window → minimize; group with several windows → thumbnail list.
- Middle-click → new instance. Shift+click → new instance. Ctrl+Shift+click → run as admin.
- Hover → live thumbnails (`DwmRegisterThumbnail`) with title + close button; hovering a thumbnail previews that window (optional "peek").
- Right-click → jump list (recent/pinned/tasks), pin/unpin, close window(s), "open file location".
- Drag to reorder pins. Drop files on an icon → open with that app.
- **Progress bars and overlay badges** (`ITaskbarList3`): research item (see section 13). Apps send these to the stock taskbar; capturing them needs a prototype.
- Windowing actions: `SetForegroundWindow` (use a shell-hook/`AllowSetForegroundWindow`-friendly path, a fallback with a synthetic `Alt` key press if foreground lock blocks us), `ShowWindowAsync(SW_MINIMIZE/SW_RESTORE)`, `PostMessage(WM_SYSCOMMAND, SC_CLOSE)`.
- Hotkeys: Win+1..9 activates pinned/running apps in order, Win+T cycles focus. (Explorer may still own these. Verify on both OS versions; if needed, handle them in the keyboard hook.)
- Hide automatically when a fullscreen app/game is in the foreground on that monitor (`SHQueryUserNotificationState` + window rect check).
- Show desktop button (right end): toggles minimize-all / restore.

#### 6.1.4 System tray (`tessera-win/tray/`)
The hardest part of the taskbar. Apps call `Shell_NotifyIcon`, which sends `WM_COPYDATA` to a window of class `Shell_TrayWnd`.
- **Approach**: study **ManagedShell** (C#, used by Cairo Desktop and RetroBar), which registers its own `Shell_TrayWnd`-class window to receive tray messages and forwards them so explorer keeps working. Port the approach to Rust. Check its license and credit it in `NOTICE` if code is translated.
- Parse `NOTIFYICONDATA` (both 32/64-bit layouts and all versions), track icons by (hwnd, uID) or GUID, handle `NIM_ADD/MODIFY/DELETE/SETVERSION/SETFOCUS`, balloon info (forward to the island as a notification source).
- Send mouse events back to icon owners using the correct `NOTIFYICON_VERSION_4` message format (`WM_CONTEXTMENU`, `NIN_SELECT`, `NIN_KEYSELECT`, popup open/close), calling `AllowSetForegroundWindow` for the owner process first.
- On startup, broadcast `TaskbarCreated` so running apps re-add their icons.
- Because Tessera's window has the class `Shell_TrayWnd`, anything that looks up Explorer's taskbar by class must skip windows of Tessera's own process (`explorer::primary_taskbar` does). `SHAppBarMessage` calls (Tessera's own included) now pass through the tray host to Explorer.
- Steps: 5a receive icons (done: icon list rules in `tessera-model::tray`), 5b-1 draw + clicks (done), 5c-1 overflow panel + placement (done), 5c-2 drag icons between bar and panel (done, saves `tray.toml`), 5b-2a own tooltips (done), 5b-2b `Shell_NotifyIconGetRect` answers + following the bar's rect (done).
- Icon positions (`Shell_NotifyIconGetRect`, `WM_COPYDATA` with `dwData` 3, decoded in `tray/wire.rs`): answered by the tray host itself and never passed on to Explorer (its hidden taskbar would give wrong positions). The question arrives inside the app's call, so the app keeps a table in the host up to date after every event (`TrayHost::set_icon_rects`, built by `taskbar::tray::icon_rects`): a bar icon answers with its slot, a hidden icon with its panel cell while the panel is open, else with the ^ button; unknown or not-shown icons answer 0 ("not found"). Each corner is packed as `MAKELONG(x, y)` (`tessera-model::tray::corner_reply`). The tray window is moved with the bar (`TrayHost::set_rect`) on DPI, display and AppBar changes.
- Pictures: the tray host copies each icon (`CopyIcon`) while the request is handled, because apps may destroy theirs right after `Shell_NotifyIcon` returns; copies get never-reused picture numbers and are destroyed when no icon refers to them. The copy is converted to pixels on the UI thread (an in-memory icon, no I/O, no other process; an exception to "icon extraction on workers").
- Mouse: moves and presses are passed to the app as well as clicks (`tessera-model::tray::callback_messages`, formats 0/3/4; double-clicks detected with the user's settings); `AllowSetForegroundWindow` for the app before presses/clicks so its menu can come to the front. Icons of closed windows are dropped on the next press or new icon.
- Overflow: a ^ button left of the tray icons (only when some icons are hidden) opens a flyout panel (`taskbar/overflow.rs`, grid of up to 5 per row, takes focus like the calendar; the flyout window code is shared in `taskbar/flyout.rs`). Where an icon goes (`tessera-model::tray_placement`), first rule wins: the user's `tray.toml` (`[[icon]]` with `program`, optional `id` or `guid`, `place = "bar" | "hidden"`), then Explorer's own icons stay on the bar (Windows always shows them, and they have no "show" setting), then the user's Windows settings (`tray_promoted` adapter: Win11 per-icon `IsPromoted`; Win10 only the "Always show all icons" switch), else hidden, as new icons on Windows 11. The most precise rule wins (GUID, then id, then program only).
- Dragging (`tessera-model::tray_drag` rules, `taskbar/tray_drag.rs`): a left press becomes a drag past Windows' drag distance (`SM_CXDRAG`/`SM_CYDRAG`, `DragDetect` rule); the source window holds the mouse (`Window::capture_mouse`, RAII `MouseCapture`; `WindowEvent::CaptureLost` cancels). Bar icon → ^ button (shown during the drag even when nothing is hidden) or the panel, which opens without focus on hovering ^ and takes focus after a drop. Panel icon → the bar's tray area. Esc (a thread hotkey held only while dragging, since the bar never has focus) or a right press cancels. The app gets its press but nothing after it. The moved icon is saved to `tray.toml` by GUID if it has one, else program + id (`TrayFile::set_place` replaces the entry for that exact icon; the file is rewritten, comments are lost), on a background thread (`taskbar/saver.rs`, shared with pins); a damaged `tray.toml` is never overwritten. No reordering on the bar yet (icons stay oldest first).
- Tooltips are drawn by Tessera (not the native tooltip control), so skins can style them (`taskbar/tooltip.rs`). They appear when the pointer rests on a tray icon, after Windows' own hover delay (`TME_HOVER` → `PointerEvent::Hover`, no timer of ours), and move straight to a neighbouring icon. The tooltip window (`create_tooltip`) is click-through (`WS_EX_TRANSPARENT` → `HTTRANSPARENT`). Win11 look: dark, rounded, 12 DIP text measured with DirectWrite (`gfx::measure_text`), wrapped at 400 DIP, centred above the icon and kept on its monitor (below the icon if there's no room above). Version-4 apps that didn't ask for the standard tip (`NIF_SHOWTIP` missing) get `NIN_POPUPOPEN`/`NIN_POPUPCLOSE` to show their own pop-up instead (`TrayIcon::hover_action`). Hidden while a button is held or dragging, on press, leave, panel close and bar changes. Tray icons only; tooltip text is never logged above debug.
- A modify for an unknown icon is taken as an add when it carries a picture (refused otherwise): some apps answer `TaskbarCreated` with a modify only, Explorer's own volume icon among them depending on timing, and never retry with an add.
- *Finding (Win11 26300):* Explorer's own volume icon ("Speakers: 36%") arrives through `Shell_NotifyIcon` like any app's, and so does the battery icon (tooltips work for both); check network too before building our own versions.
- Network indicator (Explorer doesn't send a network icon through `Shell_NotifyIcon` on Win11 26300, unlike volume and battery, which stay Explorer's own icons for now). Steps: N1 state watcher (done), N2 drawing on the bar (done: a 32 DIP column between the tray icons and the clock, `bar::network_slot`; symbols in `taskbar/network.rs::network_glyphs`, drawn as a faint full symbol plus the bars received, like Windows; Windows' symbol font per version, also used for the ^ button), N3 click (`ms-availablenetworks:`, fallback `ms-settings:network`), right-click menu (Network & Internet settings, troubleshooter) and tooltip. `tessera-win::network::NetworkWatch` runs one thread (COM MTA) woken by `NetworkInformation.NetworkStatusChanged` and WLAN signal-quality notifications (skipped without Wi-Fi); it reads every connected profile and reports only changes. Which connection and icon: `tessera-model::network` (internet connection first; else best local-only one, wireless before wired because virtual switches look wired; sign-in-page networks count as local; a cable without internet shows the "offline" globe, since a WSL/Hyper-V virtual switch is indistinguishable from a cable and always "connected"; bars capped at 4, unknown wireless strength shows full). The network name is never logged. *Finding (Win11 26300):* `WlanRegisterNotification` returns access denied without location permission (24H2+ treats Wi-Fi details as location data), so live signal-bar updates are skipped (logged once as info); the bars still refresh on every other network change.
- Built-in tray items drawn by us: **clock/date** (click → calendar flyout; option for seconds), **volume** (`IAudioEndpointVolume`; scroll to change; click → mini mixer; right-click → open sound settings), **network** and **battery** (status icons, click opens `ms-settings:` / Quick Settings via `ms-actioncenter:` if available), **notification count** (opens the island's expanded view).

### 6.2 Start menu

#### 6.2.1 Data sources
- **All apps**: enumerate `shell:AppsFolder` (`FOLDERID_AppsFolder` via `IShellItem` / `IEnumShellItems`). This yields classic Win32 shortcuts *and* Store/MSIX apps, each with a parsing name (AUMID or path), display name, and icon. Run on a worker; cache to `%LOCALAPPDATA%\Tessera\cache\apps.json`; refresh on change (watch the Start Menu `Programs` folders with `notify`, plus a refresh when the menu opens if the cache is older than N minutes).
- **Launching**: `ShellExecuteExW` on `shell:AppsFolder\<parsing name>`; or `IApplicationActivationManager::ActivateApplication` for AUMIDs. "Run as administrator" → verb `runas`.
- **Pins**: our own `pins.toml`. One-time "Import from Windows" attempt:
  - Taskbar pins: `.lnk` files in `%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar` + order from `HKCU\...\Explorer\Taskband` (best effort).
  - Start pins: Win11 `start2.bin` and the Win10 tile database are undocumented → import is best-effort inside an adapter, and allowed to fail gracefully.
- **Recommended / recent**: `%APPDATA%\Microsoft\Windows\Recent` (`.lnk` files) + jump list files (`AutomaticDestinations-ms`, OLE compound files via `cfb`; `CustomDestinations-ms`). Respect the Windows privacy setting "Show recently opened items".
- **User tile**: account picture from `%APPDATA%\Microsoft\Windows\AccountPictures` (or `SHGetUserPicturePath` fallback), display name via `GetUserNameExW(NameDisplay)`.

#### 6.2.2 Layouts (chosen in settings, styled by skins)
- **Windows 11**: search box, pinned grid (pages), "All apps" button, Recommended section, user + power at the bottom.
- **Windows 10**: left rail (user, documents, pictures, settings, power), alphabetic all-apps list with letter jump, right side pinned grid with groups (static tiles, no live tiles).
- **Classic (Windows 7)**: two columns, pinned/recent programs left, places right, search at the bottom.

#### 6.2.3 Search
- Opens instantly on typing (when Start is open, keystrokes go to search).
- Sources, in order: apps (fuzzy via `nucleo-matcher`, ranked by match score + launch frequency stored in `usage.toml`), settings pages (a built-in table of `ms-settings:` URIs with keywords, for Win10 and Win11), Control Panel items, files/folders via **Windows Search** (`SystemIndex` over OLE DB, query on a worker, cancel on new keystroke), inline calculator, `>` prefix runs a command.
- No web search by default (privacy). Optional, off by default.

#### 6.2.4 Interaction
- Opens on: Start button click, **Win key** (alone), `Ctrl+Esc`.
- **Win key handling** (`tessera-win/keyboard.rs`): `WH_KEYBOARD_LL` hook on a dedicated thread with its own message loop (the hook callback must return within a few ms or Windows removes it). On Win down→up with no other key in between: swallow it so explorer's Start doesn't open (inject a harmless dummy key event between down and up, the technique used by Open-Shell and similar tools), then post "toggle Start" to the UI thread. Win+<key> combos pass through untouched.
- Item context menu: open, run as admin, open file location, pin/unpin to Start, pin/unpin to taskbar, uninstall (opens `ms-settings:appsfeatures`, or the app's Programs and Features entry for Win32).
- Power menu: lock (`LockWorkStation`), sign out / restart / shut down (`ExitWindowsEx` with the right privilege; or `InitiateShutdownW`), sleep/hibernate (`SetSuspendState`), switch user. Respect the policy and registry settings that hide some of these.
- Closes on: Esc, focus loss, launching something, Win key again.
- **Performance**: build the Start window once and keep it hidden. Open must take < 100 ms warm. First paint of the app list can be progressive (names first, icons as they load).

### 6.3 Notification island

#### 6.3.1 Behaviour
- A pill at the top center of the primary monitor (configurable: monitor, offset, auto-hide when empty).
- **Collapsed**: row of app icons with **count badges** (WhatsApp 3, Telegram 12, Outlook 5…). Optional clock/media mini-info.
- **New notification**: animates open for ~3 s showing app icon, title and first line, then collapses back. Queue multiple events, coalescing per app.
- **Hover/click**: expands into a list grouped by app (latest N per app). Click an entry or app icon → focus that app's window (or launch it) and clear its count. Dismiss buttons.
- Do Not Disturb toggle; auto-DND during fullscreen apps/games and when Windows Focus Assist / Do Not Disturb is on (`SHQueryUserNotificationState`).
- Per-app settings: show/hide, show content or counts only (privacy), custom icon, priority.
- Window: `WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, click-through outside the pill (`WM_NCHITTEST` → `HTTRANSPARENT`).

#### 6.3.2 Notification sources (plugin trait in `tessera-model` + implementations in `tessera-win`)
```rust
pub trait NotificationSource: Send {
    fn id(&self) -> &'static str;
    fn start(&mut self, tx: crossbeam_channel::Sender<NotifEvent>) -> anyhow::Result<()>;
    fn stop(&mut self);
}

pub enum NotifEvent {
    Added   { app: AppKey, id: String, title: String, body: String, time: SystemTime },
    Removed { app: AppKey, id: String },
    Count   { app: AppKey, count: u32 },   // authoritative count from a source that knows it
    Clear   { app: AppKey },
}
```
Sources, in implementation order:
1. **Toast listener**: `Windows.UI.Notifications.Management.UserNotificationListener` (Win10 1607+, Win11). Request access (`RequestAccessAsync`), read existing notifications (`GetNotificationsAsync(NotificationKinds::Toast)`), and subscribe to `NotificationChanged`. If that event isn't delivered to non-UWP apps on some builds, fall back to re-querying on a debounce, triggered by a notification-related WinEvent or a slow 2 s timer *only while* the island is enabled (document which path is used). **Requires package identity**:
   - Create a **sparse package** (`packaging/sparse/AppxManifest.xml`) declaring `<uap3:Capability Name="userNotificationListener"/>`, with `AllowExternalContent` pointing to the install folder.
   - The `tessera.exe` manifest gets the matching `<msix publisher=… packageName=… applicationId=…/>` element.
   - Sign the package (dev: self-signed cert trusted on the test VM; release: real code signing, section 10). Register with `Add-AppxPackage -Path tessera-sparse.msix -ExternalLocation <installdir>`.
   - Sparse packages need Win10 2004+, which our 22H2 minimum covers.
   - Tip for users (show in settings): in Windows notification settings, turn off **banners** for apps shown in the island. Notifications still go to the notification center (so we see them) but Windows stops showing its own pop-ups.
2. **Tray balloons**: `NIF_INFO` from the tray host (6.1.4).
3. **Window title counts**: regexes per app, e.g., `^\((\d+)\)` or `\((\d+)\)$`, configured in `island.toml`. Provides `Count` events. Cheap fallback for apps that put counts in their title.
4. **Taskbar overlay badges**: research item (section 13).
5. **Email (optional plugin, later)**: IMAP IDLE for generic accounts, Microsoft Graph for Outlook.com/M365, Gmail API. Built as an external extension (6.6), since it needs network and possibly tokio; sends counts via IPC. Credentials stored with Windows Credential Manager (`CredWriteW`), never in plain files.

Known app identities (seed list in `island.toml`; verify AUMIDs on a real machine):
WhatsApp (Store app), Telegram Desktop, Viber, Outlook (new and classic), Windows Mail, Thunderbird, Signal, Discord, Slack, Teams.

### 6.4 Desktop widgets (`tessera-extensions.exe`)

- Each widget is its own small window placed on the **desktop layer** (behind desktop icons, above the wallpaper) via `desktop_layer.rs`:
  - Classic technique: send `0x052C` to `Progman` to spawn a `WorkerW`, then parent the widgets to the correct `WorkerW`.
  - **Windows 11 24H2+ changed this hierarchy.** Implement it as an adapter with a version check, and fall back to bottom-most `HWND_BOTTOM` top-level windows that re-assert their z-order on `WM_WINDOWPOSCHANGING`.
  - Must survive explorer restarts (`TaskbarCreated`) and Win+D / "show desktop" (widgets stay visible).
- **Edit mode** (toggle from the tray menu, the right-click desktop menu entry if possible, or a hotkey): widgets show handles, drag to move, resize, snap to a configurable grid, guides for alignment; add/remove widgets from a gallery; per-widget settings panel.
- Layout saved per monitor configuration in `widgets.toml` (key = sorted monitor IDs + resolutions), so docking/undocking a laptop restores the right layout.
- Built-in widgets (Rust, in the host): clock & date, calendar month view, system monitor (CPU/RAM/disk/network via PDH counters, update interval ≥ 1 s, only while visible), media controls (`GlobalSystemMediaTransportControlsSessionManager`: title, artist, album art, play/pause/next), weather (needs network; provider configurable, e.g., Open-Meteo, no API key), quick notes (saved to a file), app/folder launcher.
- **Custom widgets** are Luau extensions using the `widget` extension point (6.6). Same sandbox, API and limits as every other extension.
- The host crashing must not affect the shell; the watchdog restarts it.

### 6.6 Extensions (third-party contributions)

Goal: let people extend the shell without recompiling it and without being able to crash or slow down the taskbar.

#### 6.6.1 Two tiers
1. **Script extensions (Luau)**: the default for contributors. Luau is a Lua dialect: small, fast, with a built-in sandbox mode and optional type annotations, so editors autocomplete the API from `sdk/tessera.d.luau`. Embedded via `mlua` (`luau` feature).
2. **External extensions (any language)**: separate executables that talk to the shell over the `tessera-ipc` named-pipe JSON-lines protocol. For heavy work that needs the network, async runtimes or native libraries (e.g., the email extension). Launched and supervised by the extension host; killed if they misbehave.

Native DLL plugins loaded into any Tessera process are **not supported** (no isolation; one bug would crash the shell).

#### 6.6.2 Process model
- All script extensions run in `tessera-extensions.exe`, never in `tessera.exe`.
- Extensions never draw inside the core shell. For taskbar/Start/island contributions they send **data** (text, icon, badge count, menu items, search results) over IPC, and `tessera.exe` renders it with the active skin. Widgets draw in their own windows inside the extension host.
- Each script runs in its own Luau state (`Lua::sandbox(true)`), with a memory limit (default 8 MB) and an interrupt callback that enforces a CPU time slice per callback (default 50 ms). On violation the extension is stopped, logged and shown as an error in settings; three failures in 10 minutes disable it until the user re-enables it.
- No polling: the API is event-driven (`on("window_created", fn)`, `on("notification", fn)`…) plus `timer.every(ms, fn)` with a 250 ms minimum (1 s for timers that run while the result isn't visible).

#### 6.6.3 Extension points (grow over time; each one is documented and has an example in `sdk/examples/`)
| Point | What it adds | Phase |
|---|---|---|
| `widget` | A desktop widget | 6 |
| `notification_source` | Counts/notifications for the island (same model as `NotifEvent`) | 6 |
| `taskbar_item` | A small item in the taskbar/tray area (text + icon + badge + click/menu actions) | 6 |
| `search_provider` | Results in Start search (query → list of results, debounced, with a time budget) | 6 |
| `command` | Named actions bindable to hotkeys, menus or the `>` prompt in Start | 6 |
| `theme_hook` | Read-only access to skin tokens so extensions match the active skin | 6 |

#### 6.6.4 Package format and permissions
```
extensions/<id>/
├─ extension.toml     # id, name, version, author, min_tessera, entry, extension points, permissions
├─ main.luau          # entry script (or `exe = "bin/foo.exe"` for external extensions)
└─ assets/
```
- Permissions are **declared** in `extension.toml` and **approved by the user** on install (and again when an update asks for more): `network` (allow-listed hosts), `open` (launch apps/URIs), `notifications_read`, `windows_read` (titles/app ids of open windows), `storage` (a private folder under `%APPDATA%\Tessera\extensions-data\<id>\`), `clipboard`. Without a permission the API function isn't present in the sandbox.
- No file system, process, `os`, `io`, `loadstring` of downloaded code, or FFI access in the sandbox. `require` only resolves modules inside the extension's own folder.
- Installed extensions live in `%APPDATA%\Tessera\extensions\`. Extensions bundled with a skin live in `skins/<skin>/extensions/` and follow the same rules.
- `--safe-mode` starts no extensions.

#### 6.6.5 Developer experience
- `docs/extension-authoring.md`: getting started, every extension point, permissions, limits, debugging.
- `sdk/tessera.d.luau` kept in sync with the API (a test checks every exposed function is declared).
- Hot reload: saving an extension file restarts that extension only. Extension `print`/errors go to a per-extension log viewable from settings.
- The API is versioned (`api_version` in `extension.toml`); breaking changes bump the major version and the host keeps the previous major working for at least one release.

### 6.5 Settings
- A settings window in `tessera.exe` (built with our own UI toolkit): taskbar, Start, island, widgets, extensions (install, permissions, enable/disable, logs), skins, startup, advanced (feature flags for adapters), about/diagnostics (versions, RAM usage, log folder button).
- Everything is also editable as TOML; the UI writes the same files. Hot reload on file change.
- Tray-less entry points: right-click on our taskbar → "Taskbar settings", Start → Tessera Settings.

---

## 7. Undocumented API adapters (`tessera-win/src/adapters/`)

Rules: each adapter has a `probe()` returning whether it's supported on this build, a feature flag in config (`[adapters] name = true` in `config.toml`, read by `tessera-config::config`; missing = on), logs which path it took, and has a documented fallback. Disabled in `--safe-mode` (`Config::effective`).

| Adapter | What | Fallback |
|---|---|---|
| `accent_policy` | Win10 acrylic/blur via `SetWindowCompositionAttribute` | solid color |
| `desktop_layer` | WorkerW parenting for widgets (pre-24H2 vs 24H2+ paths) | bottom-most windows |
| `virtual_desktops` | Internal `IVirtualDesktopManagerInternal` (GUIDs differ per build) for "move window to desktop", desktop switcher | Documented `IVirtualDesktopManager` only (`IsWindowOnCurrentVirtualDesktop`), plus cloak detection |
| `start_pins_import` | Read Win11 `start2.bin` / Win10 tile DB | No import; empty pins with defaults |
| `taskband_order` | Taskbar pin order from `Taskband` registry blob (`Favorites`, read-only). Implemented: the blob embeds the pins' `.lnk` file names as UTF-16 in order; shortcuts are sorted by where their name first appears (`tessera-model::pin_import`) | Alphabetical |
| `tray_promoted` | Which tray icons the user chose to show in Windows' settings (read-only). Win11: one key per icon under `HKCU\Control Panel\NotifyIconSettings` (`ExecutablePath`, possibly starting with a known-folder GUID; `UID` or `IconGuid`; `IsPromoted = 1` when shown). Win10: only the documented `EnableAutoTray = 0` ("Always show all icons"); the per-icon `IconStreams` blob is not read | Icons not in `tray.toml` start in the hidden panel (Explorer's own icons stay on the bar) |
| `immersive_shell` | Opening Quick Settings / Action Center / Win+X menu programmatically | Simulate the hotkey (`SendInput` Win+A / Win+N / Win+X), or `ms-settings:` |
| `overlay_badges` | Capture `ITaskbarList3` overlay/progress | Feature hidden |
| `tray_host` | Own `Shell_TrayWnd` window receiving `Shell_NotifyIcon` requests (undocumented `WM_COPYDATA` layout, `tray/wire.rs`). Lives in `src/tray/` rather than `src/adapters/`. Every tray, AppBar and `WM_COMMAND` message is also passed on to Explorer's tray window (500 ms timeout, skipped if hung), so Explorer keeps every icon and still answers AppBar requests. Kept in front of Explorer's window by re-asserting z-order whenever Explorer shows its taskbar (no timer) | No tray icons (they stay with Explorer's hidden taskbar) |

---

## 8. Windows 10 vs 11 differences (keep updated)

| Area | Windows 10 | Windows 11 |
|---|---|---|
| Backdrop | Acrylic via adapter or blur; no Mica | Mica/Acrylic via `DWMWA_SYSTEMBACKDROP_TYPE` |
| Rounded corners | Drawn by us | DWM corner preference |
| Explorer taskbar classes | `Shell_TrayWnd`, `Shell_SecondaryTrayWnd` | same (internals differ, XAML taskbar) |
| Desktop layer | Classic WorkerW | Changed in 24H2. Use the version-specific path |
| Start pins storage | Tile database (undocumented) | `start2.bin` (undocumented) |
| Quick Settings / notification center | Action Center (Win+A) | Quick Settings (Win+A), Notifications (Win+N) |
| Virtual desktop internal GUIDs | Per build | Per build (changed several times) |
| Tray icon "show" settings | `IconStreams` blob (not read); only "Always show all icons" (`EnableAutoTray`) is used | Per-icon keys under `NotifyIconSettings` (`tray_promoted` adapter) |
| Symbol font (^ button, network icon) | Segoe MDL2 Assets | Segoe Fluent Icons (same code points) |
| Wi-Fi signal notifications | Available | Need location permission on 24H2+ (skipped otherwise) |
| Default skin | `windows10` | `windows11` |

On first run, choose the default skin and Start layout based on the OS. The user can switch any time.

---

## 9. Skins (`tessera-skin`)

### 9.1 Structure
```
skins/<name>/
├─ skin.toml          # metadata + tokens
├─ taskbar.toml       # layout of taskbar parts
├─ start.toml         # Start layout variant + overrides
├─ island.toml
├─ assets/            # SVG preferred, PNG allowed (nine-slice supported)
└─ extensions/        # optional Luau extensions/widgets bundled with the skin (see 6.6)
```

### 9.2 Three levels
1. **Tokens** (most skins only need this):
```toml
[meta]
name = "Windows 11 Dark"
author = "Tessera"
version = "1.0.0"
min_tessera = "0.1.0"
base = "windows11"            # inherit everything not overridden

[tokens.color]
surface = "#202020CC"
surface_hover = "#FFFFFF14"
text = "#FFFFFF"
text_muted = "#FFFFFF99"
accent = "system"             # follow the Windows accent color
badge_bg = "#E81123"
badge_text = "#FFFFFF"

[tokens.shape]
radius_sm = 4
radius_md = 8
radius_lg = 12

[tokens.effect]
backdrop = "mica"             # mica | acrylic | blur | solid
shadow = "medium"

[tokens.font]
family = "Segoe UI Variable, Segoe UI"
size_body = 13
size_small = 11

[tokens.size]
taskbar_height = 48
taskbar_icon = 24
```
2. **Layout + assets**: rearrange taskbar parts (`start_button`, `search`, `pins_and_tasks`, `tray`, `clock`, `show_desktop`), alignment, spacing, custom SVG backgrounds/indicators.
3. **Luau extensions/widgets** bundled with the skin.

### 9.3 Rules
- **Light/dark variants** in one skin (`[tokens.color.light]` / `[tokens.color.dark]`), following the Windows app theme setting unless overridden.
- Hot reload: saving any skin file updates the shell within ~200 ms.
- Invalid skin → log a readable error (file, line, problem), show a toast in the island, keep the previous skin. Never crash.
- Skins are **data only** (plus sandboxed Luau extensions). No native code in skins.
- `docs/skin-authoring.md` is written in Phase 7 (see section 12). Doc comments in the code are still written as features land.
- Ship: `windows11`, `windows10`, `classic7`, `minimal`.

### 9.4 Icon packs
Replace app icons without touching the apps, like Android launcher icon packs. Independent of skins (a skin may bundle or suggest a pack).
- Location: `%APPDATA%\Tessera\icon-packs\<name>\` with a `pack.toml` (name, author, version) and one file per icon. **SVG preferred, PNG allowed**, one file per icon (rendered/scaled to the exact pixel size needed).
- Applies everywhere an app icon is shown: taskbar, Start menu, notification island. Not tray icons (apps draw those themselves).
- Icon lookup, first match wins:
  1. The user's manual choice for that app (`icons.toml`, keyed by `AppKey`), set from a per-app picker in Settings.
  2. A pack file named after a **common role**: `calculator`, `calendar`, `mail`, `browser`, `terminal`, `notepad`, `settings`, `file-explorer`, `photos`, `music`, … Tessera ships a table mapping each role to known apps (AUMIDs and exe names, Win10 and Win11); `browser` follows the user's default browser (the `http` URL association).
  3. A pack file named after the program: the exe name without extension (`code.svg` for `code.exe`) or the AUMID.
  4. The app's own icon (section 6.1.2).
- The lookup rules are pure logic in `tessera-model` (TDD); file loading and SVG rendering in `tessera-skin`.

---

## 10. Build, packaging, release

- **Installer**: Inno Setup (`packaging/installer/tessera.iss`): installs to `%LOCALAPPDATA%\Programs\Tessera` (per-user, no admin needed), registers the sparse package, adds autostart (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` → `tessera-watchdog.exe`), and adds Start Menu shortcuts including **"Restore Windows taskbar"** (`tessera.exe --restore-explorer`). The uninstaller restores explorer and removes the sparse package.
- **Portable zip** as a secondary download (no notification island, since that needs identity).
- **Code signing**: needed to avoid SmartScreen/antivirus warnings and for the sparse package. Options for an open-source project: SignPath Foundation (free for qualifying OSS) or Azure Trusted Signing (low monthly cost). Until then, document the warnings honestly.
- **CI** (GitHub Actions, `windows-latest`): fmt check, clippy `-D warnings`, tests, release build for x64 + ARM64, artifact upload. Tagged releases build the installer.
- **Distribution later**: winget manifest, Scoop bucket.
- **Updates**: check GitHub Releases on startup at most once per day (opt-out), notify in the island; never auto-install silently.
- **Data locations**:
  - Config: `%APPDATA%\Tessera\` (`config.toml`, `pins.toml`, `tray.toml`, `island.toml`, `widgets.toml`, `usage.toml`, `icons.toml`, `state.toml`)
  - User skins: `%APPDATA%\Tessera\skins\`
  - Icon packs: `%APPDATA%\Tessera\icon-packs\`
  - Extensions: `%APPDATA%\Tessera\extensions\`, their private data in `%APPDATA%\Tessera\extensions-data\<id>\`
  - Cache: `%LOCALAPPDATA%\Tessera\cache\` (icons, apps index; safe to delete)
  - Logs: `%LOCALAPPDATA%\Tessera\logs\` (daily rotation, keep 7 days)
- **License**: **GPL-3.0-or-later** (`LICENSE` at the repo root; `license = "GPL-3.0-or-later"` in every `Cargo.toml`). Contributions are welcome; forks and redistributions must stay open source. Skins (data) and extensions (which talk to the shell only through the documented Luau API or IPC protocol) are separate works and may use any license; say so in `docs/skin-authoring.md` and `docs/extension-authoring.md`. Only use dependencies with GPL-3.0-compatible licenses (MIT, Apache-2.0, BSD, Zlib, MPL-2.0 are fine). Before translating code from any reference project, check its license is GPL-3.0-compatible and add attribution to `NOTICE`.

---

## 11. Testing

### 11.1 Testing on the main machine (no VM): safety net
Testing happens directly on the owner's everyday Windows install, so the recovery paths are mandatory and are built and verified **before** any code that hides the taskbar or installs hooks:
- The panic hotkey `Ctrl+Alt+Shift+F12` and `--restore-explorer` must work from Phase 0. A `restore-taskbar.cmd` script in the repo root runs `--restore-explorer` and, as a last resort, restarts explorer.
- Manual recovery that always works, even if Tessera is gone: `Ctrl+Shift+Esc` (Task Manager) → "Run new task" → `explorer.exe`; or kill and restart explorer (`taskkill /f /im explorer.exe` then `start explorer`), which brings back the stock taskbar as long as Tessera isn't running.
- Explorer state changes (auto-hide setting) are always saved to `state.toml` first and restored exactly; never write to explorer's own registry settings except through documented APIs.
- Keyboard hooks get a hard timeout and are removed on exit; risky features stay behind config flags so they can be turned off by editing a TOML file.
- Run risky experiments with Windows Sandbox when possible (it resets on close). VMs remain optional, and are recommended for Windows 10 coverage later.
- The dev machine runs Windows 11 (build 26300), so Windows 10 paths can't be verified locally for now; mark them "untested on Win10" in `docs/manual-tests.md` until someone tests them.

### 11.2 Automated
- `tessera-model`: unit tests for window grouping, pin/running merge, search ranking, notification counting/coalescing, title-count regexes.
- `tessera-skin` / `tessera-config`: parse every bundled skin, inheritance, invalid-file errors, round-trip save/load.
- `tessera-ui`: layout tests (element tree → expected rects) without a window.
- `tessera-win`: integration tests marked `#[ignore]` (run manually on Windows): app enumeration returns > 0 apps, version detection, explorer window discovery.

### 11.3 Manual test matrix (`docs/manual-tests.md`, keep updated per phase)
- OS: Win10 22H2, Win11 23H2, Win11 latest.
- DPI: 100%, 150%, 200%; two monitors with **different** DPI; hot-plug a monitor.
- Taskbar on each edge; auto-hide; fullscreen game/video.
- Explorer restart (`taskkill /f /im explorer.exe` then `start explorer`).
- Crash test: `tessera.exe --debug-crash` (debug builds only) → watchdog restarts; 3 crashes in 60 s → stock taskbar is restored.
- RDP session, lock/unlock, sleep/resume, user switch.
- Long uptime: 8+ hours, RAM must not grow (leak check).

---

## 12. Phase plan (do in order, each phase ends with its checklist passing)

### Phase 0: Foundation and safety net
- [x] Workspace, crates, CI, `rust-toolchain.toml`, manifest embedding, logging to file. (CI runs once the repo is on GitHub.)
- [x] `WinVersion` detection (unsupported versions get a message box and exit).
- [x] Find/hide/restore explorer's taskbar(s), with original state saved and restored (`state.toml`; the re-hide watcher was added in Phase 1, explorer-restart recovery comes in Phase 2). Debug builds have `--debug-hide-test` (hide 10 s, then auto-restore). Built before the panic tools so each one can be tested for real as soon as it exists.
- [x] Panic hook (log only, no popup, exit 101) + panic hotkey (thread hotkey; if taken: warn and continue) + console close/Ctrl+C handler + `--restore-explorer` + `restore-taskbar.cmd` + `--safe-mode` (flag parsed; nothing optional exists yet). Debug builds: `--debug-crash`. Logoff/shutdown (`WM_ENDSESSION`) needs a window, so it comes with the first `tessera-ui` window.
- [x] `tessera-ui` minimum: one DirectComposition window that draws a rounded rect and text with D2D/DirectWrite, handles DPI change and device loss. Placeholder bar (solid dark, exit hint) in normal run mode: bar shown first, then Explorer's taskbar hidden. Debug builds: `Ctrl+Alt+Shift+F11` simulates device loss. Session end (`WM_ENDSESSION`) restores the taskbar.
- [x] Watchdog exe: launch, restart on crash, restore explorer after 3 crashes / 60 s. Exit 0 → stop; exit 1 (startup failure / Task Manager) → restore + stop; 101 or NTSTATUS hard crash → restart after 1 s; give up → restore + message box. Debug: `--debug-crash-loop`. Single-instance mutexes (`Local\TesseraShell`, `Local\TesseraWatchdog`; `--restore-explorer` exempt). Frozen-shell detection needs an IPC heartbeat (later phase). Extension host not supervised yet.
- **Done when**: on Windows 11 (and Windows 10 when a test machine is available), running Tessera hides the stock taskbar and shows a placeholder bar; the hotkey, a crash and the watchdog all reliably bring the stock taskbar back.
- **Status**: closed on Windows 11 (build 26300), all manual tests passed. **Open item:** Phase 0 untested on Windows 10; verify on a Win10 22H2 machine or VM before the first public release.

### Phase 1: Taskbar MVP
- [x] AppBar space reservation, bottom edge, primary monitor. Released on every exit path (drop, crash handler, console close, session end) before the Windows taskbar is restored. Fullscreen notifications are logged only; hiding for fullscreen apps comes with 6.1.3 in Phase 2.
- [x] Window tracking + grouping by AUMID + icons; click to activate/minimize (a group with several windows cycles through them until thumbnails arrive in Phase 2).
- [x] Pins (`pins.toml`) merged with running apps; pin/unpin; launch. Merge, launch, icons for pins without windows and the right-click menu (app name = new window, Pin/Unpin saved on a background thread, Close window / Close all windows; native menu until Phase 2's skinned one) are done, plus the one-time import of Windows' taskbar pins on first run (no `pins.toml` yet): shortcut files in the "User Pinned\TaskBar" known folder, order from the `taskband_order` adapter, alphabetical fallback; Store apps pinned without a shortcut file are not imported.
- [x] Clock with calendar flyout. Clock in the user's regional formats, timer aimed at the next minute (or second with `[clock] show_seconds`), refreshed on time/zone/format change and resume. Calendar: Win11 style, first weekday from Windows, focus-taking flyout window that closes on outside click, Esc, clock click or a press elsewhere on the bar.
- [x] System tray host (icons appear, clicks and right-click menus work, overflow). Also: dragging icons between bar and panel (`tray.toml`), Tessera's own tooltips, icon position answers.
- [ ] Volume, network, battery indicators.
- [ ] Skin tokens v1 + `windows10` and `windows11` default skins.
- **Done when**: you can use your PC for a full day of normal work with only Tessera's taskbar; RAM ≤ budget.

### Phase 2: Taskbar complete
- [ ] Thumbnails, jump lists, context menus, drag reorder, file drop.
- [ ] All edges, multi-monitor, auto-hide, label mode, combine options.
- [ ] Fullscreen detection, explorer restart recovery, `TaskbarCreated`.
- [ ] Settings window v1.

### Phase 3: Start menu
- [ ] App index (`shell:AppsFolder`) with cache; launch; run as admin.
- [ ] Win key hook + Ctrl+Esc.
- [ ] Windows 11 layout, then Windows 10 layout, then Classic.
- [ ] Search: apps + settings + files (Windows Search) + calculator.
- [ ] Pins, recommended/recent, power menu, user tile; import attempt.

### Phase 4: Notification island
- [ ] Island window, animations, DND, fullscreen behaviour.
- [ ] Sparse package + signing pipeline (dev cert).
- [ ] Toast listener source; per-app counts; click to focus app.
- [ ] Tray balloon source; title-count source.
- [ ] Per-app settings + privacy mode.

### Phase 5: Skins v2
- [ ] Layout files, SVG/nine-slice assets, light/dark, inheritance, hot reload polish.
- [ ] `classic7` and `minimal` skins.
- [ ] Icon packs (9.4): pack loading, role table, lookup rules, per-app picker in Settings.

### Phase 6: Widgets and extensions
- [ ] Extension host process + IPC + watchdog supervision.
- [ ] Desktop layer adapter (both paths); edit mode (drag, resize, snap, gallery).
- [ ] Built-in widgets: clock, calendar, system monitor, media, weather, notes.
- [ ] Luau runtime + sandbox + limits + permission model + `extension.toml`.
- [ ] Extension points (6.6.3), `sdk/tessera.d.luau`, examples.
- [ ] External (IPC) extensions.

### Phase 7: Release hardening
- [ ] Accessibility (UI Automation provider, keyboard navigation everywhere, high contrast).
- [ ] Installer, code signing, update check, winget.
- [ ] 8-hour leak tests on all three OS VMs; performance budget verification.
- [ ] Email extension (optional, external extension).
- [ ] **Documentation (last item of the project)**, written so newcomers feel comfortable contributing: `docs/skin-authoring.md` (skins and icon packs), `docs/extension-authoring.md` (widgets and extensions), `docs/architecture.md` (how the whole codebase works: processes, crates, threads, data flow, where to start reading). Built on the doc comments written along the way.

---

## 13. Research items (prototype before committing)

1. **Overlay badges/progress capture**: can we receive `ITaskbarList3::SetOverlayIcon`/`SetProgressValue` while explorer's taskbar is hidden? Check how ManagedShell/RetroBar handle it. If it isn't reliable, rely on the toast listener and title counts.
2. **`UserNotificationListener.NotificationChanged`** delivery to a sparse-packaged Win32 app on Win10 22H2 and Win11 latest. Determine whether the event fires or polling-on-trigger is needed.
3. **Win+number hotkeys** with explorer's taskbar hidden: does explorer still handle them, and does it still switch to apps correctly?
4. **Desktop layer on 24H2+**: the reliable way to sit behind desktop icons.
5. **Foreground activation** reliability (`SetForegroundWindow` rules) from our taskbar on both OS versions. *Finding (Win11 26300):* clicks on our `WS_EX_NOACTIVATE` bar activate directly every time (`Activation::Direct` in all logged clicks); the Alt-tap fallback stays as a safety net. Untested on Win10.

Record findings here when done.

---

## 14. Performance budgets (measure with Task Manager → Details → "Memory (private working set)", or `tessera.exe --diag`)

| Process / metric | Budget |
|---|---|
| `tessera.exe` idle (taskbar + tray + island, Start closed but warm) | ≤ 30 MB |
| `tessera.exe` with Start open | ≤ 45 MB |
| `tessera-extensions.exe` with 4 built-in widgets, no scripts | ≤ 20 MB |
| Each running Luau extension (typical) | ≤ 2 MB extra (hard limit 8 MB) |
| `tessera-watchdog.exe` | ≤ 2 MB |
| Idle CPU (all processes) | 0.0% in Task Manager (no wakeups more than once per second except during animations) |
| Taskbar first paint after launch | < 300 ms |
| Start menu open (warm) | < 100 ms |
| Search results update per keystroke (apps/settings) | < 16 ms |
| Island new-notification animation start | < 50 ms after the event |
| Installer size | < 10 MB |

Add `--diag` early: prints RAM, handle count, GDI/USER object counts, and thread count every 10 s, for leak hunting.

---

## 15. Reference projects (study, don't copy blindly; check licenses)

- **ManagedShell** (C#): tray hosting, window tracking, AppBar handling. Most relevant for 6.1.
- **RetroBar** (C#/WPF): classic taskbar built on ManagedShell.
- **Cairo Desktop** (C#/WPF): full alternative shell.
- **Open-Shell** (C++): classic Start menu, Win key handling, Start menu data sources.
- **ExplorerPatcher** (C): explorer internals on Win11, version-specific quirks.
- **Windhawk** (C++): mods for explorer internals; good notes on what changes between builds.
- **Seelen UI** (Rust + Tauri): Rust project with taskbar/widgets; useful for Win32-from-Rust patterns (but it uses webviews, which we avoid).
- **Rainmeter** (C++): desktop widget placement and skin ecosystem ideas.
- **Lively Wallpaper / Wallpaper Engine**: WorkerW desktop-layer technique.
- **windows-rs samples** (github.com/microsoft/windows-rs): Direct2D, DirectComposition, WinRT usage from Rust.

---

## 16. Glossary (for the owner)

- **Shell**: the part of Windows you interact with: taskbar, Start, desktop. Normally `explorer.exe`.
- **HWND**: a handle (ID number) for a window.
- **AUMID** (AppUserModelID): the ID Windows uses to group windows and pins of the same app.
- **COM / WinRT**: Windows' object systems. Many modern features (notifications, media) are WinRT.
- **AppBar**: a window that reserves a screen edge so maximized windows don't cover it.
- **DirectComposition / Direct2D / DirectWrite**: Windows' GPU-accelerated layering, 2D drawing and text APIs.
- **Sparse package**: a small signed package that gives a normal `.exe` an "app identity", needed for some Windows APIs like reading notifications.
- **Adapter**: our wrapper around an undocumented Windows feature, so it can be switched off when an update breaks it.
- **Crate**: a Rust library/package. **Cargo**: Rust's build tool.
