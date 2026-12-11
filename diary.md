# Diary

Claude's working log for Tessera. Read at the start of every session; append a new entry at the end of every session (newest at the top). Keep entries short: what was done, decisions, where we left off, next step.

---

## 2026-12-08: Session 5c (network indicator N1)

- Tray work committed by the owner; Phase 1 "System tray host" ticked.
- Finding: Explorer sends volume and battery icons through Shell_NotifyIcon, but no network icon → we build our own.
- **Decisions (owner), all as recommended**: NetworkInformation (WinRT) + WLAN signal notifications (two `windows` features added, no new crate); Windows' symbol font for the glyphs; left-click `ms-availablenetworks:` (fallback `ms-settings:network`); right-click menu (settings, troubleshooter); volume/battery stay Explorer's icons for now. Steps N1 watcher, N2 drawing, N3 click/menu/tooltip.
- **N1 done**: `tessera-model::network` (`Link`, `Reach`, `Connection`, `NetworkIcon`, `choose`, `network_icon`; 6 tests failing first). `tessera-win::network` (`NetworkWatch` thread: MTA, `StatusSubscription` RAII for NetworkStatusChanged, `WifiSignal` RAII for WlanRegisterNotification with boxed Sender context; pings coalesced; reports only changes; `read_connection`). 2 ignored real tests pass (read: Wi-Fi, internet, 4 bars). App: `taskbar/network.rs` `NetworkIndicator` (crossbeam + LoopWaker; `collect`, `icon`); main logs "network icon changed" on Wake until N2 draws it.
- Totals: 434 automated (+6) + 21 real-Windows (+2); clippy clean.

- Owner's N1 log test: changes followed within a second. Two findings, decided (owner, as recommended): (1) Wi-Fi off showed "Wired, Local" (WSL/Hyper-V virtual switch) → a cable without internet now shows `NetworkIcon::Offline` (renamed from Disconnected; test failing first); (2) `WlanRegisterNotification` → code 5 access denied (24H2 location rule) → accepted, logged as info, no timer.
- **N2 done**: glyphs checked by rendering both fonts to a picture first. `taskbar/network.rs` `NetworkGlyphs { dim, solid }` + `network_glyphs` (4 tests failing first): Wi-Fi E872/E873/E874/E701 over faint E701; no internet EB60–EB63 over faint EB5F; mobile E86C–E86E/E870 over faint E870; cable E839; offline F384. `bar.rs`: `Target::Network`, `network_slot` (32 DIP, 4 DIP gap before clock), tray/^/drop zone end at it, `push_network`, `set_network`, `ICON_FONT_WIN11/WIN10` (chosen in main from `is_win11`; ^ uses it too), `BarContent.network/icon_font`. Main draws on Wake. 11 bar tests shifted by 32 px; 4 new bar tests (written with the code, not failing first).
- Totals: 443 automated (+9) + 21 real-Windows; clippy clean.

- Owner committed and pushed N1 + N2.

**Where we left off / next step**
1. N2 on-screen check still to confirm with the owner (icon visible, Wi-Fi off → globe, on → bars, hover highlight, tray/^/drag unaffected).
2. Then N3: click (`ms-availablenetworks:`, fallback `ms-settings:network`), right-click menu (Network & Internet settings, troubleshooter), tooltip with the network name (never logged).
3. Owner asked for fewer approval prompts: tool permissions live in Claude Code's settings, not in CLAUDE.md; pending the owner's choice of scope.

---

## 2026-12-08: Session 5b (tray 5b-2a: tooltips)

- Owner tested 5c-2: everything works.
- **Decisions (owner), all as recommended**: 5b-2 split into 5b-2a (tooltips) and 5b-2b (icon-rect answers + tray window following the bar); delay = Windows' hover setting (TME_HOVER, no own timer); Win11 look (dark, rounded, 12 DIP, centred above icon, kept on screen, wrap ~400 DIP); v4 apps without NIF_SHOWTIP get NIN_POPUPOPEN/CLOSE instead; tray icons only; for 5b-2b: hidden icon → ^ button when the panel is closed, its cell when open; unknown icon → "not found".
- **5b-2a done**: model `TrayMouse::PopupOpen/PopupClose` (v4 only), `HoverAction` + `TrayIcon::hover_action` (failing first). `tessera-win`: `PointerEvent::Hover` from WM_MOUSEHOVER (TME_HOVER re-armed on every move, so it fires only when the pointer rests), `create_tooltip` (click-through), `gfx::measure_text`; tray `notify` skips AllowSetForegroundWindow for moves/pop-ups. App: `taskbar/tooltip.rs` (pure `tooltip_layout`, `after_move`, `TrayTooltip`; tests failing first), `TrayView::hover/notify_hover`, bar `tray_slot_screen_rect`/`monitor_rect`, panel `cell_screen_rect`; main passes bar/panel mouse events to the tooltip when the drag doesn't take them, and hides it on drags, DPI/display/AppBar change, panel close.
- Totals: 416 automated (+16) + 19 real-Windows; clippy clean. Waiting for the owner's 5b-2a test.
- **Bug found while testing**: volume icon missing in some runs. Log showed Explorer answered `TaskbarCreated` with a Modify for an icon we never had (refused, no retry). Fix (owner OK): a Modify for an unknown icon with a picture is taken as an Add (`TrayIcons::apply`, 2 tests, failing first). 418 automated. Owner confirmed: volume and battery icons now appear (battery was the second missing icon), tooltips work.

- **5b-2b done**: model `RectCorner`, `corner_reply` (MAKELONG, signed 16-bit), `TrayIcons::named` (failing first). `tray/wire.rs` `decode_icon_query` (40-byte message: signature, corner, size, padding, hWnd, uID, GUID; zero GUID = none; failing first). Host: `COPYDATA_ICON_RECT = 3` answered by `answer_icon_query`, not forwarded to Explorer; `set_icon_rects`, `set_rect` (SWP_NOZORDER). App: `TrayView::keys`, pure `icon_rects` (failing first); main refreshes the table after every event and moves the tray window on bar relayout.
- Totals: 428 automated (+10) + 19 real-Windows; clippy clean.

- Owner tested 5b-2b: everything OK; committed. Phase 1 "System tray host" ticked in CLAUDE.md.

