use std::collections::{HashMap, VecDeque};
use std::ops::RangeInclusive;

use crate::palette::{Gray, Hue, PALETTE};
use crate::render::{Color, Rect, Renderer, Vec2};

pub const CELL_SIZE: f32 = 32.0;

/// A hand-authored level layout. `#` is a wall, `.` is air.
///
/// Kept as a fallback for tests and hand-built levels while the game runs on
/// procedurally generated mazes.
#[allow(dead_code)]
const MAP: [&str; 30] = [
    "##############################",
    "#.........#...........#.....##",
    "#.#######.#.#########.#.#.#.##",
    "#.......#.#.#.....#...#...#.##",
    "#.#####.#.#.#.###.#.###.###.##",
    "#.......#.#.#...#.#...#.#...##",
    "#.#.#####.#.###.#.#.#.#.#.####",
    "#.#.......#.....#...#...#...##",
    "#.#########.#####.###.#####.##",
    "#.#.......#.....#.....#...#.##",
    "#.#.#.###.###.#.#######.#.#.##",
    "#.......#...#...#...#...#.#.##",
    "#######.###.###.#.#.#.###.#.##",
    "#...#.....#...#...#.......#.##",
    "#.#.#.###.#.#.###########.#.##",
    "#...#...#...#.......#...#.#.##",
    "#.#####.#######.#.#.#.#.#.#.##",
    "#.#...........#.#.....#...#.##",
    "#.#.#######.#.#.###########.##",
    "#.#.........#...#...........##",
    "#.#######.#####.#.#########.##",
    "#.......#.#...#.#...#.....#.##",
    "#.#.###.#.#.#.#.###.#.#.#.#.##",
    "#.#.......#.#.#.#...#...#.#.##",
    "#.#.#######.#.#.#.###.###.#.##",
    "#.#.....#...#...#...#.#.....##",
    "#.###.#.#.#########.#.#.###.##",
    "#.....#.............#.......##",
    "##############################",
    "##############################",
];

/// The four directions a player can slide in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// All four directions, in a stable order.
    #[allow(dead_code)]
    pub const ALL: [Direction; 4] = [
        Direction::Up,
        Direction::Down,
        Direction::Left,
        Direction::Right,
    ];

    /// The cell-space offset for this direction.
    pub fn delta(self) -> (i32, i32) {
        match self {
            Direction::Up => (0, -1),
            Direction::Down => (0, 1),
            Direction::Left => (-1, 0),
            Direction::Right => (1, 0),
        }
    }

    /// The opposite direction.
    pub fn opposite(self) -> Direction {
        match self {
            Direction::Up => Direction::Down,
            Direction::Down => Direction::Up,
            Direction::Left => Direction::Right,
            Direction::Right => Direction::Left,
        }
    }
}

/// Which faces of a solid cell need spikes or an outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpikeFaces {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
}

impl SpikeFaces {
    /// Faces that touch open floor (Air or idle Puffer).
    pub fn around(ctx: &TileContext) -> Self {
        Self {
            up: ctx.neighbor_is_open(Direction::Up),
            down: ctx.neighbor_is_open(Direction::Down),
            left: ctx.neighbor_is_open(Direction::Left),
            right: ctx.neighbor_is_open(Direction::Right),
        }
    }

    pub fn has(self, dir: Direction) -> bool {
        match dir {
            Direction::Up => self.up,
            Direction::Down => self.down,
            Direction::Left => self.left,
            Direction::Right => self.right,
        }
    }
}

/// Spike offsets along one face, with the corner-most ones removed where a
/// perpendicular face is also active.
///
/// Two faces meeting at a corner would otherwise draw their outermost spikes
/// into the same patch of floor. Each face yields that spike, leaving a clean
/// diagonal gap instead of a cluttered cross.
pub fn spike_base_offsets(faces: SpikeFaces, dir: Direction, offsets: [f32; 3]) -> Vec<f32> {
    let (low_corner, high_corner) = match dir {
        Direction::Up | Direction::Down => (faces.left, faces.right),
        Direction::Left | Direction::Right => (faces.up, faces.down),
    };

    offsets
        .into_iter()
        .enumerate()
        .filter(|&(index, _)| !(index == 0 && low_corner) && !(index == 2 && high_corner))
        .map(|(_, offset)| offset)
        .collect()
}

