//! The taskbar window: one button per pinned or running app, centred,
//! Windows 11 style, and the clock (time above date) at the right end.
//!
//! Each button shows the app's icon, a soft highlight while the pointer is
//! over it (dimmer while pressed), a blue pill under the app in the
//! foreground and a short grey dash under the other running apps (pinned
//! apps with no open window get no mark). A small
//! box at the left reminds of the emergency hotkey until the Start button
//! exists.
//!
//! Layout and drawing are pure functions ([`button_slots`], [`hit_test`],
//! [`bar_scene`]) so they are unit-tested; [`TaskbarWindow`] puts them on
//! screen. Every position is rounded to whole pixels so icons and
//! indicators stay sharp at any scaling.
//!
//! The window is registered as an AppBar, so Windows shrinks the work area
//! and maximized windows stop above it instead of sliding underneath.

use std::sync::Arc;

use anyhow::Context;
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::presenter::{DirectBackend, Presenter};
use tessera_ui::scene::{DrawCommand, Pixels, Rect, Scene, TextAlign};
use tessera_win::appbar::{self, AppBar, Edge};
use tessera_win::menu::{self, MenuEntry, ScreenPoint};
use tessera_win::message_loop::{Point, PointerEvent, WindowId};
use tessera_win::monitor::{self, MonitorInfo, PixelRect};
use tessera_win::window::{MouseCapture, Window};

use tessera_model::network::NetworkIcon;

use super::clock::ClockText;
use super::network::{NetworkGlyphs, network_glyphs};
use super::pointer::{Click, PointerState};

/// Bar height in DIPs (Windows 11's taskbar is 48 DIPs tall).
const BAR_HEIGHT_DIP: f32 = 48.0;
/// Gap between the bar's edges and the hint box, in DIPs.
const BOX_MARGIN_DIP: f32 = 6.0;
/// Corner radius of the hint box, in DIPs.
const BOX_RADIUS_DIP: f32 = 8.0;
/// Hint text size in DIPs.
const TEXT_SIZE_DIP: f32 = 13.0;
/// Widest the hint box gets, in DIPs.
const BOX_MAX_WIDTH_DIP: f32 = 300.0;

/// Width of one button's column, in DIPs.
const SLOT_WIDTH_DIP: f32 = 44.0;
/// Side of the square highlight behind an icon, in DIPs.
const HIGHLIGHT_DIP: f32 = 40.0;
/// Corner radius of the highlight, in DIPs.
const HIGHLIGHT_RADIUS_DIP: f32 = 4.0;
/// App icon size in DIPs (Windows 11's taskbar icons are 24 DIPs).
const ICON_DIP: f32 = 24.0;
/// Corner radius of the grey square shown while an icon is missing.
const PLACEHOLDER_RADIUS_DIP: f32 = 4.0;
/// Width of the clock's column at the right end, in DIPs (fits the time
/// with seconds and a 12-hour suffix, and short dates).
const CLOCK_WIDTH_DIP: f32 = 88.0;
/// Gap between the clock's column and the bar's right edge, in DIPs.
const CLOCK_MARGIN_DIP: f32 = 6.0;
/// Clock text size in DIPs (Windows 11's clock uses 12).
const CLOCK_TEXT_DIP: f32 = 12.0;
/// Height of each of the clock's two lines, in DIPs.
const CLOCK_LINE_DIP: f32 = 16.0;
/// Width of one tray icon's column, in DIPs.
const TRAY_SLOT_DIP: f32 = 24.0;
/// Tray icon size in DIPs (Windows draws tray icons at 16 DIPs).
const TRAY_ICON_DIP: f32 = 16.0;
/// Gap between the network indicator and the clock, in DIPs.
const TRAY_GAP_DIP: f32 = 4.0;
/// Width of the network indicator's column, in DIPs.
const NETWORK_SLOT_DIP: f32 = 32.0;
/// Size of the network symbol, in DIPs (Windows draws status icons at 16).
const NETWORK_TEXT_DIP: f32 = 16.0;
/// Height of the running/active indicator, in DIPs.
const INDICATOR_HEIGHT_DIP: f32 = 3.0;
/// Gap between the indicator and the bottom of the highlight, in DIPs.
const INDICATOR_GAP_DIP: f32 = 2.0;
/// Width of the indicator under the foreground app, in DIPs.
const ACTIVE_INDICATOR_DIP: f32 = 16.0;
/// Width of the indicator under other running apps, in DIPs.
const RUNNING_INDICATOR_DIP: f32 = 6.0;

/// Bar background.
const BAR_COLOR: Color = Color::rgb(0x20, 0x20, 0x20);
/// Hint box fill.
const BOX_COLOR: Color = Color::rgb(0x2D, 0x2D, 0x2D);
/// Hint text color.
const TEXT_COLOR: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// Color of the grey square shown while an icon is missing.
const PLACEHOLDER_COLOR: Color = Color::rgb(0x50, 0x50, 0x50);
/// Highlight behind the foreground app's button.
const ACTIVE_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x10,
};
/// Highlight behind the button under the pointer.
const HOVER_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x18,
};
/// Highlight behind the button being pressed (dimmer than hover, so the
/// press is visible).
const PRESSED_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x0C,
};
/// Highlight over the tray area while a dragged icon would land there.
const DROP_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x10,
};
/// Veil of bar color drawn over the dragged icon, so it looks faded.
const FADE_COLOR: Color = Color {
    a: 0xB0,
    ..BAR_COLOR
};
/// Faint layer of the network symbol (the signal bars not received).
const NETWORK_DIM_COLOR: Color = Color {
    a: 0x50,
    ..TEXT_COLOR
};
/// Indicator under the foreground app (until skins bring the accent color).
const ACTIVE_INDICATOR_COLOR: Color = Color::rgb(0x4C, 0xC2, 0xFF);
/// Indicator under other running apps.
const RUNNING_INDICATOR_COLOR: Color = Color::rgb(0x9D, 0x9D, 0x9D);

/// Font family (present on both Windows 10 and 11; skins will choose later).
const FONT_FAMILY: &str = "Segoe UI";
/// Windows 11's symbol font (the look of its own taskbar).
pub const ICON_FONT_WIN11: &str = "Segoe Fluent Icons";
/// Windows 10's symbol font (Windows 11 has it too). Both fonts use the
/// same code points for the same symbols.
pub const ICON_FONT_WIN10: &str = "Segoe MDL2 Assets";
/// The ^ glyph (ChevronUp in the symbol fonts).
const CHEVRON_UP: &str = "\u{E70E}";
/// The v glyph (ChevronDown in the symbol fonts).
const CHEVRON_DOWN: &str = "\u{E70D}";
/// Size of the ^ glyph, in DIPs.
const CHEVRON_TEXT_DIP: f32 = 12.0;
/// The reminder shown at the left of the bar.
pub const HINT_TEXT: &str = "Tessera · Ctrl+Alt+Shift+F12 to exit";

/// The edge the bar is attached to.
const BAR_EDGE: Edge = Edge::Bottom;

/// Something on the bar that reacts to the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// App button number `n`, in button order.
    App(usize),
    /// The clock.
    Clock,
    /// Tray icon number `n`, in tray order.
    Tray(usize),
    /// The ^ button that opens the hidden-icons panel.
    Chevron,
    /// The network indicator.
    Network,
}

/// The ^ button that opens the hidden-icons panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Chevron {
    /// No icons are hidden, so there is no button.
    #[default]
    Hidden,
    /// Shown, panel closed (an upward arrow).
    Closed,
    /// Shown, panel open (a downward arrow on a highlight).
    Open,
}

/// What one tray icon shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayButton {
    /// The icon's picture; `None` if the app gave none or it can't be read
    /// (a grey square is shown instead).
    pub icon: Option<Arc<Pixels>>,
}

/// How a drag of tray icons shows on the bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BarDrag {
    /// The bar icon being dragged away (drawn faded).
    pub dragged: Option<usize>,
    /// Letting go now would move the dragged icon onto the bar (the tray
    /// area is highlighted).
    pub drop_target: bool,
    /// Letting go now would hide the dragged icon via the ^ button (it is
    /// highlighted).
    pub chevron_target: bool,
    /// An icon from the bar is being dragged: the ^ button shows even when
    /// nothing is hidden yet, so there is somewhere to drop it.
    pub show_chevron: bool,
}

