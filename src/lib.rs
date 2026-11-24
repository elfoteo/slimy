mod camera;
mod coins;
mod darts;
mod effects;
mod grates;
mod grid;
mod level;
mod menu;
mod palette;
mod player;
mod puffer;
mod render;
mod spikes;
mod tutorial;

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use camera::FollowCamera;
use coins::{HUD_COIN_SCALE, HUD_COIN_TEXELS};
use grid::{CELL_SIZE, Direction, TILE_SCALE, WALL_COLOR};
use level::Level;
use menu::Choice;
use palette::{Hue, PALETTE};
use player::Player;
use raylib::prelude::*;
use render::{RaylibRenderer, Renderer, Vec2};

/// Default and minimum window size. The window can be resized larger, but
/// level generation still guarantees hazards are visible from this viewport.
pub const MIN_WINDOW_WIDTH: i32 = 368;
pub const MIN_WINDOW_HEIGHT: i32 = 448;

/// Smallest upscale factor. Larger windows step up from here so the low-res
/// canvas and the apparent sprite size grow together.
pub(crate) const MIN_UPSCALE: i32 = 2;
/// Largest number of cells the visible canvas may span on either axis. This
/// keeps large displays from showing half the level at once; the smallest
/// supported viewport is still 2x and well below this limit. Level generation
/// uses this bound so hazards stay visible at every supported window size.
pub(crate) const MAX_VISIBLE_CELLS: f32 = 15.0;
/// Hysteresis around each upscale threshold, to avoid flicker while resizing.
const SCALE_UP_MARGIN: f32 = 1.03;
const SCALE_DOWN_MARGIN: f32 = 0.97;

/// Android restarts the native activity when the device rotates. The library
/// stays loaded, so this keeps the exact game state and lets the next `run()`
/// continue instead of starting a new level with a new seed.
static SAVED_GAME: Mutex<Option<SavedGame>> = Mutex::new(None);

/// Which part of the game owns the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Menu,
    Game,
    /// Index into [`tutorial::LEVELS`].
    Tutorial(usize),
}

struct SavedGame {
    screen: Screen,
    run_seed: u64,
    level_number: u32,
    score: i32,
    level_start_score: i32,
    death_timer: f32,
    clear_timer: f32,
    dead: bool,
    game_time: f32,
    level: Level,
    player: Player,
    camera: FollowCamera,
}

/// HUD sizes in real window pixels. Everything is derived from the world
/// upscale, so the panel, coin and text grow together with the sprite art
/// instead of staying tiny on large displays. The 2x minimum reproduces the
/// original fixed-size HUD exactly.
struct HudLayout {
    texel: f32,
    score_font: i32,
    info_font: i32,
    seed_font: i32,
    margin: i32,
    gap: i32,
    coin_width: i32,
    coin_y: i32,
    score_y: i32,
    info_y: i32,
    seed_offset: i32,
    panel_height: i32,
    panel_min_width: i32,
}

/// Measured once per frame so the HUD strip can grow tall enough for the lesson
/// text without turning it into a centred popup. Landscape hints sit beside the
/// title; portrait hints wrap across the full width below the HUD rows.
struct TutorialHudLayout {
    x: i32,
    y: i32,
    body_font: i32,
    line_height: i32,
    lines: Vec<String>,
    height: i32,
}

impl HudLayout {
    fn new(upscale: i32) -> Self {
        let ratio = upscale as f32 / MIN_UPSCALE as f32;
        let scaled = |base: i32| (base as f32 * ratio).round() as i32;
        Self {
            // HUD_COIN_SCALE and MIN_UPSCALE are both 2, so this is exactly
            // one HUD texel per world upscale step at every scale.
            texel: HUD_COIN_SCALE * ratio,
            score_font: scaled(HUD_SCORE_FONT),
            info_font: scaled(HUD_INFO_FONT),
            seed_font: scaled(HUD_SEED_FONT),
            margin: scaled(HUD_MARGIN),
            gap: scaled(HUD_GAP),
            coin_width: (HUD_COIN_TEXELS as f32 * upscale as f32).round() as i32,
            coin_y: scaled(HUD_COIN_Y),
            score_y: scaled(HUD_SCORE_Y),
            info_y: scaled(HUD_INFO_Y),
            seed_offset: scaled(HUD_SEED_OFFSET),
            panel_height: scaled(HUD_PANEL_HEIGHT),
            panel_min_width: scaled(HUD_PANEL_MIN_WIDTH),
        }
    }
}

/// How long the fatal hit stays fully visible before the screen starts to
/// darken. This pause makes the hazard that killed the player unambiguous.
const DEATH_HOLD: f32 = 0.5;
/// How long the screen then takes to fade to black. The frozen, prompt-bearing
/// death screen appears once the hold and fade have both elapsed.
const DEATH_DARKEN: f32 = 0.5;
const DEATH_TIME: f32 = DEATH_HOLD + DEATH_DARKEN;
/// Opacity of the final black wash; the world stays faintly visible behind it.
const DEATH_WASH_ALPHA: u8 = 220;
/// How long the jelly stays visible while squashing flat after a fatal hit.
const DEATH_FADE: f32 = 0.25;
/// How long the finished level celebrates before the next one starts.
const LEVEL_CLEAR_TIME: f32 = 0.9;
/// The menu starts on the original aqua, then completes one full colour-wheel
/// cycle every 15 seconds.
const MENU_HUE_START: f32 = 174.0;
const MENU_HUE_SPEED: f32 = 24.0;

