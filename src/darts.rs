use std::collections::HashMap;

use crate::grid::{
    CELL_SIZE, CellType, Direction, Grid, TILE_SCALE, TILE_TEXTURE_SIZE, WALL_COLOR,
};
use crate::palette::Hue;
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
/// How long the post-shot jaw-open and muzzle-ring animation plays.
const SINCE_ANIMATION_TIME: f32 = 0.3;
/// Seconds the reference leaves a freshly generated turret in its idle pose.
/// It uses the same value so no level starts with a muzzle ring already firing.
const INITIAL_SINCE: f32 = 9.0;

/// Horizontal repeat of the positional firing-offset pattern.
const PHASE_X_PERIOD: i32 = 20;
/// Vertical repeat of the positional firing-offset pattern.
const PHASE_Y_PERIOD: i32 = 10;

/// The reference muzzle is nine texels from the shooter's centre: one texel
/// into the air tile. The dart keeps the shooter's cell for its first frame so
/// the same offset works for all four firing directions.
const DART_SPAWN_PROGRESS: f32 = 9.0 / TILE_TEXTURE_SIZE;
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
    /// Time since the last shot, driving the jaw reopen and muzzle rings.
    since: f32,
    /// Time until the next shot, wrapping every [`FIRE_INTERVAL`].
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
                        since: INITIAL_SINCE,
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
    /// puffer area, or player body they hit. A freshly fired dart stays at the
    /// muzzle for its first frame instead of jumping down the lane.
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

            turret.since += dt;
            turret.elapsed += dt;
            if turret.elapsed >= FIRE_INTERVAL {
                turret.elapsed -= FIRE_INTERVAL;
                turret.since = 0.0;
                let (dx, dy) = turret.dir.delta();
                let ahead = (cell.0 + dx, cell.1 + dy);
                if dart_passable(grid, puffers, ahead) {
                    fired.push(Dart {
                        cell,
                        progress: DART_SPAWN_PROGRESS,
                        dir: turret.dir,
                    });
                }
            }
        }

        if !can_trigger {
            // Death pause: keep the current darts on screen but freeze them.
            return false;
        }
        // Newly fired darts stay at the muzzle for this frame. Moving them in
        // the same update made the first drawn position jump down the lane.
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
                // A puffer can become blocked while the dart is still in the
                // shooter's cell, past the normal impact point. Clamp instead
                // of stepping backwards; the check below turns it into a burst.
                let step = remaining.min((limit - dart.progress).max(0.0));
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

        survivors.extend(fired);
        self.darts = survivors;
        killed
    }

    /// Takes impact bursts as `(position, spray direction)` pairs. Wall, puffer,
    /// and player impacts all use them; the spray points back down the corridor
    /// the dart came from.
    pub fn take_bursts(&mut self) -> Vec<(Vec2, Vec2)> {
        std::mem::take(&mut self.bursts)
    }

    /// Draws the animated Chomp turrets and darts in flight. `time` drives the
    /// same charge blink the reference uses. Charging turrets also draw a beam
    /// preview along their corridor so off-screen shots are telegraphed.
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, puffers: &Puffers, hue: Hue, time: f32) {
        for (&cell, turret) in &self.turrets {
            draw_turret(d, grid, cell, turret, puffers, hue, time);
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

/// Whether `cell` is open walkable floor (Air or idle Puffer).
///
/// Used for turret frame placement: the frame's outer edge must sit at the
/// tile boundary when a neighbour is walkable, matching the wall border that
/// the neighbouring floor tile already draws against the wall face.
fn is_open(grid: &Grid, cell: (i32, i32)) -> bool {
    grid.cell(cell.0, cell.1)
        .is_some_and(|tile| matches!(tile.kind, CellType::Air | CellType::Puffer))
}

/// Whether `cell` is a solid block (wall, spike, or another dart turret).
/// Grates live on wall cells, so they are covered by `Wall` here.
fn is_solid(grid: &Grid, cell: (i32, i32)) -> bool {
    grid.cell(cell.0, cell.1)
        .is_some_and(|tile| matches!(tile.kind, CellType::Wall | CellType::Spike | CellType::Dart))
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

/// Sides of a right-facing sprite, in screen directions. Local `+y` is the
/// firing direction turned clockwise, so local top is the left-hand neighbour.
fn local_sides(dir: Direction) -> (Direction, Direction) {
    match dir {
        Direction::Right => (Direction::Up, Direction::Down),
        Direction::Down => (Direction::Right, Direction::Left),
        Direction::Left => (Direction::Down, Direction::Up),
        Direction::Up => (Direction::Left, Direction::Right),
    }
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

/// Rotates a right-facing rectangle about the tile centre. The reference draws
/// every turret in local coordinates with `+x` pointing down the firing lane;
/// these bounds are its `setTransform(f.x, f.y, -f.y, f.x, ...)` for whole
/// texels. Widths and heights swap on the quarter turns.
fn rotate_turret_rect(dir: Direction, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    match dir {
        Direction::Right => (x, y, w, h),
        Direction::Down => (16 - y - h, x, h, w),
        Direction::Left => (16 - x - w, 16 - y - h, w, h),
        Direction::Up => (y, 16 - x - w, h, w),
    }
}

/// Draws right-facing rectangles through a turret's direction transform.
struct FacingArt<'a> {
    art: &'a PixelArt,
    renderer: &'a mut dyn Renderer,
    dir: Direction,
}

impl FacingArt<'_> {
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        let (rx, ry, rw, rh) = rotate_turret_rect(self.dir, x, y, w, h);
        self.art.rect(
            self.renderer,
            rx as f32,
            ry as f32,
            rw as f32,
            rh as f32,
            color,
        );
    }

    /// One hollow rectangle of a muzzle ring. The reference grows four rings
    /// from the muzzle over the first 0.16s after a shot.
    fn hollow(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        self.rect(x, y, w, 1, color);
        self.rect(x, y + h - 1, w, 1, color);
        self.rect(x, y, 1, h, color);
        self.rect(x + w - 1, y, 1, h, color);
    }
}

/// The carved mouth/cavity of a dart turret.
///
/// The cavity is centered in the tile (y = 2..13, 12 texels tall), leaving
/// 2 texels on top and bottom so the air-facing wall double outline
/// drawn by [`draw_wall_borders`] runs continuously across the tile. The back
/// keeps the same margin beside solid blocks, where the dart layer supplies
/// the outline itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TurretFrame {
    cavity_x: i32,
    cavity_y: i32,
    cavity_w: i32,
    cavity_h: i32,
}

