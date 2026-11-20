use std::collections::HashMap;

use raylib::prelude::*;

use crate::grid::{CELL_SIZE, CellType, Direction, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Gray, Hue, PALETTE};

/// A grate panel covers roughly one third of the wall cell, measured inward
/// from the active face. Art is authored in the same 16x16 texel space as the
/// other tiles.
const GRATE_DEPTH_TEXELS: f32 = 6.0;

/// Bars are two texels wide with a two texel gap. The pattern is anchored to
/// world texels so it continues across adjacent wall cells instead of
/// restarting in every cell.
const GRATE_PATTERN_PERIOD: i32 = 4;
const GRATE_PATTERN_OFFSET: i32 = 1;

/// How far the base lip sits in front of the wall, so there is a dark recess
/// between the lip and the back of the housing.
const GRATE_BASE_LIFT_TEXELS: i32 = 1;

/// Whether texel `u` along a grate face belongs to a vertical bar.
///
/// The coordinate is anchored to the cell's position in the world, so the
/// cadence continues across neighbouring wall cells.
fn bar_at(dir: Direction, cell: (i32, i32), u: i32) -> bool {
    let along = match dir {
        Direction::Up | Direction::Down => cell.0 * TILE_TEXTURE_SIZE as i32,
        Direction::Left | Direction::Right => cell.1 * TILE_TEXTURE_SIZE as i32,
    };
    matches!(
        (along + u - GRATE_PATTERN_OFFSET).rem_euclid(GRATE_PATTERN_PERIOD),
        0 | 1
    )
}

/// Brightness of one texel on a grate face, or `None` for the dark gaps.
///
/// `v` is the distance inward from the opening, so `v == 0` is the tip of a
/// vertical bar. The tip gets the shadow shade, giving the bars a vertical
/// highlight instead of a second shaded column. The horizontal lip is shaded
/// on its upper edge, so it reads as catching light from below.
fn grate_texel_gray(
    dir: Direction,
    cell: (i32, i32),
    u: i32,
    v: i32,
    base_top: i32,
    base_bottom: i32,
) -> Option<Gray> {
    if v == base_top {
        Some(PALETTE.grate_shadow)
    } else if v == base_bottom {
        Some(PALETTE.grate_light)
    } else if bar_at(dir, cell, u) {
        if v == 0 {
            Some(PALETTE.grate_shadow)
        } else {
            Some(PALETTE.grate_light)
        }
    } else {
        None
    }
}

/// Directional grates mounted on solid wall cells.
///
/// Each active face is permanently deadly: a player who slams into that face
/// dies immediately. There is no warning and no cooldown. Lethal impacts are
/// queued as burst positions for the shared effects layer.
pub struct Grates {
    traps: HashMap<(i32, i32), Grate>,
    bursts: Vec<Vector2>,
}

struct Grate {
    faces: GrateFaces,
}

/// A bitmask of active grate faces. A face points outward from the wall cell
/// toward the walkable cell the player approaches from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GrateFaces(u8);

impl GrateFaces {
    pub fn empty() -> Self {
        Self(0)
    }

    pub fn insert(&mut self, dir: Direction) {
        self.0 |= 1 << face_bit(dir);
    }

    pub fn contains(self, dir: Direction) -> bool {
        self.0 & (1 << face_bit(dir)) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = Direction> {
        Direction::ALL
            .into_iter()
            .filter(move |&dir| self.contains(dir))
    }
}

fn face_bit(dir: Direction) -> u8 {
    match dir {
        Direction::Up => 0,
        Direction::Right => 1,
        Direction::Down => 2,
        Direction::Left => 3,
    }
}

impl Grates {
    /// Builds the hazard layer from wall-cell placements.
    ///
    /// `seed` is kept for compatibility with level generation but grates have
    /// no randomised state of their own.
    pub fn new(placements: HashMap<(i32, i32), GrateFaces>, _seed: u64) -> Self {
        let traps = placements
            .into_iter()
            .filter(|(_, faces)| !faces.is_empty())
            .map(|(cell, faces)| (cell, Grate { faces }))
            .collect();

        Self {
            traps,
            bursts: Vec::new(),
        }
    }

    /// Whether a slide ending at `target` in `dir` would slam into an active
    /// grate face.
    pub fn blocks(&self, target: (i32, i32), dir: Direction) -> bool {
        let (dx, dy) = dir.delta();
        let wall = (target.0 + dx, target.1 + dy);
        self.is_fatal(wall, dir.opposite())
    }

