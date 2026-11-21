mod camera;
mod coins;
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
use palette::PALETTE;
use player::Player;
use raylib::prelude::*;

pub const WINDOW_WIDTH: i32 = 368;
pub const WINDOW_HEIGHT: i32 = 448;

/// How long the game pauses after a fatal hazard before restarting the level.
const DEATH_PAUSE: f32 = 1.0;

/// Default-font sizes for the three HUD labels.
const HUD_SCORE_FONT: i32 = 20;
const HUD_INFO_FONT: i32 = 14;
const HUD_SEED_FONT: i32 = 12;

fn main() {
    let (mut rl, thread) = raylib::init()
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .title("DOTM")
        .build();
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
            let view = camera.view_rect(Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32));
            level.spikes.update(dt, player.cell(), &level.grid, false);
            level
                .puffers
                .update(dt, player.cell(), &level.grid, false, view);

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
            let view = camera.view_rect(Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32));

            let spike_hit = level.spikes.update(dt, player.cell(), &level.grid, true);
            let puffer_hit = level
                .puffers
                .update(dt, player.cell(), &level.grid, true, view);
            let grate_hit = player
                .take_impact()
                .is_some_and(|(wall, dir)| level.grates.impact(wall, dir, &level.grid));

            // Every lethal hazard queues the same kind of burst, which is
            // rendered by the single shared particle system.
            let mut bursts = level.spikes.take_bursts();
            bursts.extend(level.puffers.take_bursts());
            bursts.extend(level.grates.take_bursts());
            for pos in bursts {
                level.effects.burst(pos);
            }

            if spike_hit || puffer_hit || grate_hit {
                death_timer = DEATH_PAUSE;
            } else if level.coins.is_empty() && !player.is_moving() {
                level_number += 1;
                level_start_score = score;
                (level, player, camera) = start_level(run_seed, level_number);
            }
        }

        let level_text = format!("LEVEL {}", level.number);
        let coin_x = 10 + rl.measure_text(&level_text, HUD_INFO_FONT) + 10;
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

        let screen = Vector2::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32);
        let view = camera.view_rect(screen);
        let cam = camera.camera(screen);
        {
            let mut mode = d.begin_mode2D(cam);
            level.grid.draw(&mut mode, hue, view);
            level.coins.draw(&mut mode, &level.grid, time, hue);
            player.draw(&mut mode, hue);
            level.spikes.draw(&mut mode, &level.grid, time, hue);
            level.puffers.draw(&mut mode, &level.grid, hue);
            level.grates.draw(&mut mode, &level.grid, hue);
            level.effects.draw(&mut mode, hue);
        }

        d.draw_text(
            &format!("SCORE {score}"),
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
            &format!("{}/{}", level.coins.collected(), level.coins.total()),
            coin_x + HUD_COIN_WIDTH + 4,
            29,
            HUD_INFO_FONT,
            hue.tint(PALETTE.hud_info),
        );
        d.draw_text(
            &format!("SEED {:08X}  [R] REROLL", run_seed as u32),
            10,
            WINDOW_HEIGHT - 20,
            HUD_SEED_FONT,
            hue.tint(PALETTE.hud_seed),
        );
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