impl TurretFrame {
    fn around(grid: &Grid, cell: (i32, i32), dir: Direction) -> Self {
        // The back edge gets the same two-texel margin next to any neighbour,
        // whether it is open floor or a solid block such as a wall, grate or
        // spike. Only a missing neighbour outside the grid keeps the old inset.
        let outlined = |d: Direction| {
            let (dx, dy) = d.delta();
            let neighbour = (cell.0 + dx, cell.1 + dy);
            is_open(grid, neighbour) || is_solid(grid, neighbour)
        };

        let cavity_x = if outlined(dir.opposite()) { 2 } else { 3 };
        let cavity_y = 2;
        let cavity_w = 16 - cavity_x;
        let cavity_h = 12;

        Self {
            cavity_x,
            cavity_y,
            cavity_w,
            cavity_h,
        }
    }
}

/// Number of fang rows in the reference's Chomp variant. `extra` is its one
/// extra row of mouth clearance around the loaded dart.
fn chomp_fang_rows(charge: f32, since: f32, extra: i32) -> i32 {
    if charge > 0.0 {
        // Jaws close over the last three steps of the charge.
        3 - (charge * 2.99).floor() as i32
    } else if since < 0.2 {
        4 + extra
    } else {
        3
    }
}

fn draw_turret(
    d: &mut dyn Renderer,
    grid: &Grid,
    cell: (i32, i32),
    turret: &Turret,
    puffers: &Puffers,
    hue: Hue,
    time: f32,
) {
    let charge = ((turret.elapsed - (FIRE_INTERVAL - CHARGE_TIME)) / CHARGE_TIME).clamp(0.0, 1.0);
    let blink = (time * (6.0 + 16.0 * charge)).floor() as i64 % 2 == 1;
    let frame = TurretFrame::around(grid, cell, turret.dir);

    if charge > 0.0 {
        let color = charge_beam_color(hue, time, charge, blink);
        draw_charge_beam(d, grid, puffers, cell, turret.dir, color);
    }

    let art = PixelArt::cell(grid, cell);
    let mut facing = FacingArt {
        art: &art,
        renderer: d,
        dir: turret.dir,
    };

    // Carved fang slit. Air-facing sides keep the continuous two-step wall border
    // drawn by draw_wall_borders in grid.rs. The cavity itself is carved into
    // the masonry and sits cleanly between y = 2..13 without truncating
    // or interrupting any adjacent wall outlines.
    facing.rect(
        frame.cavity_x,
        frame.cavity_y,
        frame.cavity_w,
        frame.cavity_h,
        hue.tint_hazard_gray(30),
    );

    // The backmost row of the drawn turret body uses the dark wall outline.
    // It sits at the cavity edge, inside the margin, so it never paints over
    // the surrounding masonry or the two-step outline when the back faces air.
    facing.rect(
        frame.cavity_x,
        frame.cavity_y,
        1,
        frame.cavity_h,
        hue.tint_wall_outline_inner(),
    );

    // Each side facing a solid block gets its own dark outline, since the
    // two-step wall border is only drawn next to open floor. Air and Puffer
    // neighbours are skipped so this never paints over an existing outline.
    // At the front end, where the dark line meets an air-facing edge, the
    // outermost pixel stays light so the outer outline runs unbroken.
    let (fx, fy) = turret.dir.delta();
    let front_open = is_open(grid, (cell.0 + fx, cell.1 + fy));
    let (top_side, bottom_side) = local_sides(turret.dir);
    for (side, y) in [
        (top_side, frame.cavity_y),
        (bottom_side, frame.cavity_y + frame.cavity_h - 1),
    ] {
        let (dx, dy) = side.delta();
        if is_solid(grid, (cell.0 + dx, cell.1 + dy)) {
            facing.rect(
                frame.cavity_x,
                y,
                frame.cavity_w,
                1,
                hue.tint_wall_outline_inner(),
            );
            if front_open {
                facing.rect(
                    frame.cavity_x + frame.cavity_w - 1,
                    y,
                    1,
                    1,
                    hue.tint_wall_outline(),
                );
            }
        }
    }

    let extra = 1;
    let rows = chomp_fang_rows(charge, turret.since, extra);
    let tooth_color = if charge > 0.0 {
        if charge > 0.7 && blink {
            hue.tint_hazard(6)
        } else {
            hue.tint_hazard(5)
        }
    } else if turret.since < 0.06 {
        hue.tint_hazard(6)
    } else {
        hue.tint_hazard(5)
    };
    let shadow = hue.tint_hazard(3);

    // Three mirrored fangs/ribs. Only the outermost row is a bare tooth tip; the
    // other rows get a darker tooth on either side.
    for k in 0..3 {
        let cx = 5 + 4 * k;
        for r in 0..rows {
            let tip = r == rows - 1;
            let top = frame.cavity_y + r;
            let bottom = frame.cavity_y + frame.cavity_h - 1 - r;
            for y in [top, bottom] {
                facing.rect(cx, y, 1, 1, tooth_color);
                if !tip {
                    facing.rect(cx - 1, y, 1, 1, shadow);
                    facing.rect(cx + 1, y, 1, 1, shadow);
                }
            }
        }
    }

    // A loaded dart pulls back while charging, then slides into the lane after
    // the reload. It only appears once the jaws have closed enough to frame it.
    if rows < 4 && (charge > 0.0 || turret.since > SINCE_ANIMATION_TIME) {
        let p0 = if charge > 0.0 {
            -(3.0 * charge).round() as i32
        } else {
            (-3 + ((turret.since - SINCE_ANIMATION_TIME) * 14.0).floor() as i32).min(0)
        };
        let x = p0 + 8;
        facing.rect(x, 7, 1, 2, hue.tint_hazard(2));
        facing.rect(x + 1, 7, 4, 2, hue.tint_hazard(4));
        facing.rect(x + 5, 7, 2, 2, hue.tint_hazard(6));
        facing.rect(x + 7, 7, 1, 1, hue.tint_hazard(5));
    }

    // The muzzle rings replace the old charge square: four hard-stepped hollow
    // rectangles expand out of the barrel during the first 0.16s after firing.
    if charge == 0.0 {
        if turret.since < 0.04 {
            facing.hollow(16, 7, 2, 2, hue.tint_hazard(6));
        } else if turret.since < 0.08 {
            facing.hollow(16, 6, 4, 4, hue.tint_hazard(6));
        } else if turret.since < 0.12 {
            facing.hollow(17, 5, 6, 6, hue.tint_hazard(5));
        } else if turret.since < 0.16 {
            facing.hollow(18, 4, 8, 8, hue.tint_hazard(4));
        }
    }
}

