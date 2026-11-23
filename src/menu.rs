//! The title screen: a small, self-contained pixel-art menu drawn in real
//! window pixels so it stays crisp at every world upscale.

use crate::grid::{CellType, Grid};
use crate::palette::{Hue, PALETTE};
use crate::player::Player;
use crate::render::{Camera, Color, Renderer, Vec2};

pub const TITLE: &str = "Slimy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Play,
    Tutorial,
}

#[derive(Clone, Copy, Debug)]
pub struct Button {
    pub choice: Choice,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Real-pixel layout, derived from the screen centre and the world upscale but
/// capped so the panel always fits the viewport. At the minimum 2x viewport `s`
/// is 1 and the panel is 300x300.
struct Layout {
    s: f32,
    panel: (f32, f32, f32, f32),
    buttons: [Button; 2],
    title_font: i32,
    button_font: i32,
}

fn layout(screen: Vec2, texel: f32) -> Layout {
    // Follow the world upscale until the 300-unit panel would stop fitting;
    // on large displays the menu stays centred instead of being clipped.
    let s = (texel / 2.0)
        .min(screen.x / 320.0)
        .min(screen.y / 320.0)
        .max(0.5);
    let w = 300.0 * s;
    let h = 300.0 * s;
    let x = (screen.x - w) * 0.5;
    let y = (screen.y - h) * 0.5;

    let button = |choice, top| Button {
        choice,
        x: x + 24.0 * s,
        y: y + top * s,
        w: 252.0 * s,
        h: 44.0 * s,
    };

    Layout {
        s,
        panel: (x, y, w, h),
        buttons: [button(Choice::Play, 145.0), button(Choice::Tutorial, 205.0)],
        title_font: (40.0 * s).round().max(8.0) as i32,
        button_font: (20.0 * s).round().max(8.0) as i32,
    }
}

pub fn buttons(screen: Vec2, texel: f32) -> [Button; 2] {
    layout(screen, texel).buttons
}

pub fn hit_test(screen: Vec2, texel: f32, point: Vec2) -> Option<Choice> {
    buttons(screen, texel)
        .iter()
        .find(|button| {
            point.x >= button.x
                && point.x < button.x + button.w
                && point.y >= button.y
                && point.y < button.y + button.h
        })
        .map(|button| button.choice)
}

/// Draws the whole title screen: dark slime-tinted backdrop, drifting bubbles,
/// a framed title plate and two chunky buttons.
pub fn draw(
    d: &mut dyn Renderer,
    screen: Vec2,
    texel: f32,
    hue: Hue,
    time: f32,
    hover: Option<Choice>,
) {
    let l = layout(screen, texel);
    let (px, py, pw, _) = l.panel;
    let s = l.s;
    let background = hue.tint(PALETTE.background);
    let shadow = hue.tint(PALETTE.hud_shadow);
    let bright = hue.tint(PALETTE.hud_score);

    d.rect(0.0, 0.0, screen.x, screen.y, background);

    // A slow column of bubbles gives the empty backdrop a bit of life without
    // moving anything the player needs to read.
    for i in 0..9u32 {
        let seed = (i * 37) as f32;
        let speed = 9.0 + (i % 4) as f32 * 5.0;
        let bx = (seed * 41.0 % screen.x.max(1.0)).round();
        let by = screen.y - ((time * speed + seed * 13.0) % (screen.y + 30.0));
        let size = (2.0 + (i % 3) as f32 * 2.0) * s;
        d.rect(bx, by, size, size, shadow);
    }

    draw_player(d, Vec2::new(px + pw * 0.5, py + 36.0 * s), s, hue, time);

    let title_width = d.measure_text(TITLE, l.title_font) as f32;
    let title_x = px + (pw - title_width) * 0.5;
    let title_y = py + 70.0 * s;
    d.text(TITLE, title_x, title_y, l.title_font, bright);

    for button in &l.buttons {
        draw_button(
            d,
            *button,
            l.button_font,
            s,
            hover == Some(button.choice),
            hue,
        );
    }
}

fn draw_button(d: &mut dyn Renderer, button: Button, font: i32, s: f32, active: bool, hue: Hue) {
    // Medium-light at rest, noticeably lighter on hover. The label and frame
    // stay black so the increase in fill brightness is easy to read.
    let fill = hue.tint(if active {
        PALETTE.jelly[4]
    } else {
        PALETTE.jelly[2]
    });
    let shadow = hue.tint(PALETTE.hud_shadow);
    let edge = Color::new(0, 0, 0, 255);

    d.rect(
        button.x + 2.0 * s,
        button.y + 3.0 * s,
        button.w,
        button.h,
        shadow,
    );
    d.rect(button.x, button.y, button.w, button.h, fill);

    let label = match button.choice {
        Choice::Play => "PLAY",
        Choice::Tutorial => "TUTORIAL",
    };
    let text_width = d.measure_text(label, font) as f32;
    d.text(
        label,
        button.x + (button.w - text_width) * 0.5,
        button.y + (button.h - font as f32) * 0.5,
        font,
        edge,
    );
}

/// Places the real in-game jelly above the title. A one-cell pocket with a
/// solid floor gives the player its usual resting pose; the camera maps the
/// sprite's drawn centre to the requested screen point.
fn draw_player(d: &mut dyn Renderer, center: Vec2, s: f32, hue: Hue, time: f32) {
    let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
    grid.set(1, 1, CellType::Air);
    let player = Player::new((1, 1), &grid);

    d.world(
        Camera {
            target: player.draw_center(),
            offset: center,
            zoom: 2.0 * s,
        },
        &mut |r| player.draw(r, time, hue),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_the_game_name() {
        assert_eq!(TITLE, "Slimy");
    }

    #[test]
    fn buttons_are_inside_the_panel_and_do_not_overlap() {
        let screen = Vec2::new(368.0, 448.0);
        let [play, tutorial] = buttons(screen, 2.0);
        assert!(play.y + play.h < tutorial.y);
        for button in [play, tutorial] {
            assert!(button.x > 0.0 && button.x + button.w < screen.x);
            assert!(button.y > 0.0 && button.y + button.h < screen.y);
        }
    }

    #[test]
    fn hit_test_maps_each_button_to_its_choice() {
        let screen = Vec2::new(368.0, 448.0);
        let [play, tutorial] = buttons(screen, 2.0);
        assert_eq!(
            hit_test(screen, 2.0, Vec2::new(play.x + 5.0, play.y + 5.0)),
            Some(Choice::Play)
        );
        assert_eq!(
            hit_test(screen, 2.0, Vec2::new(tutorial.x + 5.0, tutorial.y + 5.0)),
            Some(Choice::Tutorial)
        );
        assert_eq!(hit_test(screen, 2.0, Vec2::new(1.0, 1.0)), None);
    }

    #[test]
    fn layout_scales_with_the_world_upscale() {
        let small = layout(Vec2::new(368.0, 448.0), 2.0);
        let large = layout(Vec2::new(736.0, 896.0), 4.0);
        assert_eq!(large.panel.2, small.panel.2 * 2.0);
        assert_eq!(large.title_font, small.title_font * 2);
    }

    #[test]
    fn panel_fits_large_wide_viewports() {
        let screen = Vec2::new(1920.0, 1080.0);
        let l = layout(screen, 8.0);
        assert!(l.panel.0 >= 0.0 && l.panel.0 + l.panel.2 <= screen.x);
        assert!(l.panel.1 >= 0.0 && l.panel.1 + l.panel.3 <= screen.y);
    }
}
