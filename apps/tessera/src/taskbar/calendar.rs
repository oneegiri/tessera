//! The calendar flyout that opens from the taskbar clock, Windows 11 style.
//!
//! From top to bottom: today's full date, the shown month with ▲/▼ buttons
//! to change it, the weekday names, and a fixed six-week grid
//! (`tessera_model::calendar::month_grid`) with today in an accent circle
//! and the neighbouring months' days dimmed. Clicking a day does nothing.
//!
//! The flyout takes keyboard focus so it knows when the user clicks
//! elsewhere (it closes) and can close with Esc. It always reopens on the
//! current month. Its window is created on first use and then kept hidden
//! between uses, so opening it again is instant.
//!
//! Layout and drawing are pure functions ([`Layout`], [`calendar_scene`],
//! [`hit_target`]) so they are unit-tested; [`CalendarFlyout`] puts them
//! on screen.

use anyhow::Context;
use tessera_model::calendar::{Date, WEEK_DAYS, Weekday, YearMonth, month_grid, weekdays_from};
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::scene::{DrawCommand, Rect, Scene, TextAlign};
use tessera_win::datetime::{self, DateStyle, LocalTime};
use tessera_win::message_loop::{MouseButton, Point, PointerEvent, WindowId};
use tessera_win::monitor::PixelRect;

use super::flyout::{FlyoutWindow, push_panel};
use super::pointer::PointerState;

/// Gap between the flyout's edges and its content, in DIPs.
const PADDING_DIP: f32 = 16.0;
/// Side of one day cell, in DIPs.
const CELL_DIP: f32 = 42.0;
/// Height of the full-date line at the top, in DIPs.
const HEADER_DIP: f32 = 20.0;
/// Gap above and below the line under the full date, in DIPs.
const SEPARATOR_GAP_DIP: f32 = 12.0;
/// Height of the month row (title and ▲/▼ buttons), in DIPs.
const MONTH_ROW_DIP: f32 = 36.0;
/// Side of the ▲/▼ buttons, in DIPs.
const ARROW_BUTTON_DIP: f32 = 32.0;
/// Gap between the ▲ and ▼ buttons, in DIPs.
const ARROW_GAP_DIP: f32 = 4.0;
/// Height of the weekday names row, in DIPs.
const WEEKDAY_ROW_DIP: f32 = 32.0;
/// Diameter of the circle around today, in DIPs.
const TODAY_DIP: f32 = 36.0;
/// Gap between the flyout and the screen edge / the bar, in DIPs.
const SCREEN_GAP_DIP: f32 = 12.0;
/// Corner radius of the ▲/▼ highlights, in DIPs.
const BUTTON_RADIUS_DIP: f32 = 4.0;
/// Text sizes, in DIPs.
const TITLE_TEXT_DIP: f32 = 14.0;
/// See [`TITLE_TEXT_DIP`].
const DAY_TEXT_DIP: f32 = 13.0;
/// See [`TITLE_TEXT_DIP`].
const SMALL_TEXT_DIP: f32 = 12.0;
/// See [`TITLE_TEXT_DIP`].
const ARROW_TEXT_DIP: f32 = 10.0;

/// The line under the full date.
const SEPARATOR_COLOR: Color = Color::rgb(0x3F, 0x3F, 0x3F);
/// Normal text.
const TEXT_COLOR: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// Weekday names and the neighbouring months' days.
const MUTED_TEXT_COLOR: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x70,
};
/// The circle around today (until skins bring the accent color).
const TODAY_COLOR: Color = Color::rgb(0x4C, 0xC2, 0xFF);
/// Today's number, dark on the light accent circle.
const TODAY_TEXT_COLOR: Color = Color::rgb(0x00, 0x00, 0x00);
/// Highlight behind the ▲/▼ button under the pointer.
const HOVER_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x14,
};
/// Highlight behind the ▲/▼ button being pressed.
const PRESSED_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x0A,
};

/// Font family (present on both Windows 10 and 11; skins will choose later).
const FONT_FAMILY: &str = "Segoe UI";

/// Something in the flyout that reacts to the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarTarget {
    /// ▲: show the previous month.
    Previous,
    /// ▼: show the next month.
    Next,
}

