use std::collections::HashMap;

use crate::effects::Sparks;
use crate::grid::{CELL_SIZE, CellType, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{FishGrays, Gray, Hue, PALETTE};
use crate::render::{Color, Rect, Renderer, Vec2};

/// How long the fish rests between pulses.
const IDLE_TIME: f32 = 2.0;
/// How long the puffer visibly telegraphs before the area becomes dangerous.
const WARNING_TIME: f32 = 0.8;
/// How quickly the fish inflates.
const INFLATE_TIME: f32 = 0.1;
/// How long the fish stays fully inflated.
const EXPANDED_TIME: f32 = 1.0;
/// How quickly the fish deflates.
const DEFLATE_TIME: f32 = 0.1;
/// Side length of the unexpanded fish body, in texels. Spikes fill the rest of
/// the 16x16 tile.
const IDLE_BODY_TEXELS: f32 = 12.0;
/// How often warning bubbles are emitted.
const WARNING_EMIT_INTERVAL: f32 = 0.04;

/// Pufferfish traps and their warning sparks.
///
/// Lethal hits are handed to the shared effects layer as burst positions, so
/// every hazard uses the same death effect.
pub struct Puffers {
    traps: HashMap<(i32, i32), Trap>,
    particles: Vec<Particle>,
    bursts: Vec<Vec2>,
    rng: Sparks,
}

struct Trap {
    state: TrapState,
}

#[derive(Clone, Copy)]
enum TrapState {
    Idle {
        elapsed: f32,
    },
    Warning {
        elapsed: f32,
        emit: f32,
    },
    Inflating {
        elapsed: f32,
    },
    Expanded {
        elapsed: f32,
        hit: bool,
    },
    Deflating {
        elapsed: f32,
        hit: bool,
    },
    /// Reverse animation played when the puffer leaves the view. It keeps the
    /// current visual pose and shrinks it back to the idle fish instead of
    /// snapping shut in one frame.
    Closing {
        elapsed: f32,
        from: f32,
        expanded: bool,
        warning_charge: f32,
    },
}

struct Particle {
    pos: Vec2,
    vel: Vec2,
    life: f32,
    max_life: f32,
    gray: Gray,
    size: f32,
}

/// One fish pose's palette grays resolved through the current hue.
struct FishColors {
    outline: Color,
    body: Color,
    belly: Color,
    spike: Color,
    eye: Color,
    pupil: Color,
}

impl FishColors {
    fn new(grays: &FishGrays, hue: Hue) -> Self {
        Self {
            outline: hue.tint(grays.outline),
            body: hue.tint(grays.body),
            belly: hue.tint(grays.belly),
            spike: hue.tint(grays.spike),
            eye: hue.tint(grays.eye),
            pupil: hue.tint(grays.pupil),
        }
    }
}

impl Puffers {
    /// Collects every pufferfish cell in `grid`.
    pub fn new(grid: &Grid, seed: u64) -> Self {
        let mut traps = HashMap::new();

        for y in 0..grid.height() as i32 {
            for x in 0..grid.width() as i32 {
                if grid
                    .cell(x, y)
                    .is_some_and(|cell| cell.kind == CellType::Puffer)
                {
                    traps.insert(
                        (x, y),
                        Trap {
                            state: TrapState::Idle { elapsed: 0.0 },
                        },
                    );
                }
            }
        }

        Self {
            traps,
            particles: Vec::new(),
            bursts: Vec::new(),
            rng: Sparks::new(seed),
        }
    }

    /// Advances pufferfish and effects. Returns `true` on the frame a puffer
    /// catches the player in its inflated 3x3 area.
    ///
    /// Puffers pulse on their own clock: they rest briefly, warn, inflate, stay
    /// dangerous for one second, then deflate. Each puffer keeps its own timer
    /// state, so their cycles are independent.
    ///
    /// A puffer only progresses while it is inside `view`. If it leaves the
    /// screen its timer resets, which prevents the player from ever landing in
    /// (or re-entering) an expanded puffer that was not visible.
    pub fn update(
        &mut self,
        dt: f32,
        player_cell: (i32, i32),
        grid: &Grid,
        can_trigger: bool,
        view: Rect,
    ) -> bool {
        self.update_particles(dt);

        let mut traps = std::mem::take(&mut self.traps);
        let mut new_particles = Vec::new();
        let mut killed = false;

        for (&cell, trap) in traps.iter_mut() {
            let visible = point_in_rect(grid.cell_center(cell), view);
            if !visible {
                let closing = match trap.state {
                    TrapState::Idle { .. } => None,
                    TrapState::Warning { elapsed, .. } => {
                        let charge = (elapsed / WARNING_TIME).clamp(0.0, 1.0);
                        Some(TrapState::Closing {
                            elapsed: 0.0,
                            from: warning_scale(charge),
                            expanded: false,
                            warning_charge: charge,
                        })
                    }
                    TrapState::Inflating { elapsed } => {
                        let t = (elapsed / INFLATE_TIME).clamp(0.0, 1.0);
                        Some(TrapState::Closing {
                            elapsed: 0.0,
                            from: CLOSED_SCALE + (1.0 - CLOSED_SCALE) * smooth(t),
                            expanded: true,
                            warning_charge: 0.0,
                        })
                    }
                    TrapState::Expanded { .. } => Some(TrapState::Closing {
                        elapsed: 0.0,
                        from: 1.0,
                        expanded: true,
                        warning_charge: 0.0,
                    }),
                    TrapState::Deflating { elapsed, .. } => {
                        let t = (elapsed / DEFLATE_TIME).clamp(0.0, 1.0);
                        Some(TrapState::Closing {
                            elapsed,
                            from: 1.0 - (1.0 - CLOSED_SCALE) * smooth(t),
                            expanded: true,
                            warning_charge: 0.0,
                        })
                    }
                    closing @ TrapState::Closing { .. } => Some(closing),
                };

                if let Some(closing) = closing {
                    trap.state = closing;
                }

                let mut finished = false;
                if let TrapState::Closing { elapsed, .. } = &mut trap.state {
                    *elapsed += dt;
                    finished = *elapsed >= DEFLATE_TIME;
                }
                if finished {
                    trap.state = TrapState::Idle { elapsed: 0.0 };
                }
                continue;
            }

            match &mut trap.state {
                TrapState::Idle { elapsed } => {
                    if can_trigger && player_cell == cell {
                        self.bursts.push(grid.cell_center(player_cell));
                        killed = true;
                    }

                    *elapsed += dt;
                    if *elapsed >= IDLE_TIME {
                        trap.state = TrapState::Warning {
                            elapsed: 0.0,
                            emit: 0.0,
                        };
                    }
                }
                TrapState::Warning { elapsed, emit } => {
                    if can_trigger && player_cell == cell {
                        self.bursts.push(grid.cell_center(player_cell));
                        killed = true;
                    }
                    if !can_trigger {
                        trap.state = TrapState::Idle { elapsed: 0.0 };
                        continue;
                    }

                    *elapsed += dt;
                    *emit += dt;
                    while *emit >= WARNING_EMIT_INTERVAL {
                        *emit -= WARNING_EMIT_INTERVAL;
                        spawn_warning_particles(cell, grid, &mut self.rng, &mut new_particles);
                    }

                    if *elapsed >= WARNING_TIME {
                        trap.state = TrapState::Inflating { elapsed: 0.0 };
                    }
                }
                TrapState::Inflating { elapsed } => {
                    let touching = can_trigger && player_cell == cell;
                    if touching {
                        self.bursts.push(grid.cell_center(player_cell));
                        killed = true;
                    }

                    *elapsed += dt;
                    if *elapsed >= INFLATE_TIME {
                        let area_hit = can_trigger && in_area(cell, player_cell);
                        if !touching && area_hit {
                            self.bursts.push(grid.cell_center(player_cell));
                            killed = true;
                        }
                        trap.state = TrapState::Expanded {
                            elapsed: 0.0,
                            hit: touching || area_hit,
                        };
                    }
                }
                TrapState::Expanded { elapsed, hit } => {
                    let touching = can_trigger && player_cell == cell;
                    let area_hit = can_trigger && in_area(cell, player_cell);
                    if touching || (!*hit && area_hit) {
                        if !*hit {
                            self.bursts.push(grid.cell_center(player_cell));
                            *hit = true;
                        }
                        killed = true;
                    }

                    *elapsed += dt;
                    if *elapsed >= EXPANDED_TIME {
                        trap.state = TrapState::Deflating {
                            elapsed: 0.0,
                            hit: *hit,
                        };
                    }
                }
                TrapState::Deflating { elapsed, hit } => {
                    let touching = can_trigger && player_cell == cell;
                    let area_hit = can_trigger && in_area(cell, player_cell);
                    if touching || (!*hit && area_hit) {
                        if !*hit {
                            self.bursts.push(grid.cell_center(player_cell));
                            *hit = true;
                        }
                        killed = true;
                    }

                    *elapsed += dt;
                    if *elapsed >= DEFLATE_TIME {
                        trap.state = TrapState::Idle { elapsed: 0.0 };
                    }
                }
                TrapState::Closing { elapsed, .. } => {
                    // A puffer that left the view is still closing when it
                    // comes back. It cannot hurt the player until the cycle
                    // restarts from Idle.
                    *elapsed += dt;
                    if *elapsed >= DEFLATE_TIME {
                        trap.state = TrapState::Idle { elapsed: 0.0 };
                    }
                }
            }
        }

        self.traps = traps;
        self.particles.extend(new_particles);

        killed
    }

    /// Takes the lethal-hit bursts queued since the last frame.
    pub fn take_bursts(&mut self) -> Vec<Vec2> {
        std::mem::take(&mut self.bursts)
    }

    /// Whether a cell is covered by a puffer's dangerous 3x3 area right now.
    ///
    /// Darts use this so an expanded fish blocks its whole footprint instead of
    /// only its centre tile. A closing, off-screen fish is harmless and does
    /// not block anything.
    pub fn blocks_projectile(&self, cell: (i32, i32)) -> bool {
        self.traps.iter().any(|(&center, trap)| {
            matches!(
                trap.state,
                TrapState::Expanded { .. } | TrapState::Deflating { .. }
            ) && in_area(center, cell)
        })
    }

    fn update_particles(&mut self, dt: f32) {
        let drag = (-3.0 * dt).exp();

        for particle in &mut self.particles {
            particle.life -= dt;
            particle.pos += particle.vel * dt;
            particle.vel *= drag;
        }
        self.particles.retain(|particle| particle.life > 0.0);
    }

    /// Draws resting fish, inflation warnings, inflated bodies, and effects.
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, hue: Hue) {
        for (&cell, trap) in &self.traps {
            match &trap.state {
                TrapState::Idle { .. } => {
                    draw_fish(d, grid, cell, 1.0, &PALETTE.fish_idle, hue);
                }
                TrapState::Warning { elapsed, .. } => {
                    let charge = (*elapsed / WARNING_TIME).clamp(0.0, 1.0);
                    draw_warning(d, grid, cell, charge, hue);
                    draw_fish(
                        d,
                        grid,
                        cell,
                        warning_scale(charge),
                        &PALETTE.fish_warning,
                        hue,
                    );
                }
                TrapState::Inflating { elapsed } => {
                    let t = (*elapsed / INFLATE_TIME).clamp(0.0, 1.0);
                    let scale = CLOSED_SCALE + (1.0 - CLOSED_SCALE) * smooth(t);
                    draw_inflated(d, grid, cell, scale, hue);
                }
                TrapState::Expanded { .. } => {
                    // The fully expanded body is sized to touch the 3x3 cell
                    // border, so keep it at full scale while held.
                    draw_inflated(d, grid, cell, 1.0, hue);
                }
                TrapState::Deflating { elapsed, .. } => {
                    let t = (*elapsed / DEFLATE_TIME).clamp(0.0, 1.0);
                    let scale = 1.0 - (1.0 - CLOSED_SCALE) * smooth(t);
                    draw_inflated(d, grid, cell, scale, hue);
                }
                TrapState::Closing {
                    elapsed,
                    from,
                    expanded,
                    warning_charge,
                } => {
                    let t = (*elapsed / DEFLATE_TIME).clamp(0.0, 1.0);
                    let eased = smooth(t);
                    if *expanded {
                        let scale = *from + (CLOSED_SCALE - *from) * eased;
                        draw_inflated(d, grid, cell, scale, hue);
                    } else {
                        let charge = *warning_charge * (1.0 - eased);
                        let scale = *from + (1.0 - *from) * eased;
                        let grays = if charge > 0.0 {
                            draw_warning(d, grid, cell, charge, hue);
                            &PALETTE.fish_warning
                        } else {
                            &PALETTE.fish_idle
                        };
                        draw_fish(d, grid, cell, scale, grays, hue);
                    }
                }
            }
        }

        for particle in &self.particles {
            let t = (particle.life / particle.max_life).clamp(0.0, 1.0);
            let alpha = (255.0 * t) as u8;
            let color = hue.tint_alpha(particle.gray, alpha);
            let size = (particle.size * (0.35 + 0.65 * t) * TILE_SCALE)
                .round()
                .max(1.0);

            d.rect(
                particle.pos.x.round(),
                particle.pos.y.round(),
                size,
                size,
                color,
            );
        }
    }
}

