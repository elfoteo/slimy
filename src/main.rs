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
mod spikes;

use std::time::{SystemTime, UNIX_EPOCH};

use camera::FollowCamera;
use coins::HUD_COIN_WIDTH;
use grid::{Direction, WALL_COLOR};
use level::Level;
use palette::{Hue, PALETTE};
use player::Player;
use raylib::prelude::*;

/// Default and minimum window size. The window can be resized larger, but
/// level generation still guarantees hazards are visible from this viewport.
pub const MIN_WINDOW_WIDTH: i32 = 368;
pub const MIN_WINDOW_HEIGHT: i32 = 448;

/// How long the game pauses after a fatal hazard before restarting the level.
const DEATH_PAUSE: f32 = 1.0;
/// How long the jelly stays visible while squashing flat after a fatal hit.
const DEATH_FADE: f32 = 0.25;

/// Default-font sizes for the three HUD labels.
const HUD_SCORE_FONT: i32 = 20;
const HUD_INFO_FONT: i32 = 14;
const HUD_SEED_FONT: i32 = 12;

fn main() {
    let (mut rl, thread) = raylib::init()
        .size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
        .title("DOTM")
        .resizable()
        .build();
    rl.set_window_min_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
    rl.set_target_fps(60);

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
        let screen = Vector2::new(rl.get_screen_width() as f32, rl.get_screen_height() as f32);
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
            let far_pos = Vector2::new(-1.0e6, -1.0e6);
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
        let coin_x = 10 + rl.measure_text(&level_text, HUD_INFO_FONT) + 10;
        let count_x = coin_x + HUD_COIN_WIDTH + 4;
        let panel_width = (rl
            .measure_text(&score_text, HUD_SCORE_FONT)
            .max(count_x + rl.measure_text(&count_text, HUD_INFO_FONT))
            + 20)
            .max(150);
        let time = rl.get_time() as f32;
        let mut d = rl.begin_drawing(&thread);

        // Hue belongs to the current node of the level's slide graph. While
        // sliding, blend between the from/to node hues using slide progress so
        // the tint changes smoothly instead of tracking raw cell coordinates.
        let hue = match player.slide_transition() {
            Some((from, to, progress)) => level.hue_at(from).lerp(level.hue_at(to), progress),
            None => level.hue_at(player.cell()),
        };
        // Past the grid the masonry simply keeps going: the same fixed wall
        // fill is used for the clear and for the boundary wall ring drawn
        // below, so the two meet without a seam.
        d.clear_background(WALL_COLOR);

        let view = camera.view_rect(screen);
        let cam = camera.camera(screen);
        {
            let mut mode = d.begin_mode2D(cam);
            level.grid.draw(&mut mode, hue, view);
            level.coins.draw(&mut mode, &level.grid, time, hue);
            if death_timer > 0.0 {
                let fade = ((DEATH_PAUSE - death_timer) / DEATH_FADE).clamp(0.0, 1.0);
                if fade < 1.0 {
                    player.draw_death(&mut mode, time, hue, fade);
                }
            } else {
                player.draw(&mut mode, time, hue);
            }
            level.spikes.draw(&mut mode, &level.grid, time, hue);
            level.puffers.draw(&mut mode, &level.grid, hue);
            level.grates.draw(&mut mode, &level.grid, hue);
            level.darts.draw(&mut mode, &level.grid, hue);
            level.effects.draw(&mut mode, hue);
        }

        draw_hud_panel(&mut d, panel_width, 54, hue);
        d.draw_text(
            &score_text,
            10,
            6,
            HUD_SCORE_FONT,
            hue.tint(PALETTE.hud_score),
        );
        d.draw_text(
            &level_text,
            10,
            29,
            HUD_INFO_FONT,
            hue.tint(PALETTE.hud_info),
        );
        level.coins.draw_hud(&mut d, coin_x, 26, time, hue);
        d.draw_text(
            &count_text,
            count_x,
            29,
            HUD_INFO_FONT,
            hue.tint(PALETTE.hud_info),
        );
        d.draw_text(
            &format!("SEED {:08X}  [R] REROLL", run_seed as u32),
            10,
            screen.y as i32 - 20,
            HUD_SEED_FONT,
            hue.tint(PALETTE.hud_seed),
        );
    }
}

/// Opaque, pixel-art plate behind the top-left HUD so level coins cannot be
/// mistaken for the counter gem. The bright frame and corner accents are tinted
/// by the current hue while the plate itself is pure black.
fn draw_hud_panel(d: &mut impl RaylibDraw, width: i32, height: i32, hue: Hue) {
    let black = hue.tint(PALETTE.background);
    let edge = hue.tint(PALETTE.hud_score);
    let shadow = hue.tint(PALETTE.dart_outline);

    d.draw_rectangle(0, 0, width, height, black);

    // Crisp two-pixel frame with a darker inset line.
    d.draw_rectangle(0, 0, width, 2, edge);
    d.draw_rectangle(0, height - 2, width, 2, edge);
    d.draw_rectangle(0, 0, 2, height, edge);
    d.draw_rectangle(width - 2, 0, 2, height, edge);
    d.draw_rectangle(2, 2, width - 4, 1, shadow);
    d.draw_rectangle(2, height - 3, width - 4, 1, shadow);

    // Reinforced corners.
    for (x, y) in [
        (0, 0),
        (width - 5, 0),
        (0, height - 5),
        (width - 5, height - 5),
    ] {
        d.draw_rectangle(x, y, 5, 5, edge);
    }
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
