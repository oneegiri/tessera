//! A frame described as data: the list of things to draw, in order.
//!
//! Building a [`Scene`] is pure (no Windows calls), so what a surface looks
//! like can be unit-tested; a backend then turns the scene into pixels.
//! All coordinates are physical pixels relative to the surface.

use std::sync::Arc;

pub use tessera_win::gfx::{Pixels, TextAlign};

use crate::geometry::Color;

/// A rectangle in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl Rect {
    /// Whether `other` lies entirely inside this rectangle.
    #[must_use]
    pub fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.x + other.width <= self.x + self.width
            && other.y + other.height <= self.y + self.height
    }
}

/// One drawing operation.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    /// Fill the whole surface.
    Clear(Color),
    /// Fill a rectangle with rounded corners.
    RoundedRect {
        /// Where.
        rect: Rect,
        /// Corner radius in pixels.
        radius: f32,
        /// Fill color.
        color: Color,
    },
    /// Draw a line of text in a rectangle, centered vertically.
    Text {
        /// What to write.
        text: String,
        /// Where.
        rect: Rect,
        /// Horizontal placement in `rect`.
        align: TextAlign,
        /// Font family name.
        font_family: String,
        /// Font size in pixels.
        size: f32,
        /// Text color.
        color: Color,
    },
    /// Draw an image stretched to fill a rectangle.
    Image {
        /// The pixels, shared so that scenes stay cheap to build and the
        /// renderer can reuse its GPU copy across frames.
        pixels: Arc<Pixels>,
        /// Where.
        rect: Rect,
    },
}

/// Everything to draw for one frame of a surface.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    /// Surface width in pixels.
    pub width: u32,
    /// Surface height in pixels.
    pub height: u32,
    /// Drawing operations, painted in order (later ones on top).
    pub commands: Vec<DrawCommand>,
}

impl Scene {
    /// An empty scene for a `width` × `height` pixel surface.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            commands: Vec::new(),
        }
    }

    /// The whole surface as a rectangle.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        #[expect(
            clippy::cast_precision_loss,
            reason = "surface sizes are far below 2^24"
        )]
        Rect {
            x: 0.0,
            y: 0.0,
            width: self.width as f32,
            height: self.height as f32,
        }
    }

    /// Appends a drawing operation.
    pub fn push(&mut self, command: DrawCommand) {
        self.commands.push(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_cover_the_whole_surface() {
        let scene = Scene::new(1920, 48);
        assert_eq!(
            scene.bounds(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 48.0
            }
        );
    }

    #[test]
    fn containment_includes_touching_edges_and_rejects_overflow() {
        let outer = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
        };
        assert!(outer.contains(&outer));
        assert!(!outer.contains(&Rect {
            x: 90.0,
            y: 0.0,
            width: 20.0,
            height: 10.0
        }));
    }
}