fn in_area(center: (i32, i32), player: (i32, i32)) -> bool {
    (center.0 - player.0).abs() <= 1 && (center.1 - player.1).abs() <= 1
}

fn point_in_rect(point: Vec2, rect: Rect) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Body scale during the warning phase. Shared by the live draw and the
/// off-screen closing animation so the fish never snaps between poses.
fn warning_scale(charge: f32) -> f32 {
    1.0 + 0.2 * charge.clamp(0.0, 1.0)
}

#[derive(Clone, Copy)]
struct SpikeStyle {
    horizontal: usize,
    vertical: usize,
    length: f32,
    spread: f32,
    corner_spikes: bool,
}

/// Every spike is a 3x3-texel base with a 1-texel tip, so it reads as a point
/// instead of a rectangle. Short idle spikes use a shallower tapered base.
const SPIKE_BASE_WIDTH: f32 = 3.0;
const SPIKE_TIP_WIDTH: f32 = 1.0;
/// Pull full-size diagonal spikes one texel toward the body.
const CORNER_SPIKE_INSET: f32 = 1.0;

/// Odd counts keep a centred spike on all four sides of the small fish.
const SMALL_SPIKES: SpikeStyle = SpikeStyle {
    horizontal: 3,
    vertical: 3,
    length: 2.0,
    spread: 0.55,
    corner_spikes: false,
};