fn charge_beam_color(hue: Hue, time: f32, charge: f32, blink: bool) -> Color {
    let pulse = 0.85 + 0.15 * (time * 18.0).sin();
    let alpha = ((180.0 + 60.0 * charge) * pulse).round().clamp(0.0, 255.0) as u8;
    let gray: u8 = if blink { 255 } else { 220 };
    hue.tint_alpha(gray, alpha)
}

fn draw_charge_beam(
    d: &mut dyn Renderer,
    grid: &Grid,
    puffers: &Puffers,
    cell: (i32, i32),
    dir: Direction,
    color: Color,
) {
    let (dx, dy) = dir.delta();
    let mut next = (cell.0 + dx, cell.1 + dy);
    let mut tiles = 0i32;
    while tiles < MAX_FREE_TILES && dart_passable(grid, puffers, next) {
        tiles += 1;
        next = (next.0 + dx, next.1 + dy);
    }
    if tiles <= 0 {
        return;
    }

    let center = grid.cell_center(cell);
    let vector = dir_vector(dir);
    let start = Vec2::new(center.x + vector.x * CELL_SIZE * 0.5, center.y + vector.y * CELL_SIZE * 0.5);
    let length = tiles as f32 * CELL_SIZE;
    let thickness = TILE_SCALE;

    match dir {
        Direction::Left | Direction::Right => {
            let x = if vector.x > 0.0 { start.x } else { start.x - length };
            let y = (start.y - thickness * 0.5).round();
            d.rect(x.round(), y, length.round(), thickness, color);
        }
        Direction::Up | Direction::Down => {
            let y = if vector.y > 0.0 { start.y } else { start.y - length };
            let x = (start.x - thickness * 0.5).round();
            d.rect(x, y.round(), thickness, length.round(), color);
        }
    }
}