fn menu_hue(time: f32) -> Hue {
    Hue::from_degrees(MENU_HUE_START + time * MENU_HUE_SPEED)
}

#[cfg(target_os = "android")]
const RETRY_TEXT: &str = "Tap to retry";
#[cfg(not(target_os = "android"))]
const RETRY_TEXT: &str = "Press any key to retry";

#[cfg(target_os = "android")]
const MENU_TEXT: &str = "TAP TOP-LEFT: MENU";
#[cfg(not(target_os = "android"))]
const MENU_TEXT: &str = "ESC: MENU";

/// Default-font sizes for the three HUD labels.
const HUD_SCORE_FONT: i32 = 20;
const HUD_INFO_FONT: i32 = 14;
const HUD_SEED_FONT: i32 = 12;
/// Height of the HUD panel at the smallest 2x viewport, in real pixels.
const HUD_PANEL_HEIGHT: i32 = 54;
/// Remaining HUD layout values, all specified for the smallest 2x viewport.
const HUD_MARGIN: i32 = 10;
const HUD_GAP: i32 = 4;
const HUD_COIN_Y: i32 = 26;
const HUD_SCORE_Y: i32 = 6;
const HUD_INFO_Y: i32 = 29;
const HUD_SEED_OFFSET: i32 = 20;
const HUD_PANEL_MIN_WIDTH: i32 = 150;

