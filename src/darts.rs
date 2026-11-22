use std::collections::HashMap;

use crate::grid::{CELL_SIZE, CellType, Direction, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Hue, PALETTE};
use crate::player::CELLS_PER_SECOND;
use crate::puffer::Puffers;
#[cfg(test)]
use crate::render::Rect;
use crate::render::{Color, Renderer, Vec2};

/// Seconds between shots from one turret.
pub const FIRE_INTERVAL: f32 = 3.0;
/// Seconds a turret glows before releasing a dart.
pub const CHARGE_TIME: f32 = 0.5;
/// Dart speed in cells per second. Matching the player means a dashing player
/// can never close the gap on a dart already in flight.
pub const DART_SPEED: f32 = CELLS_PER_SECOND;
/// Longest corridor a turret may watch. At 30 cells/s the player crosses it in
/// one second, comfortably inside half of [`FIRE_INTERVAL`].
pub const MAX_FREE_TILES: i32 = 30;
/// Minimum open tiles in front of a turret. One would leave the dart appearing
/// on top of the player with no room to read its direction.
pub const MIN_FREE_TILES: i32 = 2;

/// Horizontal repeat of the positional firing-offset pattern.
const PHASE_X_PERIOD: i32 = 20;
/// Vertical repeat of the positional firing-offset pattern.
const PHASE_Y_PERIOD: i32 = 10;

/// How far the drawn tip reaches past the dart's centre, in texture texels.
const DART_TIP_TEXELS: f32 = 2.0;
/// Centre-to-centre travel fraction at which the tip touches a blocking tile.
/// Stopping here keeps the whole dart inside the air cell instead of letting it
/// sink halfway into the wall.
const IMPACT_PROGRESS: f32 = 0.5 - DART_TIP_TEXELS / TILE_TEXTURE_SIZE;

/// Dart turrets, the darts they have fired, and their impact bursts.
pub struct Darts {
    turrets: HashMap<(i32, i32), Turret>,
    darts: Vec<Dart>,
    bursts: Vec<(Vec2, Vec2)>,
}

struct Turret {
    dir: Direction,
    elapsed: f32,
}

struct Dart {
    /// Cell the dart currently occupies.
    cell: (i32, i32),
    /// Fraction of the way from this cell's centre to the next one.
    progress: f32,
    dir: Direction,
}

impl Darts {
    /// Builds the turret layer from `(cell, firing direction)` placements.
    pub fn new(placements: HashMap<(i32, i32), Direction>) -> Self {
        let turrets = placements
            .into_iter()
            .map(|(cell, dir)| {
                (
                    cell,
                    Turret {
                        dir,
                        elapsed: phase_at(cell),
                    },
                )
            })
            .collect();

        Self {
            turrets,
            darts: Vec::new(),
            bursts: Vec::new(),
        }
    }

    /// Advances turrets and darts. Returns `true` on the frame a dart catches
    /// the player.
    ///
    /// Turrets charge for [`CHARGE_TIME`] and then fire once every
    /// [`FIRE_INTERVAL`]. Their clock comes from their world position and keeps
    /// running even while they are off screen. Darts fly in a straight line at
    /// [`DART_SPEED`] and are destroyed by the first non-air tile, expanded
    /// puffer area, or player body they hit.
    pub fn update(
        &mut self,
        dt: f32,
        player_pos: Vec2,
        grid: &Grid,
        puffers: &Puffers,
        can_trigger: bool,
    ) -> bool {
        let mut fired = Vec::new();
        for (&cell, turret) in &mut self.turrets {
            if !can_trigger {
                continue;
            }

            turret.elapsed += dt;
            if turret.elapsed >= FIRE_INTERVAL {
                turret.elapsed -= FIRE_INTERVAL;
                let (dx, dy) = turret.dir.delta();
                let ahead = (cell.0 + dx, cell.1 + dy);
                if dart_passable(grid, puffers, ahead) {
                    fired.push(Dart {
                        cell: ahead,
                        progress: 0.0,
                        dir: turret.dir,
                    });
                }
            }
        }

        if !can_trigger {
            // Death pause: keep the current darts on screen but freeze them.
            return false;
        }
        self.darts.extend(fired);

        let mut survivors = Vec::new();
        let mut killed = false;

        for mut dart in self.darts.drain(..) {
            let before = dart_position(grid, &dart);
            let mut remaining = DART_SPEED * dt;
            let mut impact = None;

            while remaining > 0.0 {
                let (dx, dy) = dart.dir.delta();
                let next = (dart.cell.0 + dx, dart.cell.1 + dy);
                let blocked = !dart_passable(grid, puffers, next);
                let limit = if blocked { IMPACT_PROGRESS } else { 1.0 };
                let step = remaining.min(limit - dart.progress);
                dart.progress += step;
                remaining -= step;

                if dart.progress >= limit {
                    if blocked {
                        // Queue the burst at the wall face; the dart itself has
                        // already stopped a couple of texels short of it.
                        let center = grid.cell_center(dart.cell);
                        let vector = dir_vector(dart.dir);
                        impact = Some(Vec2::new(
                            center.x + vector.x * CELL_SIZE * 0.5,
                            center.y + vector.y * CELL_SIZE * 0.5,
                        ));
                        break;
                    }
                    dart.cell = next;
                    dart.progress = 0.0;
                }
            }

            let after = impact.unwrap_or_else(|| dart_position(grid, &dart));
            if segment_distance(before, after, player_pos) <= CELL_SIZE * 0.4 {
                // A body hit stops the dart just like a wall: no survivor, and
                // a backward cone burst at the contact point.
                killed = true;
                impact = Some(player_pos);
            }

            if let Some(point) = impact {
                let vector = dir_vector(dart.dir);
                self.bursts.push((point, Vec2::new(-vector.x, -vector.y)));
            } else {
                survivors.push(dart);
            }
        }

        self.darts = survivors;
        killed
    }