/// Everything the bar shows besides the pointer's hover and press.
#[derive(Debug, Clone, Copy)]
pub struct BarContent<'a> {
    /// The app buttons, in order.
    pub buttons: &'a [Button],
    /// The visible tray icons, in order.
    pub tray: &'a [TrayButton],
    /// The ^ button for the hidden icons.
    pub chevron: Chevron,
    /// The clock's text.
    pub clock: &'a ClockText,
    /// A drag of tray icons in progress.
    pub drag: BarDrag,
    /// The network indicator's symbols.
    pub network: NetworkGlyphs,
    /// Windows' symbol font for this Windows version.
    pub icon_font: &'a str,
}

/// What one button shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    /// The app's icon; `None` while it loads or if the app has none (a grey
    /// square is shown instead).
    pub icon: Option<Arc<Pixels>>,
    /// One of the app's windows is in the foreground.
    pub active: bool,
    /// The app has open windows (a pinned app may have none; it then gets
    /// no indicator).
    pub running: bool,
}

/// Bar height in pixels at the monitor's scaling.
fn bar_thickness(monitor: MonitorInfo) -> u32 {
    Scale::from_dpi(monitor.dpi).px_round(BAR_HEIGHT_DIP)
}

/// Where the bar goes on `monitor` when nothing else claims the edge: full
/// width, along the bottom. The shell may adjust it (see [`AppBar::reserve`]).
#[must_use]
pub fn bar_rect(monitor: MonitorInfo) -> PixelRect {
    appbar::fit_to_edge(monitor.rect, BAR_EDGE, bar_thickness(monitor))
}

/// Icon size in pixels at a given scale.
#[must_use]
pub fn icon_size_px(scale: Scale) -> u32 {
    scale.px_round(ICON_DIP)
}

/// A whole number of pixels for `dips`, as `f32` for drawing.
#[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
fn whole_px(scale: Scale, dips: f32) -> f32 {
    scale.px_round(dips) as f32
}

/// The column each of `count` buttons occupies: full bar height (so the very
/// bottom pixel row of the screen still hits a button), side by side,
/// centred in the bar, on whole pixels.
#[must_use]
pub fn button_slots(width: u32, height: u32, scale: Scale, count: usize) -> Vec<Rect> {
    let slot = whole_px(scale, SLOT_WIDTH_DIP);
    #[expect(clippy::cast_precision_loss, reason = "sizes and counts are tiny")]
    let (width, height, count_f) = (width as f32, height as f32, count as f32);
    let start = ((width - slot * count_f) / 2.0).round();
    (0..count)
        .map(|index| {
            #[expect(clippy::cast_precision_loss, reason = "button counts are tiny")]
            let x = start + slot * index as f32;
            Rect {
                x,
                y: 0.0,
                width: slot,
                height,
            }
        })
        .collect()
}

/// Tray icon size in pixels at a given scale.
#[must_use]
pub fn tray_icon_size_px(scale: Scale) -> u32 {
    scale.px_round(TRAY_ICON_DIP)
}

/// The columns of `count` tray icons: full bar height, side by side, ending
/// just left of the network indicator, on whole pixels.
#[must_use]
pub fn tray_slots(width: u32, height: u32, scale: Scale, count: usize) -> Vec<Rect> {
    let slot = whole_px(scale, TRAY_SLOT_DIP);
    let end = network_slot(width, height, scale).x;
    #[expect(clippy::cast_precision_loss, reason = "sizes and counts are tiny")]
    let (height, count_f) = (height as f32, count as f32);
    let start = end - slot * count_f;
    (0..count)
        .map(|index| {
            #[expect(clippy::cast_precision_loss, reason = "icon counts are tiny")]
            let x = start + slot * index as f32;
            Rect {
                x,
                y: 0.0,
                width: slot,
                height,
            }
        })
        .collect()
}

/// The ^ button's column: as wide as a tray icon's, just left of the
/// `tray_count` tray icons.
#[must_use]
pub fn chevron_slot(width: u32, height: u32, scale: Scale, tray_count: usize) -> Rect {
    let slot = whole_px(scale, TRAY_SLOT_DIP);
    let end = network_slot(width, height, scale).x;
    #[expect(clippy::cast_precision_loss, reason = "sizes and counts are tiny")]
    let (height, count) = (height as f32, tray_count as f32);
    Rect {
        x: end - slot * (count + 1.0),
        y: 0.0,
        width: slot,
        height,
    }
}

/// Where an icon dragged from the hidden panel can be dropped onto the bar:
/// the tray icons, the ^ button and one more column left of it (so there is
/// room even with no icons on the bar), up to the network indicator.
#[must_use]
pub fn tray_drop_zone(width: u32, height: u32, scale: Scale, tray_count: usize) -> Rect {
    let slot = whole_px(scale, TRAY_SLOT_DIP);
    let left = (chevron_slot(width, height, scale, tray_count).x - slot).max(0.0);
    let right = network_slot(width, height, scale).x;
    #[expect(clippy::cast_precision_loss, reason = "sizes are tiny")]
    let height = height as f32;
    Rect {
        x: left,
        y: 0.0,
        width: (right - left).max(0.0),
        height,
    }
}

/// The network indicator's column: full bar height, just left of the
/// clock (after a small gap), on whole pixels.
#[must_use]
pub fn network_slot(width: u32, height: u32, scale: Scale) -> Rect {
    let slot = whole_px(scale, NETWORK_SLOT_DIP);
    let end = clock_slot(width, height, scale).x - whole_px(scale, TRAY_GAP_DIP);
    #[expect(clippy::cast_precision_loss, reason = "sizes are tiny")]
    let height = height as f32;
    Rect {
        x: (end - slot).max(0.0),
        y: 0.0,
        width: slot,
        height,
    }
}

/// The clock's column: full bar height at the right end, on whole pixels.
#[must_use]
pub fn clock_slot(width: u32, height: u32, scale: Scale) -> Rect {
    let clock_width = whole_px(scale, CLOCK_WIDTH_DIP);
    #[expect(clippy::cast_precision_loss, reason = "sizes are tiny")]
    let (width, height) = (width as f32, height as f32);
    Rect {
        x: (width - whole_px(scale, CLOCK_MARGIN_DIP) - clock_width).max(0.0),
        y: 0.0,
        width: clock_width,
        height,
    }
}

/// Whether `rect` contains `point`, including its left and top edges but
/// not its right and bottom ones, so neighbours never overlap.
fn contains(rect: &Rect, point: Point) -> bool {
    #[expect(clippy::cast_precision_loss, reason = "window coordinates are tiny")]
    let (x, y) = (point.x as f32, point.y as f32);
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

/// Which slot contains `point`, if any.
#[must_use]
pub fn hit_test(slots: &[Rect], point: Point) -> Option<usize> {
    slots.iter().position(|slot| contains(slot, point))
}

/// The bar's clickable areas besides the app buttons.
#[derive(Debug, Clone, Copy)]
pub struct RightSide<'a> {
    /// The tray icons' columns.
    pub tray: &'a [Rect],
    /// The ^ button's column, if it is shown.
    pub chevron: Option<Rect>,
    /// The network indicator's column.
    pub network: Rect,
    /// The clock's column.
    pub clock: Rect,
}

/// What is under `point`: an app button (they win if a very narrow screen
/// makes them overlap the tray or clock), else a tray icon, else the ^
/// button, else the network indicator, else the clock, else nothing.
#[must_use]
pub fn hit_target(slots: &[Rect], right: RightSide<'_>, point: Point) -> Option<Target> {
    hit_test(slots, point)
        .map(Target::App)
        .or_else(|| hit_test(right.tray, point).map(Target::Tray))
        .or_else(|| {
            right
                .chevron
                .filter(|chevron| contains(chevron, point))
                .map(|_| Target::Chevron)
        })
        .or_else(|| contains(&right.network, point).then_some(Target::Network))
        .or_else(|| contains(&right.clock, point).then_some(Target::Clock))
}

