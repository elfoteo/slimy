mod camera;
mod coins;
mod darts;
mod effects;
mod grates;
mod grid;
mod level;
mod palette;
mod player;
mod puffer;
mod render;
mod spikes;

use std::time::{SystemTime, UNIX_EPOCH};

use camera::FollowCamera;
use coins::{HUD_COIN_SCALE, HUD_COIN_WIDTH};
use grid::{Direction, WALL_COLOR};
use level::Level;
use palette::{Hue, PALETTE};
use player::Player;
use raylib::prelude::*;
use render::{RaylibRenderer, Renderer, Vec2};

/// Default and minimum window size. The window can be resized larger, but
/// level generation still guarantees hazards are visible from this viewport.
pub const MIN_WINDOW_WIDTH: i32 = 368;
pub const MIN_WINDOW_HEIGHT: i32 = 448;

/// The game is authored on a canvas this many times smaller than the window.
const GAME_UPSCALE: i32 = 2;

/// How long the game pauses after a fatal hazard before restarting the level.
const DEATH_PAUSE: f32 = 1.0;
/// How long the jelly stays visible while squashing flat after a fatal hit.
const DEATH_FADE: f32 = 0.25;

/// Default-font sizes for the three HUD labels.
const HUD_SCORE_FONT: i32 = 20;
const HUD_INFO_FONT: i32 = 14;
const HUD_SEED_FONT: i32 = 12;
/// Height of the HUD panel in real window pixels.
const HUD_PANEL_HEIGHT: i32 = 54;

