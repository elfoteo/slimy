use std::collections::HashMap;

use crate::effects::Sparks;
use crate::grid::{
    CELL_SIZE, CellType, Direction, Grid, SpikeFaces, TILE_SCALE, TILE_TEXTURE_SIZE,
    draw_spike_triangles, spike_base_offsets,
};
use crate::palette::{Gray, Hue, PALETTE};
use crate::render::{Renderer, Vec2};

/// How long the warning lasts before the spikes fire.
///
/// Matches the puffer's telegraph: a half-second was too short to reliably
/// spot the warning and move away before the spikes fired.
const WARNING_TIME: f32 = 0.8;
/// How quickly the spikes extend once they fire.
const EXTEND_TIME: f32 = 0.08;
/// How long the spikes stay out before retracting.
const EXTENDED_TIME: f32 = 0.5;
/// How quickly the spikes retract after staying out.
const RETRACT_TIME: f32 = 0.08;
/// How often warning particles are emitted during the warning.
const WARNING_EMIT_INTERVAL: f32 = 0.07;

/// The four cardinal directions a spike face can point.
const DIRECTIONS: [(i32, i32); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];

/// Spike traps and their warning sparks.
///
/// Lethal hits are handed to the shared effects layer as burst positions, so
/// spikes use the same death effect as puffers and grates.
pub struct Spikes {
    traps: HashMap<(i32, i32), Trap>,
    particles: Vec<Particle>,
    bursts: Vec<Vec2>,
    rng: Sparks,
}

struct Trap {
    /// One independent state machine per side of the spike cell. A wall cell
    /// with two open sides can have both faces active at once, each on its
    /// own cooldown.
    faces: [Face; 4],
}

struct Face {
    state: FaceState,
}

enum FaceState {
    Idle,
    Warning { elapsed: f32, emit: f32 },
    Extended { elapsed: f32, hit: bool },
    Retracting { elapsed: f32, hit: bool },
}

impl Trap {
    /// Faces currently drawing a warning or spikes.
    ///
    /// Corner spikes are trimmed against other *visible* faces only, so a face
    /// that is idle does not make its neighbour leave a needless gap.
    fn visible_faces(&self) -> SpikeFaces {
        SpikeFaces {
            up: !matches!(self.faces[0].state, FaceState::Idle),
            down: !matches!(self.faces[1].state, FaceState::Idle),
            left: !matches!(self.faces[2].state, FaceState::Idle),
            right: !matches!(self.faces[3].state, FaceState::Idle),
        }
    }
}

struct Particle {
    pos: Vec2,
    vel: Vec2,
    life: f32,
    max_life: f32,
    gray: Gray,
    size: f32,
}