    /// Takes impact bursts as `(position, spray direction)` pairs. Wall, puffer,
    /// and player impacts all use them; the spray points back down the corridor
    /// the dart came from.
    pub fn take_bursts(&mut self) -> Vec<(Vec2, Vec2)> {
        std::mem::take(&mut self.bursts)
    }

    /// Draws turret sockets, charge glows, and darts in flight.
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, hue: Hue) {
        for (&cell, turret) in &self.turrets {
            draw_turret(d, grid, cell, turret, hue);
        }
        for dart in &self.darts {
            draw_dart(d, grid, dart, hue);
        }
    }

    #[cfg(test)]
    pub fn placements(&self) -> impl Iterator<Item = ((i32, i32), Direction)> + '_ {
        self.turrets
            .iter()
            .map(|(&cell, turret)| (cell, turret.dir))
    }
}

/// Firing offset from a turret's absolute grid coordinates.
///
/// The modulo pattern repeats every 20x10 cells, giving nearby turrets a
/// different clock without any random state. It never reaches a full interval,
/// so every turret still fires within [`FIRE_INTERVAL`] of level start.
fn phase_at(cell: (i32, i32)) -> f32 {
    let offset = cell.0.rem_euclid(PHASE_X_PERIOD) + cell.1.rem_euclid(PHASE_Y_PERIOD);
    offset as f32 / (PHASE_X_PERIOD + PHASE_Y_PERIOD) as f32 * FIRE_INTERVAL
}

fn is_air(grid: &Grid, cell: (i32, i32)) -> bool {
    grid.cell(cell.0, cell.1)
        .is_some_and(|tile| tile.kind == CellType::Air)
}

/// Whether a dart may occupy `cell`. An expanded puffer's 3x3 area behaves like
/// a solid tile for projectiles even though the grid cells underneath are air.
fn dart_passable(grid: &Grid, puffers: &Puffers, cell: (i32, i32)) -> bool {
    is_air(grid, cell) && !puffers.blocks_projectile(cell)
}

fn dir_vector(dir: Direction) -> Vec2 {
    let (dx, dy) = dir.delta();
    Vec2::new(dx as f32, dy as f32)
}

/// Centre of a dart, in world pixels.
fn dart_position(grid: &Grid, dart: &Dart) -> Vec2 {
    let center = grid.cell_center(dart.cell);
    let vector = dir_vector(dart.dir);
    Vec2::new(
        center.x + vector.x * dart.progress * CELL_SIZE,
        center.y + vector.y * dart.progress * CELL_SIZE,
    )
}

/// Shortest distance from `point` to the segment `a`..`b`. Using the whole
/// travelled segment stops a fast dart tunnelling past the player in one frame.
fn segment_distance(a: Vec2, b: Vec2, point: Vec2) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let length_squared = abx * abx + aby * aby;
    let t = if length_squared <= 0.0 {
        0.0
    } else {
        ((point.x - a.x) * abx + (point.y - a.y) * aby) / length_squared
    }
    .clamp(0.0, 1.0);
    let dx = point.x - (a.x + abx * t);
    let dy = point.y - (a.y + aby * t);
    (dx * dx + dy * dy).sqrt()
}

