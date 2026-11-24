use std::collections::VecDeque;

use crate::grid::{Direction, Grid, TILE_SCALE};
use crate::palette::{Hue, PALETTE};
use crate::render::{Color, Renderer, Vec2};

/// How fast the player glides, measured in cells per second.
pub(crate) const CELLS_PER_SECOND: f32 = 30.0;
/// Brief crouch before a dash, matching the demo's windup.
const WINDUP: f32 = 0.1;
/// How many directions a player can pre-enter while a dash is still running.
/// Two is enough to chain moves without letting stale inputs pile up.
const INPUT_QUEUE_CAPACITY: usize = 2;
/// Distance from the cell centre to the jelly's base, in low-res texels.
const IDLE_OFFSET: f32 = 8.0;
const DASH_OFFSET: f32 = 5.5;
/// Jelly mould dimensions in low-res texels.
const JELLY_W: f32 = 6.0;
const JELLY_H: f32 = 11.0;
/// Sampling radius around the base anchor, in low-res texels.
const JELLY_R: i32 = 26;

/// From/to slide-graph nodes and the `0..=1` progress between them.
type SlideTransition = ((i32, i32), (i32, i32), f32);

#[derive(Clone, Copy, PartialEq, Eq)]
enum JellyState {
    Idle,
    Windup,
    Dash,
}

#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
    t: f32,
    k: f32,
    c: f32,
}

impl Spring {
    fn new(k: f32, c: f32) -> Self {
        Self {
            x: 0.0,
            v: 0.0,
            t: 0.0,
            k,
            c,
        }
    }

    fn step(&mut self, dt: f32) {
        let a = -self.k * (self.x - self.t) - self.c * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
    }
}

fn dir_vec(dir: Direction) -> Vec2 {
    match dir {
        Direction::Up => Vec2::new(0.0, -1.0),
        Direction::Down => Vec2::new(0.0, 1.0),
        Direction::Left => Vec2::new(-1.0, 0.0),
        Direction::Right => Vec2::new(1.0, 0.0),
    }
}

/// Inward normal for a jelly resting against a solid tile in `dir`.
fn surface_normal(dir: Direction) -> Vec2 {
    let d = dir_vec(dir);
    Vec2::new(-d.x, -d.y)
}

/// Rest the spawned jelly against a real neighbouring solid. Down is preferred
/// so ordinary floor spawns keep their familiar pose; otherwise any wall will do.
fn spawn_normal(cell: (i32, i32), grid: &Grid) -> Vec2 {
    for dir in [
        Direction::Down,
        Direction::Left,
        Direction::Right,
        Direction::Up,
    ] {
        let (dx, dy) = dir.delta();
        if !grid.is_walkable(cell.0 + dx, cell.1 + dy) {
            return surface_normal(dir);
        }
    }
    surface_normal(Direction::Down)
}

fn same_dir(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() < 0.5
}

fn dot(a: Vec2, b: Vec2) -> f32 {
    a.x * b.x + a.y * b.y
}

/// The implicit jelly silhouette: a tapered body with a scalloped dome on top.
fn jelly_inside(x: f32, y: f32) -> bool {
    if y < 0.0 || y > JELLY_H {
        return false;
    }

    let t = y / JELLY_H;
    let w = JELLY_W * (1.0 - 0.12 * t);
    if x.abs() > w {
        return false;
    }

    let dome = (1.0 - (x / JELLY_W) * (x / JELLY_W)).max(0.0).sqrt();
    let top = (JELLY_H - 2.4) + 2.4 * dome + 0.9 * (x * 1.05).abs().cos() - 0.4;
    y <= top
}