**Where we left off / next step**
1. (done) Owner tests 5b-2b (apps that place pop-ups next to their icon; hard to see directly, check the log's "icon position question" lines).
2. If OK: tick the Phase 1 "System tray host" item, commit, then next Phase 1 item (volume/network/battery indicators: decide whether to rely on Explorer's own icons or build ours; network icon status to check).

---

## 2026-12-08: Session 5 (tray 5c-2: drag icons between bar and panel)

- Owner confirmed 5c-1 (panel) and 5b-1 (clicks/menus on tray icons) both work; they are in commit `b60d9fc`.
- **Decisions (owner), all as recommended**: remember just the moved icon (GUID if it has one, else program + id); moving only, no reordering on the bar; while dragging, the icon is faded in place, the landing area is highlighted and ^ lights up (no floating icon following the cursor; that's Phase 2 with taskbar-button dragging); damaged `tray.toml` → drags work in memory, file never overwritten; dragging rewrites `tray.toml` keeping entries but not comments; Esc or right-click cancels.
- **5c-2 done**: `tessera-model::tray_drag` (`TrayPlace` moved here, `DragDistance`, `Drag::moves_to`, `DragGesture<K>`: press → drag past the rectangle centred on the press → release/cancel; tests seen failing on stubs first) and `tray_placement::format_guid` (failing first). `tessera-config::tray`: `TrayFile::save` (header explains the format) and `set_place` (replaces the entry naming exactly that icon; program compared ignoring case/slashes, GUID ignoring case/braces; broader entries kept; failing first). `tessera-win`: `Window::capture_mouse` → RAII `MouseCapture` (releases only if still the holder), `Window::drag_distance` (`GetSystemMetricsForDpi` SM_CXDRAG/SM_CYDRAG), `WindowEvent::CaptureLost` from WM_CAPTURECHANGED. App: `taskbar/saver.rs` (`FileSaver<F: SavedFile>`, one thread per file; `PinSaver` now wraps it); `flyout.rs` `Shown { No, WithoutFocus, WithFocus }` + `show_without_focus`, `capture_mouse`, `drag_distance`; `overflow.rs` `PanelDrag` (faded icon, highlighted cells), `open_without_focus`, `take_focus`, `screen_rect`, `set_drag`, `cancel_press`; `bar.rs` `BarDrag` (faded icon, highlighted drop zone, lit ^, ^ shown during a bar drag even with nothing hidden), `tray_drop_zone` (tray icons + ^ + one more column, up to the clock), `set_drag`, `cancel_press`, `capture_mouse`, `drag_distance`, `tray_drop_zone_screen`; `tray.rs` `LoadedPlacement { settings, file, can_save }`, `IconKey`, `key_at`/`find`/`can_move`/`move_icon`, pure `choice_for`; new `tray_drag.rs` (`TrayDrag` glue, `Parts`, `Handled { Pass, Taken, Moved }`, Esc hotkey id 3, pure `drop_place`); main routes bar and panel mouse events through the drag first, and cancels it on DPI/display/AppBar change, panel deactivation, capture loss and Esc.
- Note: the drawing tests (bar/panel drag look) and `drop_place` tests were written together with the code, not strictly failing-first.
- Totals: 400 automated (+29) + 18 real-Windows; clippy clean. Waiting for the owner's 5c-2 test.

**Where we left off / next step**
1. Owner tests 5c-2 (drag panel → bar, bar → ^/panel, Esc/right-click cancel, restart keeps places, `tray.toml` contents).
2. Then 5b-2: our own tooltips, answering apps that ask where their icon is, tray window following the bar.

---

## 2026-12-07: Session 4 (Phase 1 pins: 3c right-click menu, 3d import, clock + calendar, tray 5a–5c-1)

- Git: session 3 work committed as `a5cc243`; CLAUDE.md + diary.md still untracked.
- **Decisions (owner), all as recommended**: 3c split into 3c-1 (menu + Close) and 3c-2 (Pin/Unpin + saving); menu has the app's name as first entry (opens a new window); "Close all windows" for several windows; new pins go at the end; pin name = name Windows shows (looked up off the UI thread), fallback file name; save both AUMID and program path when known; damaged `pins.toml` → pin/unpin work in memory, never saved that run; right-click on empty bar does nothing.
- **3c-1 done**: `tessera-model::menu` (`MenuItem`, `button_menu`, TDD). `tessera-win`: `MouseButton` + `PointerEvent::Press/Release(Point, MouseButton)`, WM_RBUTTONDOWN/UP; `menu.rs` (`show_popup`: native popup, RAII HMENU, owner brought to the foreground then focus handed back; thread messages sent while it is open are lost, so the app re-collects icon results afterwards; emergency hotkey pressed while a menu is open is lost too); `window_actions::close` (WM_SYSCOMMAND/SC_CLOSE, posted); `apps::app_name`/`window_app_name` (AppsFolder display name, else file description) and `launch_like_window`. App: `pointer.rs` returns `Click { index, mouse, at }`; `IconCache` also stores app names (looked up on the icon thread); `launcher` gets `Target::LikeWindow`; `Tracker::close_all`; `taskbar/menu.rs` (`ButtonMenu` labels/ids, `fallback_name`; Pin/Unpin greyed via `PINNING_READY = false`); `TaskbarApps::menu/run_menu`; `TaskbarWindow::show_menu` (opens upwards from the bar's top edge).
- Totals: 240 automated (+19) + 12 real-Windows (+1, app names, passing); clippy clean.
- Owner tested 3c-1: everything good.
- **3c-2 done**: `top_windows::app_ids` → `AppIds { aumid, program }` (also reads the program path when the window carries its own AUMID; never the frame host; empty when provisional). App: `pins.rs` `LoadedPins { pins, can_save }`, `to_file`, `PinSaver` (thread "tessera-save", writes only the newest waiting file); `WindowSystem::app_ids` + `Tracker::app_ids`; `change_pins` (pure, TDD) — Pin adds at the end with both ids and the menu's name, Unpin removes by the pin's key; `TaskbarApps::new` takes `Helpers { icons, launcher, saver }`, `run_menu(&mut self) -> bool`; saver not started when the file was damaged (changes in memory only, warning logged). Menu entries all enabled (`PINNING_READY` removed). CLAUDE.md Phase 1 pins line updated (only 3d left).
- Totals: 248 automated (+8) + 13 real-Windows (+1, app ids, passing); clippy clean. Waiting for the owner's 3c-2 test.

- Owner tested 3c-2: all good.
- **Decisions (owner) for 3d, all as recommended**: import automatically only when `pins.toml` doesn't exist (no command-line flag; Settings gets a button in Phase 2); build the `taskband_order` adapter now with `config.toml` `[adapters]` switch (on by default, off in safe mode), alphabetical fallback; skip Store apps pinned without a shortcut; import before the first frame (time logged); name = shortcut name, deleted targets skipped, empty `pins.toml` written even if nothing found.
- Found on the owner's machine: 3 Windows pins (Waterfox, SourceGit, Midgard Survivors); the `Favorites` blob holds their `.lnk` names as UTF-16 (at odd and even offsets) in pin order.
- **3d done**: `tessera-model::pin_import::order_by_blob` (TDD; standalone-name rule so `Git.lnk` isn't found in `SourceGit.lnk`). `tessera-config::config` (`Config { adapters: Adapters { taskband_order } }`, `effective(safe_mode)`, `DataDirs::config_file`). `tessera-win`: `shortcuts.rs` (`taskbar_pins_folder` via `FOLDERID_UserPinned`, `read_folder`, `read` with IShellLinkW + IPersistFile, AUMID from the link's property store; `top_windows::store_aumid` shared), `adapters/{mod,taskband_order}.rs` (`probe`, `read`); new feature `Win32_Storage_FileSystem` (approved list). App: `taskbar/import.rs` (`import_windows_pins`, pure `pins_from`), `LoadedPins::first_run`, `run_shell(.., safe_mode, ..)` loads config, imports on first run, saver writes it at once.
- Totals: 268 automated (+20) + 16 real-Windows (+3: shortcuts, taskband blob, full import showing Waterfox, SourceGit, Midgard Survivors; all passing); clippy clean. Waiting for the owner's 3d test.

- Owner tested and committed 3d. Phase 1 Pins box ticked.

- **Decisions (owner) for the clock, all as recommended**: two steps (4a clock, 4b calendar); Win11 look (time above date, right end); Windows regional formats; seconds off with `[clock] show_seconds`; calendar Win11 style (full date header, month + ▲/▼, fixed 6-week grid, today in a blue circle, first weekday from Windows, clicking a day does nothing, reopening shows the current month); calendar takes focus, closes on outside click / Esc / clock click, Esc gives focus back; no animation.
- **4a done**: `tessera-win`: `datetime.rs` (`LocalTime::now/second/millisecond/format_time/format_short_date`, GetTimeFormatEx/GetDateFormatEx with the user locale; feature `Win32_Globalization` added); `WindowEvent::{TimeChanged, RegionalFormatsChanged, Resumed}` from WM_TIMECHANGE, WM_SETTINGCHANGE "intl", WM_POWERBROADCAST resume. `tessera-config`: `[clock] show_seconds`. App: `taskbar/clock.rs` (`delay_to_next_change` TDD, 25 ms margin; `Clock::tick` re-aims a fresh timer each tick); `pointer.rs` generic (`PointerState<T>`, `Click<T> { target, .. }`); `bar.rs` `Target::{App, Clock}`, `clock_slot` (88 DIP column, 6 DIP right margin), `hit_target`, clock highlight + two 12 DIP lines, `set_clock`; main refreshes the clock on its timer, the three events, and after a right-click menu (its timer tick may be lost while a menu is open). Clock left-click only logs until 4b.
- Owner's formats: en-US, `h:mm tt` / `M/d/yyyy` (e.g. "10:05 AM" / "12/7/2026").
- Totals: 279 automated (+11) + 16 real-Windows; clippy clean. Waiting for the owner's 4a test.

- Owner tested 4a: time and date show correctly.
- **4b done**: `tessera-model::calendar` (`Weekday`, `YearMonth`, `Date` with day-number arithmetic, `weekdays_from`, `month_grid` = always 42 cells, 1st in the first row). `tessera-win`: `gfx::TextAlign` (Center/Leading) + `DrawCommand::Text.align`; `datetime` gains `year/month/day`, `format_date(.., DateStyle::{Long, YearMonth})`, `first_day_of_week` (LOCALE_IFIRSTDAYOFWEEK), `shortest_day_names`; `Window::create_flyout` (no WS_EX_NOACTIVATE), `show_active() -> PreviousFocus`, `hide`, `PreviousFocus::restore`; WM_MOUSEACTIVATE now activates windows without WS_EX_NOACTIVATE; `WindowEvent::{Deactivated, KeyDown(VIRTUAL_KEY)}` (WM_ACTIVATE inactive, WM_KEYDOWN); `VK_ESCAPE` re-exported. App: `taskbar/calendar.rs` (`Layout` 326×397 DIP-based, `flyout_rect` 12 DIP above the bar's right end, `calendar_scene`, `hit_target` for ▲/▼, `CalendarFlyout` created on first open and kept hidden); `bar.rs` `screen_rect/scale/target_at`; main: clock click toggles (closing gives focus back), Esc closes + gives focus back, deactivation closes (focus stays), a press elsewhere on the bar closes (the bar never takes focus, so it can't deactivate the flyout), DPI/display change closes.
- Note: the calendar model's tests were written together with the code in one pass, not strictly failing-first.
- Totals: 300 automated (+21) + 16 real-Windows; clippy clean. Waiting for the owner's 4b test.

- Owner tested 4b: all good. Phase 1 clock box ticked.
- **Decisions (owner) for the tray, all as recommended**: steps 5a (receive, log only) / 5b (draw, clicks, tooltips, icon rect answers) / 5c (overflow + `tray.toml`); pass every tray message on to Explorer; default visibility follows the user's Windows "show" settings (read-only adapter, 5c), new icons go to the overflow; our own drawn tooltips; z-order kept by events, no timer.
- **5a done**: `tessera-model::tray` (`TrayIcons::apply`, `remove_dead`, `Balloon` with privacy-safe `Debug`; tests written first and seen failing against a stub). `tessera-win`: `tray/wire.rs` (decodes the undocumented `WM_COPYDATA` layout, 32-bit handles sign-extended, short messages zero-filled), `tray/mod.rs` (`TrayHost::start(rect)`: own `Shell_TrayWnd` class/window placed at the bar's rect and never shown, `ChangeWindowMessageFilterEx(WM_COPYDATA)`, topmost, `TaskbarCreated` broadcast; every `WM_COPYDATA` and `WM_COMMAND` passed on to Explorer; `bring_to_front`, `is_first_in_line`, `icons()`, `owner_program`); `LoopEvent::TrayChanged`; `explorer::primary_taskbar` now skips our own process's `Shell_TrayWnd`; `top_windows::program_of`; feature `Win32_System_DataExchange`. `tessera-config`: `[adapters] tray_host` (on; off in safe mode). App: `taskbar/tray.rs` `TrayLog` (summary at info when icons appear/disappear, details at debug); main starts the tray after the shell hook, re-fronts it on `ExplorerTaskbarShown`, drops it before the bar on exit.
- Real-Windows check: the test tray host was found first and got 6 icons in 1.5 s (QuickLook, ShareX, DownloadsFlyout ×2, Windows Security, Explorer's own volume icon).
- Totals: 325 automated (+25) + 17 real-Windows (+1); clippy clean. Waiting for the owner's 5a test.

- Owner asked to go on to 5b. 5b split into 5b-1 (draw + clicks) and 5b-2 (tooltips, icon rect answers).
- **5b-1 done**: `tessera-model::tray` gains `TrayMouse`, `CallbackMessage`, `callback_messages` (versions 0/3/4) and `DoubleClicks` (tests seen failing on a stub first); `IconFields.icon`/`TrayIcon.icon` now mean "picture number". `tessera-win`: tray host keeps `HostState { icons, pictures: HashMap<isize, OwnedIcon>, next_picture }` (CopyIcon on add/modify, unused copies destroyed), `TrayHost::picture(number, size)` (WIC via `IconLoader::icon_pixels`), `remove_dead`, `tray::notify` (AllowSetForegroundWindow + PostMessage), `double_click_settings`. App: `bar.rs` `Target::Tray`, `TrayButton`, `BarContent` (bar_scene now takes it), `tray_slots` (24 DIP columns ending 4 DIP left of the clock), 16 DIP icons with hover/press highlight, `set_tray`, `tray_icon_size_px`; `taskbar/tray.rs` `TrayView` (shown icons = not hidden, oldest first; pictures converted once per number; pointer → TrayMouse; log summary kept); main: `show_tray` on TrayChanged and DPI change, `tray_mouse_before_bar` (moves/presses; a press first drops dead icons), clicks on tray icons.
- Real-Windows: tray test now also reads pictures (5/5 readable; Explorer's volume icon didn't answer a second broadcast seconds after the first).
- Totals: 338 automated (+13) + 17 real-Windows; clippy clean. Waiting for the owner's 5b-1 test.

- Owner saw the icons and asked for a Windows-like overflow (^ button + grid) so many icons don't clutter the bar. Whether 5b-1 clicks/menus worked was asked but not answered yet.
- **Decisions (owner) for 5c, all as recommended**: 5c before 5b-2; 5c-1 = ^ button + panel + Windows "show" settings + `tray.toml` (read only), 5c-2 = drag icons between panel and bar (saves `tray.toml`); grid up to 5 per row growing in rows; ^ hidden when nothing is hidden; panel behaves like the calendar (focus, closes on outside click / Esc / ^ click); Win10 reads only the "Always show all icons" switch.
- Found on the owner's machine: Win11 keeps one `NotifyIconSettings` key per icon; only the DownloadsFlyout entries are promoted; Explorer's own icons (volume) have no `IsPromoted` but are always shown by Windows → rule "explorer.exe icons stay on the bar".
- **5c-1 done**: `tessera-model::tray_placement` (`PlacementSettings::on_bar`: user rules → explorer.exe → Windows rules → default; most precise rule wins; `parse_guid`; tests seen failing on a stub). `tessera-config::tray` (`TrayFile`, `Place`, load only) + `DataDirs::tray_file` + `[adapters] tray_promoted`. `tessera-win::adapters::tray_promoted` (`probe`, `read`; known-folder prefixes expanded). App: `tray.rs` `TrayView` splits into bar/overflow (`TrayLists`, `TrayPlace`, owner programs cached per window, `load_placement`, pure `user_rules`/`windows_rules`/`split`, tests failing first); `bar.rs` `Target::Chevron`, `Chevron {Hidden, Closed, Open}`, `chevron_slot` (24 DIP left of the tray icons), `RightSide` for `hit_target`, glyphs E70E/E70D in Segoe MDL2 Assets, `set_tray(icons, has_hidden)`, `set_overflow_open`, `chevron_screen_rect`; new `flyout.rs` (`FlyoutWindow` + `push_panel`, calendar refactored onto it); new `overflow.rs` (`Layout` 40 DIP cells, 8 DIP padding, `panel_rect` centred over ^ and kept within the bar, `hit_test`, `overflow_scene`, `OverflowFlyout` follows icon changes, closes when empty); main: ^ click toggles, presses elsewhere on the bar close both flyouts, panel pointer events go to the apps like on the bar, ^ drawn open/closed after every event.
- Totals: 371 automated (+33) + 18 real-Windows (+1, Windows tray settings readable); clippy clean. Waiting for the owner's 5c-1 test.

**Where we left off / next step**
1. Owner tests 5c-1 (^ button, panel, clicks inside it, closing rules, `tray.toml` override) and 5b-1 clicks/menus.
2. Then 5c-2: drag icons between panel and bar, saving `tray.toml`.
3. Then 5b-2: our own tooltips, answering apps that ask where their icon is, tray window following the bar.

---

## 2026-12-03: Session 3 (taskbar pop-up fix, icon sharpness, icon packs design)

- Git: everything up to 2c is in the "initial commit"; CLAUDE.md and diary.md were still untracked.
- Owner proposed an Android-style widget grid, then **dropped it**: section 6.4 unchanged.
- **Decisions (owner)**: documentation (skins + icon packs, extensions, new `docs/architecture.md`) is the **last item of Phase 7**; doc comments still written as we go. **Icon packs** designed (CLAUDE.md 9.4, Phase 5): separate packs in `%APPDATA%\Tessera\icon-packs\`, lookup = manual choice (`icons.toml`) → role file (`calculator.svg`…, `browser` = default browser) → program-name file → app's own icon; SVG preferred, PNG allowed; taskbar + Start + island. Explorer-restart recovery stays in Phase 2.
- Owner reported: (1) Explorer's auto-hidden taskbar slides up when the mouse hits the bottom edge; (2) icons not crisp.
- **Done (1)**: `explorer::TaskbarWatch` (EVENT_OBJECT_SHOW, Explorer's process only, filtered to taskbar classes → `LoopEvent::ExplorerTaskbarShown`); `WinEventHook` in shellhook made reusable (process + callback); `Taskbar::watch` + `HiddenTaskbar::hide_again`, watch dropped before restore (TDD, 5 tests); `explorer::block_hiding()` one-way switch called first by panic hook, console handler, session-end handler (so a still-running UI thread can't re-hide after an emergency restore). CLAUDE.md global-state rule updated.
- **Done (2)**: diagnosed by dumping icon pixels: shell bitmaps are straight alpha, we read them as premultiplied (bright fringes) → `WICBitmapUseAlpha`. `Canvas::draw_bitmap` copies exactly (nearest neighbour) when size matches on whole pixels; placeholder icon positions rounded (half-pixel at 125%). Owner's screen: 2560×1600 at 150% (icons 36 px).
- Totals: 163 automated (+8) + 10 real-Windows (+1); clippy clean.
- Owner tested: icons good, Explorer's taskbar stays hidden. 2c and the pop-up fix accepted.

- **Decisions (owner) for 2d**: bar moved to `taskbar/bar.rs` (keeps a small exit hint at the left); Win11 look (hover square, blue pill under active app, grey dash under running ones); fixed blue until skin tokens; click on release over the same button; Alt-tap fallback included and logged; no tooltips/middle/right-click (Phase 2).
- **2d done**: `tessera-win`: `WindowEvent::Pointer(PointerEvent::{Move, Leave, Press, Release})` with `Point` (TrackMouseEvent for leave; `WM_MOUSELEAVE` defined locally to avoid the `Win32_UI_Controls` feature); `window_actions.rs` (`activate` → `Activation::{Direct, AfterAltKey, Refused}`, `minimize`). App: `taskbar/pointer.rs` (`PointerState`, TDD), `WindowSystem::activate/minimize` + `Tracker::click` (TDD), `taskbar/bar.rs` (`git mv` from placeholder.rs; `TaskbarWindow`, `Button`, `button_slots` full-height columns on whole pixels, `hit_test`, `bar_scene` with hover/pressed/active backgrounds + indicators, TDD). `RunningApps::buttons/click`.
- Totals: 187 automated (+24) + 10 real-Windows; clippy clean. Owner hasn't committed this session's work yet.
- Owner tested 2d: dashes, click to minimize/restore work; Phase 1 box ticked. Feedback: a group with 2 windows shows a single dash, so cycling on click is surprising. **Decision (owner): wait for Phase 2 thumbnails** (no per-window marker). Research item 5 answered from the log: all clicks `Direct`.
- Owner reported: opening Start (Win key) or Search adds two buttons. Log shows AUMIDs `microsoft.windows.startmenuexperiencehost_cw5n1h2txyewy!fulltrustapp` and `microsoftwindows.client.cbs_cw5n1h2txyewy!cortanaui`. Their windows don't show up in a plain EnumWindows from PowerShell on 26300 (likely a separate window band), so their class couldn't be confirmed.
- **Decision (owner): rule 1 only** (no block-list of shell apps). Done: `WindowFacts::system_surface` (top-level window of class `Windows.UI.Core.CoreWindow`), `shows_on_taskbar` rejects it even with `WS_EX_APPWINDOW` (TDD, 2 tests + 1 tracker test); `top_windows::class_name`; tracker logs skipped surfaces at debug level. Totals: 190 automated + 10 real-Windows; clippy clean. Owner tested: no buttons for Start or Search any more.

- **Decisions (owner) for Phase 1 pins**: four sub-steps (3a file + merge rules, 3b launch + pin icons, 3c right-click menu, 3d one-time import of Windows taskbar pins); a pin stores AUMID and/or program path + name, matching either; temporary native right-click menu (Pin/Unpin, Close window) until Phase 2's skinned menu; import with alphabetical fallback order; `pins.toml` read at startup only (no file watching until Settings).
- **3a done** (TDD): `tessera-model::pins` (`Pin::new/matches`, `PinList` without duplicates, `pin/unpin/position`, `merge` → `Slot { pin, group }`: pins first, each claiming its first matching group, then unclaimed groups in order). `tessera-config`: new `toml_file` (shared `FileError`, atomic `read`/`write`; `state.rs` now uses it, `StateError` removed), `pins` (`PinsFile`/`PinEntry`, `load` → `Ok(None)` when never saved), `DataDirs::pins_file()`. Nothing visible yet.
- Totals: 207 automated (+17) + 10 real-Windows; clippy clean.

- **Decisions (owner) for 3b**: launch with `ShellExecuteExW` on a background thread (`shell:AppsFolder\<AUMID>` if the pin has an AUMID, else the program path); damaged `pins.toml` → no pins, readable error in the log, file never overwritten that run; read once at startup before the first frame, saving (from 3c) always on a background thread.
- **3b done**: `tessera-win`: `apps.rs` (`launch_target`, `launch` with `AllowSetForegroundWindow` + `SEE_MASK_NOASYNC`, `LaunchError`; needed the `Win32_System_Registry` feature, already on the approved list); `IconLoader::app_icon_by_id` (AUMID → program icon without a window; shared `identity_image`). App: `taskbar/icons.rs` `IconSource::{Window, App}`, `IconCache::sync` takes the wanted (key, source) list; `taskbar/pins.rs` (`load`, `from_file` skipping unusable/duplicate entries with warnings, `icon_key`/`icon_source`); `taskbar/launcher.rs` (thread "tessera-launch", STA); `RunningApps` renamed `TaskbarApps` (pins + launcher, buttons from `merge`, `click` → `ButtonClick::{Window, Launch}`); `Button::running` (pinned, not running → no indicator). A pinned app keeps its pin's icon while it runs.
- Totals: 221 automated (+14) + 11 real-Windows (+1, Character Map icon without a window, passing); clippy clean. Waiting for the owner's 3b test (Calculator by AUMID, Character Map by program path).
- Owner tested 3b: everything works. Session closed by the owner. Work of this session not committed yet (suggested: one commit for the session, or per step).

**Where we left off / next step**
1. Workspace compiles, clippy clean, all tests pass. `%APPDATA%\Tessera\pins.toml` on the owner's machine holds the Calculator + Character Map test pins.
2. Next: 3c (native right-click menu: Pin/Unpin, Close window; saving `pins.toml` on a worker, disabled after a damaged file), then 3d (import of Windows taskbar pins). Plan + choices first for each. Tick the Phase 1 Pins box after 3c/3d pass.

---

## 2026-12-02: Session 2, part 2 (Phase 1: AppBar, then task 2 sub-steps 2a–2c)

- RAM measured by owner (release): tessera.exe 19.7 MB (budget 30), watchdog 0.8 MB (budget 2). Owner will commit later.
- **Decisions (owner)**: `--debug-crash` now runs the full shell (bar + AppBar) and crashes after 3 s; fullscreen notification only logged (hiding comes in Phase 2).
- **Done**: `tessera-win/src/appbar.rs` (`AppBar::register`/`reserve`, drop = ABM_REMOVE, `fit_to_edge`, `release_all_in_process` for crash/console/session-end paths, callback → `WindowEvent::AppBarPositionChanged` / `FullscreenApp`); `PixelRect::right()`; placeholder bar reserves its strip, relayouts after hiding Explorer's taskbar and on AppBar changes; normal exit releases the space before restoring the taskbar. `--debug-hide-test` simplified (`run_hide_test`).
- Totals: 77 automated (+6) + 5 real-Windows, all passing; clippy clean.

- Owner ran the manual AppBar tests: all OK. Phase 1 AppBar box ticked in CLAUDE.md.

- **Decisions (owner) for Phase 1 task 2**: four sub-steps (2a rules in tessera-model, 2b window tracking, 2c icons on a worker, 2d drawing + clicks in `apps/tessera/src/taskbar/`); buttons centered; group click cycles windows (single window: click active → minimize); icons only, no labels.

- **2a done** (TDD: 24 tests failed against stubs, then implemented): `tessera-model` modules `app_key` (`WindowKey(u64)`, `AppKey::{Aumid, Program}` case-folded, blank AUMID → program path), `window_filter` (`WindowFacts`, `shows_on_taskbar`: visible && !cloaked && (app_window || (!tool && !visible owner && title))), `tasks` (`TaskList`: groups in first-seen order, windows in open order, `upsert`/`remove`/`set_foreground`, activation stamps, window moves group if its app changes), `click` (`click_action` → Activate most recent / Minimize single active / cycle next in open order).
- Totals: 111 automated (+34: 32 unit + 2 doc examples) + 5 real-Windows; clippy clean.

- **Decisions (owner) for 2b**: list windows from all monitors; titles only at debug log level; check via console log (no extra debug command).
- **2b done**: `tessera-win` `com.rs` (`ComApartment::single_threaded`), `top_windows.rs` (renamed from planned `windows.rs` to avoid clashing with the `windows` crate name; `WindowHandle`, `facts`, `title`, `app_identity` with provisional flag for detached Store frames), `shellhook.rs` (`ShellHook::start`, `ShellEvent::{Changed, Destroyed, Activated}`; shell hook + WinEvents FOREGROUND/CLOAKED/UNCLOAKED; NAMECHANGE skipped for idle CPU, REDRAW covers titles); `message_loop::post_event_and_wake` (WM_APP+2 thread wake-up) + `LoopEvent::Shell`; `Window::create_message_sink`. `tessera-model`: `TaskList::app_of`. App: `taskbar/tracker.rs` (`WindowSystem` trait, `LiveWindows`, `Tracker`, `describe` → `[notepad.exe ×2 (active), …]`), wired in `run_shell` (COM first; hook before first scan; failures of COM/hook only warn).
- Totals: 136 automated (+25) + 7 real-Windows (+2); clippy clean. Owner ran the 2b manual test: everything OK (incl. Calculator identity and virtual desktops).

- **Decisions (owner) for 2c**: sharp shell icon first (AUMID, then exe), window icon as fallback; check via a temporary icon row on the placeholder bar. Owner said to run all safe commands without asking and report at the end.
- **2c done**: `tessera-win` `gfx::Pixels` / `GpuBitmap` / `create_bitmap` / `Canvas::draw_bitmap`; `icons.rs` (`IconLoader::app_icon`); `top_windows::raw_identity` (original-case AUMID/path); `com::multi_threaded`; `message_loop::LoopWaker` + `LoopEvent::Wake` (fixed a lost-wake-up hang: `current()` now creates the thread's queue with `PeekMessageW`). `tessera-ui`: `DrawCommand::Image { Arc<Pixels> }`, presenter `ImageCache` (GPU copies keyed by Arc, pruned, rebuilt after device loss). App: `taskbar/icons.rs` (`IconCache<P>` TDD, `IconWorker` thread "tessera-icons" via crossbeam-channel), `taskbar::RunningApps` glue, placeholder bar shows centred icon row (hint box moved left, 420 DIP max), DPI change re-requests icons.
- Totals: 155 automated (+19) + 9 real-Windows (+2, incl. a real 36 px icon fetch); clippy clean. Not yet run by the owner.

**Where we left off (end of day)**
- Session closed by the owner after 2c was built. Workspace compiles, clippy clean, all tests pass.
- 2c (icons) **not yet tested by the owner** on screen. Open question to watch: if icon edges look dark/fringed, flip `WICBitmapUsePremultipliedAlpha` → `WICBitmapUseAlpha` in `tessera-win/src/icons.rs` (`shell_image`).
- Commits: owner commits themselves; suggested messages were given for AppBar, 2a, 2b, 2c. Check `git log` at the start of next session to see what's committed.
- Phase 1 checklist: AppBar ticked; "Window tracking + grouping + icons; click to activate/minimize" stays unticked until 2d passes.

**Next step**
1. Owner runs the 2c manual test (icons visible and sharp; Calculator icon; open/close updates; `Ctrl+Alt+Shift+F11` keeps icons). Fix anything found.
2. Plan 2d (real buttons replacing the placeholder: hover highlight, click → activate/minimize/cycle via `tessera-model::click`, active indicator, foreground-activation reliability per research item 5). Present plan + choices, wait for OK.

---

## 2026-12-02: Session 2 (Phase 0 wrap-up)

- Owner: watchdog tests (normal run, crash loop + give-up message, single instance) all OK.
- **Nothing is committed yet** (repo has no commits; all files untracked). Offered to make the commit; waiting for answer.
- **Decisions (owner)**: close Phase 0 on Windows 11 and track "Windows 10 untested" as an open item (recorded in CLAUDE.md Phase 0 status); Phase 1 "done when" reworded from VM to the owner's PC.
- Asked owner to measure release-build RAM (private working set) of tessera.exe and tessera-watchdog.exe in Task Manager, plus CPU at idle.

**Next step**
- Get RAM numbers (budgets: shell ≤ 30 MB, watchdog ≤ 2 MB); investigate if over. Then Phase 1 planning, starting with AppBar space reservation (plan + questions first).

---

## 2026-12-02: Session 1, part 8 (Phase 0, watchdog)

Owner confirmed the placeholder bar appears and F12 stops it (elapsed_ms / F11 / DPI results not reported).

**Decisions (owner)**: startup error (exit 1) → restore + stop, no restart; give up → message box; test tool = `--debug-crash-loop` only (no F10 crash hotkey); include single-instance check.

**Done**
- `tessera-win::instance::SingleInstance` (named mutex, RAII), `SHELL_LOCK`/`WATCHDOG_LOCK`; 2 tests.
- `apps/tessera-watchdog/src/policy.rs`: `classify_exit` (0 Requested, 1 Failed, 101/NTSTATUS/unknown Crashed), `CrashPolicy` (3 in 60 s → GiveUp); 7 tests.
- Watchdog main: spawns `tessera.exe` next to itself with `std::process::Command` (blocking wait, no unsafe), restart after 1 s, restore via `tessera.exe --restore-explorer`, message box on give-up; 4 tests.
- tessera.exe takes the shell lock in every mode except `--restore-explorer`; second copy exits 0.
- Totals: 71 automated + 5 real-Windows.

**Where we left off**
- All Phase 0 checklist items implemented. Owner to test the watchdog. Windows 10 part of Phase 0 "done when" can't be verified (no Win10 machine).

**Next step**
- Owner tests watchdog. Then Phase 0 wrap-up (check RAM of the three exes, maybe docs/manual-tests.md if owner wants), then Phase 1 planning.

---

## 2026-12-02: Session 1, part 7 (Phase 0, first window)

Owner confirmed hotkey + console-close tests passed.

**Decisions (owner)**: full takeover in normal run (bar first, then hide Explorer's); solid dark background; text = name + exit hint; debug hotkey Ctrl+Alt+Shift+F11 for device loss.

**Done**
- `tessera-win`: `monitor.rs` (`PixelRect`, `primary_monitor()` with DPI), `window.rs` (`Window::create_surface` popup with NOREDIRECTIONBITMAP|TOOLWINDOW|TOPMOST|NOACTIVATE, `on_session_end`, window proc queues DPI/display events), `gfx.rs` (`GraphicsDevice` D3D11→D2D→DComp + DWrite, WARP fallback; `WindowSurface`; `Canvas` clear/rounded rect/text; `is_device_lost_code`). `message_loop` now has `LoopEvent::Window`, `WindowId`, `WindowEvent`, a pending-event queue drained after dispatch; re-exports VK_F11.
- `tessera-ui`: `geometry` (Scale, Color), `scene` (Scene/DrawCommand/Rect), `presenter` (Presenter + Backend trait + DirectBackend owning the Window).
- `apps/tessera/src/placeholder.rs`: `bar_rect`, `bar_scene` (pure, tested), `PlaceholderBar` (show, relayout on DPI/display change, simulate_device_loss). `run_shell` in main: logs first-frame time vs 300 ms budget.
- Tests: 58 automated + 5 real-Windows (all pass, incl. GPU device creation on this machine).
- Known limits: GraphicsDevice is per-backend (one per window) for now, to share later; device loss is only detected on the next draw; Explorer may re-show its taskbar (watchers in Phase 2); maximized windows overlap the bar until AppBar (Phase 1).
- I did NOT run the shell (it hides the real taskbar). Owner to test.

**Next step**
- Owner tests the bar (look, F11, DPI change, F12). Then the watchdog (last Phase 0 item): plan + questions first.

---

## 2026-12-02: Session 1, part 6 (testing)

- Owner's crash test passed (exit 101, taskbar restored). Results of hotkey test and console-close test not yet reported: ask.
- Note from the crash log: on this Win11 build ABM_GETSTATE reported `always_on_top: false`; restored as read, no issue.
- **Decision (owner)**: TDD for pure logic; Windows code behind small traits + fakes, `#[ignore]` real-Windows tests, manual steps. Added "Testing rule" to CLAUDE.md. Owner declined `docs/manual-tests.md` for now.
- Refactored `takeover.rs`: `Taskbar` trait, `ExplorerTaskbar`, generic `HiddenTaskbar<T>`, `restore(&impl Taskbar, path)`. 8 new tests with a recording `FakeTaskbar` (save-before-change, crashed-run settings kept, drop restores, no Explorer, damaged file on hide/restore, restore without Explorer keeps settings).
- Totals: 33 automated tests + 2 real-Windows (`--ignored`).

**Next step**
- Get hotkey + console-close results. Then plan + questions for the first `tessera-ui` window (Phase 0).

---

## 2026-12-02: Session 1, part 5 (Phase 0, safety net)

Owner confirmed hide test + rescue file worked.

**Decisions (owner)**: crash → log only, no popup; hotkey taken → warn and continue; include console close/Ctrl+C handling; add `--debug-crash`.

**Done**
- `tessera-win::message_loop`: `run(on_event) `, RAII `HotKey` (thread hotkey, MOD_NOREPEAT) and `Timer`; re-exports `VK_F12`.
- `tessera-win::console::on_close` (SetConsoleCtrlHandler; cleanup runs inside the handler).
- `apps/tessera/src/crash.rs`: panic hook (backtrace to log, restore, exit 101), console handler (restore, exit 0).
- `main.rs`: `Options { command, safe_mode }`; `--debug-hide-test` now waits for hotkey OR 10 s; `--debug-crash` crashes after 3 s.
- Caveat told to owner: logoff/shutdown handling needs a window → comes with the first UI window.
- All green; owner tests pending (hotkey, crash, console close).

**Next step**
- Owner tests. Then Phase 0: `tessera-ui` minimum (DirectComposition window, rounded rect + text, DPI change, device loss). Big task: plan + questions first.

---

## 2026-12-02: Session 1, part 4 (Phase 0, explorer hide/restore)

**Decisions (owner)**: hide/restore built before the panic tools (so each can be tested for real); test via auto-restoring `--debug-hide-test` (10 s); `restore-taskbar.cmd` asks before restarting Explorer; Explorer taskbar missing at startup → log warning and continue.

**Done**
- `tessera-win::explorer`: find `Shell_TrayWnd` + all `Shell_SecondaryTrayWnd`, `taskbar_state`/`set_taskbar_state` (ABM_GETSTATE/SETSTATE), `hide_taskbars`/`show_taskbars` (`ShowWindowAsync`, `SW_SHOWNA`).
- `tessera-config::state`: `ShellState { explorer: Option<SavedTaskbar> }`, atomic save (tmp + rename), `DataDirs::state_file()`.
- `apps/tessera/src/takeover.rs`: `HiddenTaskbar` guard (save first, then auto-hide + hide; restores on drop), standalone `restore()` that always shows taskbars, keeps saved settings if a previous run never restored.
- `tessera.exe` arg parsing: `--restore-explorer`, `--debug-hide-test` (debug only); unknown args are rejected.
- `restore-taskbar.cmd` (CRLF, `.gitattributes` pins it) and `serde`/`toml` deps.
- Verified by me: `--restore-explorer` (no state → just shows, exit 0), bad argument → exit 1. Hide test NOT run by me (it changes the owner's real taskbar). Waiting for owner's result.

**Next step**
- Owner runs `--debug-hide-test` and the rescue file. Then the panic tools: panic hook, Ctrl+Alt+Shift+F12 hotkey, `--safe-mode`. Plan + questions first.

---

## 2026-12-02: Session 1, part 3 (Phase 0, task 2)

**New working rule (owner):** ask before deciding anything. Present plan + choices, wait for OK. Added to CLAUDE.md section 0. Owner reviewed task 1 choices and kept them all (edition 2024, toolchain pin, logging in tessera-config, UTC timestamps, sync log writes, console only in debug).

**Done**
- `tessera-win::version`: `WinVersion { major, minor, build, revision }`, `RtlGetVersion` + `UBR` from registry, cached in a `OnceLock`; `is_win11()`, `build_at_least()`, `is_supported()`; `require_supported()` shows a message box and errors on old Windows (owner's choice: message, then exit).
- `tessera-win::dialog::show_error` (MessageBoxW).
- All three apps log the detected version at startup and exit on unsupported versions.
- First deps in tessera-win: `windows` 0.101, `windows-registry` 0.101, `thiserror`, `tracing`.
- 5 unit tests + 1 `#[ignore]` real-OS test (passes: Windows 11 build 26300.9974).
- The message-box path can't be tested on this machine (it's a supported version).

**Next step**
- Phase 0, task 3: panic hook + panic hotkey (Ctrl+Alt+Shift+F12) + `--restore-explorer` + `--safe-mode`. Needs a plan/choices discussion with the owner first. Note the explorer restore logic itself is task 4, so ordering needs discussing.

---

## 2026-12-02: Session 1, part 2 (Phase 0, task 1)

**Done**
- Cargo workspace (edition 2024, toolchain pinned to 1.100.1, resolver 3) with shared lints: `missing_docs`, deny `unwrap_used`/`expect_used`/`panic` (re-allowed in tests via `clippy.toml`), deny `undocumented_unsafe_blocks`. Non-`tessera-win` libs have `#![forbid(unsafe_code)]`.
- 7 library crates (documented skeletons) + 3 apps (`tessera`, `tessera-extensions`, `tessera-watchdog`).
- `packaging/app.manifest` + `app.rc`, embedded by each app's `build.rs` via `embed-resource` (`manifest_required`). Verified PerMonitorV2 string present in the exe.
- `tessera-config::paths::DataDirs` (from `%APPDATA%`/`%LOCALAPPDATA%`) and `tessera-config::logging::init` (daily rolling file, 7 days, synchronous writes, `TESSERA_LOG` filter, console in debug builds). 7 unit tests.
- `.github/workflows/ci.yml` (not yet exercised: no GitHub remote).
- build / clippy -D warnings / test all green. Release exes ~478 KB each.

**Where we left off**
- Owner hasn't made the first commit yet (nothing committed so far).

**Next step**
- Phase 0, task 2: `WinVersion` detection (`RtlGetVersion`) in `tessera-win/src/version.rs` (first `windows` crate dependency and first `unsafe`).

---

## 2026-12-02: Session 1 (setup)

**Done**
- Reviewed CLAUDE.md with the owner.
- Added rules: "Documentation and code quality" section (full doc comments, no history/people in comments, idiomatic Rust).
- Evaluated extension languages (Lua 5.4, Luau, JS/QuickJS, WASM, Rhai, native DLLs). Chose **Luau** (via `mlua`) for script extensions plus **external IPC extensions** for heavy work. Added CLAUDE.md section 6.6; renamed widget process to `tessera-extensions.exe`; new crate `tessera-ext`, `sdk/` folder.
- Confirmed native Direct2D/DirectComposition UI over HTML/CSS (web views cost ~80–200 MB vs ≤ 30 MB budget).
- Verified toolchain on the dev machine: Rust 1.100.1 (stable MSVC), clippy, rustfmt, VS 2022 Build Tools, Windows SDK 10.0.26100. Test program builds and runs.
- `git init` (branch `main`), `.gitignore`, `LICENSE` (GPL-3.0 text).

**Decisions**
- License: **GPL-3.0-or-later** (contributions welcome, no closed-source forks).
- Testing: owner tests on the **main machine, no VM**. CLAUDE.md 11.1 updated with the safety net this requires.
- Dev machine: Windows 11 Pro build 26300 (Insider/Canary-range build), so no Windows 10 testing for now.

**Where we left off**
- Nothing coded yet. Phase 0 not started.

**Next step**
- Phase 0, task 1: create the Cargo workspace, crates skeleton, `rust-toolchain.toml`, manifest embedding, logging to file, CI workflow.