/// Entry point shared by the desktop binary and the Android native library.
pub fn run() {
    // On Android, a zero size tells raylib's native backend to use the full
    // display resolution. Asking for the desktop minimum instead would make
    // raylib render into a tiny, letterboxed framebuffer that the compositor
    // then stretches to the screen, which is both blurry and the wrong aspect.
    #[cfg(target_os = "android")]
    let window_size = (0, 0);
    #[cfg(not(target_os = "android"))]
    let window_size = (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);

    let mut builder = raylib::init();
    builder
        .size(window_size.0, window_size.1)
        .title(menu::TITLE);
    #[cfg(not(target_os = "android"))]
    builder.resizable();
    let (mut rl, thread) = builder.build();
    #[cfg(not(target_os = "android"))]
    rl.set_window_min_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
    #[cfg(all(not(target_os = "android"), not(target_os = "emscripten")))]
    {
        let icon = Image::load_image_from_mem(".png", include_bytes!("../assets/icon.png"))
            .expect("bundled window icon is a valid PNG");
        rl.set_window_icon(icon);
    }
    rl.set_target_fps(60);

    let mut upscale = MIN_UPSCALE;
    let mut screen_texels = scaled_canvas_size(
        Vec2::new(MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32),
        upscale,
    );
    let mut game_canvas_size = padded_canvas_size(screen_texels);
    let mut game_canvas = load_game_canvas(&mut rl, &thread, game_canvas_size);

    let saved = SAVED_GAME.lock().expect("saved game lock poisoned").take();
    let fresh_seed = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |duration| duration.as_secs())
    };
    let (
        mut mode,
        mut run_seed,
        mut level_number,
        mut score,
        mut level_start_score,
        mut death_timer,
        mut clear_timer,
        mut dead,
        mut game_time,
        world,
    ) = match saved {
        Some(state) => (
            state.screen,
            state.run_seed,
            state.level_number,
            state.score,
            state.level_start_score,
            state.death_timer,
            state.clear_timer,
            state.dead,
            state.game_time,
            Some((state.level, state.player, state.camera)),
        ),
        None => (
            Screen::Menu,
            fresh_seed(),
            1,
            0,
            0,
            0.0,
            0.0,
            false,
            0.0,
            None,
        ),
    };
    let (mut level, mut player, mut camera) =
        world.unwrap_or_else(|| start_level(run_seed, level_number));
    let mut menu_time = 0.0;
    #[cfg(target_os = "android")]
    let mut touch = TouchInput::default();

    while !rl.window_should_close() {
        let dt = rl.get_frame_time().min(0.05);
        menu_time += dt;
        let screen = Vec2::new(rl.get_screen_width() as f32, rl.get_screen_height() as f32);
        let next_upscale = choose_upscale(screen, upscale);
        let next_screen_texels = scaled_canvas_size(screen, next_upscale);
        let next_canvas_size = padded_canvas_size(next_screen_texels);
        if next_upscale != upscale || next_canvas_size != game_canvas_size {
            game_canvas = load_game_canvas(&mut rl, &thread, next_canvas_size);
            screen_texels = next_screen_texels;
            game_canvas_size = next_canvas_size;
            upscale = next_upscale;
        }
        // One sprite texel is always one canvas pixel, so this is the world
        // area the visible part of the canvas shows at the current upscale.
        let visible_world = screen_texels * TILE_SCALE;

        #[cfg(target_os = "android")]
        touch.update(&rl, screen);

        let ui_texel = HUD_COIN_SCALE * upscale as f32 / MIN_UPSCALE as f32;
        let mut menu_choice = None;
        let mut back_to_menu = false;
        let (mut reroll, mut retry) = (false, false);
        // Only the mouse path updates the menu hover state; touch never does.
        #[cfg(target_os = "android")]
        let hover = None;
        #[cfg(not(target_os = "android"))]
        let mut hover = None;

        #[cfg(target_os = "android")]
        {
            if mode == Screen::Menu {
                if let Some(point) = touch.tap_pos {
                    menu_choice = menu::hit_test(screen, ui_texel, point);
                }
            } else {
                reroll = mode == Screen::Game && touch.reroll;
                back_to_menu = touch.menu_tap;
                retry = touch.tapped && !back_to_menu;
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            if mode == Screen::Menu {
                if rl.is_key_pressed(KeyboardKey::KEY_ENTER)
                    || rl.is_key_pressed(KeyboardKey::KEY_SPACE)
                {
                    menu_choice = Some(Choice::Play);
                } else if rl.is_key_pressed(KeyboardKey::KEY_T) {
                    menu_choice = Some(Choice::Tutorial);
                }
                let mouse = rl.get_mouse_position();
                let point = Vec2::new(mouse.x, mouse.y);
                hover = menu::hit_test(screen, ui_texel, point);
                if rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_LEFT) {
                    menu_choice = hover;
                }
            } else {
                reroll = mode == Screen::Game && rl.is_key_pressed(KeyboardKey::KEY_R);
                back_to_menu = rl.is_key_pressed(KeyboardKey::KEY_ESCAPE)
                    || rl.is_key_pressed(KeyboardKey::KEY_M);
                retry = rl.get_key_pressed().is_some() && !back_to_menu;
            }
        }

        if let Some(choice) = menu_choice {
            match choice {
                Choice::Play => {
                    run_seed = fresh_seed();
                    level_number = 1;
                    score = 0;
                    level_start_score = 0;
                    death_timer = 0.0;
                    clear_timer = 0.0;
                    dead = false;
                    (level, player, camera) = start_level(run_seed, level_number);
                    mode = Screen::Game;
                }
                Choice::Tutorial => {
                    score = 0;
                    level_start_score = 0;
                    death_timer = 0.0;
                    clear_timer = 0.0;
                    dead = false;
                    (level, player, camera) = start_tutorial(0);
                    mode = Screen::Tutorial(0);
                }
            }
        }

        if back_to_menu {
            mode = Screen::Menu;
            dead = false;
            death_timer = 0.0;
            clear_timer = 0.0;
        }

        if reroll {
            run_seed = run_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            level_number = 1;
            score = 0;
            level_start_score = 0;
            death_timer = 0.0;
            clear_timer = 0.0;
            dead = false;
            (level, player, camera) = start_level(run_seed, level_number);
        }

        // The menu keeps the last world in memory for Android rotation, but
        // nothing in it ticks while the title screen is up.
        if mode != Screen::Menu {
            // Death and level completion freeze the world clock. Death holds the
            // fatal frame briefly before fading; completion celebrates in place.
            // Particles always tick independently of that clock, so the death
            // burst spreads out instead of stacking into a blob on the jelly.
            if !dead && clear_timer <= 0.0 {
                game_time += dt;
            }
            level.effects.update(dt);

            if dead {
                death_timer -= dt;

                if death_timer <= 0.0 && retry {
                    score = level_start_score;
                    death_timer = 0.0;
                    clear_timer = 0.0;
                    dead = false;
                    match mode {
                        Screen::Tutorial(index) => {
                            (level, player, camera) = start_tutorial(index);
                        }
                        _ => (level, player, camera) = start_level(run_seed, level_number),
                    }
                }
            } else if clear_timer > 0.0 {
                clear_timer -= dt;
                // Hazards stay frozen, but the jelly must keep relaxing after
                // the landing that collected the last coin; otherwise its
                // squash spring freezes and it looks like a death pose.
                player.settle_visuals(dt);
                if clear_timer <= 0.0 {
                    clear_timer = 0.0;
                    match mode {
                        Screen::Tutorial(index) => {
                            let next = index + 1;
                            if next < tutorial::COUNT {
                                mode = Screen::Tutorial(next);
                                (level, player, camera) = start_tutorial(next);
                            } else {
                                mode = Screen::Menu;
                            }
                        }
                        _ => {
                            level_number += 1;
                            level_start_score = score;
                            (level, player, camera) = start_level(run_seed, level_number);
                        }
                    }
                }
            } else {
                #[cfg(target_os = "android")]
                let direction = touch.direction;
                #[cfg(not(target_os = "android"))]
                let direction = pressed_direction(&rl);

                if let Some(dir) = direction {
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
                let view = camera.view_rect(visible_world);

                let spike_hit = level.spikes.update(dt, player.cell(), &level.grid, true);
                let puffer_hit = level
                    .puffers
                    .update(dt, player.cell(), &level.grid, true, view);
                let grate_hit = player
                    .take_impact()
                    .is_some_and(|(wall, dir)| level.grates.impact(wall, dir, &level.grid));
                let dart_hit =
                    level
                        .darts
                        .update(dt, player.pos(), &level.grid, &level.puffers, true);

                drain_hazard_bursts(&mut level);

                if spike_hit || puffer_hit || grate_hit || dart_hit {
                    level.effects.death_burst(player.pos());
                    death_timer = DEATH_TIME;
                    clear_timer = 0.0;
                    dead = true;
                } else {
                    // Start a buffered direction only after this frame's landing
                    // impact has been checked, so a queued move cannot erase a
                    // fatal grate hit.
                    player.consume_queued(&level.grid);
                    if level.coins.is_empty() && !player.is_moving() {
                        level.effects.clear_burst(player.pos());
                        clear_timer = LEVEL_CLEAR_TIME;
                    }
                }
            }
        }

        let level_text = match mode {
            Screen::Tutorial(index) => format!("TUTORIAL {}/{}", index + 1, tutorial::COUNT),
            _ => format!("LEVEL {}", level.number),
        };
        let score_text = format!("SCORE {score}");
        // Lessons have no score to show, so their title takes the top-left slot.
        let primary_text: &str = match mode {
            Screen::Tutorial(index) => tutorial::get(index)
                .map_or(score_text.as_str(), |lesson| lesson.title),
            _ => &score_text,
        };
        let count_text = format!("{}/{}", level.coins.collected(), level.coins.total());
        let seed_text = match mode {
            Screen::Tutorial(_) => MENU_TEXT.to_string(),
            _ => format!("SEED {:08X}  [R] REROLL", run_seed as u32),
        };
        let clear_text = if matches!(mode, Screen::Tutorial(_)) {
            "LESSON CLEAR!"
        } else {
            "LEVEL CLEAR!"
        };
        // World (and HUD) animation time stops with death and level-complete.
        let time = game_time;
        let mut d = rl.begin_drawing(&thread);

        if mode == Screen::Menu {
            let mut ui = RaylibRenderer::new(&mut d);
            menu::draw(
                &mut ui,
                screen,
                ui_texel,
                menu_hue(menu_time),
                menu_time,
                hover,
            );
        } else {
            // Layout is measured in real window pixels because the text lives on
            // the real-size canvas. The HUD scales with the world upscale, so it
            // keeps the same proportions on every screen size.
            let hud = HudLayout::new(upscale);
            let (coin_x, count_x, left_panel_width) = {
                let ui = RaylibRenderer::new(&mut d);
                let coin_x = hud.margin + ui.measure_text(&level_text, hud.info_font) + hud.margin;
                let count_x = coin_x + hud.coin_width + hud.gap;
                let panel_width = (ui
                    .measure_text(primary_text, hud.score_font)
                    .max(count_x + ui.measure_text(&count_text, hud.info_font))
                    + 2 * hud.margin)
                    .max(hud.panel_min_width);
                (coin_x, count_x, panel_width)
            };
            let tutorial_hud = match mode {
                Screen::Tutorial(index) => {
                    let ui = RaylibRenderer::new(&mut d);
                    tutorial_hud_layout(&ui, &hud, index, left_panel_width, screen)
                }
                _ => None,
            };
            let panel_width = if tutorial_hud.is_some() {
                screen.x as i32
            } else {
                left_panel_width
            };
            let panel_height = tutorial_hud
                .as_ref()
                .map_or(hud.panel_height, |layout| layout.height);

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
            // Keeping zoom at 1 / TILE_SCALE makes one texel exactly one canvas
            // pixel, so the upscale alone decides the sprite's on-screen size.
            let zoom = 1.0 / TILE_SCALE;
            let cam = camera.camera(game_canvas_size, zoom);
            let blit_shift = (cam.target - camera.pos()) * (zoom * upscale as f32);
            let view = camera.view_rect(visible_world);

            // Low-res canvas: only the world. Its blit carries the smooth camera's
            // sub-texel remainder, which would shake fixed HUD art.
            {
                let mut canvas_draw = d.begin_texture_mode(&thread, &mut game_canvas);
                let mut game = RaylibRenderer::new(&mut canvas_draw);
                game.clear(WALL_COLOR);

                game.world(cam, &mut |r| {
                    level.grid.draw(r, hue, view);
                    level.coins.draw(r, &level.grid, time, hue);
                    if dead {
                        let squash = death_squash(death_timer);
                        if squash < 1.0 {
                            player.draw_death(r, time, hue, squash);
                        }
                    } else {
                        player.draw(r, time, hue);
                    }
                    level.spikes.draw(r, &level.grid, time, hue);
                    level.puffers.draw(r, &level.grid, hue);
                    level.grates.draw(r, &level.grid, hue);
                    level.darts.draw(r, &level.grid, &level.puffers, hue, time);
                    level.effects.draw(r, hue);
                });
            }

            // Blit the low-res world canvas. The negative source height flips
            // raylib's framebuffer texture so the image is upright. The extra
            // texel of overscan on each side is drawn off-screen, so the smooth
            // camera shift can never expose a one-pixel gap at a screen edge.
            d.clear_background(Color::new(
                WALL_COLOR.r,
                WALL_COLOR.g,
                WALL_COLOR.b,
                WALL_COLOR.a,
            ));
            let blit_x = blit_shift.x - upscale as f32;
            let blit_y = blit_shift.y - upscale as f32;
            d.draw_texture_pro(
                game_canvas.texture(),
                Rectangle::new(0.0, 0.0, game_canvas_size.x, -game_canvas_size.y),
                Rectangle::new(
                    blit_x,
                    blit_y,
                    game_canvas_size.x * upscale as f32,
                    game_canvas_size.y * upscale as f32,
                ),
                Vector2::new(0.0, 0.0),
                0.0,
                Color::WHITE,
            );
            // Real-resolution UI: death wash, retry prompt, HUD plate, coin, and
            // text all share the world's integer upscale, so they stay crisp and
            // keep the same proportions from the tiny 2x viewport up to a large
            // phone display. The HUD is drawn after the wash to stay readable.
            let mut ui = RaylibRenderer::new(&mut d);
            if dead {
                let darken = death_darken(death_timer);
                draw_death_overlay(&mut ui, screen, &hud, hue, darken, darken >= 1.0);
            } else if clear_timer > 0.0 {
                draw_clear_overlay(
                    &mut ui,
                    screen,
                    &hud,
                    hue,
                    clear_text,
                    clear_progress(clear_timer),
                );
            }
            draw_hud_panel(&mut ui, panel_width, panel_height, hue, hud.texel);
            level
                .coins
                .draw_hud(&mut ui, coin_x, hud.coin_y, time, hue, hud.texel);
            ui.text(
                primary_text,
                hud.margin as f32,
                hud.score_y as f32,
                hud.score_font,
                hue.tint(PALETTE.hud_score),
            );
            ui.text(
                &level_text,
                hud.margin as f32,
                hud.info_y as f32,
                hud.info_font,
                hue.tint(PALETTE.hud_info),
            );
            ui.text(
                &count_text,
                count_x as f32,
                hud.info_y as f32,
                hud.info_font,
                hue.tint(PALETTE.hud_info),
            );
            ui.text(
                &seed_text,
                hud.margin as f32,
                (screen.y as i32 - hud.seed_offset) as f32,
                hud.seed_font,
                hue.tint(PALETTE.hud_seed),
            );
            if let Some(layout) = &tutorial_hud {
                draw_tutorial_hud(&mut ui, layout);
            }
        }
    }

    // Keep the run intact across an Android orientation change. A fresh launch
    // (or a desktop exit) simply overwrites this with a new snapshot on the
    // next run, because `saved` was taken above.
    *SAVED_GAME.lock().expect("saved game lock poisoned") = Some(SavedGame {
        screen: mode,
        run_seed,
        level_number,
        score,
        level_start_score,
        death_timer,
        clear_timer,
        dead,
        game_time,
        level,
        player,
        camera,
    });
}