/// What lives inside a single grid cell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellType {
    /// Empty space. The player can move through it.
    Air,
    /// Solid. The player cannot enter it.
    Wall,
    /// A wall-mounted spike trap. Solid, but dangerous when the player is
    /// standing in an adjacent cell.
    Spike,
    /// A pufferfish hazard resting on the floor. Walkable while idle, but it
    /// inflates into the surrounding 3x3 area when disturbed.
    Puffer,
    /// A solid dart turret. It fires along one fixed axis on a timer.
    Dart,
    /// A locked door. Solid until the player opens it with a key.
    Door,
}

/// Logical resolution tile art is authored at. Every tile renderer draws in a
/// 16x16 texture space, which is then upscaled to [`CELL_SIZE`].
pub const TILE_TEXTURE_SIZE: f32 = 16.0;

/// Screen pixels per texture pixel.
pub const TILE_SCALE: f32 = CELL_SIZE / TILE_TEXTURE_SIZE;

/// Width of each step of the air-facing outline, in texture pixels. The outer
/// step sits next to the floor and the inner step gives the border some depth.
const AIR_BORDER_STEP_TEXELS: f32 = 1.0;

/// Fixed wall fill. Everything else, including wall outlines, follows the hue.
///
/// The region beyond the level grid is painted with this same colour, so the
/// masonry appears to continue forever without drawing any more tiles.
pub const WALL_COLOR: Color = Color::new(80, 86, 108, 255);

/// Read-only view of one cell and its orthogonal neighbours.
///
/// Every tile renderer receives this context so it can inspect the surrounding
/// level without being able to mutate it.
pub struct TileContext<'a> {
    grid: &'a Grid,
    pub cell: (i32, i32),
    pub left: f32,
    pub top: f32,
}

impl<'a> TileContext<'a> {
    /// The kind of the cell this context belongs to.
    #[allow(dead_code)]
    pub fn kind(&self) -> CellType {
        self.grid
            .cell(self.cell.0, self.cell.1)
            .map_or(CellType::Wall, |cell| cell.kind)
    }

    /// The kind of the neighbouring cell in `dir`, or `None` at the grid edge.
    pub fn neighbor(&self, dir: Direction) -> Option<CellType> {
        let (dx, dy) = dir.delta();
        self.kind_at(dx, dy)
    }

    /// The kind at an offset from this cell, or `None` outside the grid.
    pub fn kind_at(&self, dx: i32, dy: i32) -> Option<CellType> {
        self.grid
            .cell(self.cell.0 + dx, self.cell.1 + dy)
            .map(|cell| cell.kind)
    }

    /// Whether the neighbouring cell in `dir` is strictly `Air` (no puffer).
    #[allow(dead_code)]
    pub fn neighbor_is_air(&self, dir: Direction) -> bool {
        self.neighbor(dir) == Some(CellType::Air)
    }

    /// Whether the neighbouring cell in `dir` is open walkable floor.
    ///
    /// Returns `true` for both `Air` and `Puffer` cells. Use this for outline
    /// and spike-face logic so that walls next to a puffer cell still draw
    /// their border correctly.
    pub fn neighbor_is_open(&self, dir: Direction) -> bool {
        matches!(
            self.neighbor(dir),
            Some(CellType::Air) | Some(CellType::Puffer)
        )
    }

    /// Fills a rectangle expressed in 16x16 texture coordinates.
    fn fill(&self, d: &mut dyn Renderer, x: f32, y: f32, w: f32, h: f32, color: Color) {
        d.rect(
            self.left + x * TILE_SCALE,
            self.top + y * TILE_SCALE,
            w * TILE_SCALE,
            h * TILE_SCALE,
            color,
        );
    }
}

/// Draws an outlined, texel-snapped triangle pointing in `dir`.
///
/// The base centre, half-width, and length are in 16x16 texture coordinates.
/// The caller can place the base outside `0..16` to draw spikes that extend
/// into a neighbouring cell.
pub fn draw_spike_triangles(
    d: &mut dyn Renderer,
    ctx: &TileContext,
    dir: Direction,
    bases: &[(f32, f32)],
    base_width: f32,
    length: f32,
    color: Color,
) {
    for &base in bases {
        fill_triangle(d, ctx, dir, base, base_width, length, color);
    }
}