fn main() {
    let (mut rl, thread) = raylib::init()
        .size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
        .title("DOTM")
        .resizable()
        .build();
    rl.set_window_min_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
    rl.set_target_fps(60);

    let mut game_canvas_size =
        scaled_canvas_size(Vec2::new(MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32));
    let mut game_canvas = load_game_canvas(&mut rl, &thread, game_canvas_size);
    // The HUD plate gets its own low-res canvas so the sub-texel blit offset
    // used for smooth camera motion cannot make it vibrate.
    let mut hud_canvas = load_game_canvas(&mut rl, &thread, game_canvas_size);

    let mut run_seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |duration| duration.as_secs());
    let mut level_number = 1;
    let mut score = 0;
    let mut level_start_score = 0;
    let mut death_timer = 0.0;

    let (mut level, mut player, mut camera) = start_level(run_seed, level_number);

    while !rl.window_should_close() {
        let dt = rl.get_frame_time().min(0.05);
        let screen = Vec2::new(rl.get_screen_width() as f32, rl.get_screen_height() as f32);
        let next_canvas_size = scaled_canvas_size(screen);
        if next_canvas_size != game_canvas_size {
            game_canvas = load_game_canvas(&mut rl, &thread, next_canvas_size);
            hud_canvas = load_game_canvas(&mut rl, &thread, next_canvas_size);
            game_canvas_size = next_canvas_size;
        }
        level.effects.update(dt);

        if rl.is_key_pressed(KeyboardKey::KEY_R) {
            run_seed = run_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            level_number = 1;
            score = 0;
            level_start_score = 0;
            death_timer = 0.0;
            (level, player, camera) = start_level(run_seed, level_number);
        }

        if death_timer > 0.0 {
            death_timer -= dt;
            camera.update(&player, dt);
            let view = camera.view_rect(screen);

            // Hazards keep running during the death pause, but the dead player
            // is treated as being far away so nothing can hit them twice. Darts
            // in particular fly out of the frame instead of hanging in mid-air.
            let far_pos = Vec2::new(-1.0e6, -1.0e6);
            let far_cell = (-1000, -1000);
            level.spikes.update(dt, far_cell, &level.grid, true);
            level.puffers.update(dt, far_cell, &level.grid, true, view);
            level
                .darts
                .update(dt, far_pos, &level.grid, &level.puffers, true);
            drain_hazard_bursts(&mut level);

            if death_timer <= 0.0 {
                score = level_start_score;
                (level, player, camera) = start_level(run_seed, level_number);
            }
        } else {
            if let Some(dir) = pressed_direction(&rl) {
                player.press(dir, &level.grid);
            }
            player.update(dt);

            for cell in player.take_visited() {
                if level.coins.collect(cell) {
                    score += 1;
                }
            }

            // Update the camera before hazards so puffer visibility matches
            // the view the player is about to see.
            camera.update(&player, dt);
            let view = camera.view_rect(screen);

            let spike_hit = level.spikes.update(dt, player.cell(), &level.grid, true);
            let puffer_hit = level
                .puffers
                .update(dt, player.cell(), &level.grid, true, view);
            let grate_hit = player
                .take_impact()
                .is_some_and(|(wall, dir)| level.grates.impact(wall, dir, &level.grid));
            let dart_hit = level
                .darts
                .update(dt, player.pos(), &level.grid, &level.puffers, true);

            drain_hazard_bursts(&mut level);

            if spike_hit || puffer_hit || grate_hit || dart_hit {
                level.effects.death_burst(player.pos());
                death_timer = DEATH_PAUSE;
            } else if level.coins.is_empty() && !player.is_moving() {
                level_number += 1;
                level_start_score = score;
                (level, player, camera) = start_level(run_seed, level_number);
            }
        }

        let level_text = format!("LEVEL {}", level.number);
        let score_text = format!("SCORE {score}");
        let count_text = format!("{}/{}", level.coins.collected(), level.coins.total());
        let seed_text = format!("SEED {:08X}  [R] REROLL", run_seed as u32);
        let time = rl.get_time() as f32;
        let mut d = rl.begin_drawing(&thread);

        // Layout is measured in real window pixels because the text lives on
        // the real-size canvas.
        let (coin_x, count_x, panel_width) = {
            let ui = RaylibRenderer::new(&mut d);
            let coin_x = 10 + ui.measure_text(&level_text, HUD_INFO_FONT) + 10;
            let count_x = coin_x + HUD_COIN_WIDTH + 4;
            let panel_width = (ui
                .measure_text(&score_text, HUD_SCORE_FONT)
                .max(count_x + ui.measure_text(&count_text, HUD_INFO_FONT))
                + 20)
                .max(150);
            (coin_x, count_x, panel_width)
        };

        // Hue belongs to the current node of the level's slide graph. While
        // sliding, blend between the from/to node hues using slide progress so
        // the tint changes smoothly instead of tracking raw cell coordinates.
        let hue = match player.slide_transition() {
            Some((from, to, progress)) => level.hue_at(from).lerp(level.hue_at(to), progress),
            None => level.hue_at(player.cell()),
        };

        // Pixel-snapped camera for the low-res canvas. The smooth camera is
        // ahead by at most half a canvas texel; that remainder is applied to
        // the blit below so motion still has full window-pixel granularity.
        let zoom = 1.0 / GAME_UPSCALE as f32;
        let cam = camera.camera(game_canvas_size, zoom);
        // World pixels map 1:1 to window pixels after the upscale, so this
        // remainder can be used directly as a blit offset.
        let blit_shift = cam.target - camera.pos();

        // First canvas: only the world. Its blit carries the smooth camera's
        // sub-texel remainder, which would shake a fixed HUD plate.
        {
            let mut canvas_draw = d.begin_texture_mode(&thread, &mut game_canvas);
            let mut game = RaylibRenderer::new(&mut canvas_draw);
            game.clear(WALL_COLOR);

            let view = camera.view_rect(screen);
            game.world(cam, &mut |r| {
                level.grid.draw(r, hue, view);
                level.coins.draw(r, &level.grid, time, hue);
                if death_timer > 0.0 {
                    let fade = ((DEATH_PAUSE - death_timer) / DEATH_FADE).clamp(0.0, 1.0);
                    if fade < 1.0 {
                        player.draw_death(r, time, hue, fade);
                    }
                } else {
                    player.draw(r, time, hue);
                }
                level.spikes.draw(r, &level.grid, time, hue);
                level.puffers.draw(r, &level.grid, hue);
                level.grates.draw(r, &level.grid, hue);
                level.darts.draw(r, &level.grid, hue);
                level.effects.draw(r, hue);
            });
        }

        // Second canvas: the pixel-art HUD plate and coin. Still low-res, but
        // blitted at an exact integer position so it cannot vibrate.
        {
            let mut canvas_draw = d.begin_texture_mode(&thread, &mut hud_canvas);
            let mut hud = RaylibRenderer::new(&mut canvas_draw);
            hud.clear(render::Color::new(0, 0, 0, 0));

            let canvas_scale = 1.0 / GAME_UPSCALE as f32;
            draw_hud_panel(&mut hud, panel_width, HUD_PANEL_HEIGHT, hue, canvas_scale);
            level.coins.draw_hud(
                &mut hud,
                coin_x / GAME_UPSCALE,
                26 / GAME_UPSCALE,
                time,
                hue,
                HUD_COIN_SCALE * canvas_scale,
            );
        }

        // Blit the low-res canvases. The negative source height flips raylib's
        // framebuffer texture so the images are upright. Only the world gets
        // the sub-texel camera remainder; the HUD stays pixel-aligned.
        d.clear_background(Color::new(
            WALL_COLOR.r,
            WALL_COLOR.g,
            WALL_COLOR.b,
            WALL_COLOR.a,
        ));
        d.draw_texture_pro(
            game_canvas.texture(),
            Rectangle::new(0.0, 0.0, game_canvas_size.x, -game_canvas_size.y),
            Rectangle::new(
                blit_shift.x,
                blit_shift.y,
                game_canvas_size.x * GAME_UPSCALE as f32,
                game_canvas_size.y * GAME_UPSCALE as f32,
            ),
            Vector2::new(0.0, 0.0),
            0.0,
            Color::WHITE,
        );
        d.draw_texture_pro(
            hud_canvas.texture(),
            Rectangle::new(0.0, 0.0, game_canvas_size.x, -game_canvas_size.y),
            Rectangle::new(
                0.0,
                0.0,
                game_canvas_size.x * GAME_UPSCALE as f32,
                game_canvas_size.y * GAME_UPSCALE as f32,
            ),
            Vector2::new(0.0, 0.0),
            0.0,
            Color::WHITE,
        );

        // Third canvas: only the text, drawn at real window resolution.
        let mut ui = RaylibRenderer::new(&mut d);
        ui.text(
            &score_text,
            10.0,
            6.0,
            HUD_SCORE_FONT,
            hue.tint(PALETTE.hud_score),
        );
        ui.text(
            &level_text,
            10.0,
            29.0,
            HUD_INFO_FONT,
            hue.tint(PALETTE.hud_info),
        );
        ui.text(
            &count_text,
            count_x as f32,
            29.0,
            HUD_INFO_FONT,
            hue.tint(PALETTE.hud_info),
        );
        ui.text(
            &seed_text,
            10.0,
            (screen.y as i32 - 20) as f32,
            HUD_SEED_FONT,
            hue.tint(PALETTE.hud_seed),
        );
    }
}