/// Seconds since the fatal hit. The timer starts at [`DEATH_TIME`].
fn death_elapsed(death_timer: f32) -> f32 {
    DEATH_TIME - death_timer
}

/// How far the plain-black death fade has progressed, from 0 to 1. It stays at
/// zero for [`DEATH_HOLD`] seconds so the fatal frame stays fully visible.
fn death_darken(death_timer: f32) -> f32 {
    ((death_elapsed(death_timer) - DEATH_HOLD) / DEATH_DARKEN).clamp(0.0, 1.0)
}

/// How far the jelly has squashed flat. It starts after the same hold as the
/// screen fade, but finishes sooner than the wash.
fn death_squash(death_timer: f32) -> f32 {
    ((death_elapsed(death_timer) - DEATH_HOLD) / DEATH_FADE).clamp(0.0, 1.0)
}

/// Progress of the level-clear celebration, from 0 at the last coin to 1 when
/// the next level starts.
fn clear_progress(clear_timer: f32) -> f32 {
    (1.0 - clear_timer / LEVEL_CLEAR_TIME).clamp(0.0, 1.0)
}

/// Top-left Y for text whose visual centre matches the centre of its box.
fn centered_text_y(box_y: f32, box_height: f32, font: i32) -> f32 {
    box_y + (box_height - font as f32) * 0.5
}

