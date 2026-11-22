use std::collections::HashMap;

use raylib::prelude::*;

use crate::grid::{CELL_SIZE, Direction, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Gray, Hue, PALETTE};

/// A grate panel is half a wall cell deep: two 16x4 texel sections measured
/// inward from the active face. Art is authored in the same 16x16 texel space
/// as the other tiles.
const GRATE_DEPTH_TEXELS: f32 = 8.0;
const GRATE_SECTION_TEXELS: i32 = 4;
const GRATE_HOLE_ROW_IN_SECTION: i32 = 2;

/// Columns occupied by the three 2px holes in a 16px section. The coloured
/// bars are `BBB..BB..BB..BBB`: 3px at each end and 2px between holes.
fn grate_hole_at(u: i32) -> bool {
    matches!(
        u.rem_euclid(TILE_TEXTURE_SIZE as i32),
        3 | 4 | 7 | 8 | 11 | 12
    )
}

/// Shade of the 4px section containing `v`, counted inward from the air.
fn grate_section_gray(v: i32) -> Gray {
    if v < GRATE_SECTION_TEXELS {
        PALETTE.grate_light
    } else {
        PALETTE.grate_shadow
    }
}

/// Frame colour. A one-pixel bright outline wraps the dark section on all four
/// sides; every other frame texel uses the shade of its own section.
fn grate_frame_gray(v: i32, u: i32, ends: GrateFrameEnds, size: i32) -> Gray {
    let dark_rows = (GRATE_SECTION_TEXELS..GRATE_DEPTH_TEXELS as i32).contains(&v);
    let top_edge = v == GRATE_SECTION_TEXELS - 1;
    let bottom_edge = v == GRATE_DEPTH_TEXELS as i32;
    let side_edge =
        dark_rows && ((!ends.joins_low && u == 0) || (!ends.joins_high && u == size - 1));

    if top_edge || bottom_edge || side_edge {
        PALETTE.wall_outline
    } else {
        grate_section_gray(v)
    }
}

