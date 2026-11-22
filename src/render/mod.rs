//! Platform-independent rendering primitives.
//!
//! Game systems draw only through [`Renderer`]. The raylib-specific
//! implementation lives in [`raylib_backend`] and is created once by the
//! program's composition root.

use std::ops::{Add, AddAssign, Mul, MulAssign, Sub};

mod raylib_backend;

pub use raylib_backend::RaylibRenderer;

/// A two-component world-space vector.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl Add for Vec2 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl AddAssign for Vec2 {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl MulAssign<f32> for Vec2 {
    fn mul_assign(&mut self, rhs: f32) {
        *self = *self * rhs;
    }
}

/// An axis-aligned world-space rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// RGBA colour in byte channels, independent of any graphics library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

/// Camera transform for the world layer. The HUD is drawn without one.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub target: Vec2,
    pub offset: Vec2,
    pub zoom: f32,
}

/// The only drawing surface game code is allowed to use.
///
/// Coordinates are in world pixels inside [`Renderer::world`] and in screen
/// pixels outside it. Rectangles use a floating-point top-left corner so the
/// same interface covers both crisp integer HUD shapes and interpolated world
/// art.
pub trait Renderer {
    /// Clears the whole framebuffer.
    fn clear(&mut self, color: Color);

    /// Draws a filled rectangle.
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color);

    /// Draws default-font text with its baseline at `(x, y)`.
    fn text(&mut self, text: &str, x: f32, y: f32, size: i32, color: Color);

    /// Width of `text` in the same coordinate space used by [`Renderer::text`].
    fn measure_text(&self, text: &str, size: i32) -> i32;

    /// Runs `draw` with a camera transform active, restoring screen space after.
    fn world(&mut self, camera: Camera, draw: &mut dyn FnMut(&mut dyn Renderer));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny renderer with no graphics dependency. It proves the interface is
    /// implementable outside the raylib backend.
    struct RecordingRenderer {
        rects: usize,
        texts: usize,
        worlds: usize,
    }

    impl Renderer for RecordingRenderer {
        fn clear(&mut self, _color: Color) {}

        fn rect(&mut self, _x: f32, _y: f32, _width: f32, _height: f32, _color: Color) {
            self.rects += 1;
        }

        fn text(&mut self, _text: &str, _x: f32, _y: f32, _size: i32, _color: Color) {
            self.texts += 1;
        }

        fn measure_text(&self, text: &str, size: i32) -> i32 {
            text.len() as i32 * size
        }

        fn world(&mut self, _camera: Camera, draw: &mut dyn FnMut(&mut dyn Renderer)) {
            self.worlds += 1;
            draw(self);
        }
    }

    #[test]
    fn independent_renderer_implementation_works() {
        let mut renderer = RecordingRenderer {
            rects: 0,
            texts: 0,
            worlds: 0,
        };
        let camera = Camera {
            target: Vec2::new(0.0, 0.0),
            offset: Vec2::new(0.0, 0.0),
            zoom: 1.0,
        };

        renderer.world(camera, &mut |r| {
            r.rect(0.0, 0.0, 1.0, 1.0, Color::new(1, 2, 3, 255));
            r.text("x", 0.0, 0.0, 1, Color::new(1, 2, 3, 255));
        });

        assert_eq!((renderer.rects, renderer.texts, renderer.worlds), (1, 1, 1));
        assert_eq!(renderer.measure_text("abc", 2), 6);
    }
}