    /// Whether `impact_face` of `wall` is an active grate face.
    pub fn is_fatal(&self, wall: (i32, i32), impact_face: Direction) -> bool {
        self.traps
            .get(&wall)
            .is_some_and(|grate| grate.faces.contains(impact_face))
    }

    fn has_face(&self, wall: (i32, i32), face: Direction) -> bool {
        self.is_fatal(wall, face)
    }

    /// Resolves a player impact. Returns `true` and queues the shared burst
    /// when the impact face is active.
    pub fn impact(&mut self, wall: (i32, i32), dir: Direction, grid: &Grid) -> bool {
        if !self.is_fatal(wall, dir.opposite()) {
            return false;
        }

        let (dx, dy) = dir.delta();
        let player_cell = (wall.0 - dx, wall.1 - dy);
        self.bursts.push(grid.cell_center(player_cell));
        true
    }

    /// Takes the lethal-hit bursts queued since the last frame.
    pub fn take_bursts(&mut self) -> Vec<Vector2> {
        std::mem::take(&mut self.bursts)
    }

    /// Draws the active grate panels.
    pub fn draw(&self, d: &mut impl RaylibDraw, grid: &Grid, hue: Hue) {
        // Carve all the dark housings first. If a wall cell has grates on two
        // faces, their strips overlap at the corner; drawing both backgrounds
        // up front keeps the second face from cutting a notch out of the first
        // face's bars.
        for (&cell, grate) in &self.traps {
            let art = GrateArt::cell(grid, cell);
            for dir in grate.faces.iter() {
                draw_panel_background(d, &art, dir, hue);
            }
        }

        for (&cell, grate) in &self.traps {
            let art = GrateArt::cell(grid, cell);
            draw_cell_patterns(d, &art, grate.faces, cell, hue);
            draw_grate_outlines(d, self, grid, &art, cell, grate.faces, hue);
        }
    }

    #[cfg(test)]
    pub fn placements(&self) -> impl Iterator<Item = ((i32, i32), GrateFaces)> + '_ {
        self.traps.iter().map(|(&cell, grate)| (cell, grate.faces))
    }
}

/// Maps the 16x16 texel grid of one wall cell onto the screen.
struct GrateArt {
    left: f32,
    top: f32,
}

impl GrateArt {
    fn cell(grid: &Grid, cell: (i32, i32)) -> Self {
        let center = grid.cell_center(cell);
        let half = CELL_SIZE * 0.5;
        Self {
            left: center.x - half,
            top: center.y - half,
        }
    }

    fn rect(&self, d: &mut impl RaylibDraw, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        d.draw_rectangle_rec(
            Rectangle::new(
                self.left + x.round() * TILE_SCALE,
                self.top + y.round() * TILE_SCALE,
                w.round().max(1.0) * TILE_SCALE,
                h.round().max(1.0) * TILE_SCALE,
            ),
            color,
        );
    }
}

fn panel_for(dir: Direction) -> GratePanel {
    let depth = GRATE_DEPTH_TEXELS as i32;
    let (origin_x, origin_y) = match dir {
        Direction::Up => (0.0, 0.0),
        Direction::Down => (0.0, TILE_TEXTURE_SIZE - depth as f32),
        Direction::Left => (0.0, 0.0),
        Direction::Right => (TILE_TEXTURE_SIZE - depth as f32, 0.0),
    };

    GratePanel {
        dir,
        origin_x,
        origin_y,
        depth,
    }
}

fn draw_panel_background(d: &mut impl RaylibDraw, art: &GrateArt, dir: Direction, hue: Hue) {
    let panel = panel_for(dir);
    let length = TILE_TEXTURE_SIZE as i32;
    panel.rect(
        d,
        art,
        0,
        0,
        length,
        panel.depth,
        hue.tint(PALETTE.background),
    );
}

/// Coordinates along a face: `u` runs along the opening, `v` is the distance
/// inward from the opening.
fn face_coords(dir: Direction, x: i32, y: i32) -> (i32, i32) {
    let last = TILE_TEXTURE_SIZE as i32 - 1;
    match dir {
        Direction::Up => (x, y),
        Direction::Down => (x, last - y),
        Direction::Left => (y, x),
        Direction::Right => (y, last - x),
    }
}