/// Draws one tray icon in `slot`: highlight (if any), then the picture.
fn push_tray_button(
    scene: &mut Scene,
    scale: Scale,
    slot: &Rect,
    button: &TrayButton,
    state: ButtonState,
) {
    let highlight_height = whole_px(scale, HIGHLIGHT_DIP);
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle => None,
    };
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: Rect {
                y: ((slot.height - highlight_height) / 2.0).round(),
                height: highlight_height,
                ..*slot
            },
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }
    let icon = tray_icon_rect(scale, slot);
    scene.push(match &button.icon {
        Some(pixels) => DrawCommand::Image {
            pixels: Arc::clone(pixels),
            rect: icon,
        },
        None => DrawCommand::RoundedRect {
            rect: icon,
            radius: scale.px(PLACEHOLDER_RADIUS_DIP) / 2.0,
            color: PLACEHOLDER_COLOR,
        },
    });
}

/// Where a tray icon's picture goes in its column `slot`: centred, on
/// whole pixels.
fn tray_icon_rect(scale: Scale, slot: &Rect) -> Rect {
    let side = whole_px(scale, TRAY_ICON_DIP);
    centred_in(slot, side, ((slot.height - side) / 2.0).round(), side)
}

/// Draws the ^ button in `slot`: highlight (always while the panel is
/// open), then the arrow glyph, pointing down while the panel is open.
fn push_chevron(
    scene: &mut Scene,
    scale: Scale,
    slot: &Rect,
    chevron: Chevron,
    state: ButtonState,
    icon_font: &str,
) {
    let glyph = match chevron {
        Chevron::Hidden => return,
        Chevron::Closed => CHEVRON_UP,
        Chevron::Open => CHEVRON_DOWN,
    };
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle if chevron == Chevron::Open => Some(ACTIVE_BACKGROUND),
        ButtonState::Idle => None,
    };
    let highlight_height = whole_px(scale, HIGHLIGHT_DIP);
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: Rect {
                y: ((slot.height - highlight_height) / 2.0).round(),
                height: highlight_height,
                ..*slot
            },
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }
    scene.push(DrawCommand::Text {
        text: glyph.to_owned(),
        rect: *slot,
        align: TextAlign::Center,
        font_family: icon_font.to_owned(),
        size: scale.px(CHEVRON_TEXT_DIP),
        color: TEXT_COLOR,
    });
}

/// A `size` × `height` rectangle centred horizontally in `slot`, with its top
/// at `y`, on whole pixels.
fn centred_in(slot: &Rect, size: f32, y: f32, height: f32) -> Rect {
    Rect {
        x: slot.x + ((slot.width - size) / 2.0).round(),
        y,
        width: size,
        height,
    }
}

/// Draws one button in `slot`: highlight (if any), icon, indicator.
fn push_button(scene: &mut Scene, scale: Scale, slot: &Rect, button: &Button, state: ButtonState) {
    let highlight_side = whole_px(scale, HIGHLIGHT_DIP);
    let highlight = centred_in(
        slot,
        highlight_side,
        ((slot.height - highlight_side) / 2.0).round(),
        highlight_side,
    );
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle if button.active => Some(ACTIVE_BACKGROUND),
        ButtonState::Idle => None,
    };
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: highlight,
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }

    let icon_side = whole_px(scale, ICON_DIP);
    let icon = centred_in(
        slot,
        icon_side,
        ((slot.height - icon_side) / 2.0).round(),
        icon_side,
    );
    scene.push(match &button.icon {
        Some(pixels) => DrawCommand::Image {
            pixels: Arc::clone(pixels),
            rect: icon,
        },
        None => DrawCommand::RoundedRect {
            rect: icon,
            radius: scale.px(PLACEHOLDER_RADIUS_DIP),
            color: PLACEHOLDER_COLOR,
        },
    });

    let (width, color) = if button.active {
        (ACTIVE_INDICATOR_DIP, ACTIVE_INDICATOR_COLOR)
    } else if button.running {
        (RUNNING_INDICATOR_DIP, RUNNING_INDICATOR_COLOR)
    } else {
        return;
    };
    let height = whole_px(scale, INDICATOR_HEIGHT_DIP);
    let top = highlight.y + highlight.height - whole_px(scale, INDICATOR_GAP_DIP) - height;
    scene.push(DrawCommand::RoundedRect {
        rect: centred_in(slot, whole_px(scale, width), top, height),
        radius: height / 2.0,
        color,
    });
}

/// Draws the network indicator in `slot`: highlight (if any), then the
/// faint full symbol, then the bars received.
fn push_network(
    scene: &mut Scene,
    scale: Scale,
    slot: &Rect,
    glyphs: NetworkGlyphs,
    state: ButtonState,
    icon_font: &str,
) {
    let highlight_height = whole_px(scale, HIGHLIGHT_DIP);
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle => None,
    };
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: Rect {
                y: ((slot.height - highlight_height) / 2.0).round(),
                height: highlight_height,
                ..*slot
            },
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }
    let layers = [(glyphs.dim, NETWORK_DIM_COLOR), (glyphs.solid, TEXT_COLOR)];
    for (glyph, color) in layers {
        if let Some(glyph) = glyph {
            scene.push(DrawCommand::Text {
                text: glyph.to_owned(),
                rect: *slot,
                align: TextAlign::Center,
                font_family: icon_font.to_owned(),
                size: scale.px(NETWORK_TEXT_DIP),
                color,
            });
        }
    }
}

/// Draws the clock in `slot`: highlight (if any), then the time above the
/// date.
fn push_clock(scene: &mut Scene, scale: Scale, slot: &Rect, clock: &ClockText, state: ButtonState) {
    let highlight_height = whole_px(scale, HIGHLIGHT_DIP);
    let highlight = Rect {
        y: ((slot.height - highlight_height) / 2.0).round(),
        height: highlight_height,
        ..*slot
    };
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle => None,
    };
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: highlight,
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }
    let line = whole_px(scale, CLOCK_LINE_DIP);
    let middle = (slot.height / 2.0).round();
    for (text, top) in [(&clock.time, middle - line), (&clock.date, middle)] {
        scene.push(DrawCommand::Text {
            text: text.clone(),
            rect: Rect {
                y: top,
                height: line,
                ..*slot
            },
            align: TextAlign::Center,
            font_family: FONT_FAMILY.to_owned(),
            size: scale.px(CLOCK_TEXT_DIP),
            color: TEXT_COLOR,
        });
    }
}

/// How `target` is being touched by the pointer: pressed only while still
/// hovered (sliding off a pressed target shows it released, since letting
/// go there won't click it).
fn state_of(target: Target, hovered: Option<Target>, pressed: Option<Target>) -> ButtonState {
    if hovered == Some(target) && pressed == Some(target) {
        ButtonState::Pressed
    } else if hovered == Some(target) {
        ButtonState::Hovered
    } else {
        ButtonState::Idle
    }
}

/// How the pointer is interacting with one button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonState {
    /// The pointer is elsewhere.
    Idle,
    /// The pointer is over the button.
    Hovered,
    /// The left mouse button went down on this button and hasn't come up.
    Pressed,
}

