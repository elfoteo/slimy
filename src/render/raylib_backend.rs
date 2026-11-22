//! Raylib-backed implementation of the game renderer.

use std::ffi::CString;

use raylib::prelude::*;

use super::{Camera, Color, Renderer, Vec2};

/// Object-safe subset of raylib's drawing trait needed by the renderer.
///
/// Wrapping it in a trait object keeps [`RaylibRenderer`] non-generic, so its
/// `world` method can call back into itself without generating an endlessly
/// nested `RaylibMode2D<RaylibMode2D<...>>` type.
trait DrawSurface {
    fn clear(&mut self, color: raylib::color::Color);
    fn rect(&mut self, rect: Rectangle, color: raylib::color::Color);
    fn text(&mut self, text: &str, x: i32, y: i32, size: i32, color: raylib::color::Color);
}

impl<T: RaylibDraw> DrawSurface for T {
    fn clear(&mut self, color: raylib::color::Color) {
        self.clear_background(color);
    }

    fn rect(&mut self, rect: Rectangle, color: raylib::color::Color) {
        self.draw_rectangle_rec(rect, color);
    }

    fn text(&mut self, text: &str, x: i32, y: i32, size: i32, color: raylib::color::Color) {
        self.draw_text(text, x, y, size, color);
    }
}

/// Adapts a raylib drawing surface to the platform-independent renderer.
pub struct RaylibRenderer<'a> {
    draw: &'a mut dyn DrawSurface,
}

impl<'a> RaylibRenderer<'a> {
    pub fn new<D: RaylibDraw>(draw: &'a mut D) -> Self {
        Self { draw }
    }
}

impl Renderer for RaylibRenderer<'_> {
    fn clear(&mut self, color: Color) {
        self.draw.clear(to_raylib_color(color));
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color) {
        self.draw
            .rect(Rectangle::new(x, y, width, height), to_raylib_color(color));
    }

    fn text(&mut self, text: &str, x: f32, y: f32, size: i32, color: Color) {
        self.draw.text(
            text,
            x.round() as i32,
            y.round() as i32,
            size,
            to_raylib_color(color),
        );
    }

    fn measure_text(&self, text: &str, size: i32) -> i32 {
        let text = CString::new(text).unwrap();
        // This is the same default-font measurement used by `DrawText`, so HUD
        // layout stays exact even though the renderer hides the raylib call.
        unsafe { raylib::ffi::MeasureText(text.as_ptr(), size) }
    }

    fn world(&mut self, camera: Camera, draw: &mut dyn FnMut(&mut dyn Renderer)) {
        let camera = Camera2D {
            target: to_raylib_vec(camera.target),
            offset: to_raylib_vec(camera.offset),
            rotation: 0.0,
            zoom: camera.zoom,
        };
        unsafe { raylib::ffi::BeginMode2D(camera.into()) };
        let _guard = Mode2DGuard;
        draw(self);
    }
}

/// Ends the 2D camera mode even if the world-drawing closure panics.
struct Mode2DGuard;

impl Drop for Mode2DGuard {
    fn drop(&mut self) {
        unsafe { raylib::ffi::EndMode2D() };
    }
}

fn to_raylib_color(color: Color) -> raylib::color::Color {
    raylib::color::Color::new(color.r, color.g, color.b, color.a)
}

fn to_raylib_vec(vec: Vec2) -> raylib::math::Vector2 {
    raylib::math::Vector2::new(vec.x, vec.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip_channel_for_channel() {
        let color = Color::new(12, 34, 56, 78);
        let raylib_color = to_raylib_color(color);

        assert_eq!(
            (
                raylib_color.r,
                raylib_color.g,
                raylib_color.b,
                raylib_color.a
            ),
            (12, 34, 56, 78)
        );
    }
}