/// Draws the bars and base lip for every active face on one wall cell.
///
/// Each texel is assigned to the nearest active face. On a wall corner this
/// produces a diagonal miter: the two combs meet along a 45-degree seam and the
/// base lip turns around the corner instead of drawing a cross or cutting the
/// neighbouring face short.
fn draw_cell_patterns(
    d: &mut impl RaylibDraw,
    art: &GrateArt,
    faces: GrateFaces,
    cell: (i32, i32),
    hue: Hue,
) {
    let size = TILE_TEXTURE_SIZE as i32;
    let depth = GRATE_DEPTH_TEXELS as i32;
    let base_top = depth - 2 - GRATE_BASE_LIFT_TEXELS;
    let base_bottom = depth - 1 - GRATE_BASE_LIFT_TEXELS;

    for y in 0..size {
        for x in 0..size {
            let mut nearest: Option<(Direction, i32, i32)> = None;
            for dir in faces.iter() {
                let (u, v) = face_coords(dir, x, y);
                if v < depth && nearest.map_or(true, |(_, _, best_v)| v < best_v) {
                    nearest = Some((dir, u, v));
                }
            }

            let Some((dir, u, v)) = nearest else {
                continue;
            };

            // The bright lip and its shadowed underside sit slightly in
            // front of the wall. Bars continue underneath it all the way to
            // the inner edge.
            let gray = grate_texel_gray(dir, cell, u, v, base_top, base_bottom);

            if let Some(gray) = gray {
                art.rect(d, x as f32, y as f32, 1.0, 1.0, hue.tint(gray));
            }
        }
    }
}

/// Offset to the neighbouring wall cell along the face's opening direction.
/// `side` is -1 for the low end of `u` and +1 for the high end.
fn along_face_offset(dir: Direction, side: i32) -> (i32, i32) {
    match dir {
        Direction::Up | Direction::Down => (side, 0),
        Direction::Left | Direction::Right => (0, side),
    }
}

/// Whether the neighbouring wall cell continues this grate face, in which case
/// no end cap should be drawn between the two panels.
fn joins_along_face(grates: &Grates, cell: (i32, i32), dir: Direction, low: bool) -> bool {
    let side = if low { -1 } else { 1 };
    let (dx, dy) = along_face_offset(dir, side);
    grates.has_face((cell.0 + dx, cell.1 + dy), dir)
}

/// Whether the neighbouring cell along a face is open air rather than wall.
fn air_along_face(grid: &Grid, cell: (i32, i32), dir: Direction, low: bool) -> bool {
    let side = if low { -1 } else { 1 };
    let (dx, dy) = along_face_offset(dir, side);
    grid.cell(cell.0 + dx, cell.1 + dy)
        .is_some_and(|neighbor| neighbor.kind == CellType::Air)
}

/// What lies beyond each end of a panel along its opening.
#[derive(Clone, Copy, Debug)]
struct GrateFrameEnds {
    joins_low: bool,
    joins_high: bool,
    air_low: bool,
    air_high: bool,
}

/// Which outline step a texel of the frame uses: `Some(true)` is the bright
/// outer step, `Some(false)` the grayer inner step.
fn grate_frame_step(v: i32, u: i32, ends: GrateFrameEnds, depth: i32, size: i32) -> Option<bool> {
    if v > depth + 1 {
        return None;
    }

    let low_cap = !ends.joins_low;
    let high_cap = !ends.joins_high;
    let low_miter = low_cap && !ends.air_low;
    let high_miter = high_cap && !ends.air_high;
    let outer_v = v == 0 || v == depth;
    let inner_v = v == 1 || v == depth + 1;
    let outer_low = low_cap && u == 0;
    let inner_low = low_cap && u == 1;
    let outer_high = high_cap && u == size - 1;
    let inner_high = high_cap && u == size - 2;

    if !outer_v && !outer_low && !outer_high {
        return if inner_v || inner_low || inner_high {
            Some(false)
        } else {
            None
        };
    }

    // A cap against another wall is a diagonal corner of the recess: only the
    // tip stays bright and the grey band turns around it. A cap against open
    // air is a convex wall corner, so the bright outer L continues instead.
    if outer_v && ((low_miter && u == 1) || (high_miter && u == size - 2)) {
        return Some(false);
    }
    if ((low_miter && u == 0) || (high_miter && u == size - 1))
        && (v == 1 || v == depth - 1 || v == depth + 1)
    {
        return Some(false);
    }

    Some(true)
}