/// What the bar looks like: background, hint box, each button, the tray
/// icons, the clock.
#[must_use]
pub fn bar_scene(
    width: u32,
    height: u32,
    scale: Scale,
    content: BarContent<'_>,
    hovered: Option<Target>,
    pressed: Option<Target>,
) -> Scene {
    let BarContent {
        buttons,
        tray,
        chevron,
        clock,
        drag,
        network,
        icon_font,
    } = content;
    let chevron = if chevron == Chevron::Hidden && drag.show_chevron {
        Chevron::Closed
    } else {
        chevron
    };
    let mut scene = Scene::new(width, height);
    let bounds = scene.bounds();
    scene.push(DrawCommand::Clear(BAR_COLOR));

    let margin = scale.px(BOX_MARGIN_DIP);
    let box_width = (bounds.width - 2.0 * margin)
        .min(scale.px(BOX_MAX_WIDTH_DIP))
        .max(0.0);
    let box_rect = Rect {
        x: margin,
        y: margin,
        width: box_width,
        height: (bounds.height - 2.0 * margin).max(0.0),
    };
    scene.push(DrawCommand::RoundedRect {
        rect: box_rect,
        radius: scale.px(BOX_RADIUS_DIP),
        color: BOX_COLOR,
    });
    scene.push(DrawCommand::Text {
        text: HINT_TEXT.to_owned(),
        rect: box_rect,
        align: TextAlign::Center,
        font_family: FONT_FAMILY.to_owned(),
        size: scale.px(TEXT_SIZE_DIP),
        color: TEXT_COLOR,
    });

    let slots = button_slots(width, height, scale, buttons.len());
    for (index, (slot, button)) in slots.iter().zip(buttons).enumerate() {
        let state = state_of(Target::App(index), hovered, pressed);
        push_button(&mut scene, scale, slot, button, state);
    }
    if drag.drop_target {
        let zone = tray_drop_zone(width, height, scale, tray.len());
        let highlight_height = whole_px(scale, HIGHLIGHT_DIP);
        scene.push(DrawCommand::RoundedRect {
            rect: Rect {
                y: ((zone.height - highlight_height) / 2.0).round(),
                height: highlight_height,
                ..zone
            },
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color: DROP_BACKGROUND,
        });
    }
    let tray_slots = tray_slots(width, height, scale, tray.len());
    for (index, (slot, button)) in tray_slots.iter().zip(tray).enumerate() {
        let state = state_of(Target::Tray(index), hovered, pressed);
        push_tray_button(&mut scene, scale, slot, button, state);
        if drag.dragged == Some(index) {
            scene.push(DrawCommand::RoundedRect {
                rect: tray_icon_rect(scale, slot),
                radius: 0.0,
                color: FADE_COLOR,
            });
        }
    }
    let chevron_state = if drag.chevron_target {
        ButtonState::Hovered
    } else {
        state_of(Target::Chevron, hovered, pressed)
    };
    push_chevron(
        &mut scene,
        scale,
        &chevron_slot(width, height, scale, tray.len()),
        chevron,
        chevron_state,
        icon_font,
    );
    push_network(
        &mut scene,
        scale,
        &network_slot(width, height, scale),
        network,
        state_of(Target::Network, hovered, pressed),
        icon_font,
    );
    let clock_state = state_of(Target::Clock, hovered, pressed);
    push_clock(
        &mut scene,
        scale,
        &clock_slot(width, height, scale),
        clock,
        clock_state,
    );
    scene
}

/// The taskbar window on screen.
pub struct TaskbarWindow {
    /// The bar's screen-space reservation. Declared before `presenter` so it
    /// is released before the window it belongs to is destroyed (fields drop
    /// in declaration order).
    appbar: AppBar,
    /// Draws into the bar's window; owns the window.
    presenter: Presenter<DirectBackend>,
    /// Current placement.
    rect: PixelRect,
    /// The monitor the bar is on.
    monitor: PixelRect,
    /// Current DIP-to-pixel scale.
    scale: Scale,
    /// The buttons, in order.
    buttons: Vec<Button>,
    /// What the clock shows.
    clock: ClockText,
    /// The visible tray icons, in order.
    tray: Vec<TrayButton>,
    /// The ^ button for the hidden icons.
    chevron: Chevron,
    /// Mouse position and press over the bar.
    pointer: PointerState<Target>,
    /// A drag of tray icons in progress.
    drag: BarDrag,
    /// The network indicator's symbols.
    network: NetworkGlyphs,
    /// Windows' symbol font for this Windows version.
    icon_font: &'static str,
}

impl TaskbarWindow {
    /// Creates the bar on the primary monitor, reserves its strip of the
    /// screen, draws its first frame and shows it. `icon_font` is Windows'
    /// symbol font for this version ([`ICON_FONT_WIN11`] or
    /// [`ICON_FONT_WIN10`]).
    ///
    /// # Errors
    ///
    /// Fails if the monitor can't be described, the window can't be created
    /// or registered as an AppBar, or the first frame can't be drawn.
    pub fn show(icon_font: &'static str) -> anyhow::Result<Self> {
        let monitor = monitor::primary_monitor().context("cannot describe the primary monitor")?;
        let window =
            Window::create_surface(bar_rect(monitor)).context("cannot create the bar window")?;
        let appbar = AppBar::register(&window).context("cannot reserve screen space")?;
        let rect = appbar.reserve(monitor.rect, BAR_EDGE, bar_thickness(monitor));
        window.set_rect(rect).context("cannot move the bar")?;
        let mut bar = Self {
            appbar,
            presenter: Presenter::new(DirectBackend::new(window, rect.width, rect.height)),
            rect,
            monitor: monitor.rect,
            scale: Scale::from_dpi(monitor.dpi),
            buttons: Vec::new(),
            clock: ClockText::default(),
            tray: Vec::new(),
            chevron: Chevron::Hidden,
            pointer: PointerState::default(),
            drag: BarDrag::default(),
            network: network_glyphs(NetworkIcon::Offline),
            icon_font,
        };
        bar.redraw().context("cannot draw the first frame")?;
        bar.presenter.backend().window().show();
        tracing::info!(?rect, dpi = monitor.dpi, "taskbar shown");
        Ok(bar)
    }

    /// Identifies the bar's window in loop events.
    #[must_use]
    pub fn window_id(&self) -> WindowId {
        self.presenter.backend().window().id()
    }

    /// Re-reads the monitor, asks the shell for the bar's strip again and
    /// moves, resizes and redraws the bar if anything changed. Call after a
    /// DPI or display change, when another AppBar moves, and after hiding
    /// Explorer's taskbar (which frees the space it held).
    ///
    /// # Errors
    ///
    /// Fails if the monitor can't be described or the bar can't be moved or drawn.
    pub fn relayout(&mut self) -> anyhow::Result<()> {
        let monitor = monitor::primary_monitor().context("cannot describe the primary monitor")?;
        let rect = self
            .appbar
            .reserve(monitor.rect, BAR_EDGE, bar_thickness(monitor));
        let scale = Scale::from_dpi(monitor.dpi);
        self.monitor = monitor.rect;
        if rect == self.rect && scale == self.scale {
            return Ok(());
        }
        self.presenter
            .backend()
            .window()
            .set_rect(rect)
            .context("cannot move the bar")?;
        self.presenter
            .backend_mut()
            .set_size(rect.width, rect.height);
        // The surface was created for the old size; recreate it.
        self.presenter.discard();
        self.rect = rect;
        self.scale = scale;
        tracing::info!(?rect, dpi = monitor.dpi, "taskbar moved");
        self.redraw()
    }

    /// The bar's place on screen, in pixels (flyouts open next to it).
    #[must_use]
    pub fn screen_rect(&self) -> PixelRect {
        self.rect
    }

    /// The bar's current DIP-to-pixel scale.
    #[must_use]
    pub fn scale(&self) -> Scale {
        self.scale
    }

    /// What is under `point` (window pixels), if anything.
    #[must_use]
    pub fn target_at(&self, point: Point) -> Option<Target> {
        let tray = self.tray_slots();
        hit_target(&self.slots(), self.right_side(&tray), point)
    }

    /// The ^ button's place on screen, in pixels (the hidden-icons panel
    /// opens above it); `None` while it isn't shown.
    #[must_use]
    pub fn chevron_screen_rect(&self) -> Option<PixelRect> {
        if self.chevron == Chevron::Hidden && !self.drag.show_chevron {
            return None;
        }
        let slot = chevron_slot(
            self.rect.width,
            self.rect.height,
            self.scale,
            self.tray.len(),
        );
        Some(self.slot_on_screen(slot))
    }

    /// Tray icon `index`'s column on screen (tooltips open above it);
    /// `None` if there is no such icon.
    #[must_use]
    pub fn tray_slot_screen_rect(&self, index: usize) -> Option<PixelRect> {
        self.tray_slots()
            .get(index)
            .map(|slot| self.slot_on_screen(*slot))
    }

    /// The bar's monitor, in screen pixels (tooltips stay inside it).
    #[must_use]
    pub fn monitor_rect(&self) -> PixelRect {
        self.monitor
    }

    /// Where an icon dragged from the hidden panel can be dropped onto the
    /// bar (see [`tray_drop_zone`]), on screen.
    #[must_use]
    pub fn tray_drop_zone_screen(&self) -> PixelRect {
        self.slot_on_screen(tray_drop_zone(
            self.rect.width,
            self.rect.height,
            self.scale,
            self.tray.len(),
        ))
    }

    /// Shows a drag of tray icons (see [`BarDrag`]), redrawing if it
    /// changed. A failed redraw is logged.
    pub fn set_drag(&mut self, drag: BarDrag) {
        if drag == self.drag {
            return;
        }
        self.drag = drag;
        if let Err(error) = self.redraw() {
            tracing::error!("redrawing the taskbar during a drag failed: {error:#}");
        }
    }