/// The player piece. It lives on a grid cell but is rendered at a smooth,
/// interpolated pixel position while sliding.
pub struct Player {
    cell: (i32, i32),
    from_cell: (i32, i32),
    target: (i32, i32),
    from_pos: Vec2,
    to_pos: Vec2,
    pos: Vec2,
    /// Length of the current slide, in cells.
    distance: f32,
    /// How far along the current slide we are, in cells.
    traveled: f32,
    /// The wall cell and slide direction of the most recently completed slide.
    impact: Option<((i32, i32), Direction)>,
    state: JellyState,
    timer: f32,
    dir: Option<Direction>,
    /// Directions pressed during a dash, played in order as each slide lands.
    queued: VecDeque<Direction>,
    /// Inward surface normal: from the wall into the jelly.
    n: Vec2,
    /// Eases the base between the surface and mid-air.
    off: f32,
    /// Direction the eyes look toward.
    look: Vec2,
    blink: f32,
    blink_t: f32,
    idle_t: f32,
    s_py: Spring,
    s_px: Spring,
    s_sk: Spring,
    rng: u64,
    /// Cells crossed since the last call to [`Player::take_visited`].
    visited: Vec<(i32, i32)>,
}

impl Player {
    pub fn new(cell: (i32, i32), grid: &Grid) -> Self {
        Self {
            cell,
            from_cell: cell,
            target: cell,
            from_pos: grid.cell_center(cell),
            to_pos: grid.cell_center(cell),
            pos: grid.cell_center(cell),
            distance: 0.0,
            traveled: 0.0,
            impact: None,
            state: JellyState::Idle,
            timer: 0.0,
            dir: None,
            queued: VecDeque::new(),
            n: spawn_normal(cell, grid),
            off: IDLE_OFFSET,
            look: Vec2::new(1.0, 0.0),
            blink: 2.0,
            blink_t: 0.0,
            idle_t: 2.0,
            s_py: Spring::new(240.0, 8.0),
            s_px: Spring::new(240.0, 8.0),
            s_sk: Spring::new(160.0, 5.0),
            rng: 0x1234_5678_9ABC_DEF0,
            visited: Vec::new(),
        }
    }

