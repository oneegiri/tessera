//! The window behind a flyout (calendar, hidden tray icons): created on
//! first use, then kept hidden between uses so opening again is instant.
//!
//! A flyout takes keyboard focus while shown, so it hears when the user
//! clicks elsewhere (a deactivation, after which it closes) and can close
//! with Esc. On closing it can give focus back to the window that had it
//! before. What the flyout draws and how it reacts to the mouse is up to
//! its owner.

use anyhow::Context;
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::presenter::{DirectBackend, Presenter};
use tessera_ui::scene::{DrawCommand, Rect, Scene};
use tessera_win::message_loop::WindowId;
use tessera_win::monitor::PixelRect;
use tessera_win::window::{PreviousFocus, Window};

/// Corner radius of a flyout, in DIPs (Windows 11 flyouts use 8).
const RADIUS_DIP: f32 = 8.0;
/// Fully transparent (the corners outside the rounded panel).
const TRANSPARENT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};
/// Thin outline around the panel.
const BORDER_COLOR: Color = Color::rgb(0x3F, 0x3F, 0x3F);
/// Panel background.
const PANEL_COLOR: Color = Color::rgb(0x2B, 0x2B, 0x2B);

/// Starts a flyout's scene: transparent corners and a rounded panel with a
/// thin outline filling the whole scene.
pub fn push_panel(scene: &mut Scene, scale: Scale) {
    let bounds = scene.bounds();
    scene.push(DrawCommand::Clear(TRANSPARENT));
    let radius = scale.px(RADIUS_DIP);
    scene.push(DrawCommand::RoundedRect {
        rect: bounds,
        radius,
        color: BORDER_COLOR,
    });
    #[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
    let border = (scale.px_round(1.0) as f32).max(1.0);
    scene.push(DrawCommand::RoundedRect {
        rect: Rect {
            x: border,
            y: border,
            width: bounds.width - 2.0 * border,
            height: bounds.height - 2.0 * border,
        },
        radius: (radius - border).max(0.0),
        color: PANEL_COLOR,
    });
}

/// The flyout's window, once created.
struct Surface {
    /// Draws into the window; owns the window.
    presenter: Presenter<DirectBackend>,
    /// Current placement.
    rect: PixelRect,
}

/// A flyout's window.
#[derive(Default)]
pub struct FlyoutWindow {
    /// The window; `None` until first placed.
    surface: Option<Surface>,
    /// The window that had keyboard focus before the flyout was shown;
    /// `Some` exactly while shown.
    previous_focus: Option<PreviousFocus>,
}

impl FlyoutWindow {
    /// Identifies the window in loop events (`None` before first use).
    #[must_use]
    pub fn window_id(&self) -> Option<WindowId> {
        self.surface
            .as_ref()
            .map(|surface| surface.presenter.backend().window().id())
    }

    /// Puts the window at `rect`, creating it on first use. Call
    /// [`FlyoutWindow::present`] afterwards: a resized window must be drawn
    /// again.
    ///
    /// # Errors
    ///
    /// Fails if the window can't be created or moved.
    pub fn place(&mut self, rect: PixelRect) -> anyhow::Result<()> {
        match &mut self.surface {
            Some(surface) => {
                if surface.rect != rect {
                    surface
                        .presenter
                        .backend()
                        .window()
                        .set_rect(rect)
                        .context("cannot move the flyout")?;
                    surface
                        .presenter
                        .backend_mut()
                        .set_size(rect.width, rect.height);
                    // The drawing surface was made for the old size.
                    surface.presenter.discard();
                    surface.rect = rect;
                }
            }
            None => {
                let window =
                    Window::create_flyout(rect).context("cannot create the flyout window")?;
                self.surface = Some(Surface {
                    presenter: Presenter::new(DirectBackend::new(window, rect.width, rect.height)),
                    rect,
                });
            }
        }
        Ok(())
    }

    /// Draws `scene` (nothing before the first [`FlyoutWindow::place`]).
    ///
    /// # Errors
    ///
    /// Fails if drawing fails.
    pub fn present(&mut self, scene: &Scene) -> anyhow::Result<()> {
        if let Some(surface) = &mut self.surface {
            surface.presenter.present(scene)?;
        }
        Ok(())
    }

    /// Shows the window and gives it keyboard focus, remembering who had
    /// it. Does nothing if already shown or never placed.
    pub fn show(&mut self) {
        if self.previous_focus.is_some() {
            return;
        }
        if let Some(surface) = &self.surface {
            self.previous_focus = Some(surface.presenter.backend().window().show_active());
        }
    }

    /// Hides the window. With `restore_focus`, the window that had focus
    /// before it was shown gets it back; without, focus stays wherever the
    /// user just clicked. Hiding reports a deactivation to the owner, so
    /// the owner must already count itself closed.
    pub fn hide(&mut self, restore_focus: bool) {
        if let Some(surface) = &self.surface {
            surface.presenter.backend().window().hide();
        }
        let previous = self.previous_focus.take();
        if restore_focus && let Some(previous) = previous {
            previous.restore();
        }
    }
}