impl Spikes {
    /// Collects every spike cell in `grid`.
    pub fn new(grid: &Grid, seed: u64) -> Self {
        let mut traps = HashMap::new();

        for y in 0..grid.height() as i32 {
            for x in 0..grid.width() as i32 {
                if grid
                    .cell(x, y)
                    .is_some_and(|cell| cell.kind == CellType::Spike)
                {
                    traps.insert(
                        (x, y),
                        Trap {
                            faces: std::array::from_fn(|_| Face {
                                state: FaceState::Idle,
                            }),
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

    /// Advances traps and effects. Returns `true` on the frame a spike stabs
    /// the player.
    ///
    /// `can_trigger` is false during the death pause, which prevents other
    /// traps from starting new warnings while the shared burst plays.
    pub fn update(
        &mut self,
        dt: f32,
        player_cell: (i32, i32),
        grid: &Grid,
        can_trigger: bool,
    ) -> bool {
        self.update_particles(dt);

        let mut traps = std::mem::take(&mut self.traps);
        let mut new_particles = Vec::new();
        let mut stabbed = false;

        for (&cell, trap) in traps.iter_mut() {
            for (face, &dir) in trap.faces.iter_mut().zip(DIRECTIONS.iter()) {
                let target = (cell.0 + dir.0, cell.1 + dir.1);

                match &mut face.state {
                    FaceState::Idle => {
                        if can_trigger && player_cell == target {
                            face.state = FaceState::Warning {
                                elapsed: 0.0,
                                emit: 0.0,
                            };
                        }
                    }
                    FaceState::Warning { elapsed, emit } => {
                        if !can_trigger {
                            face.state = FaceState::Idle;
                            continue;
                        }

                        *elapsed += dt;

                        *emit += dt;
                        while *emit >= WARNING_EMIT_INTERVAL {
                            *emit -= WARNING_EMIT_INTERVAL;
                            spawn_warning_particles(
                                cell,
                                dir,
                                grid,
                                &mut self.rng,
                                &mut new_particles,
                            );
                        }

                        if *elapsed >= WARNING_TIME {
                            let hit = player_cell == target;

                            if hit {
                                self.bursts
                                    .push(grid.cell_center((cell.0 + dir.0, cell.1 + dir.1)));
                                stabbed = true;
                            }

                            face.state = FaceState::Extended { elapsed: 0.0, hit };
                        }
                    }
                    FaceState::Extended { elapsed, hit } => {
                        // Once the spikes are out, walking back into them is
                        // just as fatal as being there when they extend.
                        if !*hit && can_trigger && player_cell == target {
                            self.bursts
                                .push(grid.cell_center((cell.0 + dir.0, cell.1 + dir.1)));
                            *hit = true;
                            stabbed = true;
                        }

                        *elapsed += dt;
                        if *elapsed >= EXTENDED_TIME {
                            face.state = FaceState::Retracting {
                                elapsed: 0.0,
                                hit: *hit,
                            };
                        }
                    }
                    FaceState::Retracting { elapsed, hit } => {
                        // The spikes are still partly out while retracting,
                        // so touching them remains fatal.
                        if !*hit && can_trigger && player_cell == target {
                            self.bursts
                                .push(grid.cell_center((cell.0 + dir.0, cell.1 + dir.1)));
                            *hit = true;
                            stabbed = true;
                        }

                        *elapsed += dt;
                        if *elapsed >= RETRACT_TIME {
                            face.state = FaceState::Idle;
                        }
                    }
                }
            }
        }

        self.traps = traps;
        self.particles.extend(new_particles);

        stabbed
    }

    /// Takes the lethal-hit bursts queued since the last frame.
    pub fn take_bursts(&mut self) -> Vec<Vec2> {
        std::mem::take(&mut self.bursts)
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

    /// Draws warning sparks and extended spikes.
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, time: f32, hue: Hue) {
        for (&cell, trap) in &self.traps {
            let faces = trap.visible_faces();
            for (face, &dir) in trap.faces.iter().zip(DIRECTIONS.iter()) {
                match &face.state {
                    FaceState::Idle => {}
                    FaceState::Warning { elapsed, .. } => {
                        draw_warning(d, grid, cell, dir, faces, *elapsed, time, hue);
                    }
                    FaceState::Extended { elapsed, .. } => {
                        let t = (*elapsed / EXTEND_TIME).clamp(0.0, 1.0);
                        let progress = t * t * (3.0 - 2.0 * t);
                        draw_spikes(d, grid, cell, dir, faces, progress, hue);
                    }
                    FaceState::Retracting { elapsed, .. } => {
                        let t = (*elapsed / RETRACT_TIME).clamp(0.0, 1.0);
                        let progress = 1.0 - t * t * (3.0 - 2.0 * t);
                        draw_spikes(d, grid, cell, dir, faces, progress, hue);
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

#[allow(clippy::too_many_arguments)]
fn draw_warning(
    d: &mut dyn Renderer,
    grid: &Grid,
    cell: (i32, i32),
    dir: (i32, i32),
    faces: SpikeFaces,
    elapsed: f32,
    time: f32,
    hue: Hue,
) {
    let ctx = grid.context(cell);
    let direction = direction(dir);
    let pulse = 0.5 + 0.5 * (time * 22.0).sin();
    let charge = (elapsed / WARNING_TIME).clamp(0.0, 1.0);
    let length = 1.0 + (1.5 * pulse + 2.0 * charge).round();

    // Pixel-art hints show where the spikes will come from. The outermost hint
    // is omitted at a corner where a perpendicular face is also active.
    let offsets = spike_base_offsets(faces, direction, [-5.0, 0.0, 5.0]);
    let bases: Vec<_> = offsets
        .into_iter()
        .map(|offset| base_for(direction, offset))
        .collect();
    draw_spike_triangles(
        d,
        &ctx,
        direction,
        &bases,
        3.0,
        length,
        hue.tint(PALETTE.spike_warning),
    );
}

fn draw_spikes(
    d: &mut dyn Renderer,
    grid: &Grid,
    cell: (i32, i32),
    dir: (i32, i32),
    faces: SpikeFaces,
    progress: f32,
    hue: Hue,
) {
    if progress <= 0.01 {
        return;
    }

    let ctx = grid.context(cell);
    let direction = direction(dir);
    let length = (TILE_TEXTURE_SIZE * 0.95 * progress).max(1.0);

    let offsets = spike_base_offsets(faces, direction, [-5.0, 0.0, 5.0]);
    let bases: Vec<_> = offsets
        .into_iter()
        .map(|offset| base_for(direction, offset))
        .collect();
    draw_spike_triangles(
        d,
        &ctx,
        direction,
        &bases,
        5.0,
        length,
        hue.tint(PALETTE.spike_highlight),
    );
}

fn direction(dir: (i32, i32)) -> Direction {
    match dir {
        (0, -1) => Direction::Up,
        (0, 1) => Direction::Down,
        (-1, 0) => Direction::Left,
        _ => Direction::Right,
    }
}

/// Base centre of one spike in the wall cell's 16x16 texture space.
fn base_for(dir: Direction, offset: f32) -> (f32, f32) {
    let middle = TILE_TEXTURE_SIZE * 0.5;
    match dir {
        Direction::Up => (middle + offset, 0.0),
        Direction::Down => (middle + offset, TILE_TEXTURE_SIZE),
        Direction::Left => (0.0, middle + offset),
        Direction::Right => (TILE_TEXTURE_SIZE, middle + offset),
    }
}

fn spawn_warning_particles(
    cell: (i32, i32),
    dir: (i32, i32),
    grid: &Grid,
    rng: &mut Sparks,
    particles: &mut Vec<Particle>,
) {
    let center = grid.cell_center(cell);
    let dir_vec = Vec2::new(dir.0 as f32, dir.1 as f32);
    let perp = Vec2::new(-dir_vec.y, dir_vec.x);
    let edge = center + dir_vec * (CELL_SIZE * 0.5);

    for _ in 0..2 {
        let offset = rng.range(-0.35, 0.35) * CELL_SIZE;
        let pos = edge + perp * offset + dir_vec * rng.range(0.0, 0.2) * CELL_SIZE;
        let vel = dir_vec * rng.range(8.0, 35.0) + perp * rng.range(-30.0, 30.0);
        let life = rng.range(0.12, 0.32);

        particles.push(Particle {
            pos,
            vel,
            life,
            max_life: life,
            gray: PALETTE.spike_warning,
            size: rng.range(0.8, 1.8),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_with_spike() -> Grid {
        let mut grid = Grid::filled(5, 5, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(2, 2, CellType::Spike);
        grid
    }

    #[test]
    fn warning_gives_time_to_move_away() {
        let grid = grid_with_spike();
        let mut spikes = Spikes::new(&grid, 1);

        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(0.69, (1, 2), &grid, true));
        assert!(matches!(
            face_state(&spikes, (2, 2), (-1, 0)),
            FaceState::Warning { .. }
        ));
    }

    #[test]
    fn spike_stabs_after_warning_delay() {
        let grid = grid_with_spike();
        let mut spikes = Spikes::new(&grid, 1);

        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(WARNING_TIME * 0.5, (1, 2), &grid, true));
        assert!(spikes.update(WARNING_TIME * 0.5, (1, 2), &grid, true));
    }

    #[test]
    fn moving_away_before_firing_avoids_the_stab() {
        let grid = grid_with_spike();
        let mut spikes = Spikes::new(&grid, 1);

        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(WARNING_TIME * 0.5, (4, 4), &grid, true));
        assert!(!spikes.update(WARNING_TIME * 0.5, (4, 4), &grid, true));
        assert!(matches!(
            face_state(&spikes, (2, 2), (-1, 0)),
            FaceState::Extended { hit: false, .. }
        ));
    }

    #[test]
    fn walking_back_into_extended_spikes_is_fatal() {
        let grid = grid_with_spike();
        let mut spikes = Spikes::new(&grid, 1);

        // Start the warning, then leave before the spikes fire.
        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(WARNING_TIME * 0.5, (4, 4), &grid, true));
        assert!(!spikes.update(WARNING_TIME * 0.5, (4, 4), &grid, true));

        // The spikes are still out, so stepping back into their cell kills.
        assert!(spikes.update(0.01, (1, 2), &grid, true));
    }

    #[test]
    fn spikes_stay_out_for_the_hold_then_retract() {
        let grid = grid_with_spike();

        // Still fatal just before the hold ends.
        let mut spikes = Spikes::new(&grid, 1);
        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(WARNING_TIME, (4, 4), &grid, true));
        assert!(spikes.update(EXTENDED_TIME * 0.98, (1, 2), &grid, true));

        // After the hold and retraction, they are harmless again.
        let mut spikes = Spikes::new(&grid, 1);
        assert!(!spikes.update(0.01, (1, 2), &grid, true));
        assert!(!spikes.update(WARNING_TIME, (4, 4), &grid, true));
        assert!(!spikes.update(EXTENDED_TIME + 0.01, (4, 4), &grid, true));
        assert!(!spikes.update(RETRACT_TIME + 0.01, (4, 4), &grid, true));
        assert!(!spikes.update(0.01, (1, 2), &grid, true));
    }

    fn grid_with_two_sided_spike() -> Grid {
        let mut grid = Grid::filled(5, 5, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(2, 2, CellType::Spike);
        grid.set(1, 2, CellType::Air);
        grid.set(3, 2, CellType::Air);
        grid
    }

    fn face_state(spikes: &Spikes, cell: (i32, i32), dir: (i32, i32)) -> &FaceState {
        let trap = spikes.traps.get(&cell).expect("spike cell missing");
        let index = DIRECTIONS
            .iter()
            .position(|&candidate| candidate == dir)
            .expect("spike face missing");
        &trap.faces[index].state
    }

    #[test]
    fn visible_faces_follow_the_active_side_only() {
        let grid = grid_with_two_sided_spike();
        let mut spikes = Spikes::new(&grid, 1);

        assert_eq!(spikes.traps[&(2, 2)].visible_faces(), SpikeFaces::default());

        spikes.update(0.25, (1, 2), &grid, true);
        let faces = spikes.traps[&(2, 2)].visible_faces();
        assert!(faces.left);
        assert!(!faces.right);
        assert!(!faces.up);
        assert!(!faces.down);
    }

    #[test]
    fn spike_faces_keep_independent_timers() {
        let grid = grid_with_two_sided_spike();
        let mut spikes = Spikes::new(&grid, 1);

        // Start the left face's warning.
        assert!(!spikes.update(WARNING_TIME * 0.6, (1, 2), &grid, true));

        // Move to the right side. The left face keeps warning and the right
        // face starts its own fresh warning.
        assert!(!spikes.update(WARNING_TIME * 0.6, (3, 2), &grid, true));

        // Finish the left face's warning. It fires harmlessly because the
        // player is on the right now, while the right face is still charging.
        assert!(!spikes.update(WARNING_TIME * 0.5, (3, 2), &grid, true));

        // The left spike is still out while the right face is still charging.
        assert!(matches!(
            face_state(&spikes, (2, 2), (-1, 0)),
            FaceState::Extended { .. }
        ));
        assert!(matches!(
            face_state(&spikes, (2, 2), (1, 0)),
            FaceState::Warning { .. }
        ));

        // The right face finishes its own warning and stabs the player.
        assert!(spikes.update(WARNING_TIME * 0.5, (3, 2), &grid, true));
    }
}