/// 16x16 texel art anchored at a cell's top-left corner.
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

fn draw_turret(d: &mut dyn Renderer, grid: &Grid, cell: (i32, i32), turret: &Turret, hue: Hue) {
    let art = PixelArt::cell(grid, cell);
    let outline = hue.tint(PALETTE.dart_outline);
    let body = hue.tint(PALETTE.dart_body);
    let barrel = hue.tint(PALETTE.dart_barrel);
    let charge = hue.tint(PALETTE.dart_charge);

    // Socket: a dark frame with a lit centre reads as a fixture in the wall.
    art.rect(d, 2.0, 2.0, 12.0, 12.0, outline);
    art.rect(d, 3.0, 3.0, 10.0, 10.0, body);
    art.rect(d, 6.0, 6.0, 4.0, 4.0, body);

    // The core is drawn before the barrel so the muzzle keeps its outline on
    // the inward edge instead of being swallowed by the body square.
    let (bx, by, bw, bh) = match turret.dir {
        Direction::Up => (6.0, 2.0, 4.0, 6.0),
        Direction::Down => (6.0, 8.0, 4.0, 6.0),
        Direction::Left => (2.0, 6.0, 6.0, 4.0),
        Direction::Right => (8.0, 6.0, 6.0, 4.0),
    };
    art.rect(d, bx, by, bw, bh, outline);

    // The inner rect is the muzzle opening. The charge is clamped inside it so
    // the growing square never spills over the surrounding outline.
    let (hx, hy, hw, hh) = match turret.dir {
        Direction::Up => (7.0, 3.0, 2.0, 4.0),
        Direction::Down => (7.0, 9.0, 2.0, 4.0),
        Direction::Left => (3.0, 7.0, 4.0, 2.0),
        Direction::Right => (9.0, 7.0, 4.0, 2.0),
    };
    art.rect(d, hx, hy, hw, hh, barrel);

    // The last half-second before a shot is the visible tell. It grows from a
    // one-texel dot to fill the narrow side of the opening.
    let glow = ((turret.elapsed - (FIRE_INTERVAL - CHARGE_TIME)) / CHARGE_TIME).clamp(0.0, 1.0);
    if glow > 0.0 {
        let size = 1.0 + glow.round();
        let (mx, my) = match turret.dir {
            Direction::Up => (hx + (hw - size) * 0.5, hy),
            Direction::Down => (hx + (hw - size) * 0.5, hy + hh - size),
            Direction::Left => (hx, hy + (hh - size) * 0.5),
            Direction::Right => (hx + hw - size, hy + (hh - size) * 0.5),
        };
        art.rect(d, mx, my, size, size, charge);
    }
}