/// Draws the two-step wall outline around each grate housing.
///
/// Texels are assigned to the nearest active face, the same way the bars are,
/// so two grates on one wall cell miter cleanly instead of drawing a cross.
/// End caps are suppressed when the next wall cell continues the same face.
fn draw_grate_outlines(
    d: &mut impl RaylibDraw,
    grates: &Grates,
    grid: &Grid,
    art: &GrateArt,
    cell: (i32, i32),
    faces: GrateFaces,
    hue: Hue,
) {
    let size = TILE_TEXTURE_SIZE as i32;
    let depth = GRATE_DEPTH_TEXELS as i32;
    let outer = hue.tint(PALETTE.wall_outline);
    let inner = hue.tint(PALETTE.wall_outline_inner);

    let panel_sides: Vec<(Direction, GrateFrameEnds)> = faces
        .iter()
        .map(|dir| {
            (
                dir,
                GrateFrameEnds {
                    joins_low: joins_along_face(grates, cell, dir, true),
                    joins_high: joins_along_face(grates, cell, dir, false),
                    air_low: air_along_face(grid, cell, dir, true),
                    air_high: air_along_face(grid, cell, dir, false),
                },
            )
        })
        .collect();

    for y in 0..size {
        for x in 0..size {
            let mut nearest: Option<(i32, GrateFrameEnds, i32)> = None;
            for &(dir, ends) in &panel_sides {
                let (u, v) = face_coords(dir, x, y);
                if nearest.is_none_or(|(best_v, _, _)| v < best_v) {
                    nearest = Some((v, ends, u));
                }
            }

            let Some((v, ends, u)) = nearest else {
                continue;
            };
            let Some(is_outer) = grate_frame_step(v, u, ends, depth, size) else {
                continue;
            };

            art.rect(
                d,
                x as f32,
                y as f32,
                1.0,
                1.0,
                if is_outer { outer } else { inner },
            );
        }
    }
}

/// Panel-local texel coordinates for one grate face.
struct GratePanel {
    dir: Direction,
    origin_x: f32,
    origin_y: f32,
    depth: i32,
}