/// Everything the flyout shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarPage {
    /// Today's date (marked in the grid).
    pub today: Date,
    /// The month shown in the grid.
    pub month: YearMonth,
    /// The weekday each grid row starts on.
    pub first_weekday: Weekday,
    /// Today's full date, e.g. `Monday, December 7, 2026`.
    pub header: String,
    /// The shown month's title, e.g. `December 2026`.
    pub month_title: String,
    /// The weekday column names, Monday first (as Windows lists them).
    pub day_names: [String; WEEK_DAYS],
}

/// Where everything goes in the flyout, in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Flyout width.
    pub width: u32,
    /// Flyout height.
    pub height: u32,
    /// The full-date line.
    pub header: Rect,
    /// The line under the full date.
    pub separator: Rect,
    /// The month title.
    pub month_title: Rect,
    /// The ▲ button.
    pub previous: Rect,
    /// The ▼ button.
    pub next: Rect,
    /// The weekday names row (split into [`WEEK_DAYS`] columns).
    pub weekdays: Rect,
    /// The top-left day cell; the others follow in steps of its size.
    pub first_cell: Rect,
}

/// A whole number of pixels for `dips`, as `f32` for drawing.
#[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
fn whole_px(scale: Scale, dips: f32) -> f32 {
    scale.px_round(dips) as f32
}

impl Layout {
    /// The layout at `scale`.
    #[must_use]
    pub fn new(scale: Scale) -> Self {
        let padding = whole_px(scale, PADDING_DIP);
        let cell = whole_px(scale, CELL_DIP);
        #[expect(clippy::cast_precision_loss, reason = "a week has 7 days")]
        let grid_width = cell * WEEK_DAYS as f32;
        let width = 2.0 * padding + grid_width;

        let header = Rect {
            x: padding,
            y: padding,
            width: grid_width,
            height: whole_px(scale, HEADER_DIP),
        };
        let gap = whole_px(scale, SEPARATOR_GAP_DIP);
        let separator = Rect {
            x: 0.0,
            y: header.y + header.height + gap,
            width,
            height: whole_px(scale, 1.0).max(1.0),
        };
        let month_y = separator.y + separator.height + gap;
        let month_height = whole_px(scale, MONTH_ROW_DIP);
        let arrow = whole_px(scale, ARROW_BUTTON_DIP);
        let arrow_y = month_y + ((month_height - arrow) / 2.0).round();
        let next = Rect {
            x: width - padding - arrow,
            y: arrow_y,
            width: arrow,
            height: arrow,
        };
        let previous = Rect {
            x: next.x - whole_px(scale, ARROW_GAP_DIP) - arrow,
            ..next
        };
        let month_title = Rect {
            x: padding,
            y: month_y,
            width: (previous.x - padding).max(0.0),
            height: month_height,
        };
        let weekdays = Rect {
            x: padding,
            y: month_y + month_height,
            width: grid_width,
            height: whole_px(scale, WEEKDAY_ROW_DIP),
        };
        let first_cell = Rect {
            x: padding,
            y: weekdays.y + weekdays.height,
            width: cell,
            height: cell,
        };
        let height = first_cell.y + 6.0 * cell + padding;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "whole, positive and tiny"
        )]
        let (width_px, height_px) = (width as u32, height as u32);
        Self {
            width: width_px,
            height: height_px,
            header,
            separator,
            month_title,
            previous,
            next,
            weekdays,
            first_cell,
        }
    }

    /// The day cell at `index` (row by row, [`WEEK_DAYS`] per row).
    #[must_use]
    pub fn cell(&self, index: usize) -> Rect {
        #[expect(clippy::cast_precision_loss, reason = "the grid has 42 cells")]
        let (column, row) = ((index % WEEK_DAYS) as f32, (index / WEEK_DAYS) as f32);
        Rect {
            x: self.first_cell.x + column * self.first_cell.width,
            y: self.first_cell.y + row * self.first_cell.height,
            ..self.first_cell
        }
    }

    /// The weekday name column at `index` (0 = first column).
    #[must_use]
    pub fn weekday_column(&self, index: usize) -> Rect {
        Rect {
            y: self.weekdays.y,
            height: self.weekdays.height,
            ..self.cell(index % WEEK_DAYS)
        }
    }
}