    /// Forgets the target being held down, so letting go clicks nothing (a
    /// drag started from it).
    pub fn cancel_press(&mut self) {
        self.pointer.cancel_press();
    }

    /// Sends every mouse event to the bar until the guard is dropped (for
    /// drags that leave the bar).
    #[must_use]
    pub fn capture_mouse(&self) -> MouseCapture {
        self.presenter.backend().window().capture_mouse()
    }

    /// Windows' drag distance at the bar's scaling, in pixels (width and
    /// height of the rectangle around a press).
    #[must_use]
    pub fn drag_distance(&self) -> (u32, u32) {
        self.presenter.backend().window().drag_distance()
    }

    /// A rectangle in the bar (window pixels, whole numbers) on screen.
    fn slot_on_screen(&self, slot: Rect) -> PixelRect {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "slots are whole, positive and tiny"
        )]
        PixelRect {
            x: self.rect.x + slot.x as i32,
            y: self.rect.y + slot.y as i32,
            width: slot.width as u32,
            height: slot.height as u32,
        }
    }

    /// The pixel size app icons should have at the bar's current scaling.
    #[must_use]
    pub fn icon_size_px(&self) -> u32 {
        icon_size_px(self.scale)
    }

    /// Shows these buttons, redrawing only if something changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_buttons(&mut self, buttons: Vec<Button>) -> anyhow::Result<()> {
        if buttons == self.buttons {
            return Ok(());
        }
        // A button held down may now belong to a different app; releasing
        // over it must not click that app.
        if buttons.len() != self.buttons.len()
            && matches!(self.pointer.pressed(), Some(Target::App(_)))
        {
            self.pointer.cancel_press();
        }
        self.buttons = buttons;
        self.redraw()
    }

    /// The pixel size tray icons should have at the bar's current scaling.
    #[must_use]
    pub fn tray_icon_size_px(&self) -> u32 {
        tray_icon_size_px(self.scale)
    }

    /// Shows these tray icons, and the ^ button if `has_hidden` (some icons
    /// are in the hidden panel), redrawing only if something changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_tray(&mut self, tray: Vec<TrayButton>, has_hidden: bool) -> anyhow::Result<()> {
        let chevron = match (has_hidden, self.chevron) {
            (false, _) => Chevron::Hidden,
            (true, Chevron::Open) => Chevron::Open,
            (true, _) => Chevron::Closed,
        };
        if tray == self.tray && chevron == self.chevron {
            return Ok(());
        }
        // A tray icon held down may now belong to a different app, and the
        // ^ button moves with the number of icons.
        if tray.len() != self.tray.len()
            && matches!(
                self.pointer.pressed(),
                Some(Target::Tray(_) | Target::Chevron)
            )
        {
            self.pointer.cancel_press();
        }
        self.tray = tray;
        self.chevron = chevron;
        self.redraw()
    }

    /// Shows the ^ button as open (panel showing) or closed, redrawing only
    /// if it changed. Does nothing while the button is hidden.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_overflow_open(&mut self, open: bool) -> anyhow::Result<()> {
        let chevron = match (self.chevron, open) {
            (Chevron::Hidden, _) => Chevron::Hidden,
            (_, true) => Chevron::Open,
            (_, false) => Chevron::Closed,
        };
        if chevron == self.chevron {
            return Ok(());
        }
        self.chevron = chevron;
        self.redraw()
    }

    /// Shows the network indicator for `icon`, redrawing only if its
    /// symbols changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_network(&mut self, icon: NetworkIcon) -> anyhow::Result<()> {
        let network = network_glyphs(icon);
        if network == self.network {
            return Ok(());
        }
        self.network = network;
        self.redraw()
    }

    /// Shows this clock text, redrawing only if it changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_clock(&mut self, clock: ClockText) -> anyhow::Result<()> {
        if clock == self.clock {
            return Ok(());
        }
        self.clock = clock;
        self.redraw()
    }

    /// Shows a popup menu opening upwards from the bar's top edge, at the
    /// horizontal position `at` (window pixels, e.g. where a right-click
    /// ended). Blocks until the menu closes; returns the chosen entry's id.
    /// A menu that can't be built is logged and counts as dismissed.
    pub fn show_menu(&self, entries: &[MenuEntry], at: Point) -> Option<u32> {
        let anchor = ScreenPoint {
            x: self.rect.x + at.x,
            y: self.rect.y,
        };
        menu::show_popup(self.presenter.backend().window(), entries, anchor)
            .inspect_err(|error| tracing::error!("cannot show the menu: {error:#}"))
            .ok()
            .flatten()
    }

    /// Applies a mouse event, redrawing if the hover or press changed.
    /// Returns the click, if this event completed one. A failed redraw is
    /// logged; the click still counts.
    pub fn handle_pointer(&mut self, event: PointerEvent) -> Option<Click<Target>> {
        let before = (self.hovered(), self.pointer.pressed());
        let (slots, tray) = (self.slots(), self.tray_slots());
        let right = self.right_side(&tray);
        let clicked = self
            .pointer
            .handle(event, |point| hit_target(&slots, right, point));
        if (self.hovered(), self.pointer.pressed()) != before
            && let Err(error) = self.redraw()
        {
            tracing::error!("redrawing the taskbar after a mouse event failed: {error:#}");
        }
        clicked
    }

    /// Throws away all graphics objects, as a real driver reset would, and
    /// redraws (debug device-loss hotkey).
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn again.
    pub fn simulate_device_loss(&mut self) -> anyhow::Result<()> {
        tracing::info!("simulating graphics device loss");
        self.presenter.discard();
        self.redraw()
    }

    /// The buttons' columns at the current size.
    fn slots(&self) -> Vec<Rect> {
        button_slots(
            self.rect.width,
            self.rect.height,
            self.scale,
            self.buttons.len(),
        )
    }

    /// The tray icons' columns at the current size.
    fn tray_slots(&self) -> Vec<Rect> {
        tray_slots(
            self.rect.width,
            self.rect.height,
            self.scale,
            self.tray.len(),
        )
    }

    /// The clickable areas right of the app buttons, given the tray
    /// icons' columns.
    fn right_side<'a>(&self, tray: &'a [Rect]) -> RightSide<'a> {
        let (width, height) = (self.rect.width, self.rect.height);
        RightSide {
            tray,
            chevron: (self.chevron != Chevron::Hidden)
                .then(|| chevron_slot(width, height, self.scale, tray.len())),
            network: network_slot(width, height, self.scale),
            clock: clock_slot(width, height, self.scale),
        }
    }

    /// The target under the pointer, if any.
    fn hovered(&self) -> Option<Target> {
        self.pointer
            .position()
            .and_then(|point| self.target_at(point))
    }

    /// Draws the current scene.
    fn redraw(&mut self) -> anyhow::Result<()> {
        let content = BarContent {
            buttons: &self.buttons,
            tray: &self.tray,
            chevron: self.chevron,
            clock: &self.clock,
            drag: self.drag,
            network: self.network,
            icon_font: self.icon_font,
        };
        let scene = bar_scene(
            self.rect.width,
            self.rect.height,
            self.scale,
            content,
            self.hovered(),
            self.pointer.pressed(),
        );
        self.presenter.present(&scene)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(x: i32, width: u32, height: u32, dpi: u32) -> MonitorInfo {
        MonitorInfo {
            rect: PixelRect {
                x,
                y: 0,
                width,
                height,
            },
            dpi,
        }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// The bar's scene with an empty clock, app buttons hovered/pressed by
    /// number.
    fn scene(
        width: u32,
        height: u32,
        scale: Scale,
        buttons: &[Button],
        hovered: Option<usize>,
        pressed: Option<usize>,
    ) -> Scene {
        let content = BarContent {
            buttons,
            tray: &[],
            chevron: Chevron::Hidden,
            clock: &ClockText::default(),
            drag: BarDrag::default(),
            network: network_glyphs(NetworkIcon::Offline),
            icon_font: ICON_FONT_WIN11,
        };
        bar_scene(
            width,
            height,
            scale,
            content,
            hovered.map(Target::App),
            pressed.map(Target::App),
        )
    }

    /// A 1000 × 48 bar at 100% with no app buttons, these tray icons and
    /// the sample clock.
    fn scene_with(tray: &[TrayButton], hovered: Option<Target>, pressed: Option<Target>) -> Scene {
        scene_with_chevron(tray, Chevron::Hidden, hovered, pressed)
    }

    /// Like [`scene_with`], with the ^ button in state `chevron`.
    fn scene_with_chevron(
        tray: &[TrayButton],
        chevron: Chevron,
        hovered: Option<Target>,
        pressed: Option<Target>,
    ) -> Scene {
        scene_dragging(tray, chevron, BarDrag::default(), hovered, pressed)
    }

    /// Like [`scene_with_chevron`], during the drag `drag`.
    fn scene_dragging(
        tray: &[TrayButton],
        chevron: Chevron,
        drag: BarDrag,
        hovered: Option<Target>,
        pressed: Option<Target>,
    ) -> Scene {
        scene_full(
            tray,
            chevron,
            drag,
            network_glyphs(NetworkIcon::Offline),
            hovered,
            pressed,
        )
    }

    /// Like [`scene_dragging`], with the network indicator showing `network`.
    fn scene_full(
        tray: &[TrayButton],
        chevron: Chevron,
        drag: BarDrag,
        network: NetworkGlyphs,
        hovered: Option<Target>,
        pressed: Option<Target>,
    ) -> Scene {
        let content = BarContent {
            buttons: &[],
            tray,
            chevron,
            clock: &clock_text(),
            drag,
            network,
            icon_font: ICON_FONT_WIN11,
        };
        bar_scene(1000, 48, Scale::from_dpi(96), content, hovered, pressed)
    }

    #[test]
    fn drop_zone_covers_tray_icons_chevron_and_one_more_column_up_to_the_clock() {
        let scale = Scale::from_dpi(96);
        // Two icons from 822; ^ at 798; one more column from 774; network at 870.
        assert_eq!(
            tray_drop_zone(1000, 48, scale, 2),
            rect(774.0, 0.0, 96.0, 48.0)
        );
        // No icons on the bar: still room for a drop.
        assert_eq!(
            tray_drop_zone(1000, 48, scale, 0),
            rect(822.0, 0.0, 48.0, 48.0)
        );
    }

    #[test]
    fn the_dragged_tray_icon_is_drawn_faded() {
        let tray = [TrayButton { icon: None }, TrayButton { icon: None }];
        let drag = BarDrag {
            dragged: Some(1),
            show_chevron: true,
            ..BarDrag::default()
        };
        let scene = scene_dragging(&tray, Chevron::Closed, drag, None, None);
        assert_eq!(
            shapes(&scene, FADE_COLOR),
            [(
                shapes(&scene, FADE_COLOR)[0].0,
                rect(850.0, 16.0, 16.0, 16.0)
            )]
        );
        let placeholder = shapes(&scene, PLACEHOLDER_COLOR)[1].0;
        assert!(shapes(&scene, FADE_COLOR)[0].0 > placeholder);
    }

    #[test]
    fn a_tray_area_the_icon_would_land_in_is_highlighted() {
        let tray = [TrayButton { icon: None }];
        let drag = BarDrag {
            drop_target: true,
            ..BarDrag::default()
        };
        let scene = scene_dragging(&tray, Chevron::Closed, drag, None, None);
        // Zone 798..870, highlight 40 px tall, centred.
        assert_eq!(
            shapes(&scene, DROP_BACKGROUND)[0].1,
            rect(798.0, 4.0, 72.0, 40.0)
        );
        let idle = scene_with_chevron(&tray, Chevron::Closed, None, None);
        assert!(shapes(&idle, DROP_BACKGROUND).is_empty());
    }

    #[test]
    fn dragging_from_the_bar_shows_the_chevron_and_lights_it_as_a_target() {
        let tray = [TrayButton { icon: None }];
        let glyph_count = |scene: &Scene| {
            texts(scene)
                .into_iter()
                .filter(|(text, _)| text == CHEVRON_UP)
                .count()
        };
        let drag = BarDrag {
            dragged: Some(0),
            show_chevron: true,
            ..BarDrag::default()
        };
        // Nothing hidden yet, but the ^ appears while an icon is dragged.
        let shown = scene_dragging(&tray, Chevron::Hidden, drag, None, None);
        assert_eq!(glyph_count(&shown), 1);
        assert!(shapes(&shown, HOVER_BACKGROUND).is_empty());
        let target = BarDrag {
            chevron_target: true,
            ..drag
        };
        let lit = scene_dragging(&tray, Chevron::Hidden, target, None, None);
        assert_eq!(
            shapes(&lit, HOVER_BACKGROUND)[0].1,
            rect(822.0, 4.0, 24.0, 40.0)
        );
    }

    /// The right side with these tray columns, the ^ button and the clock
    /// of a 1000 × 48 bar at 100%.
    fn right(tray: &[Rect], chevron: Option<Rect>) -> RightSide<'_> {
        RightSide {
            tray,
            chevron,
            network: network_slot(1000, 48, Scale::from_dpi(96)),
            clock: clock_slot(1000, 48, Scale::from_dpi(96)),
        }
    }

    #[test]
    fn chevron_sits_just_left_of_the_tray_icons() {
        let scale = Scale::from_dpi(96);
        // Two tray icons start at 822.
        assert_eq!(
            chevron_slot(1000, 48, scale, 2),
            rect(798.0, 0.0, 24.0, 48.0)
        );
        // No icons on the bar: right before the network indicator.
        assert_eq!(
            chevron_slot(1000, 48, scale, 0),
            rect(846.0, 0.0, 24.0, 48.0)
        );
        let slot = chevron_slot(999, 61, Scale::from_dpi(120), 3);
        assert_eq!((slot.x.fract(), slot.width.fract()), (0.0, 0.0), "{slot:?}");
    }

    #[test]
    fn pointer_over_the_chevron_hits_it_only_while_it_is_shown() {
        let scale = Scale::from_dpi(96);
        let tray = tray_slots(1000, 48, scale, 1);
        let chevron = chevron_slot(1000, 48, scale, 1);
        let at = Point { x: 828, y: 20 };
        assert_eq!(
            hit_target(&[], right(&tray, Some(chevron)), at),
            Some(Target::Chevron)
        );
        assert_eq!(hit_target(&[], right(&tray, None), at), None);
        assert_eq!(
            hit_target(&[], right(&tray, Some(chevron)), Point { x: 848, y: 20 }),
            Some(Target::Tray(0))
        );
    }

    #[test]
    fn chevron_points_up_when_closed_and_down_on_a_highlight_when_open() {
        let tray = [TrayButton { icon: None }];
        let glyphs = |scene: &Scene| -> Vec<(String, Rect)> {
            texts(scene)
                .into_iter()
                .filter(|(text, _)| text == CHEVRON_UP || text == CHEVRON_DOWN)
                .collect()
        };
        let hidden = scene_with_chevron(&tray, Chevron::Hidden, None, None);
        assert!(glyphs(&hidden).is_empty());

        let closed = scene_with_chevron(&tray, Chevron::Closed, None, None);
        assert_eq!(
            glyphs(&closed),
            [(CHEVRON_UP.to_owned(), rect(822.0, 0.0, 24.0, 48.0))]
        );
        assert!(shapes(&closed, ACTIVE_BACKGROUND).is_empty());

        let open = scene_with_chevron(&tray, Chevron::Open, None, None);
        assert_eq!(glyphs(&open)[0].0, CHEVRON_DOWN);
        assert_eq!(
            shapes(&open, ACTIVE_BACKGROUND)[0].1,
            rect(822.0, 4.0, 24.0, 40.0)
        );

        let hovered = scene_with_chevron(&tray, Chevron::Closed, Some(Target::Chevron), None);
        assert_eq!(
            shapes(&hovered, HOVER_BACKGROUND)[0].1,
            rect(822.0, 4.0, 24.0, 40.0)
        );
    }

    fn clock_text() -> ClockText {
        ClockText {
            time: "14:35".to_owned(),
            date: "07/12/2026".to_owned(),
        }
    }

    /// Every text command: (text, rect).
    fn texts(scene: &Scene) -> Vec<(String, Rect)> {
        scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::Text { text, rect, .. } => Some((text.clone(), *rect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn clock_column_sits_at_the_right_end_on_whole_pixels() {
        assert_eq!(
            clock_slot(1000, 48, Scale::from_dpi(96)),
            rect(906.0, 0.0, 88.0, 48.0)
        );
        let slot = clock_slot(999, 61, Scale::from_dpi(120));
        for value in [slot.x, slot.width] {
            assert_eq!(value.fract(), 0.0, "{slot:?}");
        }
    }

    #[test]
    fn clock_shows_the_time_above_the_date_in_its_column() {
        let scene = scene_with(&[], None, None);
        let lines = texts(&scene);
        // Hint text, the network symbol, then the clock's two lines.
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[2], ("14:35".to_owned(), rect(906.0, 8.0, 88.0, 16.0)));
        assert_eq!(
            lines[3],
            ("07/12/2026".to_owned(), rect(906.0, 24.0, 88.0, 16.0))
        );
    }

    #[test]
    fn hovered_clock_gets_a_highlight_and_pressed_clock_the_pressed_one() {
        let hovered = scene_with(&[], Some(Target::Clock), None);
        assert_eq!(
            shapes(&hovered, HOVER_BACKGROUND)[0].1,
            rect(906.0, 4.0, 88.0, 40.0)
        );
        let pressed = scene_with(&[], Some(Target::Clock), Some(Target::Clock));
        assert_eq!(shapes(&pressed, PRESSED_BACKGROUND).len(), 1);
        assert!(shapes(&pressed, HOVER_BACKGROUND).is_empty());
    }

    #[test]
    fn pointer_over_the_clock_hits_the_clock_and_buttons_still_hit_buttons() {
        let scale = Scale::from_dpi(96);
        let slots = button_slots(1000, 48, scale, 2);
        let right = right(&[], None);
        let at = |x, y| Point { x, y };
        assert_eq!(hit_target(&slots, right, at(950, 20)), Some(Target::Clock));
        assert_eq!(hit_target(&slots, right, at(460, 20)), Some(Target::App(0)));
        assert_eq!(hit_target(&slots, right, at(700, 20)), None);
        assert_eq!(hit_target(&slots, right, at(995, 20)), None);
    }

    #[test]
    fn network_column_sits_just_left_of_the_clock_with_a_gap() {
        // Clock at 906, 4 px gap, 32 px column.
        assert_eq!(
            network_slot(1000, 48, Scale::from_dpi(96)),
            rect(870.0, 0.0, 32.0, 48.0)
        );
        let slot = network_slot(999, 61, Scale::from_dpi(120));
        assert_eq!((slot.x.fract(), slot.width.fract()), (0.0, 0.0), "{slot:?}");
    }

    #[test]
    fn pointer_over_the_network_column_hits_the_network_indicator() {
        let at = |x| Point { x, y: 20 };
        assert_eq!(
            hit_target(&[], right(&[], None), at(871)),
            Some(Target::Network)
        );
        assert_eq!(
            hit_target(&[], right(&[], None), at(901)),
            Some(Target::Network)
        );
        assert_eq!(hit_target(&[], right(&[], None), at(903)), None);
    }

    #[test]
    fn network_symbols_are_drawn_faint_then_solid_in_the_network_column() {
        let glyphs = NetworkGlyphs {
            dim: Some("\u{E701}"),
            solid: Some("\u{E873}"),
        };
        let scene = scene_full(&[], Chevron::Hidden, BarDrag::default(), glyphs, None, None);
        let network: Vec<(String, Rect, Color, String)> = scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::Text {
                    text,
                    rect,
                    color,
                    font_family,
                    ..
                } if font_family == ICON_FONT_WIN11 => {
                    Some((text.clone(), *rect, *color, font_family.clone()))
                }
                _ => None,
            })
            .collect();
        let column = rect(870.0, 0.0, 32.0, 48.0);
        let font = ICON_FONT_WIN11.to_owned();
        assert_eq!(
            network,
            [
                (
                    "\u{E701}".to_owned(),
                    column,
                    NETWORK_DIM_COLOR,
                    font.clone()
                ),
                ("\u{E873}".to_owned(), column, TEXT_COLOR, font),
            ]
        );
    }

    #[test]
    fn hovered_network_indicator_gets_a_highlight() {
        let scene = scene_with(&[], Some(Target::Network), None);
        assert_eq!(
            shapes(&scene, HOVER_BACKGROUND)[0].1,
            rect(870.0, 4.0, 32.0, 40.0)
        );
    }

    #[test]
    fn tray_icons_sit_side_by_side_just_left_of_the_network_indicator() {
        // Network 870..902; two 24 px columns end at 870.
        assert_eq!(
            tray_slots(1000, 48, Scale::from_dpi(96), 2),
            [rect(822.0, 0.0, 24.0, 48.0), rect(846.0, 0.0, 24.0, 48.0)]
        );
        for slot in tray_slots(999, 61, Scale::from_dpi(120), 3) {
            assert_eq!(slot.x.fract(), 0.0, "{slot:?}");
            assert_eq!(slot.width.fract(), 0.0, "{slot:?}");
        }
    }

    #[test]
    fn pointer_over_a_tray_icon_hits_it_and_the_gap_hits_nothing() {
        let scale = Scale::from_dpi(96);
        let tray = tray_slots(1000, 48, scale, 2);
        let right = right(&tray, None);
        let at = |x, y| Point { x, y };
        assert_eq!(hit_target(&[], right, at(828, 20)), Some(Target::Tray(0)));
        assert_eq!(hit_target(&[], right, at(869, 47)), Some(Target::Tray(1)));
        assert_eq!(hit_target(&[], right, at(904, 20)), None);
        assert_eq!(hit_target(&[], right, at(818, 20)), None);
    }

    #[test]
    fn tray_icons_are_drawn_centred_with_a_placeholder_when_missing() {
        let tray = [
            TrayButton {
                icon: Some(icon_pixels()),
            },
            TrayButton { icon: None },
        ];
        let scene = scene_with(&tray, None, None);
        assert_eq!(images(&scene)[0].1, rect(826.0, 16.0, 16.0, 16.0));
        assert_eq!(
            shapes(&scene, PLACEHOLDER_COLOR),
            [(
                shapes(&scene, PLACEHOLDER_COLOR)[0].0,
                rect(850.0, 16.0, 16.0, 16.0)
            )]
        );
    }

    #[test]
    fn hovered_and_pressed_tray_icons_get_highlights() {
        let tray = [TrayButton { icon: None }, TrayButton { icon: None }];
        let hovered = scene_with(&tray, Some(Target::Tray(1)), None);
        assert_eq!(
            shapes(&hovered, HOVER_BACKGROUND)[0].1,
            rect(846.0, 4.0, 24.0, 40.0)
        );
        let pressed = scene_with(&tray, Some(Target::Tray(0)), Some(Target::Tray(0)));
        assert_eq!(
            shapes(&pressed, PRESSED_BACKGROUND)[0].1,
            rect(822.0, 4.0, 24.0, 40.0)
        );
    }

    fn icon_pixels() -> Arc<Pixels> {
        Arc::new(Pixels::new(24, 24, vec![0xFF; 24 * 24 * 4]).unwrap())
    }

    fn button(active: bool) -> Button {
        Button {
            icon: Some(icon_pixels()),
            active,
            running: true,
        }
    }

    /// Every rounded rectangle of a given color, in drawing order, with its
    /// position in the command list.
    fn shapes(scene: &Scene, wanted: Color) -> Vec<(usize, Rect)> {
        scene
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| match command {
                DrawCommand::RoundedRect { rect, color, .. } if *color == wanted => {
                    Some((index, *rect))
                }
                _ => None,
            })
            .collect()
    }

    /// Every image, in drawing order, with its position in the command list.
    fn images(scene: &Scene) -> Vec<(usize, Rect)> {
        scene
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| match command {
                DrawCommand::Image { rect, .. } => Some((index, *rect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bar_spans_the_bottom_edge_at_100_percent() {
        let rect = bar_rect(monitor(0, 1920, 1080, 96));
        assert_eq!(
            rect,
            PixelRect {
                x: 0,
                y: 1032,
                width: 1920,
                height: 48
            }
        );
    }

    #[test]
    fn bar_height_scales_with_dpi() {
        assert_eq!(bar_rect(monitor(0, 2560, 1440, 144)).height, 72);
        assert_eq!(bar_rect(monitor(0, 3840, 2160, 192)).height, 96);
    }

    #[test]
    fn bar_follows_a_monitor_left_of_the_main_one() {
        let rect = bar_rect(monitor(-1920, 1920, 1080, 96));
        assert_eq!((rect.x, rect.y), (-1920, 1032));
    }

    #[test]
    fn bar_never_exceeds_a_tiny_monitor() {
        assert_eq!(bar_rect(monitor(0, 100, 30, 192)).height, 30);
    }

    #[test]
    fn scene_shows_the_exit_hint_inside_a_box_inside_the_bar() {
        let scene = scene(1920, 48, Scale::from_dpi(96), &[], None, None);
        let bounds = scene.bounds();

        assert_eq!(scene.commands.first(), Some(&DrawCommand::Clear(BAR_COLOR)));
        let Some(DrawCommand::RoundedRect { rect: box_rect, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert!(bounds.contains(box_rect));
        let Some(DrawCommand::Text { text, rect, .. }) = scene.commands.get(2) else {
            panic!("third command should be the text");
        };
        assert!(text.contains("Ctrl+Alt+Shift+F12"));
        assert_eq!(rect, box_rect);
    }

    #[test]
    fn hint_text_and_corners_scale_with_dpi() {
        let scene = scene(2880, 72, Scale::from_dpi(144), &[], None, None);
        let Some(DrawCommand::RoundedRect { radius, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert_eq!(*radius, 12.0);
        let Some(DrawCommand::Text { size, .. }) = scene.commands.get(2) else {
            panic!("third command should be the text");
        };
        assert_eq!(*size, 19.5);
    }

    #[test]
    fn hint_box_sits_at_the_left_and_is_capped_on_wide_screens() {
        let scene = scene(3840, 48, Scale::from_dpi(96), &[], None, None);
        let Some(DrawCommand::RoundedRect { rect, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert_eq!(rect.width, BOX_MAX_WIDTH_DIP);
        assert_eq!(rect.x, BOX_MARGIN_DIP);
    }

    #[test]
    fn button_slots_are_centred_full_height_columns() {
        let slots = button_slots(1000, 48, Scale::from_dpi(96), 2);
        assert_eq!(
            slots,
            [rect(456.0, 0.0, 44.0, 48.0), rect(500.0, 0.0, 44.0, 48.0)]
        );
    }

    #[test]
    fn button_slots_sit_on_whole_pixels_at_fractional_scaling() {
        for width in [999, 1000] {
            for slot in button_slots(width, 61, Scale::from_dpi(120), 3) {
                assert_eq!(slot.x.fract(), 0.0, "x = {}", slot.x);
                assert_eq!(slot.width.fract(), 0.0, "width = {}", slot.width);
            }
        }
    }

    #[test]
    fn hit_test_finds_the_slot_under_the_pointer() {
        let slots = button_slots(1000, 48, Scale::from_dpi(96), 2);
        let at = |x, y| Point { x, y };
        assert_eq!(hit_test(&slots, at(456, 10)), Some(0));
        assert_eq!(hit_test(&slots, at(499, 10)), Some(0));
        assert_eq!(hit_test(&slots, at(500, 10)), Some(1));
        // The bottom pixel row of the screen still hits.
        assert_eq!(hit_test(&slots, at(520, 47)), Some(1));
        assert_eq!(hit_test(&slots, at(455, 10)), None);
        assert_eq!(hit_test(&slots, at(544, 10)), None);
        assert_eq!(hit_test(&slots, at(520, 48)), None);
    }

    #[test]
    fn icons_are_centred_in_their_slots() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            None,
            None,
        );
        let rects: Vec<Rect> = images(&scene).into_iter().map(|(_, r)| r).collect();
        assert_eq!(
            rects,
            [rect(466.0, 12.0, 24.0, 24.0), rect(510.0, 12.0, 24.0, 24.0)]
        );
    }

    #[test]
    fn missing_icon_shows_a_grey_square_in_its_slot() {
        let missing = Button {
            icon: None,
            active: false,
            running: true,
        };
        let scene = scene(1000, 48, Scale::from_dpi(96), &[missing], None, None);
        let squares = shapes(&scene, PLACEHOLDER_COLOR);
        assert_eq!(squares.len(), 1);
        assert_eq!((squares[0].1.width, squares[0].1.height), (24.0, 24.0));
    }

    #[test]
    fn hovered_button_gets_a_highlight_behind_its_icon() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            Some(1),
            None,
        );
        let highlights = shapes(&scene, HOVER_BACKGROUND);
        assert_eq!(highlights.len(), 1);
        let (order, highlight) = highlights[0];
        assert_eq!(highlight, rect(502.0, 4.0, 40.0, 40.0));
        let (icon_order, _) = images(&scene)[1];
        assert!(order < icon_order, "highlight must be drawn under the icon");
    }

    #[test]
    fn pressed_button_shows_the_pressed_highlight_instead_of_hover() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false)],
            Some(0),
            Some(0),
        );
        assert_eq!(shapes(&scene, PRESSED_BACKGROUND).len(), 1);
        assert!(shapes(&scene, HOVER_BACKGROUND).is_empty());
    }

    #[test]
    fn pressed_button_looks_released_once_the_pointer_slides_off() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            Some(1),
            Some(0),
        );
        assert!(shapes(&scene, PRESSED_BACKGROUND).is_empty());
        assert_eq!(shapes(&scene, HOVER_BACKGROUND).len(), 1);
    }

    #[test]
    fn active_app_gets_a_background_and_a_wide_accent_pill() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(true)],
            None,
            None,
        );
        assert_eq!(
            shapes(&scene, ACTIVE_BACKGROUND),
            [(
                shapes(&scene, ACTIVE_BACKGROUND)[0].0,
                rect(502.0, 4.0, 40.0, 40.0)
            )]
        );
        let pills = shapes(&scene, ACTIVE_INDICATOR_COLOR);
        assert_eq!(pills.len(), 1);
        // 16 wide, centred under the icon, 2 px above the highlight's bottom.
        assert_eq!(pills[0].1, rect(514.0, 39.0, 16.0, 3.0));
    }

    #[test]
    fn other_running_apps_get_a_short_grey_dash() {
        let scene = scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(true)],
            None,
            None,
        );
        let dashes = shapes(&scene, RUNNING_INDICATOR_COLOR);
        assert_eq!(dashes.len(), 1);
        assert_eq!(dashes[0].1, rect(475.0, 39.0, 6.0, 3.0));
    }

    #[test]
    fn pinned_app_that_is_not_running_has_no_indicator() {
        let pinned = Button {
            running: false,
            ..button(false)
        };
        let scene = scene(1000, 48, Scale::from_dpi(96), &[pinned], Some(0), None);
        assert_eq!(images(&scene).len(), 1);
        assert_eq!(shapes(&scene, HOVER_BACKGROUND).len(), 1);
        assert!(shapes(&scene, RUNNING_INDICATOR_COLOR).is_empty());
        assert!(shapes(&scene, ACTIVE_INDICATOR_COLOR).is_empty());
    }

    #[test]
    fn every_button_shape_sits_on_whole_pixels_at_fractional_scaling() {
        let buttons = [
            button(true),
            Button {
                icon: None,
                active: false,
                running: true,
            },
            button(false),
        ];
        for width in [999, 1000] {
            let scene = scene(width, 61, Scale::from_dpi(120), &buttons, Some(2), None);
            // Skip the background, hint box and hint text; the rest are the
            // buttons and the clock.
            for command in &scene.commands[3..] {
                let rect = match command {
                    DrawCommand::Image { rect, .. }
                    | DrawCommand::RoundedRect { rect, .. }
                    | DrawCommand::Text { rect, .. } => rect,
                    other @ DrawCommand::Clear(_) => panic!("unexpected command {other:?}"),
                };
                for value in [rect.x, rect.y, rect.width, rect.height] {
                    assert_eq!(value.fract(), 0.0, "{rect:?}");
                }
            }
        }
    }

    #[test]
    fn icon_size_scales_with_dpi() {
        assert_eq!(icon_size_px(Scale::from_dpi(96)), 24);
        assert_eq!(icon_size_px(Scale::from_dpi(144)), 36);
        assert_eq!(icon_size_px(Scale::from_dpi(192)), 48);
    }
}