impl GratePanel {
    fn rect(
        &self,
        d: &mut impl RaylibDraw,
        art: &GrateArt,
        u: i32,
        v: i32,
        du: i32,
        dv: i32,
        color: Color,
    ) {
        // `u` runs along the wall face; `v` measures inward from the face (0)
        // toward the wall (depth). Rotate that local layout for each face.
        let (x, y, w, h) = match self.dir {
            Direction::Up => (u as f32, v as f32, du as f32, dv as f32),
            Direction::Down => (u as f32, (self.depth - v - dv) as f32, du as f32, dv as f32),
            Direction::Left => (v as f32, u as f32, dv as f32, du as f32),
            Direction::Right => ((self.depth - v - dv) as f32, u as f32, dv as f32, du as f32),
        };

        art.rect(d, self.origin_x + x, self.origin_y + y, w, h, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::CellType;

    fn cross_grid() -> Grid {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vector2::new(0.0, 0.0));
        grid.set(3, 2, CellType::Air);
        grid.set(4, 3, CellType::Air);
        grid.set(3, 4, CellType::Air);
        grid.set(2, 3, CellType::Air);
        grid
    }

    fn grate(faces: &[Direction]) -> Grates {
        let mut mask = GrateFaces::empty();
        for &dir in faces {
            mask.insert(dir);
        }
        Grates::new(HashMap::from([((3, 3), mask)]), 1)
    }

    fn ends(joins_low: bool, joins_high: bool, air_low: bool, air_high: bool) -> GrateFrameEnds {
        GrateFrameEnds {
            joins_low,
            joins_high,
            air_low,
            air_high,
        }
    }

    #[test]
    fn grate_kills_only_on_active_faces() {
        let grates = grate(&[Direction::Down]);

        // Approaching from below hits the down-facing side.
        assert!(grates.blocks((3, 4), Direction::Up));
        // Approaching from above hits the up-facing side, which is inactive.
        assert!(!grates.blocks((3, 2), Direction::Down));
        // A different wall is harmless.
        assert!(!grates.blocks((5, 5), Direction::Right));
    }

    #[test]
    fn grate_can_have_multiple_active_faces() {
        let grates = grate(&[Direction::Down, Direction::Left]);

        assert!(grates.blocks((3, 4), Direction::Up));
        assert!(grates.blocks((2, 3), Direction::Right));
        assert!(!grates.blocks((4, 3), Direction::Left));
        assert!(!grates.blocks((3, 2), Direction::Down));
    }

    #[test]
    fn impact_is_instant_and_repeatable() {
        let grid = cross_grid();
        let mut grates = grate(&[Direction::Down]);

        assert!(grates.impact((3, 3), Direction::Up, &grid));
        assert!(!grates.bursts.is_empty());

        // No cooldown: a second impact is fatal as well.
        let first_bursts = grates.bursts.len();
        assert!(grates.impact((3, 3), Direction::Up, &grid));
        assert!(grates.bursts.len() > first_bursts);
    }

    #[test]
    fn inactive_face_does_not_trigger() {
        let grid = cross_grid();
        let mut grates = grate(&[Direction::Down]);

        assert!(!grates.impact((3, 3), Direction::Down, &grid));
        assert!(grates.bursts.is_empty());
    }

    #[test]
    fn empty_face_mask_is_not_a_trap() {
        let grates = Grates::new(HashMap::from([((3, 3), GrateFaces::empty())]), 1);

        assert!(!grates.blocks((3, 4), Direction::Up));
        assert!(!grates.is_fatal((3, 3), Direction::Down));
    }

    #[test]
    fn grate_pattern_keeps_its_cadence_across_cells() {
        // The two-texel bar ending at u=14 in one cell, then the gap across
        // the cell boundary, must continue the same cadence rather than
        // restarting with a cell-sized gap or a doubled bar.
        let bars = [
            bar_at(Direction::Up, (0, 0), 13),
            bar_at(Direction::Up, (0, 0), 14),
            bar_at(Direction::Up, (0, 0), 15),
            bar_at(Direction::Up, (1, 0), 0),
            bar_at(Direction::Up, (1, 0), 1),
            bar_at(Direction::Up, (1, 0), 2),
        ];

        assert_eq!(bars, [true, true, false, false, true, true]);

        // Vertical faces use the cell's y coordinate for the same cadence.
        assert!(bar_at(Direction::Left, (0, 1), 1));
    }

    #[test]
    fn grate_frame_uses_two_steps_around_the_housing() {
        let depth = GRATE_DEPTH_TEXELS as i32;
        let size = TILE_TEXTURE_SIZE as i32;
        let joined = ends(true, true, false, false);

        assert_eq!(grate_frame_step(0, 8, joined, depth, size), Some(true));
        assert_eq!(grate_frame_step(1, 8, joined, depth, size), Some(false));
        assert_eq!(grate_frame_step(depth, 8, joined, depth, size), Some(true));
        assert_eq!(
            grate_frame_step(depth + 1, 8, joined, depth, size),
            Some(false)
        );
        assert_eq!(grate_frame_step(2, 8, joined, depth, size), None);
        assert_eq!(grate_frame_step(depth + 2, 8, joined, depth, size), None);

        let wall_low = ends(false, true, false, false);
        assert_eq!(grate_frame_step(2, 0, wall_low, depth, size), Some(true));
        assert_eq!(grate_frame_step(2, 1, wall_low, depth, size), Some(false));
        assert_eq!(grate_frame_step(2, 0, joined, depth, size), None);
        let wall_high = ends(true, false, false, false);
        assert_eq!(
            grate_frame_step(2, size - 1, wall_high, depth, size),
            Some(true)
        );

        // A cap against another wall is a diagonal corner: only the tip stays
        // bright and the grey band turns around it.
        assert_eq!(grate_frame_step(0, 0, wall_low, depth, size), Some(true));
        assert_eq!(grate_frame_step(0, 1, wall_low, depth, size), Some(false));
        assert_eq!(grate_frame_step(1, 0, wall_low, depth, size), Some(false));
        assert_eq!(
            grate_frame_step(depth, 0, wall_low, depth, size),
            Some(true)
        );
        assert_eq!(
            grate_frame_step(depth, 1, wall_low, depth, size),
            Some(false)
        );
        assert_eq!(
            grate_frame_step(depth - 1, 0, wall_low, depth, size),
            Some(false)
        );
        assert_eq!(
            grate_frame_step(depth + 1, 0, wall_low, depth, size),
            Some(false)
        );

        // A cap against open air keeps the convex wall outline's bright L.
        let air_low = ends(false, true, true, false);
        assert_eq!(grate_frame_step(0, 1, air_low, depth, size), Some(true));
        assert_eq!(grate_frame_step(1, 0, air_low, depth, size), Some(true));
        let air_high = ends(true, false, false, true);
        assert_eq!(
            grate_frame_step(0, size - 2, air_high, depth, size),
            Some(true)
        );
        assert_eq!(
            grate_frame_step(1, size - 1, air_high, depth, size),
            Some(true)
        );
    }

    #[test]
    fn neighboring_grate_panels_share_an_unbroken_frame() {
        let mut mask = GrateFaces::empty();
        mask.insert(Direction::Up);
        let grates = Grates::new(HashMap::from([((2, 2), mask), ((3, 2), mask)]), 1);

        assert!(joins_along_face(&grates, (2, 2), Direction::Up, false));
        assert!(joins_along_face(&grates, (3, 2), Direction::Up, true));
        assert!(!joins_along_face(&grates, (2, 2), Direction::Up, true));
        assert!(!joins_along_face(&grates, (3, 2), Direction::Up, false));
    }
}