/// Where the flyout goes: above `bar`, at its right end (under the clock),
/// with a small gap to the bar and the screen edge.
#[must_use]
pub fn flyout_rect(bar: PixelRect, scale: Scale, layout: &Layout) -> PixelRect {
    let gap = i32::try_from(scale.px_round(SCREEN_GAP_DIP)).unwrap_or(0);
    let width = i32::try_from(layout.width).unwrap_or(0);
    let height = i32::try_from(layout.height).unwrap_or(0);
    PixelRect {
        x: (bar.right() - gap - width).max(bar.x),
        y: bar.y - gap - height,
        width: layout.width,
        height: layout.height,
    }
}

/// Whether `rect` contains `point` (left/top edges included, right/bottom
/// excluded).
fn contains(rect: &Rect, point: Point) -> bool {
    #[expect(clippy::cast_precision_loss, reason = "window coordinates are tiny")]
    let (x, y) = (point.x as f32, point.y as f32);
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

/// What is under `point`: one of the ▲/▼ buttons, or nothing.
#[must_use]
pub fn hit_target(layout: &Layout, point: Point) -> Option<CalendarTarget> {
    if contains(&layout.previous, point) {
        Some(CalendarTarget::Previous)
    } else if contains(&layout.next, point) {
        Some(CalendarTarget::Next)
    } else {
        None
    }
}

/// A `size` × `size` square centred in `rect`, on whole pixels.
fn centred_square(rect: &Rect, size: f32) -> Rect {
    Rect {
        x: rect.x + ((rect.width - size) / 2.0).round(),
        y: rect.y + ((rect.height - size) / 2.0).round(),
        width: size,
        height: size,
    }
}

/// A line of text command.
fn text(text: &str, rect: Rect, align: TextAlign, size: f32, color: Color) -> DrawCommand {
    DrawCommand::Text {
        text: text.to_owned(),
        rect,
        align,
        font_family: FONT_FAMILY.to_owned(),
        size,
        color,
    }
}

/// What the flyout looks like: panel, full date, month row, weekday names
/// and the six-week grid. `hovered` / `pressed` highlight the ▲/▼ buttons.
#[must_use]
pub fn calendar_scene(
    scale: Scale,
    page: &CalendarPage,
    hovered: Option<CalendarTarget>,
    pressed: Option<CalendarTarget>,
) -> Scene {
    let layout = Layout::new(scale);
    let mut scene = Scene::new(layout.width, layout.height);
    push_panel(&mut scene, scale);

    let title = scale.px(TITLE_TEXT_DIP);
    scene.push(text(
        &page.header,
        layout.header,
        TextAlign::Leading,
        title,
        TEXT_COLOR,
    ));
    scene.push(DrawCommand::RoundedRect {
        rect: layout.separator,
        radius: 0.0,
        color: SEPARATOR_COLOR,
    });
    scene.push(text(
        &page.month_title,
        layout.month_title,
        TextAlign::Leading,
        title,
        TEXT_COLOR,
    ));
    for (target, rect, arrow) in [
        (CalendarTarget::Previous, layout.previous, "▲"),
        (CalendarTarget::Next, layout.next, "▼"),
    ] {
        let background = if hovered == Some(target) && pressed == Some(target) {
            Some(PRESSED_BACKGROUND)
        } else if hovered == Some(target) {
            Some(HOVER_BACKGROUND)
        } else {
            None
        };
        if let Some(color) = background {
            scene.push(DrawCommand::RoundedRect {
                rect,
                radius: scale.px(BUTTON_RADIUS_DIP),
                color,
            });
        }
        scene.push(text(
            arrow,
            rect,
            TextAlign::Center,
            scale.px(ARROW_TEXT_DIP),
            TEXT_COLOR,
        ));
    }

    for (column, weekday) in weekdays_from(page.first_weekday).into_iter().enumerate() {
        let name = page
            .day_names
            .get(weekday.monday_index())
            .map_or("", String::as_str);
        scene.push(text(
            name,
            layout.weekday_column(column),
            TextAlign::Center,
            scale.px(SMALL_TEXT_DIP),
            MUTED_TEXT_COLOR,
        ));
    }

    let today_side = whole_px(scale, TODAY_DIP);
    for (index, day) in month_grid(page.month, page.first_weekday)
        .into_iter()
        .enumerate()
    {
        let cell = layout.cell(index);
        let color = if day.date == page.today {
            scene.push(DrawCommand::RoundedRect {
                rect: centred_square(&cell, today_side),
                radius: today_side / 2.0,
                color: TODAY_COLOR,
            });
            TODAY_TEXT_COLOR
        } else if day.in_month {
            TEXT_COLOR
        } else {
            MUTED_TEXT_COLOR
        };
        scene.push(text(
            &day.date.day().to_string(),
            cell,
            TextAlign::Center,
            scale.px(DAY_TEXT_DIP),
            color,
        ));
    }
    scene
}

/// The user's first day of the week, Monday if Windows can't tell.
fn first_weekday() -> Weekday {
    datetime::first_day_of_week()
        .and_then(Weekday::from_monday_index)
        .unwrap_or(Weekday::Monday)
}

/// The shown month's title in the user's format.
fn month_title(month: YearMonth) -> String {
    let year = u16::try_from(month.year()).unwrap_or(0);
    datetime::format_date(year, u16::from(month.month()), 1, DateStyle::YearMonth)
}

/// The page for today, read from the system clock and regional settings.
/// `None` only if the system clock gives an impossible date.
fn today_page() -> Option<CalendarPage> {
    let now = LocalTime::now();
    let today = Date::new(
        i32::from(now.year()),
        u8::try_from(now.month()).ok()?,
        u8::try_from(now.day()).ok()?,
    )?;
    Some(CalendarPage {
        today,
        month: today.year_month(),
        first_weekday: first_weekday(),
        header: datetime::format_date(now.year(), now.month(), now.day(), DateStyle::Long),
        month_title: month_title(today.year_month()),
        day_names: datetime::shortest_day_names(),
    })
}

/// The calendar flyout on screen.
#[derive(Default)]
pub struct CalendarFlyout {
    /// The flyout's window.
    window: FlyoutWindow,
    /// The DIP-to-pixel scale the flyout was last laid out for.
    scale: Option<Scale>,
    /// What is shown; `Some` exactly while the flyout is open.
    page: Option<CalendarPage>,
    /// Mouse position and press over the flyout.
    pointer: PointerState<CalendarTarget>,
}

impl CalendarFlyout {
    /// Identifies the flyout's window in loop events (`None` before the
    /// first open).
    #[must_use]
    pub fn window_id(&self) -> Option<WindowId> {
        self.window.window_id()
    }

    /// Whether the flyout is showing.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.page.is_some()
    }

    /// Opens the flyout on the current month, above `bar` (the taskbar's
    /// screen rectangle) at `scale`, and gives it keyboard focus.
    ///
    /// # Errors
    ///
    /// Fails if the window can't be created, moved or drawn; the flyout then
    /// stays closed.
    pub fn open(&mut self, bar: PixelRect, scale: Scale) -> anyhow::Result<()> {
        let page = today_page().context("the system clock gave an impossible date")?;
        let layout = Layout::new(scale);
        let rect = flyout_rect(bar, scale, &layout);
        self.window
            .place(rect)
            .context("cannot place the calendar")?;
        self.scale = Some(scale);
        self.pointer = PointerState::default();
        self.page = Some(page);
        if let Err(error) = self.redraw() {
            self.page = None;
            return Err(error).context("cannot draw the calendar");
        }
        self.window.show();
        tracing::info!(?rect, "calendar opened");
        Ok(())
    }

    /// Closes the flyout. With `restore_focus`, the window that had focus
    /// before it opened gets it back (Esc, clock click); without, focus
    /// stays wherever the user just clicked.
    pub fn close(&mut self, restore_focus: bool) {
        // Cleared first: hiding the window reports a deactivation, which
        // must find the flyout already closed.
        if self.page.take().is_none() {
            return;
        }
        self.window.hide(restore_focus);
        tracing::info!(restore_focus, "calendar closed");
    }

    /// Applies a mouse event: ▲/▼ change the shown month. Redraws if the
    /// hover, press or month changed; a failed redraw is logged.
    pub fn handle_pointer(&mut self, event: PointerEvent) {
        let Some(scale) = self.scale else {
            return;
        };
        if self.page.is_none() {
            return;
        }
        let layout = Layout::new(scale);
        let hit = |point| hit_target(&layout, point);
        let before = (self.hovered(&layout), self.pointer.pressed());
        let click = self.pointer.handle(event, hit);
        let mut changed = (self.hovered(&layout), self.pointer.pressed()) != before;
        if let Some(click) = click
            && click.mouse == MouseButton::Left
            && let Some(page) = &mut self.page
        {
            page.month = match click.target {
                CalendarTarget::Previous => page.month.previous(),
                CalendarTarget::Next => page.month.next(),
            };
            page.month_title = month_title(page.month);
            changed = true;
        }
        if changed && let Err(error) = self.redraw() {
            tracing::error!("redrawing the calendar failed: {error:#}");
        }
    }

    /// The ▲/▼ button under the pointer, if any.
    fn hovered(&self, layout: &Layout) -> Option<CalendarTarget> {
        self.pointer
            .position()
            .and_then(|point| hit_target(layout, point))
    }

    /// Draws the current page (nothing while closed).
    fn redraw(&mut self) -> anyhow::Result<()> {
        let (Some(scale), Some(page)) = (self.scale, &self.page) else {
            return Ok(());
        };
        let layout = Layout::new(scale);
        let scene = calendar_scene(scale, page, self.hovered(&layout), self.pointer.pressed());
        self.window.present(&scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    fn page(first_weekday: Weekday) -> CalendarPage {
        let today = date(2026, 12, 7);
        CalendarPage {
            today,
            month: today.year_month(),
            first_weekday,
            header: "Monday, December 7, 2026".to_owned(),
            month_title: "December 2026".to_owned(),
            day_names: ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(str::to_owned),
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

    /// Every text command: (text, rect, color).
    fn texts(scene: &Scene) -> Vec<(String, Rect, Color)> {
        scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::Text {
                    text, rect, color, ..
                } => Some((text.clone(), *rect, *color)),
                _ => None,
            })
            .collect()
    }

    /// Every rounded rectangle of a given color.
    fn shapes(scene: &Scene, wanted: Color) -> Vec<Rect> {
        scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::RoundedRect { rect, color, .. } if *color == wanted => Some(*rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn layout_at_100_percent_fits_seven_columns_and_six_weeks() {
        let layout = Layout::new(Scale::from_dpi(96));
        assert_eq!(layout.width, 16 + 7 * 42 + 16);
        assert_eq!(layout.header, rect(16.0, 16.0, 294.0, 20.0));
        // Header 16–36, gap, 1 px line at 48, gap, month row 61–97,
        // weekday names 97–129, then the grid.
        assert_eq!(layout.separator, rect(0.0, 48.0, 326.0, 1.0));
        assert_eq!(layout.month_title, rect(16.0, 61.0, 226.0, 36.0));
        assert_eq!(layout.first_cell, rect(16.0, 129.0, 42.0, 42.0));
        assert_eq!(layout.height, 129 + 6 * 42 + 16);
        assert_eq!(layout.cell(8), rect(58.0, 171.0, 42.0, 42.0));
        assert_eq!(layout.next, rect(278.0, 63.0, 32.0, 32.0));
        assert_eq!(layout.previous, rect(242.0, 63.0, 32.0, 32.0));
    }

    #[test]
    fn flyout_sits_above_the_bar_at_its_right_end() {
        let scale = Scale::from_dpi(96);
        let layout = Layout::new(scale);
        let bar = PixelRect {
            x: 0,
            y: 1032,
            width: 1920,
            height: 48,
        };
        let placed = flyout_rect(bar, scale, &layout);
        assert_eq!(placed.right(), 1920 - 12);
        assert_eq!(placed.bottom(), 1032 - 12);
        assert_eq!((placed.width, placed.height), (layout.width, layout.height));
    }

    #[test]
    fn scene_shows_the_full_date_month_title_and_weekdays_in_order() {
        let scene = calendar_scene(Scale::from_dpi(96), &page(Weekday::Sunday), None, None);
        let lines = texts(&scene);
        assert_eq!(lines[0].0, "Monday, December 7, 2026");
        assert_eq!(lines[1].0, "December 2026");
        // ▲ ▼, then the weekday names starting on Sunday.
        let names: Vec<&str> = lines[4..11].iter().map(|line| line.0.as_str()).collect();
        assert_eq!(names, ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]);
    }

    #[test]
    fn today_gets_the_accent_circle_and_dark_text_in_its_cell() {
        let scale = Scale::from_dpi(96);
        let scene = calendar_scene(scale, &page(Weekday::Sunday), None, None);
        // Sunday first: 29 and 30 November, then December; the 7th is the
        // second row's second cell (index 8).
        let cell = Layout::new(scale).cell(8);
        assert_eq!(
            shapes(&scene, TODAY_COLOR),
            [rect(cell.x + 3.0, cell.y + 3.0, 36.0, 36.0)]
        );
        let today: Vec<_> = texts(&scene)
            .into_iter()
            .filter(|line| line.2 == TODAY_TEXT_COLOR)
            .collect();
        assert_eq!(today, [("7".to_owned(), cell, TODAY_TEXT_COLOR)]);
    }

    #[test]
    fn neighbouring_months_days_are_dimmed() {
        let scene = calendar_scene(Scale::from_dpi(96), &page(Weekday::Sunday), None, None);
        let days: Vec<_> = texts(&scene).into_iter().skip(11).collect();
        assert_eq!(days.len(), 42);
        assert_eq!(days[0].0, "29");
        assert_eq!(days[0].2, MUTED_TEXT_COLOR);
        assert_eq!(days[2].0, "1");
        assert_eq!(days[2].2, TEXT_COLOR);
        // 1–9 January 2027 close the grid.
        assert_eq!(days[41].0, "9");
        assert_eq!(days[41].2, MUTED_TEXT_COLOR);
    }

    #[test]
    fn today_is_not_marked_when_another_month_is_shown() {
        let mut shown = page(Weekday::Monday);
        shown.month = shown.month.next().next();
        let scene = calendar_scene(Scale::from_dpi(96), &shown, None, None);
        assert!(shapes(&scene, TODAY_COLOR).is_empty());
    }

    #[test]
    fn arrows_are_hit_and_highlighted() {
        let scale = Scale::from_dpi(96);
        let layout = Layout::new(scale);
        let at = |x, y| Point { x, y };
        assert_eq!(
            hit_target(&layout, at(250, 70)),
            Some(CalendarTarget::Previous)
        );
        assert_eq!(hit_target(&layout, at(300, 70)), Some(CalendarTarget::Next));
        assert_eq!(hit_target(&layout, at(100, 70)), None);
        assert_eq!(hit_target(&layout, at(250, 200)), None);

        let page = page(Weekday::Monday);
        let hovered = calendar_scene(scale, &page, Some(CalendarTarget::Next), None);
        assert_eq!(shapes(&hovered, HOVER_BACKGROUND), [layout.next]);
        let pressed = calendar_scene(
            scale,
            &page,
            Some(CalendarTarget::Next),
            Some(CalendarTarget::Next),
        );
        assert_eq!(shapes(&pressed, PRESSED_BACKGROUND), [layout.next]);
        assert!(shapes(&pressed, HOVER_BACKGROUND).is_empty());
    }

    #[test]
    fn every_shape_sits_on_whole_pixels_at_fractional_scaling() {
        let scene = calendar_scene(Scale::from_dpi(120), &page(Weekday::Monday), None, None);
        for command in &scene.commands {
            let rect = match command {
                DrawCommand::RoundedRect { rect, .. } | DrawCommand::Text { rect, .. } => rect,
                DrawCommand::Image { rect, .. } => rect,
                DrawCommand::Clear(_) => continue,
            };
            for value in [rect.x, rect.y, rect.width, rect.height] {
                assert_eq!(value.fract(), 0.0, "{rect:?}");
            }
        }
    }
}