/// Gradual plain-black fade, followed by the hue-tinted retry prompt once the
/// world has already been frozen. Only the wash is untinted.
fn draw_death_overlay(
    d: &mut dyn Renderer,
    screen: Vec2,
    hud: &HudLayout,
    hue: Hue,
    darken: f32,
    prompt: bool,
) {
    let alpha = (DEATH_WASH_ALPHA as f32 * darken).round() as u8;
    d.rect(
        0.0,
        0.0,
        screen.x,
        screen.y,
        render::Color::new(0, 0, 0, alpha),
    );
    if !prompt {
        return;
    }

    let font = hud.score_font;
    let text_width = d.measure_text(RETRY_TEXT, font);
    let box_width = text_width + 2 * hud.margin;
    let box_height = font + hud.margin;
    let x = ((screen.x - box_width as f32) * 0.5).max(0.0);
    let y = (screen.y * 0.5 - box_height as f32 * 0.5).max(0.0);

    d.rect(
        x,
        y,
        box_width as f32,
        box_height as f32,
        render::Color::new(
            PALETTE.background,
            PALETTE.background,
            PALETTE.background,
            220,
        ),
    );
    let edge = hue.tint(PALETTE.hud_score);
    let border = hud.texel.min(box_height as f32);
    d.rect(x, y, box_width as f32, border, edge);
    d.rect(
        x,
        y + box_height as f32 - border,
        box_width as f32,
        border,
        edge,
    );

    // Renderer::text takes a top-left origin, so subtract half the glyph height
    // to actually centre the text between the two border strips.
    d.text(
        RETRY_TEXT,
        x + hud.margin as f32,
        centered_text_y(y, box_height as f32, font),
        font,
        edge,
    );
}

/// Brief centred banner for a finished level. It pops slightly at the start,
/// then fades out so the next level appears without a hard cut.
fn draw_clear_overlay(
    d: &mut dyn Renderer,
    screen: Vec2,
    hud: &HudLayout,
    hue: Hue,
    text: &str,
    progress: f32,
) {
    let alpha = (255.0 * (1.0 - progress * progress)).round() as u8;
    if alpha == 0 {
        return;
    }

    let pop = (progress * std::f32::consts::PI).sin();
    let font = hud.score_font + (hud.score_font as f32 * 0.3 * pop).round() as i32;
    let text_width = d.measure_text(text, font);
    let box_width = text_width + 2 * hud.margin;
    let box_height = font + hud.margin;
    let x = ((screen.x - box_width as f32) * 0.5).max(0.0);
    let y = (screen.y * 0.38 - box_height as f32 * 0.5).max(0.0);

    d.rect(
        x,
        y,
        box_width as f32,
        box_height as f32,
        render::Color::new(
            PALETTE.background,
            PALETTE.background,
            PALETTE.background,
            (200.0 * (1.0 - progress)).round() as u8,
        ),
    );
    let edge = hue.tint_alpha(PALETTE.hud_score, alpha);
    let border = hud.texel.min(box_height as f32);
    d.rect(x, y, box_width as f32, border, edge);
    d.rect(
        x,
        y + box_height as f32 - border,
        box_width as f32,
        border,
        edge,
    );
    d.text(
        text,
        x + hud.margin as f32,
        centered_text_y(y, box_height as f32, font),
        font,
        edge,
    );
}