fn fill_triangle(
    d: &mut dyn Renderer,
    ctx: &TileContext,
    dir: Direction,
    base: (f32, f32),
    base_width: f32,
    length: f32,
    color: Color,
) {
    let rows = length.max(1.0).round() as i32;
    // Keep every row an odd number of texels wide. That lets each row stay
    // centred on the same texel column, so the spike cannot lean left or right.
    let base_width = (base_width.round().max(1.0) as i32) | 1;

    for row in 0..rows {
        let along = row as f32;
        let target = (base_width as f32 * (1.0 - along / rows as f32)).floor() as i32;
        let width = (target.max(1) | 1) as f32;
        let cross = base.0 - (width - 1.0) * 0.5;
        let cross_y = base.1 - (width - 1.0) * 0.5;

        let (x, y, w, h) = match dir {
            Direction::Up => (cross, base.1 - along - 1.0, width, 1.0),
            Direction::Down => (cross, base.1 + along, width, 1.0),
            Direction::Left => (base.0 - along - 1.0, cross_y, 1.0, width),
            Direction::Right => (base.0 + along, cross_y, 1.0, width),
        };
        ctx.fill(d, x, y, w, h, color);
    }
}

/// Face-local coordinates: `u` runs along the face, `v` is the distance inward
/// from the air edge. All faces use the same 0..16 layout, so their art mirrors
/// exactly instead of needing per-direction fudge factors.
fn spike_face_coords(dir: Direction, x: i32, y: i32, size: i32) -> (i32, i32) {
    let last = size - 1;
    match dir {
        Direction::Up => (x, y),
        Direction::Down => (x, last - y),
        Direction::Left => (y, x),
        Direction::Right => (y, last - x),
    }
}

/// Gray for one texel of a spike face's sockets, throats, and teeth.
///
/// Distances are face-local. The tooth tapers to a two-texel tip, and the
/// socket/throat sit directly behind it with no overlap.
fn spike_detail_gray(v: i32, u: i32, centers: &[f32]) -> Option<Gray> {
    for &center in centers {
        let across = (u as f32 - center).abs();
        if across > 1.0 {
            continue;
        }

        if (5..=6).contains(&v) {
            return Some(PALETTE.spike_slot);
        }
        if v == 7 {
            return Some(PALETTE.spike_body);
        }
        if (1..=4).contains(&v) && across <= if v >= 3 { 1.0 } else { 0.0 } {
            return Some(PALETTE.spike_highlight);
        }
    }
    None
}

/// Base floor tile the player can move through.
#[derive(Clone, Copy, Debug, Default)]
pub struct AirTile;

/// Solid wall tile.
#[derive(Clone, Copy, Debug, Default)]
pub struct WallTile;

/// Wall-mounted spike trap tile.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpikeTile;

/// Pufferfish hazard floor tile.
#[derive(Clone, Copy, Debug, Default)]
pub struct PufferTile;

/// Dart turret block. The fixture itself is drawn by the dart layer so it can
/// show its firing direction and charge state.
#[derive(Clone, Copy, Debug, Default)]
pub struct DartTile;

/// Locked door tile. Solid until opened by a key, then it becomes air.
#[derive(Clone, Copy, Debug, Default)]
pub struct DoorTile;

impl AirTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
        ctx.fill(
            d,
            0.0,
            0.0,
            TILE_TEXTURE_SIZE,
            TILE_TEXTURE_SIZE,
            hue.tint(PALETTE.background),
        );
    }
}

impl WallTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext) {
        ctx.fill(
            d,
            0.0,
            0.0,
            TILE_TEXTURE_SIZE,
            TILE_TEXTURE_SIZE,
            WALL_COLOR,
        );
    }
}