/// Expanded puffer keeps five spikes centred on each side. The outermost pair
/// is replaced by one diagonal spike at each of the four corners.
const EXPANDED_SIDE_SPIKES: usize = 5;
const EXPANDED_SPIKE_LENGTH: f32 = 4.0;

/// Inflated-body scale whose body width matches the unexpanded fish body, so
/// the animation starts from the same silhouette it ends on.
const CLOSED_SCALE: f32 =
    IDLE_BODY_TEXELS / (TILE_TEXTURE_SIZE * 3.0 - 2.0 * EXPANDED_SPIKE_LENGTH);
// Leave the corner area free for the diagonal spikes. On a 40-texel body this
// puts the five side spikes at -12, -6, 0, 6 and 12.
const EXPANDED_SPIKE_SPREAD: f32 = 0.60;

/// Maps texel coordinates (16 texels per cell) onto the screen.
///
/// All pufferfish art is authored on this coarse grid; coordinates are
/// quantised to whole texels so the result upscales into crisp 2x2 screen
/// pixel blocks instead of smooth circles.
struct PixelArt {
    left: f32,
    top: f32,
}

impl PixelArt {
    fn cell(grid: &Grid, cell: (i32, i32)) -> Self {
        let center = grid.cell_center(cell);
        let half = CELL_SIZE * 0.5;
        Self {
            left: center.x - half,
            top: center.y - half,
        }
    }