fn draw_dart(d: &mut dyn Renderer, grid: &Grid, dart: &Dart, hue: Hue) {
    let art = PixelArt::cell(grid, dart.cell);
    let vector = dir_vector(dart.dir);
    let cx = 8.0 + vector.x * dart.progress * TILE_TEXTURE_SIZE;
    let cy = 8.0 + vector.y * dart.progress * TILE_TEXTURE_SIZE;

    let (bx, by, bw, bh) = match dart.dir {
        Direction::Up | Direction::Down => (cx - 1.0, cy - 2.0, 2.0, 4.0),
        Direction::Left | Direction::Right => (cx - 2.0, cy - 1.0, 4.0, 2.0),
    };
    art.rect(d, bx, by, bw, bh, hue.tint(PALETTE.dart_body));

    let (tx, ty, tw, th) = match dart.dir {
        Direction::Up => (cx - 1.0, cy - 2.0, 2.0, 1.0),
        Direction::Down => (cx - 1.0, cy + 1.0, 2.0, 1.0),
        Direction::Left => (cx - 2.0, cy - 1.0, 1.0, 2.0),
        Direction::Right => (cx + 1.0, cy - 1.0, 1.0, 2.0),
    };
    art.rect(d, tx, ty, tw, th, hue.tint(PALETTE.dart_charge));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        // A 20x1 open corridor. Cell (0, 0) has a deterministic phase of zero,
        // which keeps the timing tests simple.
        Grid::filled(20, 1, CellType::Air, Vec2::new(0.0, 0.0))
    }

    #[test]
    fn dart_matches_player_speed() {
        assert_eq!(DART_SPEED, CELLS_PER_SECOND);
    }

    #[test]
    fn longest_corridor_is_shorter_than_half_the_fire_interval() {
        // The player moves 30 cells/s, so 30 cells take one second. A turret
        // must never be able to fire twice while the player crosses its lane.
        assert!(MAX_FREE_TILES as f32 / 30.0 <= FIRE_INTERVAL * 0.5);
    }

    #[test]
    fn dart_is_destroyed_at_the_first_non_air_tile() {
        let mut grid = grid();
        grid.set(5, 0, CellType::Wall);
        let mut darts = Darts::new(HashMap::from([((0, 0), Direction::Right)]));

        // The turret fires after its interval; the dart then reaches the wall
        // at x=5 shortly afterwards.
        darts.update(
            FIRE_INTERVAL + 0.5,
            Vec2::new(-1000.0, -1000.0),
            &grid,
            &Puffers::new(&grid, 0),
            true,
        );

        assert!(!darts.bursts.is_empty());
        assert!(
            darts
                .bursts
                .iter()
                .all(|&(_, spray)| spray.x < 0.0 && spray.y == 0.0),
            "impact spray should point back down the corridor"
        );
        assert!(darts.darts.is_empty());
    }

    #[test]
    fn dart_is_destroyed_by_an_expanded_puffer_area() {
        let mut grid = Grid::filled(20, 3, CellType::Air, Vec2::new(0.0, 0.0));
        grid.set(5, 1, CellType::Puffer);
        let mut puffers = Puffers::new(&grid, 0);
        let view = Rect::new(-100.0, -100.0, 1000.0, 1000.0);
        let away = Vec2::new(-1000.0, -1000.0);

        for _ in 0..300 {
            puffers.update(1.0 / 60.0, (100, 100), &grid, true, view);
            if puffers.blocks_projectile((4, 1)) {
                break;
            }
        }
        assert!(puffers.blocks_projectile((4, 1)));

        let mut darts = Darts::new(HashMap::from([((0, 1), Direction::Right)]));
        darts.update(FIRE_INTERVAL + 0.5, away, &grid, &puffers, true);

        assert!(!darts.bursts.is_empty());
        assert!(darts.darts.is_empty());
    }

    #[test]
    fn dart_kills_the_player_in_its_path() {
        let grid = grid();
        let mut darts = Darts::new(HashMap::from([((0, 0), Direction::Right)]));

        // After firing, the dart's segment passes through the player at x=3.
        let player = grid.cell_center((3, 0));
        let killed = darts.update(
            FIRE_INTERVAL + 0.3,
            player,
            &grid,
            &Puffers::new(&grid, 0),
            true,
        );

        assert!(killed);
        assert!(darts.darts.is_empty(), "the dart should stop on the player");
        assert_eq!(darts.bursts.len(), 1);
        assert!(
            darts
                .bursts
                .iter()
                .all(|&(_, spray)| spray.x < 0.0 && spray.y == 0.0),
            "player impact should spray back down the corridor"
        );
    }

    #[test]
    fn turret_charges_before_firing() {
        let grid = grid();
        let mut darts = Darts::new(HashMap::from([((0, 0), Direction::Right)]));
        let away = Vec2::new(-1000.0, -1000.0);

        // The charge window opens one charge-time before the shot.
        darts.update(
            FIRE_INTERVAL - CHARGE_TIME,
            away,
            &grid,
            &Puffers::new(&grid, 0),
            true,
        );
        assert!(darts.darts.is_empty());
        darts.update(CHARGE_TIME, away, &grid, &Puffers::new(&grid, 0), true);
        assert_eq!(darts.darts.len(), 1);
    }

    #[test]
    fn firing_phase_comes_from_absolute_world_position() {
        // Nearby cells get different offsets; the pattern repeats every 20x10
        // cells so turrets stay deterministic without random state.
        assert_ne!(phase_at((0, 0)), phase_at((1, 0)));
        assert_eq!(phase_at((0, 0)), phase_at((20, 10)));
        assert!(phase_at((0, 0)) >= 0.0);
        assert!(phase_at((19, 9)) < FIRE_INTERVAL);
    }

    #[test]
    fn turrets_fire_regardless_of_the_camera() {
        // The clock comes from world position, not view culling. A fresh turret
        // offset only by its position still reaches its first shot on schedule.
        let grid = grid();
        let mut darts = Darts::new(HashMap::from([((1, 0), Direction::Right)]));
        let away = Vec2::new(-1000.0, -1000.0);

        for _ in 0..40 {
            darts.update(0.1, away, &grid, &Puffers::new(&grid, 0), true);
        }

        // It fired and either is still flying or already hit the corridor end.
        assert!(!darts.darts.is_empty() || !darts.bursts.is_empty());
    }
}