impl SpikeTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
        // Spike blocks are wall blocks with tinted teeth, so they blend into
        // the surrounding masonry instead of reading as a different material.
        ctx.fill(
            d,
            0.0,
            0.0,
            TILE_TEXTURE_SIZE,
            TILE_TEXTURE_SIZE,
            WALL_COLOR,
        );

        // Every texel belongs to its nearest active face, just like grate art.
        // Drawing faces one after another used to let a later face overwrite a
        // socket or throat at a corner; a single owner makes the detail miter.
        let faces = SpikeFaces::around(ctx);
        let size = TILE_TEXTURE_SIZE as i32;
        let panels: Vec<(Direction, Vec<f32>)> = Direction::ALL
            .into_iter()
            .filter(|&dir| faces.has(dir))
            .map(|dir| (dir, spike_base_offsets(faces, dir, [4.0, 8.0, 12.0])))
            .collect();

        for y in 0..size {
            for x in 0..size {
                let mut nearest: Option<(i32, i32, &Vec<f32>)> = None;
                for &(dir, ref centers) in &panels {
                    let (u, v) = spike_face_coords(dir, x, y, size);
                    if nearest.is_none_or(|(best_v, _, _)| v < best_v) {
                        nearest = Some((v, u, centers));
                    }
                }

                let Some((v, u, centers)) = nearest else {
                    continue;
                };
                let Some(gray) = spike_detail_gray(v, u, centers) else {
                    continue;
                };
                ctx.fill(d, x as f32, y as f32, 1.0, 1.0, hue.tint(gray));
            }
        }
    }
}

impl PufferTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
        // The hazard is announced by the fish itself, not by a different floor.
        AirTile::draw(d, ctx, hue);
    }
}

impl DartTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext) {
        // Same masonry as a wall; the dart layer draws the gun on top.
        WallTile::draw(d, ctx);
    }
}

impl DoorTile {
    pub fn draw(d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
        // Doors sit in wall masonry: draw wall base, then a tinted door panel.
        WallTile::draw(d, ctx);

        let size = TILE_TEXTURE_SIZE;
        let frame = hue.tint_wall_outline();
        let inner = hue.tint_wall_outline_inner();
        let panel = hue.tint(PALETTE.gem_shadow);
        let panel_light = hue.tint(PALETTE.gem_light);

        // Inset panel.
        ctx.fill(d, 2.0, 1.0, size - 4.0, size - 2.0, frame);
        ctx.fill(d, 3.0, 2.0, size - 6.0, size - 4.0, inner);
        ctx.fill(d, 4.0, 3.0, size - 8.0, size - 6.0, panel);
        // Keyhole/light accent.
        ctx.fill(d, 7.0, 6.0, 2.0, 1.0, panel_light);
        ctx.fill(d, 7.0, 7.0, 2.0, 3.0, panel_light);
        ctx.fill(d, 6.0, 9.0, 4.0, 1.0, panel_light);
    }
}

impl CellType {
    /// Draws this cell's tile using a read-only view of its neighbours.
    pub fn draw(self, d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
        match self {
            CellType::Air => AirTile::draw(d, ctx, hue),
            CellType::Wall => WallTile::draw(d, ctx),
            CellType::Spike => SpikeTile::draw(d, ctx, hue),
            CellType::Puffer => PufferTile::draw(d, ctx, hue),
            CellType::Dart => DartTile::draw(d, ctx),
            CellType::Door => DoorTile::draw(d, ctx, hue),
        }

        // Solid blocks use the same air-facing outline as walls.
        if matches!(
            self,
            CellType::Wall | CellType::Spike | CellType::Dart | CellType::Door
        ) {
            draw_wall_borders(d, ctx, hue);
        }
    }
}

/// Which sides and corners of a wall need the air-facing border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WallBorderMask {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    up_left: bool,
    up_right: bool,
    down_left: bool,
    down_right: bool,
}

impl WallBorderMask {
    fn around(ctx: &TileContext) -> Self {
        // Open floor includes Puffer cells: a wall bordering a puffer tile
        // must still draw its outline, since the puffer is walkable floor.
        let open = |dx: i32, dy: i32| {
            matches!(
                ctx.kind_at(dx, dy),
                Some(CellType::Air) | Some(CellType::Puffer)
            )
        };
        Self {
            up: ctx.neighbor_is_open(Direction::Up),
            down: ctx.neighbor_is_open(Direction::Down),
            left: ctx.neighbor_is_open(Direction::Left),
            right: ctx.neighbor_is_open(Direction::Right),
            up_left: open(-1, -1),
            up_right: open(1, -1),
            down_left: open(-1, 1),
            down_right: open(1, 1),
        }
    }
}