    fn area_3x3(grid: &Grid, cell: (i32, i32)) -> Self {
        let center = grid.cell_center(cell);
        let half = CELL_SIZE * 1.5;
        Self {
            left: center.x - half,
            top: center.y - half,
        }
    }

    fn rect(&self, d: &mut dyn Renderer, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        d.rect(
            self.left + x.round() * TILE_SCALE,
            self.top + y.round() * TILE_SCALE,
            w.round().max(1.0) * TILE_SCALE,
            h.round().max(1.0) * TILE_SCALE,
            color,
        );
    }
}

/// Telegraphs the coming 3x3 danger area with corner brackets that grow toward
/// the centre as the warning charge builds. Mid-side ticks appear near the end
/// so the last moment before inflation reads as a countdown.
fn draw_warning(d: &mut dyn Renderer, grid: &Grid, cell: (i32, i32), charge: f32, hue: Hue) {
    let art = PixelArt::area_3x3(grid, cell);
    let charge = charge.clamp(0.0, 1.0);
    let color = hue.tint_alpha(
        PALETTE.warning_particle,
        (70.0 + 185.0 * charge).round() as u8,
    );
    let edge = TILE_TEXTURE_SIZE * 3.0;
    let span = (2.0 + 10.0 * charge).round();

    // Four corner brackets close in along the border of the future blast area.
    art.rect(d, 0.0, 0.0, span, 1.0, color);
    art.rect(d, 0.0, 0.0, 1.0, span, color);
    art.rect(d, edge - span, 0.0, span, 1.0, color);
    art.rect(d, edge - 1.0, 0.0, 1.0, span, color);
    art.rect(d, 0.0, edge - 1.0, span, 1.0, color);
    art.rect(d, 0.0, edge - span, 1.0, span, color);
    art.rect(d, edge - span, edge - 1.0, span, 1.0, color);
    art.rect(d, edge - 1.0, edge - span, 1.0, span, color);

    if charge > 0.5 {
        let mid = edge * 0.5;
        art.rect(d, mid - 2.0, 0.0, 4.0, 1.0, color);
        art.rect(d, mid - 2.0, edge - 1.0, 4.0, 1.0, color);
        art.rect(d, 0.0, mid - 2.0, 1.0, 4.0, color);
        art.rect(d, edge - 1.0, mid - 2.0, 1.0, 4.0, color);
    }
}

fn draw_fish(
    d: &mut dyn Renderer,
    grid: &Grid,
    cell: (i32, i32),
    scale: f32,
    grays: &FishGrays,
    hue: Hue,
) {
    let art = PixelArt::cell(grid, cell);
    let cx = TILE_TEXTURE_SIZE * 0.5;
    let cy = TILE_TEXTURE_SIZE * 0.5;
    let body = IDLE_BODY_TEXELS * scale;

    // Let the spikes reach the cell border instead of leaving a one-texel
    // margin. As the body grows during warning, the spikes shorten to fit.
    let spike_length = ((TILE_TEXTURE_SIZE - body) * 0.5).max(1.0);
    let spikes = SpikeStyle {
        length: spike_length,
        ..SMALL_SPIKES
    };

    // A square body fills the cell's vertical space instead of reserving room
    // for a bob animation. The small fish has no body frame: its spikes sit
    // directly against the body.
    let colors = FishColors::new(grays, hue);
    let body = Rect::new(cx - body * 0.5, cy - body * 0.5, body, body);
    draw_puffer_sprite(d, &art, body, spikes, 1.0, &colors);
}

