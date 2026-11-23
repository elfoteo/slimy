use std::collections::HashMap;

use crate::grid::{CELL_SIZE, CellType, Direction, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Gray, Hue, PALETTE};
use crate::render::{Color, Renderer, Vec2};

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

/// Wall-outline step of the 4px section containing `v`, counted inward from
/// the air. Grates have no palette entries of their own.
fn grate_section_gray(v: i32) -> Gray {
    if v < GRATE_SECTION_TEXELS {
        PALETTE.wall_outline
    } else {
        PALETTE.wall_outline_inner
    }
}

/// Colour of one grate section: the light and dark wall-outline steps.
fn grate_section_color(hue: Hue, v: i32) -> Color {
    if v < GRATE_SECTION_TEXELS {
        hue.tint_wall_outline()
    } else {
        hue.tint_wall_outline_inner()
    }
}

/// Colour of one frame texel.
///
/// Dark-section side pixels, including the back border row, switch to the
/// light wall outline when the tile alongside that side is air. Light-section
/// side pixels do the opposite: beside a plain wall they turn dark, except for
/// the frontmost row that still faces the grate's open direction.
fn grate_frame_color(hue: Hue, v: i32, u: i32, ends: GrateFrameEnds, size: i32) -> Color {
    let dark_section = (GRATE_SECTION_TEXELS..=GRATE_DEPTH_TEXELS as i32).contains(&v);
    let light_section = (1..GRATE_SECTION_TEXELS).contains(&v);

    let on_low_side = u == 0;
    let on_high_side = u == size - 1;
    let air_side = (ends.air_low && on_low_side) || (ends.air_high && on_high_side);
    let wall_side = (!ends.joins_low && !ends.air_low && on_low_side)
        || (!ends.joins_high && !ends.air_high && on_high_side);

    if dark_section && air_side {
        hue.tint_wall_outline()
    } else if light_section && wall_side {
        hue.tint_wall_outline_inner()
    } else {
        grate_section_color(hue, v)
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
    bursts: Vec<Vec2>,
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
    pub fn take_bursts(&mut self) -> Vec<Vec2> {
        std::mem::take(&mut self.bursts)
    }

    /// Draws the active grate panels.
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, hue: Hue) {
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

fn draw_panel_background(d: &mut dyn Renderer, art: &GrateArt, dir: Direction, hue: Hue) {
    let panel = panel_for(dir);
    let length = TILE_TEXTURE_SIZE as i32;
    let (w, h) = match panel.dir {
        Direction::Up | Direction::Down => (length as f32, panel.depth as f32),
        Direction::Left | Direction::Right => (panel.depth as f32, length as f32),
    };
    art.rect(
        d,
        panel.origin_x,
        panel.origin_y,
        w,
        h,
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
fn draw_cell_patterns(d: &mut dyn Renderer, art: &GrateArt, faces: GrateFaces, hue: Hue) {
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

            if grate_texel_gray(u, v).is_some() {
                art.rect(d, x as f32, y as f32, 1.0, 1.0, grate_section_color(hue, v));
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

/// Whether the neighbouring cell along a face's end is open floor.
fn end_touches_air(grid: &Grid, cell: (i32, i32), dir: Direction, low: bool) -> bool {
    let side = if low { -1 } else { 1 };
    let (dx, dy) = along_face_offset(dir, side);
    grid.cell(cell.0 + dx, cell.1 + dy)
        .is_some_and(|tile| matches!(tile.kind, CellType::Air | CellType::Puffer))
}

/// Which ends of a panel are capped instead of joining the next wall cell,
/// and whether each exposed side faces open floor.
#[derive(Clone, Copy, Debug)]
struct GrateFrameEnds {
    joins_low: bool,
    joins_high: bool,
    air_low: bool,
    air_high: bool,
}

/// Whether a texel lies on the two-pixel frame around a grate housing.
///
/// The frame keeps the simple edge test: the first two rows and last two rows
/// of the panel, plus the two end columns when they are not joined.
fn grate_frame_at(v: i32, u: i32, ends: GrateFrameEnds, depth: i32, size: i32) -> bool {
    if v > depth {
        return false;
    }

    let along_edges = v <= 1 || v == GRATE_SECTION_TEXELS - 1 || v == depth;
    let capped_low = !ends.joins_low && (u == 0 || u == 1);
    let capped_high = !ends.joins_high && (u == size - 1 || u == size - 2);

    along_edges || capped_low || capped_high
}

/// Fills the frame around each grate housing with its section's outline colour.
///
/// A dark-section side border switches to the light outline when the tile
/// outside that side is air; a light-section side border switches to the dark
/// outline beside a plain wall, except for its frontmost row. Both rules apply
/// independently for each side. Texels are assigned to the nearest active
/// face, the same way the bars are, so two grates on one wall cell miter
/// cleanly instead of drawing a cross.
fn draw_grate_outlines(
    d: &mut dyn Renderer,
    grates: &Grates,
    grid: &Grid,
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
                    air_low: end_touches_air(grid, cell, dir, true),
                    air_high: end_touches_air(grid, cell, dir, false),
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
                grate_frame_color(hue, v, u, ends, size),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::CellType;

    fn cross_grid() -> Grid {
        let mut grid = Grid::filled(7, 7, CellType::Wall, Vec2::new(0.0, 0.0));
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
            air_low: false,
            air_high: false,
        }
    }

    fn air_ends(air_low: bool, air_high: bool) -> GrateFrameEnds {
        GrateFrameEnds {
            joins_low: false,
            joins_high: false,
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
    fn grate_sections_have_three_centered_holes() {
        assert_eq!(GRATE_DEPTH_TEXELS, 8.0);
        assert_eq!(grate_section_gray(0), PALETTE.wall_outline);
        assert_eq!(
            grate_section_gray(GRATE_SECTION_TEXELS),
            PALETTE.wall_outline_inner
        );

        // BBB..BB..BB..BBB: three 2px holes with 3px end bars and 2px gaps.
        let holes = [3, 4, 7, 8, 11, 12];
        for u in 0..TILE_TEXTURE_SIZE as i32 {
            assert_eq!(grate_hole_at(u), holes.contains(&u), "u={u}");
        }

        for v in 0..GRATE_DEPTH_TEXELS as i32 {
            let section_gray = grate_section_gray(v);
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

        let hue = Hue::from_degrees(174.0);
        let light_outline = hue.tint_wall_outline();
        let dark_outline = hue.tint_wall_outline_inner();

        // Every frame texel uses only its section's wall-outline colour.
        assert_eq!(grate_frame_color(hue, 0, 8, joined, size), light_outline);
        assert_eq!(
            grate_frame_color(hue, GRATE_SECTION_TEXELS - 1, 8, joined, size),
            light_outline
        );
        assert_eq!(
            grate_frame_color(hue, GRATE_SECTION_TEXELS, 8, joined, size),
            dark_outline
        );
        assert_eq!(grate_frame_color(hue, depth, 8, joined, size), dark_outline);
    }

    #[test]
    fn dark_section_side_pixels_lighten_only_on_air_facing_sides() {
        let hue = Hue::from_degrees(174.0);
        let size = TILE_TEXTURE_SIZE as i32;
        let light = hue.tint_wall_outline();
        let dark = hue.tint_wall_outline_inner();
        let v = GRATE_SECTION_TEXELS + 1;

        let enclosed = ends(false, false);
        let low_air = air_ends(true, false);
        let high_air = air_ends(false, true);
        let both_air = air_ends(true, true);

        // No air: dark-section border stays dark.
        assert_eq!(grate_frame_color(hue, v, 0, enclosed, size), dark);
        assert_eq!(grate_frame_color(hue, v, size - 1, enclosed, size), dark);

        // Each side is checked on its own.
        assert_eq!(grate_frame_color(hue, v, 0, low_air, size), light);
        assert_eq!(grate_frame_color(hue, v, size - 1, low_air, size), dark);
        assert_eq!(grate_frame_color(hue, v, 0, high_air, size), dark);
        assert_eq!(grate_frame_color(hue, v, size - 1, high_air, size), light);
        assert_eq!(grate_frame_color(hue, v, 0, both_air, size), light);
        assert_eq!(grate_frame_color(hue, v, size - 1, both_air, size), light);

        // Only the outermost border column changes, from the first dark row
        // through the back border. The inner cap column keeps its shade.
        assert_eq!(grate_frame_color(hue, v, 1, low_air, size), dark);
        assert_eq!(grate_frame_color(hue, v, size - 2, high_air, size), dark);
        assert_eq!(
            grate_frame_color(hue, GRATE_SECTION_TEXELS - 1, 0, low_air, size),
            light
        );
        assert_eq!(
            grate_frame_color(hue, GRATE_DEPTH_TEXELS as i32, 0, low_air, size),
            light
        );
    }

    #[test]
    fn light_section_side_pixels_darken_only_beside_plain_walls() {
        let hue = Hue::from_degrees(174.0);
        let size = TILE_TEXTURE_SIZE as i32;
        let light = hue.tint_wall_outline();
        let dark = hue.tint_wall_outline_inner();

        let plain_wall = ends(false, false);
        let low_air = air_ends(true, false);
        let high_air = air_ends(false, true);
        let low_joined = ends(true, false);

        // Beside a wall, the three rows behind the frontmost one turn dark.
        assert_eq!(grate_frame_color(hue, 0, 0, plain_wall, size), light);
        assert_eq!(grate_frame_color(hue, 1, 0, plain_wall, size), dark);
        assert_eq!(grate_frame_color(hue, 2, 0, plain_wall, size), dark);
        assert_eq!(
            grate_frame_color(hue, GRATE_SECTION_TEXELS - 1, 0, plain_wall, size),
            dark
        );
        assert_eq!(grate_frame_color(hue, 2, size - 1, plain_wall, size), dark);

        // Only the outer border column changes; the inner cap stays light.
        assert_eq!(grate_frame_color(hue, 2, 1, plain_wall, size), light);
        assert_eq!(grate_frame_color(hue, 2, size - 2, plain_wall, size), light);

        // Air beside a side keeps the light section light, as does a grate
        // panel that continues past the side.
        assert_eq!(grate_frame_color(hue, 2, 0, low_air, size), light);
        assert_eq!(grate_frame_color(hue, 2, size - 1, high_air, size), light);
        assert_eq!(grate_frame_color(hue, 2, 0, low_joined, size), light);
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
    fn grate_uses_only_the_two_wall_outline_colors() {
        // WALL | WALL | WALL
        // WALL | GRATE | AIR
        // AIR  | AIR   | AIR
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(2, 1, CellType::Air);
        grid.set(1, 2, CellType::Air);
        grid.set(2, 2, CellType::Air);

        let mut faces = GrateFaces::empty();
        faces.insert(Direction::Right);
        faces.insert(Direction::Down);
        let grates = Grates::new(HashMap::from([((1, 1), faces)]), 1);
        let hue = Hue::from_degrees(174.0);
        let mut recorder = RectRecorder::default();
        grates.draw(&mut recorder, &grid, hue);

        let left = CELL_SIZE;
        let texel = |n: f32| left + (n + 0.5) * TILE_SCALE;
        let light = hue.tint_wall_outline();
        let dark = hue.tint_wall_outline_inner();
        let background = hue.tint(PALETTE.background);

        // Openings and the light section's frame use the light wall outline.
        assert_eq!(
            color_at(&recorder.rects, texel(15.0), texel(8.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(8.0), texel(15.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(12.0), texel(8.0)),
            Some(light)
        );

        // Dark-section bars and their frame use the dark wall outline.
        assert_eq!(
            color_at(&recorder.rects, texel(9.0), texel(9.0)),
            Some(dark)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(7.0)),
            Some(dark)
        );

        // Holes stay black, including where two panels meet at a corner.
        assert_eq!(
            color_at(&recorder.rects, texel(13.0), texel(12.0)),
            Some(background)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(12.0), texel(13.0)),
            Some(background)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(9.0)),
            Some(background)
        );

        // No third colour appears in any per-texel grate rect.
        for &(_, _, w, h, color) in &recorder.rects {
            if w == TILE_SCALE && h == TILE_SCALE {
                assert!(
                    color == light || color == dark,
                    "unexpected grate colour {color:?}"
                );
            }
        }
    }

    #[test]
    fn dark_section_side_border_tracks_its_own_air_neighbor() {
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(2, 1, CellType::Air); // face opens this way
        grid.set(1, 2, CellType::Air); // high side is exposed to air
        // The cell above stays wall, so the low side is not exposed.

        let mut faces = GrateFaces::empty();
        faces.insert(Direction::Right);
        let grates = Grates::new(HashMap::from([((1, 1), faces)]), 1);
        let hue = Hue::from_degrees(174.0);
        let mut recorder = RectRecorder::default();
        grates.draw(&mut recorder, &grid, hue);

        let left = CELL_SIZE;
        let texel = |n: f32| left + (n + 0.5) * TILE_SCALE;
        let light = hue.tint_wall_outline();
        let dark = hue.tint_wall_outline_inner();

        // Low side faces a wall: its dark-section border stays dark.
        assert_eq!(
            color_at(&recorder.rects, texel(9.0), texel(0.0)),
            Some(dark)
        );
        // With air on a side, the border lightens all the way through the
        // last dark row and its back-border pixel.
        assert_eq!(
            color_at(&recorder.rects, texel(8.0), texel(15.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(7.0), texel(15.0)),
            Some(light)
        );
        // High side faces air: its dark-section border lightens.
        assert_eq!(
            color_at(&recorder.rects, texel(9.0), texel(15.0)),
            Some(light)
        );
        // Light section beside a wall: the frontmost pixel stays light, the
        // three behind it turn dark.
        assert_eq!(
            color_at(&recorder.rects, texel(15.0), texel(0.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(14.0), texel(0.0)),
            Some(dark)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(13.0), texel(0.0)),
            Some(dark)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(12.0), texel(0.0)),
            Some(dark)
        );

        // Light section beside air stays light, including the same three rows.
        assert_eq!(
            color_at(&recorder.rects, texel(15.0), texel(15.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(14.0), texel(15.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(13.0), texel(15.0)),
            Some(light)
        );
        assert_eq!(
            color_at(&recorder.rects, texel(12.0), texel(15.0)),
            Some(light)
        );
    }
}