/// Draws a two-step border on each wall side that faces an air cell.
///
/// The step touching the floor uses the bright outline gray; the step behind
/// it uses a grayer shade. Perpendicular steps meet as an L-shaped miter, and
/// diagonal air cells get a 2x2 corner so the band stays continuous.
fn draw_wall_borders(d: &mut dyn Renderer, ctx: &TileContext, hue: Hue) {
    let size = TILE_TEXTURE_SIZE;
    let step = AIR_BORDER_STEP_TEXELS;
    let mask = WallBorderMask::around(ctx);
    let outer = hue.tint_wall_outline();
    let inner = hue.tint_wall_outline_inner();

    // Inner step first: the outer step is drawn on top so convex corners keep
    // their bright L instead of being clipped by the grayer band.
    if mask.up {
        ctx.fill(d, 0.0, step, size, step, inner);
    }
    if mask.down {
        ctx.fill(d, 0.0, size - 2.0 * step, size, step, inner);
    }
    if mask.left {
        ctx.fill(d, step, 0.0, step, size, inner);
    }
    if mask.right {
        ctx.fill(d, size - 2.0 * step, 0.0, step, size, inner);
    }

    if mask.up {
        ctx.fill(d, 0.0, 0.0, size, step, outer);
    }
    if mask.down {
        ctx.fill(d, 0.0, size - step, size, step, outer);
    }
    if mask.left {
        ctx.fill(d, 0.0, 0.0, step, size, outer);
    }
    if mask.right {
        ctx.fill(d, size - step, 0.0, step, size, outer);
    }

    // Only fill a diagonal corner when neither orthogonal side is already
    // outlined; otherwise the L above has already mitred that corner.
    // The 2×2 patch is filled with `inner` first, then the extreme corner
    // pixel is painted `outer` on top. This keeps the bright anchor visible
    // while making the surrounding area symmetric instead of an asymmetric L.
    if mask.up_left && !mask.up && !mask.left {
        ctx.fill(d, 0.0, 0.0, 2.0 * step, 2.0 * step, inner);
        ctx.fill(d, 0.0, 0.0, step, step, outer);
    }
    if mask.up_right && !mask.up && !mask.right {
        ctx.fill(d, size - 2.0 * step, 0.0, 2.0 * step, 2.0 * step, inner);
        ctx.fill(d, size - step, 0.0, step, step, outer);
    }
    if mask.down_left && !mask.down && !mask.left {
        ctx.fill(d, 0.0, size - 2.0 * step, 2.0 * step, 2.0 * step, inner);
        ctx.fill(d, 0.0, size - step, step, step, outer);
    }
    if mask.down_right && !mask.down && !mask.right {
        ctx.fill(
            d,
            size - 2.0 * step,
            size - 2.0 * step,
            2.0 * step,
            2.0 * step,
            inner,
        );
        ctx.fill(d, size - step, size - step, step, step, outer);
    }
}

/// One cell of the level grid.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub kind: CellType,
}

impl Cell {
    fn new(kind: CellType) -> Self {
        Self { kind }
    }
}

/// The level: a fixed-size grid of cells with a pixel-space origin.
#[derive(Clone)]
pub struct Grid {
    width: usize,
    height: usize,
    cells: Vec<Cell>,
    origin: Vec2,
}

impl Grid {
    /// Builds a grid from the hand-authored [`MAP`], positioned at `origin`.
    #[allow(dead_code)]
    pub fn from_map(origin: Vec2) -> Self {
        let height = MAP.len();
        let width = MAP.first().map_or(0, |row| row.len());
        let mut cells = Vec::with_capacity(width * height);

        for row in MAP {
            for tile in row.chars() {
                let kind = match tile {
                    '#' => CellType::Wall,
                    _ => CellType::Air,
                };
                cells.push(Cell::new(kind));
            }
        }

        Self {
            width,
            height,
            cells,
            origin,
        }
    }

    /// Builds a grid of `width` x `height` cells all containing `kind`.
    pub fn filled(width: usize, height: usize, kind: CellType, origin: Vec2) -> Self {
        Self {
            width,
            height,
            cells: vec![Cell::new(kind); width * height],
            origin,
        }
    }

    #[allow(dead_code)]
    pub fn width(&self) -> usize {
        self.width
    }

    #[allow(dead_code)]
    pub fn height(&self) -> usize {
        self.height
    }