fn draw_inflated(d: &mut dyn Renderer, grid: &Grid, cell: (i32, i32), scale: f32, hue: Hue) {
    let art = PixelArt::area_3x3(grid, cell);
    let center = TILE_TEXTURE_SIZE * 1.5;

    // Body plus spikes spans the full 3x3 expansion area at full scale.
    let fill = scale.clamp(0.0, 1.0);
    let body = (TILE_TEXTURE_SIZE * 3.0 - 2.0 * EXPANDED_SPIKE_LENGTH) * fill;
    let spikes = SpikeStyle {
        horizontal: EXPANDED_SIDE_SPIKES,
        vertical: EXPANDED_SIDE_SPIKES,
        length: EXPANDED_SPIKE_LENGTH * fill,
        spread: EXPANDED_SPIKE_SPREAD,
        corner_spikes: true,
    };

    let body = Rect::new(center - body * 0.5, center - body * 0.5, body, body);
    draw_puffer_sprite(
        d,
        &art,
        body,
        spikes,
        1.0,
        &FishColors::new(&PALETTE.fish_expanded, hue),
    );
}

fn draw_puffer_sprite(
    d: &mut dyn Renderer,
    art: &PixelArt,
    body: Rect,
    spikes: SpikeStyle,
    corner: f32,
    colors: &FishColors,
) {
    let cx = body.x + body.width * 0.5;
    let cy = body.y + body.height * 0.5;
    let body_w = body.width.max(4.0);
    let body_h = body.height.max(4.0);

    draw_spikes(d, art, body, spikes, colors);

    draw_rounded_square(
        d,
        art,
        Rect::new(cx - body_w * 0.5, cy - body_h * 0.5, body_w, body_h),
        corner,
        colors.body,
    );

    // Pale belly.
    let belly_w = (body_w * 0.56).round().max(2.0);
    let belly_h = (body_h * 0.3).round().max(1.0);
    art.rect(
        d,
        (cx - belly_w * 0.5).round(),
        (cy + body_h * 0.5 - belly_h - 1.0).round(),
        belly_w,
        belly_h,
        colors.belly,
    );

    // Face. A slightly larger eye, eye border, and mouth make the expression
    // read more clearly on the inflated body.
    let eye = (body_w * 0.22).clamp(2.0, 8.0).round();
    let eye_border = (eye * 0.3).round().max(1.0);
    let eye_x = (cx + body_w * 0.18 - eye * 0.5).round();
    let eye_y = (cy - body_h * 0.16 - eye * 0.5).round();
    art.rect(
        d,
        eye_x - eye_border,
        eye_y - eye_border,
        eye + eye_border * 2.0,
        eye + eye_border * 2.0,
        colors.outline,
    );
    art.rect(d, eye_x, eye_y, eye, eye, colors.eye);
    let pupil = (eye * 0.5).round().max(1.0);
    art.rect(
        d,
        eye_x + eye - pupil,
        eye_y + pupil,
        pupil,
        pupil,
        colors.pupil,
    );

    let mouth_w = (body_w * 0.24).round().max(1.0);
    let mouth_h = (body_h * 0.05).round().max(1.0);
    art.rect(
        d,
        (cx + body_w * 0.1).round(),
        (cy + body_h * 0.2).round(),
        mouth_w,
        mouth_h,
        colors.outline,
    );
}

fn draw_spikes(
    d: &mut dyn Renderer,
    art: &PixelArt,
    body: Rect,
    style: SpikeStyle,
    colors: &FishColors,
) {
    let cx = body.x + body.width * 0.5;
    let cy = body.y + body.height * 0.5;
    let half_w = body.width * 0.5;
    let half_h = body.height * 0.5;
    let length = style.length.max(1.0).round();
    let base_len = spike_base_length(length);
    let tip = SPIKE_TIP_WIDTH;
    let top = (cy - half_h).round();
    let bottom = (cy + half_h).round();
    let left = (cx - half_w).round();
    let right = (cx + half_w).round();

    for offset in spike_offsets(half_w, style.horizontal, style.spread) {
        let base_x = (cx + offset - SPIKE_BASE_WIDTH * 0.5).round();
        let tip_x = (cx + offset - tip * 0.5).round();

        if base_len >= 1.0 {
            art.rect(
                d,
                base_x,
                top - base_len,
                SPIKE_BASE_WIDTH,
                base_len,
                colors.spike,
            );
            art.rect(d, base_x, bottom, SPIKE_BASE_WIDTH, base_len, colors.spike);
        }
        art.rect(d, tip_x, top - length, tip, tip, colors.spike);
        art.rect(d, tip_x, bottom + length - tip, tip, tip, colors.spike);
    }

    for offset in spike_offsets(half_h, style.vertical, style.spread) {
        let base_y = (cy + offset - SPIKE_BASE_WIDTH * 0.5).round();
        let tip_y = (cy + offset - tip * 0.5).round();

        if base_len >= 1.0 {
            art.rect(
                d,
                left - base_len,
                base_y,
                base_len,
                SPIKE_BASE_WIDTH,
                colors.spike,
            );
            art.rect(d, right, base_y, base_len, SPIKE_BASE_WIDTH, colors.spike);
        }
        art.rect(d, left - length, tip_y, tip, tip, colors.spike);
        art.rect(d, right + length - tip, tip_y, tip, tip, colors.spike);
    }

    if style.corner_spikes && base_len >= SPIKE_BASE_WIDTH {
        // The base sits one texel into the rounded body corner so it touches
        // the body orthogonally. A second full-size base, one texel closer to
        // the body, widens the root before the inward-pulled tip.
        let inset = CORNER_SPIKE_INSET;
        let root = 1.0_f32;
        let mut corner = |base_x, base_y, in_x, in_y, tip_x, tip_y| {
            art.rect(
                d,
                base_x + in_x * root,
                base_y + in_y * root,
                base_len,
                base_len,
                colors.spike,
            );
            art.rect(d, base_x, base_y, base_len, base_len, colors.spike);
            art.rect(d, tip_x, tip_y, tip, tip, colors.spike);
        };

        corner(
            left - base_len + 1.0,
            top - base_len + 1.0,
            1.0,
            1.0,
            left - length + inset,
            top - length + inset,
        );
        corner(
            right - 1.0,
            top - base_len + 1.0,
            -1.0,
            1.0,
            right + length - tip - inset,
            top - length + inset,
        );
        corner(
            left - base_len + 1.0,
            bottom - 1.0,
            1.0,
            -1.0,
            left - length + inset,
            bottom + length - tip - inset,
        );
        corner(
            right - 1.0,
            bottom - 1.0,
            -1.0,
            -1.0,
            right + length - tip - inset,
            bottom + length - tip - inset,
        );
    }
}