fn draw_dart(d: &mut dyn Renderer, grid: &Grid, dart: &Dart, hue: Hue) {
    let art = PixelArt::cell(grid, dart.cell);
    let mut facing = FacingArt {
        art: &art,
        renderer: d,
        dir: dart.dir,
    };
    // Advance along the right-facing tile's local +x only. `FacingArt` then
    // rotates that offset into the firing direction; shifting both cx and cy
    // here would rotate the offset a second time and draw the dart sideways.
    let cx = (8.0 + dart.progress * TILE_TEXTURE_SIZE).round() as i32;
    let cy = 8;

    // No dark outline box: just the dart body, bright tip, and stone flanges.
    facing.rect(cx - 4, cy - 1, 6, 2, hue.tint_hazard(4));
    facing.rect(cx + 2, cy - 1, 2, 2, hue.tint_hazard(6));
    facing.rect(cx - 5, cy - 2, 2, 1, WALL_COLOR);
    facing.rect(cx - 5, cy + 1, 2, 1, WALL_COLOR);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        // A 20x1 open corridor. Cell (0, 0) has a deterministic phase of zero,
        // which keeps the timing tests simple.
        Grid::filled(20, 1, CellType::Air, Vec2::new(0.0, 0.0))
    }

    #[derive(Default)]
    struct RectRecorder {
        rects: Vec<(f32, f32, f32, f32, Color)>,
    }

    impl Renderer for RectRecorder {
        fn clear(&mut self, _color: Color) {}

        fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color) {
            self.rects.push((x, y, width, height, color));
        }

        fn text(&mut self, _text: &str, _x: f32, _y: f32, _size: i32, _color: Color) {}

        fn measure_text(&self, _text: &str, _size: i32) -> i32 {
            0
        }

        fn world(
            &mut self,
            _camera: crate::render::Camera,
            draw: &mut dyn FnMut(&mut dyn Renderer),
        ) {
            draw(self);
        }
    }

    fn color_at(rects: &[(f32, f32, f32, f32, Color)], x: f32, y: f32) -> Option<Color> {
        rects.iter().rev().find_map(|(rx, ry, rw, rh, color)| {
            (x >= *rx && x < *rx + *rw && y >= *ry && y < *ry + *rh).then_some(*color)
        })
    }

    #[test]
    fn turret_rotation_turns_the_right_facing_silhouette() {
        // One fang texel, three quarters clockwise from the right-facing pose.
        assert_eq!(
            rotate_turret_rect(Direction::Right, 6, 3, 1, 1),
            (6, 3, 1, 1)
        );
        assert_eq!(
            rotate_turret_rect(Direction::Down, 6, 3, 1, 1),
            (12, 6, 1, 1)
        );
        assert_eq!(
            rotate_turret_rect(Direction::Left, 6, 3, 1, 1),
            (9, 12, 1, 1)
        );
        assert_eq!(rotate_turret_rect(Direction::Up, 6, 3, 1, 1), (3, 9, 1, 1));

        // The outer wall step around the slit, open on the firing side.
        assert_eq!(
            rotate_turret_rect(Direction::Right, 3, 1, 13, 14),
            (3, 1, 13, 14)
        );
        assert_eq!(
            rotate_turret_rect(Direction::Down, 3, 1, 13, 14),
            (1, 3, 14, 13)
        );
        assert_eq!(
            rotate_turret_rect(Direction::Left, 3, 1, 13, 14),
            (0, 1, 13, 14)
        );
        assert_eq!(
            rotate_turret_rect(Direction::Up, 3, 1, 13, 14),
            (1, 0, 14, 13)
        );
    }

    #[test]
    fn turret_slit_has_an_open_front() {
        // The cavity reaches the firing edge in every direction, so the gaps
        // between fangs stay cavity-coloured instead of showing a wall step.
        let open = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        for dir in Direction::ALL {
            let frame = TurretFrame::around(&open, (1, 1), dir);
            let (x, y, w, h) = rotate_turret_rect(
                dir,
                frame.cavity_x,
                frame.cavity_y,
                frame.cavity_w,
                frame.cavity_h,
            );
            match dir {
                Direction::Right => assert_eq!(x + w, 16),
                Direction::Left => assert_eq!(x, 0),
                Direction::Down => assert_eq!(y + h, 16),
                Direction::Up => assert_eq!(y, 0),
            }
        }
    }

    #[test]
    fn turret_outline_joins_air_and_solid_neighbours() {
        // AIR | AIR | AIR
        // AIR | SHOOTER | WALL
        // WALL| WALL | WALL
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        for (x, y) in [(0, 0), (1, 0), (2, 0), (0, 1)] {
            grid.set(x, y, CellType::Air);
        }
        grid.set(1, 1, CellType::Dart);

        let frame = TurretFrame::around(&grid, (1, 1), Direction::Up);

        // The back neighbour below is solid, but it gets the same two-texel
        // margin as an air neighbour so the dark back row fits.
        let (x, y, w, h) = rotate_turret_rect(
            Direction::Up,
            frame.cavity_x,
            frame.cavity_y,
            frame.cavity_w,
            frame.cavity_h,
        );
        // On the left (screen x=0..1), 2 texels remain for the double outline.
        assert_eq!(x, 2);
        assert_eq!(w, 12);
        // Front is open to fire along the corridor (y=0).
        assert_eq!(y, 0);
        assert_eq!(h, 14);
    }

    #[test]
    fn turret_back_row_is_dark_beside_a_solid_block() {
        let grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        let darts = Darts::new(HashMap::from([((1, 1), Direction::Right)]));
        let hue = Hue::from_degrees(179.0);
        let mut recorder = RectRecorder::default();
        let puffers = Puffers::new(&grid, 0);
        darts.draw(&mut recorder, &grid, &puffers, hue, INITIAL_SINCE);

        let left = CELL_SIZE;
        let texel = |n: f32| left + (n + 0.5) * TILE_SCALE;
        // The back neighbour is solid, so the cavity starts at texel 2. Its
        // first row is the dark wall outline; the next row is the gray cavity.
        assert_eq!(
            color_at(&recorder.rects, texel(2.0), texel(8.0)),
            Some(hue.tint_wall_outline_inner())
        );
        assert_eq!(
            color_at(&recorder.rects, texel(3.0), texel(8.0)),
            Some(hue.tint_hazard_gray(30))
        );
        // Nothing is drawn over the surrounding wall margin (texels 0 and 1).
        assert_eq!(color_at(&recorder.rects, texel(0.0), texel(8.0)), None);
        assert_eq!(color_at(&recorder.rects, texel(1.0), texel(8.0)), None);
    }

    #[test]
    fn turret_side_outline_is_dark_beside_solid_neighbours_only() {
        let hue = Hue::from_degrees(179.0);
        let left = CELL_SIZE;
        let texel = |n: f32| left + (n + 0.5) * TILE_SCALE;

        // All-solid neighbourhood: both side edges of the cavity get the dark
        // outline, independently of each other.
        let solid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        let darts = Darts::new(HashMap::from([((1, 1), Direction::Right)]));
        let mut recorder = RectRecorder::default();
        let puffers = Puffers::new(&solid, 0);
        darts.draw(&mut recorder, &solid, &puffers, hue, INITIAL_SINCE);
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(2.0)),
            Some(hue.tint_wall_outline_inner())
        );
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(13.0)),
            Some(hue.tint_wall_outline_inner())
        );

        // With air in front, the frontmost pixel of each dark side line stays
        // light so the outer outline continues across the corner.
        let mut front_air = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        front_air.set(2, 1, CellType::Air);
        let darts = Darts::new(HashMap::from([((1, 1), Direction::Right)]));
        let mut recorder = RectRecorder::default();
        let puffers = Puffers::new(&front_air, 0);
        darts.draw(&mut recorder, &front_air, &puffers, hue, INITIAL_SINCE);
        assert_eq!(
            color_at(&recorder.rects, texel(15.0), texel(2.0)),
            Some(hue.tint_wall_outline())
        );
        assert_eq!(
            color_at(&recorder.rects, texel(15.0), texel(13.0)),
            Some(hue.tint_wall_outline())
        );
        // The rest of the same line stays dark.
        assert_eq!(
            color_at(&recorder.rects, texel(14.0), texel(2.0)),
            Some(hue.tint_wall_outline_inner())
        );

        // Open floor on both sides: grid.rs owns the outline, so the turret
        // leaves its cavity edges gray.
        let mut open = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        open.set(1, 0, CellType::Air);
        open.set(1, 2, CellType::Air);
        let darts = Darts::new(HashMap::from([((1, 1), Direction::Right)]));
        let mut recorder = RectRecorder::default();
        let puffers = Puffers::new(&open, 0);
        darts.draw(&mut recorder, &open, &puffers, hue, INITIAL_SINCE);
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(2.0)),
            Some(hue.tint_hazard_gray(30))
        );
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(13.0)),
            Some(hue.tint_hazard_gray(30))
        );
    }

    #[test]
    fn chomp_jaws_close_on_charge_and_reopen_after_the_shot() {
        let extra = 1;
        assert_eq!(chomp_fang_rows(0.0, INITIAL_SINCE, extra), 3);
        assert_eq!(chomp_fang_rows(0.2, 0.0, extra), 3);
        assert_eq!(chomp_fang_rows(0.9, 0.0, extra), 1);
        assert_eq!(chomp_fang_rows(0.0, 0.1, extra), 5);
        assert_eq!(chomp_fang_rows(0.0, 0.25, extra), 3);
    }

    #[test]
    fn firing_starts_the_post_shot_animation_clock() {
        let grid = grid();
        let mut darts = Darts::new(HashMap::from([((0, 0), Direction::Right)]));
        let away = Vec2::new(-1000.0, -1000.0);
        let puffers = Puffers::new(&grid, 0);

        assert_eq!(darts.turrets[&(0, 0)].since, INITIAL_SINCE);
        darts.update(FIRE_INTERVAL, away, &grid, &puffers, true);
        assert_eq!(darts.turrets[&(0, 0)].since, 0.0);
        darts.update(0.1, away, &grid, &puffers, true);
        assert!((darts.turrets[&(0, 0)].since - 0.1).abs() < 1e-6);
    }

    #[test]
    fn dart_matches_player_speed() {
        assert_eq!(DART_SPEED, CELLS_PER_SECOND);
    }

    #[test]
    fn a_new_dart_waits_at_the_muzzle_for_one_frame() {
        let grid = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        let away = Vec2::new(-1000.0, -1000.0);

        for dir in Direction::ALL {
            let mut darts = Darts::new(HashMap::from([((1, 1), dir)]));
            darts.update(FIRE_INTERVAL, away, &grid, &Puffers::new(&grid, 0), true);

            let dart = &darts.darts[0];
            let centre = grid.cell_center((1, 1));
            let vector = dir_vector(dir);
            assert_eq!(dart.cell, (1, 1));
            assert_eq!(dart.progress, DART_SPAWN_PROGRESS);

            // Nine texels from the shooter centre: one texel into the air tile.
            let pos = dart_position(&grid, dart);
            assert_eq!(pos.x, centre.x + vector.x * DART_SPAWN_PROGRESS * CELL_SIZE);
            assert_eq!(pos.y, centre.y + vector.y * DART_SPAWN_PROGRESS * CELL_SIZE);
        }
    }

    #[test]
    fn darts_are_drawn_along_their_firing_direction() {
        let grid = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        let hue = Hue::from_degrees(179.0);

        for dir in Direction::ALL {
            let dart = Dart {
                cell: (1, 1),
                progress: DART_SPAWN_PROGRESS,
                dir,
            };
            let mut recorder = RectRecorder::default();
            draw_dart(&mut recorder, &grid, &dart, hue);

            let tip = recorder
                .rects
                .iter()
                .find(|(_, _, _, _, color)| *color == hue.tint_hazard(6))
                .expect("dart tip is drawn");
            let actual = Vec2::new(tip.0 + tip.2 * 0.5, tip.1 + tip.3 * 0.5);
            let centre = dart_position(&grid, &dart);
            let vector = dir_vector(dir);
            // The bright tip is a two-texel rect starting one texel ahead of
            // the dart centre, so its midpoint is three texels ahead.
            let tip_center = DART_TIP_TEXELS + 1.0;
            let expected = Vec2::new(
                centre.x + vector.x * tip_center * TILE_SCALE,
                centre.y + vector.y * tip_center * TILE_SCALE,
            );

            assert_eq!(actual.x, expected.x, "{dir:?} dart tip x");
            assert_eq!(actual.y, expected.y, "{dir:?} dart tip y");
        }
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
        let away = Vec2::new(-1000.0, -1000.0);
        let puffers = Puffers::new(&grid, 0);
        darts.update(FIRE_INTERVAL, away, &grid, &puffers, true);
        darts.update(0.5, away, &grid, &puffers, true);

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
        darts.update(FIRE_INTERVAL, away, &grid, &puffers, true);
        darts.update(0.5, away, &grid, &puffers, true);

        assert!(!darts.bursts.is_empty());
        assert!(darts.darts.is_empty());
    }

    #[test]
    fn dart_kills_the_player_in_its_path() {
        let grid = grid();
        let mut darts = Darts::new(HashMap::from([((0, 0), Direction::Right)]));

        // After firing, the dart's segment passes through the player at x=3.
        let player = grid.cell_center((3, 0));
        let away = Vec2::new(-1000.0, -1000.0);
        let puffers = Puffers::new(&grid, 0);
        darts.update(FIRE_INTERVAL, away, &grid, &puffers, true);
        let killed = darts.update(0.3, player, &grid, &puffers, true);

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