/// Opaque, pixel-art plate behind the top-left HUD so level coins cannot be
/// mistaken for the counter gem. The bright frame and corner accents are tinted
/// by the current hue while the plate itself is pure black.
fn draw_hud_panel(d: &mut dyn Renderer, width: i32, height: i32, hue: Hue, scale: f32) {
    let black = hue.tint(PALETTE.background);
    let edge = hue.tint(PALETTE.hud_score);
    let shadow = hue.tint(PALETTE.dart_outline);

    // Work directly in canvas texels. Scaling the old screen-space geometry
    // and then rounding made the one-texel inset land on the same row/column
    // as the outer frame, so the bottom and sides lost one of their lines.
    let width = (width as f32 * scale).round().max(4.0) as i32;
    let height = (height as f32 * scale).round().max(4.0) as i32;
    let border = (2.0 * scale).round().max(1.0) as i32;
    let inset = (1.0 * scale).round().max(1.0) as i32;
    let corner = (5.0 * scale).round().max(1.0) as i32;

    d.rect(0.0, 0.0, width as f32, height as f32, black);

    // Outer frame, one border thick on every side.
    d.rect(0.0, 0.0, width as f32, border as f32, edge);
    d.rect(
        0.0,
        (height - border) as f32,
        width as f32,
        border as f32,
        edge,
    );
    d.rect(0.0, 0.0, border as f32, height as f32, edge);
    d.rect(
        (width - border) as f32,
        0.0,
        border as f32,
        height as f32,
        edge,
    );

    // Inner frame sits just inside it, including the bottom and both sides.
    let inner_w = width - 2 * border;
    let inner_h = height - 2 * border;
    d.rect(
        border as f32,
        border as f32,
        inner_w as f32,
        inset as f32,
        shadow,
    );
    d.rect(
        border as f32,
        (height - border - inset) as f32,
        inner_w as f32,
        inset as f32,
        shadow,
    );
    d.rect(
        border as f32,
        border as f32,
        inset as f32,
        inner_h as f32,
        shadow,
    );
    d.rect(
        (width - border - inset) as f32,
        border as f32,
        inset as f32,
        inner_h as f32,
        shadow,
    );

    // Reinforced corners.
    for (cx, cy) in [
        (0, 0),
        (width - corner, 0),
        (0, height - corner),
        (width - corner, height - corner),
    ] {
        d.rect(cx as f32, cy as f32, corner as f32, corner as f32, edge);
    }
}