/// Length of the 3-texel-wide base. A 4-texel spike therefore has a 3x3 base
/// and a 1-texel tip; shorter idle spikes keep a shallower taper.
fn spike_base_length(length: f32) -> f32 {
    (length - SPIKE_TIP_WIDTH).max(0.0).round()
}

/// Evenly spaces `count` spikes across the side, inset by `spread`.
fn spike_offsets(half: f32, count: usize, spread: f32) -> Vec<f32> {
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![0.0];
    }

    let half = (half * spread).max(0.0);
    let step = half * 2.0 / (count - 1) as f32;

    (0..count)
        .map(|index| -half + step * index as f32)
        .collect()
}

fn draw_rounded_square(
    d: &mut dyn Renderer,
    art: &PixelArt,
    rect: Rect,
    corner: f32,
    color: Color,
) {
    let rows = rect.height.round().max(1.0) as i32;
    let corner = corner.clamp(0.0, rect.width.min(rect.height) * 0.5);

    for row in 0..rows {
        let ry = row as f32;
        let distance = ry.min((rows - 1) as f32 - ry);
        let inset = if distance < corner {
            (corner - distance).ceil()
        } else {
            0.0
        };
        let row_w = (rect.width - inset * 2.0).max(1.0);

        art.rect(d, rect.x + inset, rect.y + ry, row_w, 1.0, color);
    }
}