    fn rand(&mut self) -> f32 {
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.rng >> 33) as f32) / (u32::MAX as f32)
    }

    /// Request a dash in `dir`. Presses made while winding up or dashing are
    /// buffered and played in order as each slide lands, so a quick next
    /// direction is never dropped. At most two presses are remembered.
    pub fn press(&mut self, dir: Direction, grid: &Grid) {
        if self.state != JellyState::Idle {
            if self.queued.len() < INPUT_QUEUE_CAPACITY {
                self.queued.push_back(dir);
            }
            // Turn the eyes toward the buffered direction for immediate feedback.
            self.look = dir_vec(dir);
            return;
        }

        self.start_press(dir, grid);
    }

    /// Begin the actual windup and dash. Only called from an idle state.
    fn start_press(&mut self, dir: Direction, grid: &Grid) {
        let d = dir_vec(dir);
        self.look = d;
        let target = grid.slide_target(self.cell, dir);

        // A blocked direction still has a solid tile next to us. Turning onto
        // it is a real push, not a free cosmetic flip: report the same impact
        // a landed slide would, so an adjacent grate face can kill us.
        if target == self.cell {
            self.n = surface_normal(dir);
            self.s_py.x = -0.25;
            self.s_px.x = 0.15;
            let (dx, dy) = dir.delta();
            self.impact = Some(((self.cell.0 + dx, self.cell.1 + dy), dir));
            return;
        }

        self.dir = Some(dir);
        self.state = JellyState::Windup;
        self.timer = WINDUP;
        self.from_pos = grid.cell_center(self.cell);
        self.to_pos = grid.cell_center(target);
        self.from_cell = self.cell;
        self.target = target;
        self.distance = (target.0 - self.cell.0).unsigned_abs() as f32
            + (target.1 - self.cell.1).unsigned_abs() as f32;
        self.traveled = 0.0;
        self.impact = None;

        let along = same_dir(d, self.n);
        self.s_py.t = if along { -0.3 } else { -0.15 };
        self.s_px.t = if along { 0.25 } else { -0.05 };
    }

    fn launch(&mut self) {
        self.state = JellyState::Dash;

        let d = dir_vec(self.dir.expect("a windup always has a direction"));
        let along = dot(d, self.n).abs() > 0.5;
        self.s_py.t = if along { 0.6 } else { 0.0 };
        self.s_px.t = if along { 0.0 } else { 0.6 };
        self.s_py.x = if along { 0.2 } else { 0.0 };
        self.s_px.x = if along { 0.0 } else { 0.2 };
        self.s_sk.v = if along { 0.0 } else { -d.x * 3.0 };
    }

    fn land(&mut self) {
        let dir = self.dir.expect("a dash always has a direction");
        let d = dir_vec(dir);
        self.n = Vec2::new(-d.x, -d.y);

        self.cell = self.target;
        self.pos = self.to_pos;
        self.state = JellyState::Idle;

        self.s_py.x = -0.45;
        self.s_py.v = 0.0;
        self.s_py.t = 0.0;
        self.s_px.x = 0.0;
        self.s_px.v = 0.0;
        self.s_px.t = 0.0;
        self.s_sk.x = 0.0;
        self.s_sk.v = if self.rand() < 0.5 { -7.0 } else { 7.0 };
        self.idle_t = 2.0;

        let dx = (self.target.0 - self.from_cell.0).signum();
        let dy = (self.target.1 - self.from_cell.1).signum();
        self.impact = Some(((self.target.0 + dx, self.target.1 + dy), dir));
    }

    /// Advance the dash and all the jelly animation springs.
    pub fn update(&mut self, dt: f32) {
        if self.state == JellyState::Windup {
            self.timer -= dt;
            if self.timer <= 0.0 {
                self.launch();
            }
        }

        if self.state == JellyState::Dash {
            self.traveled = (self.traveled + CELLS_PER_SECOND * dt).min(self.distance);

            // Commit each cell boundary as it is crossed so pickups can react
            // during the dash rather than only at the destination.
            let dx = (self.target.0 - self.from_cell.0).signum();
            let dy = (self.target.1 - self.from_cell.1).signum();
            let passed = self.traveled.floor() as i32;
            let new_cell = (
                self.from_cell.0 + dx * passed,
                self.from_cell.1 + dy * passed,
            );

            while self.cell != new_cell {
                self.cell = (self.cell.0 + dx, self.cell.1 + dy);
                self.visited.push(self.cell);
            }

            let t = self.traveled / self.distance;
            self.pos = Vec2::new(
                self.from_pos.x + (self.to_pos.x - self.from_pos.x) * t,
                self.from_pos.y + (self.to_pos.y - self.from_pos.y) * t,
            );

            if t >= 1.0 {
                self.land();
            }
        }

        self.update_visuals(dt);
    }

    /// Advance only the jelly's pose springs and blink timers, leaving its
    /// slide state untouched. The level-clear pause uses this so a jelly that
    /// just landed relaxes out of its impact squash instead of freezing in a
    /// crouch that reads as a death pose.
    pub fn settle_visuals(&mut self, dt: f32) {
        self.update_visuals(dt);
    }

    fn update_visuals(&mut self, dt: f32) {
        let off_t = if self.state == JellyState::Dash {
            DASH_OFFSET
        } else {
            IDLE_OFFSET
        };
        self.off += (off_t - self.off) * (dt * 22.0).min(1.0);

        self.s_py.step(dt);
        self.s_px.step(dt);
        self.s_sk.step(dt);

        self.blink -= dt;
        if self.blink <= 0.0 {
            self.blink_t = 0.13;
            self.blink = 1.8 + self.rand() * 3.0;
        }
        if self.blink_t > 0.0 {
            self.blink_t -= dt;
        }

        self.idle_t -= dt;
        if self.idle_t <= 0.0 && self.state == JellyState::Idle {
            let sign = if self.rand() < 0.5 { -1.0 } else { 1.0 };
            self.s_sk.v += sign * 5.0;
            self.s_py.v += 2.0;
            self.idle_t = 2.5 + self.rand() * 3.0;
        }
    }

    /// Returns and clears the wall cell hit by the most recently completed
    /// dash, together with the dash direction.
    pub fn take_impact(&mut self) -> Option<((i32, i32), Direction)> {
        self.impact.take()
    }

    /// Starts the next buffered direction after a slide lands. Called by the
    /// game loop rather than by `update`, because starting a new dash clears
    /// the landing impact that hazard checks still need to inspect.
    pub fn consume_queued(&mut self, grid: &Grid) {
        if self.state != JellyState::Idle {
            return;
        }
        if let Some(dir) = self.queued.pop_front() {
            self.start_press(dir, grid);
        }
    }

    /// Grab a new surface after the one the jelly rested against disappears.
    ///
    /// `lost` is the direction from the jelly's cell to the surface that just
    /// vanished (an opened door). Another adjacent solid wins; if none is left,
    /// keep the current pose so the jelly simply floats where it is.
    pub fn stick_to_nearby_surface(&mut self, grid: &Grid, lost: Direction) {
        let Some(dir) = grid
            .solid_neighbors(self.cell.0, self.cell.1)
            .find(|&dir| dir != lost)
        else {
            return;
        };
        self.n = surface_normal(dir);
        // Nudge the springs without discarding the landing squash.
        self.s_py.v -= 1.0;
        self.s_px.v += 0.5;
    }

    /// Returns and clears the cells crossed since the last call.
    pub fn take_visited(&mut self) -> Vec<(i32, i32)> {
        std::mem::take(&mut self.visited)
    }

    /// The cell the player currently occupies.
    pub fn cell(&self) -> (i32, i32) {
        self.cell
    }

    /// Current pixel position of the player.
    pub fn pos(&self) -> Vec2 {
        self.pos
    }

    /// Unscaled centre of the drawn jelly, for placing the real sprite in UI.
    pub(crate) fn draw_center(&self) -> Vec2 {
        let base_x = self.pos.x / TILE_SCALE;
        let base_y = self.pos.y / TILE_SCALE;
        let ax = (base_x - self.n.x * self.off).round();
        let ay = (base_y - self.n.y * self.off).round();
        Vec2::new(
            (ax + self.n.x * JELLY_H * 0.5) * TILE_SCALE,
            (ay + self.n.y * JELLY_H * 0.5) * TILE_SCALE,
        )
    }

    /// Unit direction of the current dash, or the most recent one at rest.
    pub fn direction(&self) -> Vec2 {
        if self.state == JellyState::Dash {
            return dir_vec(self.dir.expect("a dash always has a direction"));
        }

        let dx = self.to_pos.x - self.from_pos.x;
        let dy = self.to_pos.y - self.from_pos.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            Vec2::new(0.0, 0.0)
        } else {
            Vec2::new(dx / len, dy / len)
        }
    }

    pub fn is_moving(&self) -> bool {
        self.state == JellyState::Dash
    }

    /// Endpoints and `0..=1` progress of the current dash, when moving.
    ///
    /// The endpoints are stopping cells, i.e. nodes of the level's slide graph.
    pub fn slide_transition(&self) -> Option<SlideTransition> {
        (self.state == JellyState::Dash).then_some((
            self.from_cell,
            self.target,
            (self.traveled / self.distance).clamp(0.0, 1.0),
        ))
    }

    /// Draws the live jelly.
    pub fn draw(&self, d: &mut dyn Renderer, time: f32, hue: Hue) {
        self.draw_impl(d, time, hue, None);
    }

    /// Draws the jelly squashing flat and fading out after a fatal hit.
    pub fn draw_death(&self, d: &mut dyn Renderer, time: f32, hue: Hue, progress: f32) {
        self.draw_impl(d, time, hue, Some(progress.clamp(0.0, 1.0)));
    }

    /// Draws the demo jelly: an implicit scalloped shape shaded with six
    /// hue-tinted grays, warped by the spring-driven squash, stretch and shear.
    fn draw_impl(&self, d: &mut dyn Renderer, time: f32, hue: Hue, death: Option<f32>) {
        let idle_breath = if death.is_none() && self.state == JellyState::Idle {
            (time * 2.2).sin() * 0.035
        } else {
            0.0
        };
        let (sy, sx, alpha) = match death {
            Some(t) => {
                let squash = 1.0 - 0.85 * t;
                (
                    ((1.0 + self.s_py.x) * squash).max(0.15),
                    ((1.0 + self.s_px.x) / squash.sqrt() * (1.0 + 0.35 * t)).max(0.2),
                    (255.0 * (1.0 - t) * (1.0 - t)).round() as u8,
                )
            }
            None => {
                let sy = (1.0 + self.s_py.x + idle_breath).max(0.3);
                (sy, (1.0 + self.s_px.x) / sy.sqrt(), 255)
            }
        };

        let base_x = self.pos.x / TILE_SCALE;
        let base_y = self.pos.y / TILE_SCALE;
        let ax = (base_x - self.n.x * self.off).round() as i32;
        let ay = (base_y - self.n.y * self.off).round() as i32;

        let n = self.n;
        let tvx = -n.y;
        let tvy = n.x;
        let look = (self.look.x * tvx + self.look.y * tvy)
            .round()
            .clamp(-1.0, 1.0) as i32;
        let blink = death.is_none() && self.blink_t > 0.0;
        let bcx = ax as f32 + n.x * JELLY_H * sy * 0.5;
        let bcy = ay as f32 + n.y * JELLY_H * sy * 0.5;

        let n_px = JELLY_R * 2;
        let mut mask = vec![false; (n_px * n_px) as usize];
        let mut shades = vec![0i32; (n_px * n_px) as usize];

        for j in 0..n_px {
            for i in 0..n_px {
                let wx = ax - JELLY_R + i;
                let wy = ay - JELLY_R + j;
                let dx = wx as f32 + 0.5 - ax as f32;
                let dy = wy as f32 + 0.5 - ay as f32;
                let ly = (dx * n.x + dy * n.y) / sy;
                let lx = (dx * tvx + dy * tvy) / sx - self.s_sk.x * ly * 0.12;
                if !jelly_inside(lx, ly) {
                    continue;
                }

                let idx = (j * n_px + i) as usize;
                mask[idx] = true;

                let nx = (wx as f32 + 0.5 - bcx) / 8.0;
                let ny = (wy as f32 + 0.5 - bcy) / 8.0;
                let v = 2.4 - (nx * 0.6 + ny * 0.7) * 1.6 + 0.35 * (lx * 1.05).cos();
                let mut k = v.round().clamp(1.0, 4.0) as i32;
                if ly < 1.2 {
                    k = 1;
                }
                if nx > -0.6 && nx < -0.35 && ny > -0.75 && ny < -0.25 {
                    k = 5;
                }

                let ix = lx.floor() as i32 - look;
                let iy = ly.floor() as i32;
                let eye_cols = ix == -4 || ix == -3 || ix == 2 || ix == 3;
                let eye_rows = if blink {
                    iy == 5
                } else {
                    (4..=6).contains(&iy)
                };
                if eye_cols && eye_rows {
                    k = if (ix == -4 || ix == 2) && iy == 6 && !blink {
                        5
                    } else {
                        0
                    };
                }
                shades[idx] = k;
            }
        }

        let colors: [Color; 6] = std::array::from_fn(|i| hue.tint_alpha(PALETTE.jelly[i], alpha));
        for j in 0..n_px {
            for i in 0..n_px {
                let idx = (j * n_px + i) as usize;
                if !mask[idx] {
                    continue;
                }

                let filled = |a: i32, b: i32| -> bool {
                    if a < 0 || b < 0 || a >= n_px || b >= n_px {
                        false
                    } else {
                        mask[(b * n_px + a) as usize]
                    }
                };
                let edge = !filled(i - 1, j)
                    || !filled(i + 1, j)
                    || !filled(i, j - 1)
                    || !filled(i, j + 1);
                let shade = if edge { 0 } else { shades[idx] };

                d.rect(
                    (ax - JELLY_R + i) as f32 * TILE_SCALE,
                    (ay - JELLY_R + j) as f32 * TILE_SCALE,
                    TILE_SCALE,
                    TILE_SCALE,
                    colors[shade as usize],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::CellType;

    fn corridor() -> Grid {
        let mut grid = Grid::filled(7, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        for x in 1..=5 {
            grid.set(x, 1, CellType::Air);
        }
        grid
    }

    #[test]
    fn dash_waits_through_the_windup() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.05);
        assert!(!player.is_moving());
        assert_eq!(player.cell(), (1, 1));

        player.update(0.06);
        assert!(player.is_moving());
    }

    #[test]
    fn a_direction_pressed_mid_dash_runs_after_landing() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        assert!(player.is_moving());

        // Too early to start: remember it until the jelly reaches the wall.
        player.press(Direction::Left, &grid);
        player.consume_queued(&grid);
        assert_eq!(player.dir, Some(Direction::Right));

        player.update(1.0);
        assert_eq!(player.cell(), (5, 1));
        assert_eq!(player.take_impact(), Some(((6, 1), Direction::Right)));

        player.consume_queued(&grid);
        assert_eq!(player.dir, Some(Direction::Left));
        player.update(0.1);
        assert_eq!(player.cell(), (2, 1));
        assert!(same_dir(player.direction(), Vec2::new(-1.0, 0.0)));
    }

    #[test]
    fn queued_directions_are_bounded_to_the_most_recent_presses() {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vec2::new(0.0, 0.0));
        for y in 1..=5 {
            for x in 1..=5 {
                grid.set(x, y, CellType::Air);
            }
        }
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        player.press(Direction::Down, &grid);
        player.press(Direction::Left, &grid);
        player.press(Direction::Up, &grid); // dropped: the queue is full

        player.update(1.0);
        player.take_impact();
        player.consume_queued(&grid);
        assert_eq!(player.dir, Some(Direction::Down));

        player.update(1.0);
        player.take_impact();
        player.consume_queued(&grid);
        assert_eq!(player.dir, Some(Direction::Left));

        player.update(1.0);
        player.take_impact();
        player.consume_queued(&grid);
        assert_eq!(player.dir, Some(Direction::Left));
    }

    #[test]
    fn jelly_lands_with_its_base_against_the_wall() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        player.update(1.0);

        let left = Vec2::new(-1.0, 0.0);
        assert!(same_dir(player.n, left));
    }

    #[test]
    fn jelly_resticks_to_another_surface_when_a_door_opens() {
        let mut grid = Grid::filled(5, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Air);
        grid.set(2, 1, CellType::Door);
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        assert!(
            same_dir(player.n, Vec2::new(-1.0, 0.0)),
            "stuck to the door"
        );

        grid.set(2, 1, CellType::Air);
        player.stick_to_nearby_surface(&grid, Direction::Right);

        // The door is gone, but the floor is still there and is the preferred
        // surface, so the jelly drops onto it instead of hanging in mid-air.
        assert!(same_dir(player.n, Vec2::new(0.0, -1.0)));
    }

    #[test]
    fn jelly_keeps_floating_when_no_surface_is_left() {
        let grid = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        let mut player = Player::new((1, 1), &grid);
        player.n = Vec2::new(-1.0, 0.0);

        player.stick_to_nearby_surface(&grid, Direction::Right);

        // A zero normal would collapse the drawn silhouette into a line.
        assert_eq!(player.n, Vec2::new(-1.0, 0.0));
    }

    #[test]
    fn jelly_springs_settle_back_to_rest() {
        let mut spring = Spring::new(240.0, 8.0);
        spring.x = 0.5;
        for _ in 0..240 {
            spring.step(1.0 / 60.0);
        }
        assert!(spring.x.abs() < 0.01);
        assert!(spring.v.abs() < 0.01);
    }

    #[test]
    fn settling_relaxes_the_landing_squash_without_sliding() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        for _ in 0..60 {
            player.update(1.0 / 60.0);
            if !player.is_moving() {
                break;
            }
        }
        assert!(!player.is_moving());
        assert!(player.s_py.x < -0.1, "landing should squash the jelly");

        let pos = player.pos();
        let cell = player.cell();
        for _ in 0..60 {
            player.settle_visuals(1.0 / 60.0);
        }

        assert!(player.s_py.x.abs() < 0.05);
        assert_eq!(player.pos(), pos);
        assert_eq!(player.cell(), cell);
        assert!(!player.is_moving());
    }

    #[test]
    fn slide_reports_every_crossed_cell() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        assert_eq!(player.take_visited(), vec![(2, 1), (3, 1), (4, 1)]);
        assert!(player.is_moving());

        player.update(0.05);
        assert_eq!(player.take_visited(), vec![(5, 1)]);
        assert!(!player.is_moving());
    }

    #[test]
    fn slide_reports_its_graph_transition() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        assert_eq!(player.slide_transition(), None);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        let (from, to, progress) = player
            .slide_transition()
            .expect("a dashing player has a transition");
        assert_eq!((from, to), ((1, 1), (5, 1)));
        assert!((progress - 0.75).abs() < 0.001);

        player.update(1.0);
        assert_eq!(player.slide_transition(), None);
    }

    #[test]
    fn slide_reports_the_wall_it_hit() {
        let grid = corridor();
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.1);
        player.update(1.0);

        assert!(!player.is_moving());
        assert_eq!(player.take_impact(), Some(((6, 1), Direction::Right)));
        assert_eq!(player.take_impact(), None);
    }

    #[test]
    fn blocked_press_turns_the_jelly_onto_the_wall_and_pushes_into_it() {
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Air);
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);

        assert!(!player.is_moving());
        assert_eq!(player.take_impact(), Some(((2, 1), Direction::Right)));
        assert_eq!(player.take_impact(), None);
        assert!(same_dir(player.n, Vec2::new(-1.0, 0.0)));
        assert!(player.s_py.x < 0.0);
        assert!(player.s_px.x > 0.0);
    }

    #[test]
    fn blocked_press_reports_an_impact_that_only_kills_on_an_active_grate_face() {
        use std::collections::HashMap;

        use crate::grates::{GrateFaces, Grates};

        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Air);

        let faces = GrateFaces::empty();
        let mut grates = Grates::new(HashMap::from([((2, 1), faces)]), 1);
        let mut player = Player::new((1, 1), &grid);
        player.press(Direction::Right, &grid);
        assert!(
            !player
                .take_impact()
                .is_some_and(|(wall, dir)| grates.impact(wall, dir, &grid))
        );

        let mut faces = GrateFaces::empty();
        faces.insert(Direction::Left);
        let mut grates = Grates::new(HashMap::from([((2, 1), faces)]), 1);
        let mut player = Player::new((1, 1), &grid);
        player.press(Direction::Right, &grid);
        assert!(
            player
                .take_impact()
                .is_some_and(|(wall, dir)| grates.impact(wall, dir, &grid))
        );
    }

    #[test]
    fn spawn_rests_against_a_real_wall_when_there_is_no_floor() {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(3, 2, CellType::Air);
        grid.set(3, 3, CellType::Air);
        grid.set(3, 4, CellType::Air);

        let player = Player::new((3, 3), &grid);

        // Below is open, so the jelly uses the wall on its left instead.
        assert!(same_dir(player.n, Vec2::new(1.0, 0.0)));
    }

    #[test]
    fn pressing_down_is_allowed_when_spawn_is_not_based_down() {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(3, 1, CellType::Air);
        grid.set(3, 2, CellType::Air);
        grid.set(3, 3, CellType::Air);
        let mut player = Player::new((3, 1), &grid);

        assert!(!same_dir(player.n, Vec2::new(0.0, -1.0)));
        player.press(Direction::Down, &grid);
        assert_eq!(player.dir, Some(Direction::Down));
    }

    #[test]
    fn generated_spawn_can_rest_on_a_left_wall_and_dash_down() {
        use crate::level::Level;

        // Generation tuning changes which exact seed produces this corner shape,
        // so search a small deterministic range instead of pinning one seed.
        let level = (0..10_000u64)
            .map(|seed| Level::generate(seed, 1))
            .find(|level| {
                let player = Player::new(level.spawn, &level.grid);
                same_dir(player.n, Vec2::new(1.0, 0.0))
                    && level.grid.slide_target(level.spawn, Direction::Down) != level.spawn
            })
            .expect("no generated spawn rested on a left wall with a downward slide");
        let mut player = Player::new(level.spawn, &level.grid);

        assert!(same_dir(player.n, Vec2::new(1.0, 0.0)));
        assert_ne!(
            level.grid.slide_target(level.spawn, Direction::Down),
            level.spawn
        );
        player.press(Direction::Down, &level.grid);
        assert_eq!(player.dir, Some(Direction::Down));
    }
}