/// Size of the low-resolution game canvas for a given window size. We round
/// up so the upscaled image always covers the whole window, even when the
/// window dimensions are not multiples of `GAME_UPSCALE`.
fn scaled_canvas_size(screen: Vec2) -> Vec2 {
    let scale = GAME_UPSCALE as f32;
    Vec2::new((screen.x / scale).ceil(), (screen.y / scale).ceil())
}

/// Creates the offscreen canvas and forces nearest-neighbour sampling so the
/// final blit keeps hard pixel edges.
fn load_game_canvas(rl: &mut RaylibHandle, thread: &RaylibThread, size: Vec2) -> RenderTexture2D {
    let width = size.x.max(1.0) as u32;
    let height = size.y.max(1.0) as u32;
    let canvas = rl
        .load_render_texture(thread, width, height)
        .expect("failed to create game canvas");
    canvas
        .texture()
        .set_texture_filter(thread, TextureFilter::TEXTURE_FILTER_POINT);
    canvas
}

/// Feeds queued hazard bursts into the shared particle system. Dart impacts
/// keep their backward cone; everything else keeps the radial burst.
fn drain_hazard_bursts(level: &mut Level) {
    let mut bursts = level.spikes.take_bursts();
    bursts.extend(level.puffers.take_bursts());
    bursts.extend(level.grates.take_bursts());
    for pos in bursts {
        level.effects.burst(pos);
    }
    for (pos, spray) in level.darts.take_bursts() {
        level.effects.burst_in_cone(pos, spray);
    }
}

fn start_level(seed: u64, number: u32) -> (Level, Player, FollowCamera) {
    let level = Level::generate(seed, number);
    let player = Player::new(level.spawn, &level.grid);
    let camera = FollowCamera::new(player.pos());
    (level, player, camera)
}

fn pressed_direction(rl: &RaylibHandle) -> Option<Direction> {
    if rl.is_key_pressed(KeyboardKey::KEY_W) || rl.is_key_pressed(KeyboardKey::KEY_UP) {
        Some(Direction::Up)
    } else if rl.is_key_pressed(KeyboardKey::KEY_S) || rl.is_key_pressed(KeyboardKey::KEY_DOWN) {
        Some(Direction::Down)
    } else if rl.is_key_pressed(KeyboardKey::KEY_A) || rl.is_key_pressed(KeyboardKey::KEY_LEFT) {
        Some(Direction::Left)
    } else if rl.is_key_pressed(KeyboardKey::KEY_D) || rl.is_key_pressed(KeyboardKey::KEY_RIGHT) {
        Some(Direction::Right)
    } else {
        None
    }
}