fn spawn_warning_particles(
    cell: (i32, i32),
    grid: &Grid,
    rng: &mut Sparks,
    particles: &mut Vec<Particle>,
) {
    let center = grid.cell_center(cell);

    for _ in 0..3 {
        let angle = rng.range(0.0, std::f32::consts::TAU);
        let dir = Vec2::new(angle.cos(), angle.sin());
        // Bubbles rise from the rim of the future 3x3 area, not just the fish
        // body, so the danger footprint is visible before inflation starts.
        let pos = center + dir * rng.range(CELL_SIZE * 0.5, CELL_SIZE * 1.2);
        let vel = dir * rng.range(8.0, 28.0) + Vec2::new(0.0, -rng.range(6.0, 16.0));
        let life = rng.range(0.25, 0.5);

        particles.push(Particle {
            pos,
            vel,
            life,
            max_life: life,
            gray: PALETTE.warning_particle,
            size: rng.range(1.0, 2.2),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 0.05;

    fn grid_with_puffer() -> Grid {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(3, 3, CellType::Puffer);
        grid
    }

    fn all_visible() -> Rect {
        Rect::new(-10_000.0, -10_000.0, 20_000.0, 20_000.0)
    }

    fn advance(
        puffers: &mut Puffers,
        grid: &Grid,
        seconds: f32,
        player: (i32, i32),
        can_trigger: bool,
    ) -> bool {
        advance_with_view(puffers, grid, seconds, player, can_trigger, all_visible())
    }

    fn advance_with_view(
        puffers: &mut Puffers,
        grid: &Grid,
        seconds: f32,
        player: (i32, i32),
        can_trigger: bool,
        view: Rect,
    ) -> bool {
        let steps = (seconds / STEP).round() as usize;
        let mut hit = false;
        for _ in 0..steps {
            hit |= puffers.update(STEP, player, grid, can_trigger, view);
        }
        hit
    }

    fn is_expanded(puffers: &Puffers) -> bool {
        puffers
            .traps
            .values()
            .any(|trap| matches!(trap.state, TrapState::Expanded { .. }))
    }

    fn is_idle(puffers: &Puffers) -> bool {
        puffers
            .traps
            .values()
            .all(|trap| matches!(trap.state, TrapState::Idle { .. }))
    }

    fn is_warning(puffers: &Puffers) -> bool {
        puffers
            .traps
            .values()
            .any(|trap| matches!(trap.state, TrapState::Warning { .. }))
    }

    fn is_closing(puffers: &Puffers) -> bool {
        puffers
            .traps
            .values()
            .any(|trap| matches!(trap.state, TrapState::Closing { .. }))
    }

    /// Advances in fixed steps until `done` is true, returning whether the
    /// player was hit and how much time passed.
    fn run_until(
        puffers: &mut Puffers,
        grid: &Grid,
        player: (i32, i32),
        can_trigger: bool,
        done: impl Fn(&Puffers) -> bool,
    ) -> (bool, f32) {
        let mut hit = false;
        let mut elapsed = 0.0;

        for _ in 0..2000 {
            if done(puffers) {
                return (hit, elapsed);
            }
            hit |= puffers.update(STEP, player, grid, can_trigger, all_visible());
            elapsed += STEP;
        }

        panic!("puffer never reached the expected state");
    }

    #[test]
    fn puffer_pulses_without_the_player() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        // The fish runs its cycle while the player is far away.
        let (hit, _) = run_until(&mut puffers, &grid, (6, 6), true, is_expanded);
        assert!(!hit);

        // It is now fully inflated, so stepping into the 3x3 area is fatal.
        assert!(puffers.update(0.01, (2, 3), &grid, true, all_visible()));
    }

    #[test]
    fn standing_inside_when_it_expands_is_fatal() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        let mut hit = false;
        let mut elapsed = 0.0;
        for _ in 0..200 {
            hit = puffers.update(STEP, (2, 3), &grid, true, all_visible());
            elapsed += STEP;
            if hit {
                break;
            }
        }

        assert!(hit, "the puffer never caught a stationary player");
        assert!(
            elapsed >= IDLE_TIME,
            "the puffer expanded after only {elapsed}s of rest"
        );
        assert!(
            elapsed <= IDLE_TIME + WARNING_TIME + INFLATE_TIME + 0.1,
            "the puffer took too long to expand: {elapsed}s"
        );
    }

    #[test]
    fn expansion_lasts_about_one_second() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        let (_, _) = run_until(&mut puffers, &grid, (6, 6), true, is_expanded);

        // 0.9s into the one-second expansion, the area is still lethal.
        assert!(!advance(
            &mut puffers,
            &grid,
            EXPANDED_TIME - 2.0 * STEP,
            (6, 6),
            true
        ));
        assert!(puffers.update(0.01, (2, 3), &grid, true, all_visible()));
    }

    #[test]
    fn puffer_rests_between_pulses() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        // Reach the inflated phase, then wait until the fish is resting again.
        let (_, _) = run_until(&mut puffers, &grid, (6, 6), true, is_expanded);
        let (_, _) = run_until(&mut puffers, &grid, (6, 6), true, is_idle);

        // Standing inside is safe for almost the whole two-second rest.
        assert!(!advance(
            &mut puffers,
            &grid,
            IDLE_TIME - 2.0 * STEP,
            (2, 3),
            true
        ));

        // The next pulse still catches the player.
        let mut hit = false;
        for _ in 0..200 {
            hit = puffers.update(STEP, (2, 3), &grid, true, all_visible());
            if hit {
                break;
            }
        }
        assert!(hit, "the puffer never pulsed again after its rest");
    }

    #[test]
    fn death_pause_suppresses_puffer_kills() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        assert!(!advance(&mut puffers, &grid, 6.0, (2, 3), false));
    }

    #[test]
    fn touching_puffer_cell_is_fatal_even_when_idle() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        // The actual puffer cell is deadly on contact, like a grate.
        assert!(puffers.update(0.01, (3, 3), &grid, true, all_visible()));
    }

    #[test]
    fn touching_puffer_cell_is_suppressed_during_death_pause() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        assert!(!puffers.update(0.01, (3, 3), &grid, false, all_visible()));
    }

    #[test]
    fn offscreen_puffer_does_not_expand() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        // The puffer is at (3, 3), far outside this tiny view.
        let offscreen = Rect::new(0.0, 0.0, 20.0, 20.0);

        // Even after several full pulse cycles, it must stay idle.
        let hit = advance_with_view(&mut puffers, &grid, 10.0, (6, 6), true, offscreen);
        assert!(!hit);
        assert!(is_idle(&puffers), "an off-screen puffer started expanding");
    }

    #[test]
    fn offscreen_puffer_resets_and_restarts_cycle() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        // Get the puffer into its warning phase while it is visible.
        let (hit, _) = run_until(&mut puffers, &grid, (6, 6), true, is_warning);
        assert!(!hit);

        // Leaving the screen resets the timer so it cannot surprise the player
        // when it comes back into view.
        let offscreen = Rect::new(0.0, 0.0, 20.0, 20.0);
        let hit = advance_with_view(&mut puffers, &grid, 2.0, (6, 6), true, offscreen);
        assert!(!hit);
        assert!(is_idle(&puffers), "an off-screen puffer did not reset");

        // Back on screen it must go through the full rest/warning before
        // becoming dangerous again.
        assert!(!advance(
            &mut puffers,
            &grid,
            IDLE_TIME + WARNING_TIME - 2.0 * STEP,
            (2, 3),
            true
        ));
        let mut killed = false;
        for _ in 0..20 {
            killed = puffers.update(STEP, (2, 3), &grid, true, all_visible());
            if killed {
                break;
            }
        }
        assert!(killed, "the reset puffer never expanded again");
    }

    #[test]
    fn expanded_puffer_animates_closed_when_it_leaves_screen() {
        let grid = grid_with_puffer();
        let mut puffers = Puffers::new(&grid, 1);

        let (hit, _) = run_until(&mut puffers, &grid, (6, 6), true, is_expanded);
        assert!(!hit);

        // Leaving the view plays the deflation animation instead of snapping
        // the fish shut. It is no longer dangerous while it closes.
        let offscreen = Rect::new(0.0, 0.0, 20.0, 20.0);
        assert!(!puffers.update(0.01, (2, 3), &grid, true, offscreen));
        assert!(is_closing(&puffers), "an off-screen puffer snapped closed");
        assert!(!puffers.update(0.01, (3, 3), &grid, true, offscreen));

        // Once the animation finishes it settles into the idle cycle.
        let hit = advance_with_view(&mut puffers, &grid, DEFLATE_TIME, (6, 6), true, offscreen);
        assert!(!hit);
        assert!(is_idle(&puffers), "an off-screen puffer did not settle");
    }

    #[test]
    fn expanded_puffer_leaves_the_corners_for_diagonal_spikes() {
        let body = TILE_TEXTURE_SIZE * 3.0 - 2.0 * EXPANDED_SPIKE_LENGTH;
        let offsets = spike_offsets(body * 0.5, EXPANDED_SIDE_SPIKES, EXPANDED_SPIKE_SPREAD);

        assert_eq!(body, 40.0);
        assert_eq!(offsets, vec![-12.0, -6.0, 0.0, 6.0, 12.0]);

        // No side spike reaches the corner region that now holds a diagonal one.
        assert!(
            offsets
                .iter()
                .all(|offset| offset.abs() < body * 0.5 - SPIKE_BASE_WIDTH)
        );
    }

    #[test]
    fn puffer_spikes_taper_from_a_three_texel_base_to_a_one_texel_tip() {
        assert_eq!(SPIKE_BASE_WIDTH, 3.0);
        assert_eq!(SPIKE_TIP_WIDTH, 1.0);
        assert_eq!(spike_base_length(EXPANDED_SPIKE_LENGTH), 3.0);
        assert_eq!(spike_base_length(SMALL_SPIKES.length), 1.0);
        assert_eq!(spike_base_length(1.0), 0.0);
    }

    #[test]
    fn expanded_puffer_touches_the_3x3_border() {
        let body = TILE_TEXTURE_SIZE * 3.0 - 2.0 * EXPANDED_SPIKE_LENGTH;
        let extent = body * 0.5 + EXPANDED_SPIKE_LENGTH;

        assert_eq!(extent, TILE_TEXTURE_SIZE * 1.5);
    }

    #[test]
    fn idle_fish_body_fills_most_of_the_tile() {
        assert_eq!(IDLE_BODY_TEXELS, 12.0);
        const {
            assert!(IDLE_BODY_TEXELS >= TILE_TEXTURE_SIZE * 0.75);
        }

        // Its spikes still close the remaining gap to the tile border.
        let spike_length = (TILE_TEXTURE_SIZE - IDLE_BODY_TEXELS) * 0.5;
        assert_eq!(spike_length, 2.0);
    }

    #[test]
    fn idle_fish_has_center_lateral_spikes() {
        // An odd count puts one spike at offset zero on the left and right.
        assert_eq!(SMALL_SPIKES.horizontal, 3);
        assert_eq!(SMALL_SPIKES.vertical, 3);
        const {
            assert!(!SMALL_SPIKES.corner_spikes);
        }

        let offsets = spike_offsets(
            IDLE_BODY_TEXELS * 0.5,
            SMALL_SPIKES.vertical,
            SMALL_SPIKES.spread,
        );
        assert_eq!(offsets.len(), 3);
        assert!(offsets.iter().any(|offset| offset.abs() < 1e-6));
    }

    #[test]
    fn inflation_starts_from_the_idle_body_size() {
        let expanded_body = TILE_TEXTURE_SIZE * 3.0 - 2.0 * EXPANDED_SPIKE_LENGTH;
        assert_eq!(CLOSED_SCALE * expanded_body, IDLE_BODY_TEXELS);
    }
}