/// Wraps a line of lesson text into the space left beside the score panel.
fn wrap_text(d: &dyn Renderer, text: &str, font: i32, max_width: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && d.measure_text(&candidate, font) > max_width {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Measures the persistent lesson hint. Landscape uses the free width beside
/// the title; portrait has too little room there, so the hint wraps across the
/// whole screen below the title and coin rows. Either way the HUD plate grows
/// only as tall as the wrapped hint needs.
fn tutorial_hud_layout(
    d: &dyn Renderer,
    hud: &HudLayout,
    index: usize,
    left_width: i32,
    screen: Vec2,
) -> Option<TutorialHudLayout> {
    let lesson = tutorial::get(index)?;
    let body_font = hud.seed_font.max(11);
    let line_height = body_font + 3;
    let screen_width = screen.x as i32;

    let (x, y, max_width) = if screen.y > screen.x {
        (
            hud.margin,
            hud.panel_height + hud.margin / 2,
            screen_width - 2 * hud.margin,
        )
    } else {
        let x = left_width + hud.margin;
        (x, hud.score_y, screen_width - x - hud.margin)
    };
    let max_width = max_width.max(1);
    let lines = wrap_text(d, lesson.hint, body_font, max_width);
    let height = (y + lines.len() as i32 * line_height + hud.margin).max(hud.panel_height);
    Some(TutorialHudLayout {
        x,
        y,
        body_font,
        line_height,
        lines,
        height,
    })
}

/// Draws the lesson hint into the HUD strip. The title lives in the score slot
/// on the left; pure white keeps the hint readable on the black plate, and it
/// never fades like the old popup.
fn draw_tutorial_hud(d: &mut dyn Renderer, layout: &TutorialHudLayout) {
    let ink = render::Color::new(255, 255, 255, 255);
    let mut y = layout.y as f32;
    for line in &layout.lines {
        d.text(line, layout.x as f32, y, layout.body_font, ink);
        y += layout.line_height as f32;
    }
}

/// Opaque, pixel-art plate behind the top HUD row so level coins cannot be
/// mistaken for the counter gem. In tutorials it spans the whole screen to hold
/// the lesson hint beside its title. The bright frame and corner accents are
/// tinted by the current hue while the plate itself is pure black.
fn draw_hud_panel(d: &mut dyn Renderer, width_px: i32, height_px: i32, hue: Hue, texel: f32) {
    let black = hue.tint(PALETTE.background);
    let edge = hue.tint(PALETTE.hud_score);
    let shadow = hue.tint(PALETTE.hud_shadow);

    // Work in design texels, exactly like the HUD coin, then scale every rect
    // to real window pixels. This keeps the plate crisp at any game upscale.
    let width = (width_px as f32 / texel).round().max(4.0) as i32;
    let height = (height_px as f32 / texel).round().max(4.0) as i32;
    let border = 1;
    let inset = 1;
    let corner = (5.0 / texel).round().max(1.0) as i32;
    let px = |value: i32| value as f32 * texel;

    d.rect(0.0, 0.0, px(width), px(height), black);

    // Outer frame, one border thick on every side.
    d.rect(0.0, 0.0, px(width), px(border), edge);
    d.rect(0.0, px(height - border), px(width), px(border), edge);
    d.rect(0.0, 0.0, px(border), px(height), edge);
    d.rect(px(width - border), 0.0, px(border), px(height), edge);

    // Inner frame sits just inside it, including the bottom and both sides.
    let inner_w = width - 2 * border;
    let inner_h = height - 2 * border;
    d.rect(px(border), px(border), px(inner_w), px(inset), shadow);
    d.rect(
        px(border),
        px(height - border - inset),
        px(inner_w),
        px(inset),
        shadow,
    );
    d.rect(px(border), px(border), px(inset), px(inner_h), shadow);
    d.rect(
        px(width - border - inset),
        px(border),
        px(inset),
        px(inner_h),
        shadow,
    );

    // Reinforced corners.
    for (cx, cy) in [
        (0, 0),
        (width - corner, 0),
        (0, height - corner),
        (width - corner, height - corner),
    ] {
        d.rect(px(cx), px(cy), px(corner), px(corner), edge);
    }
}

/// Lowest canvas resolution the game is authored for. Every upscale level is
/// a multiple of this, so stepping up does not change the visible world.
fn base_canvas_size() -> Vec2 {
    Vec2::new(
        MIN_WINDOW_WIDTH as f32 / MIN_UPSCALE as f32,
        MIN_WINDOW_HEIGHT as f32 / MIN_UPSCALE as f32,
    )
}

/// Canvas texels per cell. One world cell is `CELL_SIZE` pixels and one canvas
/// texel is `TILE_SCALE` world pixels, so this is also the sprite texture size.
fn canvas_texels_per_cell() -> f32 {
    CELL_SIZE / TILE_SCALE
}

/// Upper bound on the canvas size along either axis, in texels.
fn max_canvas_texels() -> f32 {
    MAX_VISIBLE_CELLS * canvas_texels_per_cell()
}

/// Picks the upscale that satisfies both viewport rules:
/// * never show less than the authored base canvas (the 2x minimum), and
/// * never show more than [`MAX_VISIBLE_CELLS`] cells on either axis.
///
/// The margins give separate up/down thresholds so resizing near a boundary
/// cannot flicker between two scales.
fn choose_upscale(screen: Vec2, current: i32) -> i32 {
    let base = base_canvas_size();
    let fits_base = |level: i32, margin: f32| {
        screen.x >= base.x * level as f32 * margin && screen.y >= base.y * level as f32 * margin
    };

    let mut for_base = current;
    while fits_base(for_base + 1, SCALE_UP_MARGIN) {
        for_base += 1;
    }
    while for_base > MIN_UPSCALE && !fits_base(for_base, SCALE_DOWN_MARGIN) {
        for_base -= 1;
    }

    let cap = max_canvas_texels();
    let exceeds_cap = |level: i32, margin: f32| {
        screen.x > cap * level as f32 * margin || screen.y > cap * level as f32 * margin
    };

    let mut for_cap = current;
    // Step up as soon as the current level would reveal too many cells. No
    // extra margin here, so the 15-cell limit is never exceeded.
    while exceeds_cap(for_cap, 1.0) {
        for_cap += 1;
    }
    // Only step back down once the smaller level has some headroom.
    while for_cap > MIN_UPSCALE && !exceeds_cap(for_cap - 1, SCALE_DOWN_MARGIN) {
        for_cap -= 1;
    }

    for_base.max(for_cap)
}

/// Size of the low-resolution game canvas for a given window size. We round
/// up so the upscaled image always covers the whole window, even when the
/// window dimensions are not multiples of the upscale factor.
fn scaled_canvas_size(screen: Vec2, upscale: i32) -> Vec2 {
    let scale = upscale as f32;
    Vec2::new((screen.x / scale).ceil(), (screen.y / scale).ceil())
}

/// Add a one-texel border around the visible canvas. The smooth camera offset
/// shifts the final blit by up to half an upscaled texel; without this overscan
/// that can uncover a one-pixel strip of clear colour at a screen edge. The
/// border is drawn off-screen, so it never changes the apparent sprite size.
fn padded_canvas_size(screen_texels: Vec2) -> Vec2 {
    screen_texels + Vec2::new(2.0, 2.0)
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

fn start_tutorial(index: usize) -> (Level, Player, FollowCamera) {
    let level = tutorial::build(index);
    let player = Player::new(level.spawn, &level.grid);
    let camera = FollowCamera::new(player.pos());
    (level, player, camera)
}

#[cfg(not(target_os = "android"))]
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

/// Swipe-to-move and tap-to-reroll for touch screens. raylib maps Android
/// touches to left mouse button events, with positions in real window pixels.
#[cfg(target_os = "android")]
#[derive(Default)]
struct TouchInput {
    start: Option<raylib::prelude::Vector2>,
    direction: Option<Direction>,
    reroll: bool,
    menu_tap: bool,
    tapped: bool,
    tap_pos: Option<Vec2>,
}

#[cfg(target_os = "android")]
impl TouchInput {
    fn update(&mut self, rl: &RaylibHandle, screen: Vec2) {
        self.direction = None;
        self.reroll = false;
        self.menu_tap = false;
        self.tapped = false;
        self.tap_pos = None;

        if rl.is_mouse_button_pressed(MouseButton::MOUSE_BUTTON_LEFT) {
            self.start = Some(rl.get_mouse_position());
        }
        if rl.is_mouse_button_released(MouseButton::MOUSE_BUTTON_LEFT) {
            let Some(start) = self.start.take() else {
                return;
            };
            let end = rl.get_mouse_position();
            self.tapped = true;
            self.tap_pos = Some(Vec2::new(end.x, end.y));
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let swipe = screen.x.min(screen.y) * 0.05;
            if dx.abs() > swipe || dy.abs() > swipe {
                self.direction = Some(if dx.abs() > dy.abs() {
                    if dx > 0.0 {
                        Direction::Right
                    } else {
                        Direction::Left
                    }
                } else if dy > 0.0 {
                    Direction::Down
                } else {
                    Direction::Up
                });
            } else if end.x > screen.x - screen.x * 0.2 && end.y > screen.y - screen.y * 0.12 {
                self.reroll = true;
            } else if end.x < screen.x * 0.2 && end.y < screen.y * 0.12 {
                self.menu_tap = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icon_decodes_as_a_square_png() {
        let icon = Image::load_image_from_mem(".png", include_bytes!("../assets/icon.png"))
            .expect("bundled window icon is a valid PNG");
        assert_eq!(icon.width(), 64);
        assert_eq!(icon.height(), 64);
    }

    struct TestRenderer;

    impl Renderer for TestRenderer {
        fn clear(&mut self, _color: render::Color) {}

        fn rect(&mut self, _x: f32, _y: f32, _w: f32, _h: f32, _color: render::Color) {}

        fn text(&mut self, _text: &str, _x: f32, _y: f32, _size: i32, _color: render::Color) {}

        fn measure_text(&self, text: &str, size: i32) -> i32 {
            (text.chars().count() as i32 * size + 1) / 2
        }

        fn world(&mut self, _camera: render::Camera, draw: &mut dyn FnMut(&mut dyn Renderer)) {
            draw(self);
        }
    }

    #[test]
    fn menu_hue_cycles_with_time() {
        assert_eq!(menu_hue(0.0), Hue::from_degrees(MENU_HUE_START));
        assert_ne!(menu_hue(0.0), menu_hue(1.0));
        assert_eq!(menu_hue(15.0), menu_hue(0.0));
    }

    #[test]
    fn landscape_tutorial_hint_fits_beside_the_title() {
        let hud = HudLayout::new(MIN_UPSCALE);
        // The hint strip starts after the longest lesson title in the score slot.
        let left_width = hud.panel_min_width.max(
            tutorial::LEVELS
                .iter()
                .map(|lesson| {
                    TestRenderer.measure_text(lesson.title, hud.score_font) + 2 * hud.margin
                })
                .max()
                .expect("tutorial has lessons"),
        );
        let screen = Vec2::new(MIN_WINDOW_HEIGHT as f32, MIN_WINDOW_WIDTH as f32);
        let layout = tutorial_hud_layout(&TestRenderer, &hud, 1, left_width, screen)
            .expect("tutorial lesson 1 has a HUD layout");
        let max_width = screen.x as i32 - layout.x - hud.margin;

        assert!(layout.x > left_width);
        assert_eq!(layout.y, hud.score_y);
        assert!(!layout.lines.is_empty());
        assert!(
            layout
                .lines
                .iter()
                .all(|line| TestRenderer.measure_text(line, layout.body_font) <= max_width)
        );
        assert!(layout.height <= screen.y as i32 / 3);
    }

    #[test]
    fn portrait_tutorial_hints_wrap_below_the_hud() {
        let screen = Vec2::new(600.0, 1200.0);
        let hud = HudLayout::new(choose_upscale(screen, MIN_UPSCALE));
        let max_width = screen.x as i32 - 2 * hud.margin;

        for index in 0..tutorial::COUNT {
            // Even a left panel as wide as the screen cannot push the hint
            // sideways in portrait: it starts at the margin, below the rows.
            let layout = tutorial_hud_layout(&TestRenderer, &hud, index, screen.x as i32, screen)
                .expect("every tutorial lesson has a HUD layout");

            assert_eq!(layout.x, hud.margin);
            assert!(layout.y >= hud.panel_height);
            assert!(!layout.lines.is_empty());
            assert!(
                layout
                    .lines
                    .iter()
                    .all(|line| { TestRenderer.measure_text(line, layout.body_font) <= max_width }),
                "lesson {index} hint overflows the portrait screen"
            );
            assert!(layout.height <= screen.y as i32 / 3);
        }
    }

    #[test]
    fn death_holds_before_darkening_and_finishes_before_the_prompt() {
        assert_eq!(death_darken(DEATH_TIME), 0.0);
        assert_eq!(death_darken(DEATH_TIME - DEATH_HOLD * 0.5), 0.0);
        assert_eq!(death_darken(DEATH_TIME - DEATH_HOLD), 0.0);
        assert_eq!(
            death_darken(DEATH_TIME - DEATH_HOLD - DEATH_DARKEN * 0.5),
            0.5
        );
        assert_eq!(death_darken(0.0), 1.0);
        assert_eq!(death_darken(-1.0), 1.0);

        assert_eq!(death_squash(DEATH_TIME), 0.0);
        assert_eq!(death_squash(DEATH_TIME - DEATH_HOLD), 0.0);
        assert_eq!(death_squash(DEATH_TIME - DEATH_HOLD - DEATH_FADE), 1.0);
    }

    #[test]
    fn clear_celebration_runs_from_start_to_finish() {
        assert_eq!(clear_progress(LEVEL_CLEAR_TIME), 0.0);
        assert_eq!(clear_progress(LEVEL_CLEAR_TIME * 0.5), 0.5);
        assert_eq!(clear_progress(0.0), 1.0);
        assert_eq!(clear_progress(-1.0), 1.0);
    }

    #[test]
    fn retry_text_is_centered_in_its_box() {
        let font = 20;
        let box_y = 100.0;
        let box_height = 30.0;
        let text_y = centered_text_y(box_y, box_height, font);
        assert_eq!(text_y + font as f32 * 0.5, box_y + box_height * 0.5);
    }

    #[test]
    fn hud_grows_with_the_world_upscale() {
        let base = HudLayout::new(MIN_UPSCALE);
        assert_eq!(base.texel, HUD_COIN_SCALE);
        assert_eq!(base.score_font, HUD_SCORE_FONT);
        assert_eq!(base.panel_height, HUD_PANEL_HEIGHT);

        let large = HudLayout::new(10);
        assert_eq!(large.texel, HUD_COIN_SCALE * 5.0);
        assert_eq!(large.score_font, HUD_SCORE_FONT * 5);
        assert_eq!(large.panel_height, HUD_PANEL_HEIGHT * 5);
    }

    #[test]
    fn smallest_supported_viewport_stays_at_two_x() {
        let screen = Vec2::new(MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32);
        assert_eq!(choose_upscale(screen, MIN_UPSCALE), MIN_UPSCALE);
    }

    #[test]
    fn large_viewports_never_show_more_than_the_cell_limit() {
        for screen in [Vec2::new(1080.0, 2204.0), Vec2::new(1920.0, 1080.0)] {
            let upscale = choose_upscale(screen, MIN_UPSCALE);
            let texels = scaled_canvas_size(screen, upscale);
            assert!(upscale > MIN_UPSCALE);
            assert!(texels.x <= max_canvas_texels());
            assert!(texels.y <= max_canvas_texels());
        }
    }
}