/// Brightness of one texel on a grate face, or `None` for a black hole.
///
/// `v` counts inward from the air-facing edge. The outer 4px section is the
/// lighter shade and the inner 4px section is the darker one. Each section has
/// its holes on the row two texels out, leaving two coloured rows outside it
/// and one inside.
fn grate_texel_gray(u: i32, v: i32) -> Option<Gray> {
    let row = v % GRATE_SECTION_TEXELS;
    let gray = grate_section_gray(v);

    if row == GRATE_HOLE_ROW_IN_SECTION && grate_hole_at(u) {
        None
    } else {
        Some(gray)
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

    /// Whether a wall cell already carries a grate.
    pub fn contains(&self, wall: (i32, i32)) -> bool {
        self.traps.contains_key(&wall)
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
            draw_cell_patterns(d, &art, grate.faces, hue);
            draw_grate_outlines(d, self, &art, cell, grate.faces, hue);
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

/// Draws the two grate sections for every active face on one wall cell.
///
/// Each texel is assigned to the nearest active face. On a wall corner this
/// produces a diagonal miter: the two combs meet along a 45-degree seam instead
/// of drawing a cross or cutting the neighbouring face short.
fn draw_cell_patterns(d: &mut impl RaylibDraw, art: &GrateArt, faces: GrateFaces, hue: Hue) {
    let size = TILE_TEXTURE_SIZE as i32;
    let depth = GRATE_DEPTH_TEXELS as i32;

    for y in 0..size {
        for x in 0..size {
            let mut nearest: Option<(i32, i32)> = None;
            for dir in faces.iter() {
                let (u, v) = face_coords(dir, x, y);
                if v < depth && nearest.is_none_or(|(_, best_v)| v < best_v) {
                    nearest = Some((u, v));
                }
            }

            let Some((u, v)) = nearest else {
                continue;
            };

            if let Some(gray) = grate_texel_gray(u, v) {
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

/// Which ends of a panel are capped instead of joining the next wall cell.
#[derive(Clone, Copy, Debug)]
struct GrateFrameEnds {
    joins_low: bool,
    joins_high: bool,
}

/// Whether a texel lies on the two-pixel frame around a grate housing.
///
/// The frame keeps the simple edge test: the first two rows and last two rows
/// of the panel, plus the two end columns when they are not joined. Its colour
/// comes from the section it borders, so no separate outline shade is needed.
fn grate_frame_at(v: i32, u: i32, ends: GrateFrameEnds, depth: i32, size: i32) -> bool {
    if v > depth {
        return false;
    }

    let along_edges = v <= 1 || v == GRATE_SECTION_TEXELS - 1 || v == depth;
    let capped_low = !ends.joins_low && (u == 0 || u == 1);
    let capped_high = !ends.joins_high && (u == size - 1 || u == size - 2);

    along_edges || capped_low || capped_high
}

/// Draws the frame around each grate housing in the section's own colour.
///
/// Texels are assigned to the nearest active face, the same way the bars are,
/// so two grates on one wall cell miter cleanly instead of drawing a cross.
/// End caps are suppressed when the next wall cell continues the same face.
fn draw_grate_outlines(
    d: &mut impl RaylibDraw,
    grates: &Grates,
    art: &GrateArt,
    cell: (i32, i32),
    faces: GrateFaces,
    hue: Hue,
) {
    let size = TILE_TEXTURE_SIZE as i32;
    let depth = GRATE_DEPTH_TEXELS as i32;

    let panel_sides: Vec<(Direction, GrateFrameEnds)> = faces
        .iter()
        .map(|dir| {
            (
                dir,
                GrateFrameEnds {
                    joins_low: joins_along_face(grates, cell, dir, true),
                    joins_high: joins_along_face(grates, cell, dir, false),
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
            if !grate_frame_at(v, u, ends, depth, size) {
                continue;
            }

            art.rect(
                d,
                x as f32,
                y as f32,
                1.0,
                1.0,
                hue.tint(grate_frame_gray(v, u, ends, size)),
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

    fn ends(joins_low: bool, joins_high: bool) -> GrateFrameEnds {
        GrateFrameEnds {
            joins_low,
            joins_high,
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
    fn grate_sections_have_three_centered_holes() {
        assert_eq!(GRATE_DEPTH_TEXELS, 8.0);
        assert_eq!(PALETTE.grate_shadow, 150);
        assert_eq!(PALETTE.grate_light, 240);

        // BBB..BB..BB..BBB: three 2px holes with 3px end bars and 2px gaps.
        let holes = [3, 4, 7, 8, 11, 12];
        for u in 0..TILE_TEXTURE_SIZE as i32 {
            assert_eq!(grate_hole_at(u), holes.contains(&u), "u={u}");
        }

        for v in 0..GRATE_DEPTH_TEXELS as i32 {
            let section_gray = if v < GRATE_SECTION_TEXELS {
                PALETTE.grate_light
            } else {
                PALETTE.grate_shadow
            };
            let is_hole_row = v % GRATE_SECTION_TEXELS == GRATE_HOLE_ROW_IN_SECTION;

            // u=0 is a bar, so it is coloured on every row.
            assert_eq!(grate_texel_gray(0, v), Some(section_gray));
            // u=3 is a hole: black only on the row two texels out.
            let expected = if is_hole_row {
                None
            } else {
                Some(section_gray)
            };
            assert_eq!(grate_texel_gray(3, v), expected, "v={v}");
        }
    }

    #[test]
    fn grate_frame_follows_the_section_it_borders() {
        let depth = GRATE_DEPTH_TEXELS as i32;
        let size = TILE_TEXTURE_SIZE as i32;
        let joined = ends(true, true);

        assert!(grate_frame_at(0, 8, joined, depth, size));
        assert!(grate_frame_at(1, 8, joined, depth, size));
        assert!(grate_frame_at(
            GRATE_SECTION_TEXELS - 1,
            8,
            joined,
            depth,
            size
        ));
        assert!(grate_frame_at(depth, 8, joined, depth, size));
        assert!(!grate_frame_at(depth + 1, 8, joined, depth, size));
        assert!(!grate_frame_at(2, 8, joined, depth, size));
        assert!(!grate_frame_at(depth + 2, 8, joined, depth, size));

        // Caps cover two columns, but only when the panel does not join.
        assert!(grate_frame_at(2, 0, ends(false, true), depth, size));
        assert!(grate_frame_at(2, 1, ends(false, true), depth, size));
        assert!(!grate_frame_at(2, 0, joined, depth, size));
        assert!(grate_frame_at(2, size - 1, ends(true, false), depth, size));
        assert!(grate_frame_at(2, size - 2, ends(true, false), depth, size));
        assert!(!grate_frame_at(2, size - 1, joined, depth, size));

        // A 1px bright outline wraps all four sides of the dark section.
        assert_eq!(grate_frame_gray(0, 8, joined, size), PALETTE.grate_light);
        assert_eq!(
            grate_frame_gray(GRATE_SECTION_TEXELS - 1, 8, joined, size),
            PALETTE.wall_outline
        );
        assert_eq!(
            grate_frame_gray(depth, 8, joined, size),
            PALETTE.wall_outline
        );

        let low_cap = ends(false, true);
        assert_eq!(
            grate_frame_gray(GRATE_SECTION_TEXELS, 0, low_cap, size),
            PALETTE.wall_outline
        );
        assert_eq!(
            grate_frame_gray(GRATE_SECTION_TEXELS, 1, low_cap, size),
            PALETTE.grate_shadow
        );
        assert_eq!(
            grate_frame_gray(GRATE_SECTION_TEXELS, 0, joined, size),
            PALETTE.grate_shadow
        );
        let high_cap = ends(true, false);
        assert_eq!(
            grate_frame_gray(GRATE_DEPTH_TEXELS as i32 - 1, size - 1, high_cap, size),
            PALETTE.wall_outline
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