    /// Whether `(x, y)` lies inside the grid bounds.
    pub fn in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.width as i32 && y < self.height as i32
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if self.in_bounds(x, y) {
            Some(y as usize * self.width + x as usize)
        } else {
            None
        }
    }

    /// The cell at `(x, y)`, if it is inside the grid.
    pub fn cell(&self, x: i32, y: i32) -> Option<&Cell> {
        self.index(x, y).map(|index| &self.cells[index])
    }

    /// Changes the kind of the cell at `(x, y)`. Out-of-bounds writes are ignored.
    pub fn set(&mut self, x: i32, y: i32, kind: CellType) {
        if let Some(index) = self.index(x, y) {
            self.cells[index].kind = kind;
        }
    }

    /// Whether the player can enter the cell at `(x, y)`.
    pub fn is_walkable(&self, x: i32, y: i32) -> bool {
        self.cell(x, y)
            .is_some_and(|cell| matches!(cell.kind, CellType::Air | CellType::Puffer))
    }

    /// Directions from `(x, y)` to adjacent solid cells the jelly can stick to.
    ///
    /// Floors come first so an ordinary corridor keeps the familiar resting
    /// pose; out-of-bounds edges are skipped instead of acting as surfaces.
    pub fn solid_neighbors(&self, x: i32, y: i32) -> impl Iterator<Item = Direction> + '_ {
        [
            Direction::Down,
            Direction::Left,
            Direction::Right,
            Direction::Up,
        ]
        .into_iter()
        .filter(move |&dir| {
            let (dx, dy) = dir.delta();
            self.in_bounds(x + dx, y + dy) && !self.is_walkable(x + dx, y + dy)
        })
    }

    /// Number of orthogonally adjacent walkable cells around `(x, y)`.
    pub fn walkable_neighbor_count(&self, x: i32, y: i32) -> usize {
        let mut count = 0;
        for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
            if self.is_walkable(x + dx, y + dy) {
                count += 1;
            }
        }
        count
    }

    /// Every walkable cell in the grid.
    #[allow(dead_code)]
    pub fn walkable_cells(&self) -> Vec<(i32, i32)> {
        let mut cells = Vec::new();
        for y in 0..self.height as i32 {
            for x in 0..self.width as i32 {
                if self.is_walkable(x, y) {
                    cells.push((x, y));
                }
            }
        }
        cells
    }

    /// Shortest-path distance from `start` through walkable cells and doors.
    /// Doors are treated as traversable for reachability/placement analysis.
    pub fn distances_from(&self, start: (i32, i32)) -> HashMap<(i32, i32), u32> {
        let mut distances = HashMap::new();
        let passable = |x, y| {
            self.cell(x, y).is_some_and(|c| {
                matches!(c.kind, CellType::Air | CellType::Puffer | CellType::Door)
            })
        };
        if !passable(start.0, start.1) {
            return distances;
        }

        distances.insert(start, 0);
        let mut queue = VecDeque::from([start]);

        while let Some(cell) = queue.pop_front() {
            let distance = distances[&cell];
            for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                let next = (cell.0 + dx, cell.1 + dy);
                if passable(next.0, next.1) && !distances.contains_key(&next) {
                    distances.insert(next, distance + 1);
                    queue.push_back(next);
                }
            }
        }

        distances
    }

    /// Centre of a cell in pixel space.
    pub fn cell_center(&self, cell: (i32, i32)) -> Vec2 {
        Vec2::new(
            self.origin.x + (cell.0 as f32 + 0.5) * CELL_SIZE,
            self.origin.y + (cell.1 as f32 + 0.5) * CELL_SIZE,
        )
    }

    /// Read-only drawing context for one cell.
    pub fn context(&self, cell: (i32, i32)) -> TileContext<'_> {
        TileContext {
            grid: self,
            cell,
            left: self.origin.x + cell.0 as f32 * CELL_SIZE,
            top: self.origin.y + cell.1 as f32 * CELL_SIZE,
        }
    }

    /// The last walkable cell reached by sliding from `from` in `dir`.
    ///
    /// The player stops just before the first blocking cell (or the grid edge).
    pub fn slide_target(&self, from: (i32, i32), dir: Direction) -> (i32, i32) {
        let (dx, dy) = dir.delta();
        let mut current = from;

        loop {
            let next = (current.0 + dx, current.1 + dy);
            if self.is_walkable(next.0, next.1) {
                current = next;
            } else {
                return current;
            }
        }
    }

    /// Draws only the cells that can touch `view`. Everything farther away is
    /// covered by the wall-coloured clear, so there is no need to issue draw
    /// calls for the thousands of off-screen tiles every frame.
    pub fn draw(&self, d: &mut dyn Renderer, hue: Hue, view: Rect) {
        let xs = visible_cell_bounds(view.x, view.x + view.width, self.origin.x, self.width);
        let ys = visible_cell_bounds(view.y, view.y + view.height, self.origin.y, self.height);

        for y in ys {
            for x in xs.clone() {
                // The ranges are clamped to the grid, so indexing is in bounds.
                let cell = &self.cells[y as usize * self.width + x as usize];
                let left = self.origin.x + x as f32 * CELL_SIZE;
                let top = self.origin.y + y as f32 * CELL_SIZE;
                let ctx = TileContext {
                    grid: self,
                    cell: (x, y),
                    left,
                    top,
                };
                cell.kind.draw(d, &ctx, hue);
            }
        }
    }
}

/// Cell indices whose tiles can touch the world-space span `min..max`.
///
/// The extra cell of padding keeps outlines and any art that reaches slightly
/// past a tile's own bounds in the draw list even at the screen edge.
fn visible_cell_bounds(min: f32, max: f32, origin: f32, count: usize) -> RangeInclusive<i32> {
    let first = ((min - CELL_SIZE - origin) / CELL_SIZE).floor() as i32;
    let last = ((max + CELL_SIZE - origin) / CELL_SIZE).floor() as i32;
    first.max(0)..=last.min(count as i32 - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_is_well_formed() {
        let grid = Grid::from_map(Vec2::new(0.0, 0.0));
        assert_eq!(grid.width(), MAP[0].len());
        assert_eq!(grid.height(), MAP.len());

        let distances = grid.distances_from((1, 1));
        assert!(distances.len() > 1);
    }

    #[test]
    fn visible_cell_bounds_culls_without_gaps() {
        // One cell of margin on each side of the view, clamped to the grid.
        assert_eq!(
            visible_cell_bounds(3.0 * CELL_SIZE, 6.0 * CELL_SIZE, 0.0, 10),
            2..=7
        );
        // A view fully outside the grid produces an empty range in both ways.
        assert!(visible_cell_bounds(-100.0, -50.0, 0.0, 10).is_empty());
        assert!(visible_cell_bounds(1000.0, 1100.0, 0.0, 10).is_empty());
        // The grid's pixel origin is accounted for.
        assert_eq!(visible_cell_bounds(50.0, 82.0, 18.0, 10), 0..=3);
    }

    #[test]
    fn slide_only_stops_at_walls() {
        let mut grid = Grid::filled(7, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        for x in 1..=5 {
            grid.set(x, 1, CellType::Air);
        }
        // A branch joining the middle of the corridor.
        grid.set(3, 2, CellType::Air);

        assert_eq!(grid.slide_target((3, 1), Direction::Right), (5, 1));

        // Backing out does not stop at the branch: the movement rule is
        // "slide until a wall", which is exactly why generation must avoid
        // one-way traps.
        assert_eq!(grid.slide_target((5, 1), Direction::Left), (1, 1));
    }

    #[test]
    fn solid_neighbors_skip_air_and_out_of_bounds_edges() {
        let mut grid = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        grid.set(1, 2, CellType::Wall);
        grid.set(2, 1, CellType::Door);

        assert_eq!(
            grid.solid_neighbors(1, 1).collect::<Vec<_>>(),
            vec![Direction::Down, Direction::Right]
        );
        // The map edge is not a surface the jelly can grab.
        assert_eq!(grid.solid_neighbors(0, 0).count(), 0);
    }

    #[test]
    fn tile_context_can_query_neighbors_without_mutating_the_grid() {
        let mut grid = Grid::filled(3, 3, CellType::Air, Vec2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Wall);
        grid.set(2, 1, CellType::Spike);

        let ctx = TileContext {
            grid: &grid,
            cell: (1, 1),
            left: 0.0,
            top: 0.0,
        };
        assert_eq!(ctx.kind(), CellType::Wall);
        assert_eq!(ctx.neighbor(Direction::Up), Some(CellType::Air));
        assert_eq!(ctx.neighbor(Direction::Down), Some(CellType::Air));
        assert_eq!(ctx.neighbor(Direction::Left), Some(CellType::Air));
        assert_eq!(ctx.neighbor(Direction::Right), Some(CellType::Spike));
        assert_eq!(ctx.kind_at(1, -1), Some(CellType::Air));
        assert_eq!(ctx.kind_at(0, 0), Some(CellType::Wall));
        assert!(ctx.neighbor_is_air(Direction::Up));
        assert!(!ctx.neighbor_is_air(Direction::Right));

        // Out-of-bounds neighbours are reported as absent.
        let edge = TileContext {
            grid: &grid,
            cell: (0, 0),
            left: 0.0,
            top: 0.0,
        };
        assert_eq!(edge.neighbor(Direction::Up), None);
        assert_eq!(edge.neighbor(Direction::Left), None);
        assert_eq!(edge.neighbor(Direction::Down), Some(CellType::Air));
    }

    #[test]
    fn wall_borders_fill_inner_corners_for_continuity() {
        // Only the air cell at the top-left is open. The wall at the
        // bottom-right sees it diagonally while both orthogonal neighbours are
        // walls, so its top-left corner must be filled to connect the two
        // perpendicular borders that meet there.
        let mut grid = Grid::filled(2, 2, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(0, 0, CellType::Air);

        let ctx = TileContext {
            grid: &grid,
            cell: (1, 1),
            left: 0.0,
            top: 0.0,
        };
        assert_eq!(
            WallBorderMask::around(&ctx),
            WallBorderMask {
                up_left: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn spike_faces_come_from_open_neighbours() {
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(1, 0, CellType::Air);
        grid.set(0, 1, CellType::Air);

        let ctx = TileContext {
            grid: &grid,
            cell: (1, 1),
            left: 0.0,
            top: 0.0,
        };
        assert_eq!(
            SpikeFaces::around(&ctx),
            SpikeFaces {
                up: true,
                left: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn spike_faces_share_the_same_local_layout() {
        let size = TILE_TEXTURE_SIZE as i32;
        let last = size - 1;

        assert_eq!(spike_face_coords(Direction::Up, 3, 2, size), (3, 2));
        assert_eq!(
            spike_face_coords(Direction::Down, 3, last - 2, size),
            (3, 2)
        );
        assert_eq!(spike_face_coords(Direction::Left, 2, 3, size), (3, 2));
        assert_eq!(
            spike_face_coords(Direction::Right, last - 2, 3, size),
            (3, 2)
        );
    }

    #[test]
    fn spike_details_have_no_overlapping_layers() {
        let centers = [8.0];

        assert_eq!(spike_detail_gray(5, 8, &centers), Some(PALETTE.spike_slot));
        assert_eq!(spike_detail_gray(6, 8, &centers), Some(PALETTE.spike_slot));
        assert_eq!(spike_detail_gray(7, 8, &centers), Some(PALETTE.spike_body));
        assert_eq!(
            spike_detail_gray(4, 8, &centers),
            Some(PALETTE.spike_highlight)
        );
        assert_eq!(
            spike_detail_gray(4, 9, &centers),
            Some(PALETTE.spike_highlight)
        );
        assert_eq!(spike_detail_gray(2, 9, &centers), None);
        assert_eq!(spike_detail_gray(8, 8, &centers), None);
    }

    #[test]
    fn corner_spikes_yield_instead_of_overlapping() {
        let faces = SpikeFaces {
            up: true,
            left: true,
            ..Default::default()
        };

        assert_eq!(
            spike_base_offsets(faces, Direction::Up, [4.0, 8.0, 12.0]),
            vec![8.0, 12.0]
        );
        assert_eq!(
            spike_base_offsets(faces, Direction::Left, [4.0, 8.0, 12.0]),
            vec![8.0, 12.0]
        );
        assert_eq!(
            spike_base_offsets(faces, Direction::Right, [-5.0, 0.0, 5.0]),
            vec![0.0, 5.0]
        );
        assert_eq!(
            spike_base_offsets(SpikeFaces::default(), Direction::Up, [4.0, 8.0, 12.0]),
            vec![4.0, 8.0, 12.0]
        );
    }
}
