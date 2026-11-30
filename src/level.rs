use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::{HUD_PANEL_HEIGHT, MAX_VISIBLE_CELLS, MIN_UPSCALE};
use crate::coins::Coins;
use crate::darts::{Darts, MAX_FREE_TILES, MIN_FREE_TILES};
use crate::effects::Effects;
use crate::grates::{GrateFaces, Grates};
use crate::grid::{CELL_SIZE, CellType, Direction, Grid, TILE_SCALE};
use crate::keys::{Keys, MAX_HELD_KEYS};
use crate::palette::Hue;
use crate::puffer::Puffers;
use crate::render::Vec2;
use crate::spikes::Spikes;

/// Size of the face grid used to grow the polyomino.
const FACE_WIDTH: usize = 5;
const FACE_HEIGHT: usize = 4;

/// Number of faces carved into a fully grown level.
const FACES_PER_LEVEL: usize = 14;

/// Face grid used for each level. Early levels grow inside a small patch of
/// slots, so their rooms sit close together instead of sprawling across the
/// full lattice.
fn face_grid_for_level(number: u32) -> (usize, usize) {
    match number {
        1 => (3, 3),
        2 => (4, 3),
        3 => (4, 4),
        _ => (FACE_WIDTH, FACE_HEIGHT),
    }
}

/// Faces used to grow each level. The first levels are deliberately compact so
/// the whole maze fits on screen; later levels ramp up to the full grid.
fn faces_for_level(number: u32) -> usize {
    let (width, height) = face_grid_for_level(number);
    (6 + number.saturating_sub(1) as usize * 3)
        .min(FACES_PER_LEVEL)
        .min(width * height)
}

/// How many coins a level asks for. Early runs stay short instead of sending
/// the player across the whole dungeon for twelve or more pickups.
fn wanted_coins(number: u32) -> usize {
    (4 + number as usize * 2).min(28)
}

/// Hazard budgets. The opening levels get a light sprinkling; the later levels
/// reach the original dense gauntlets.
fn wanted_spikes(number: u32) -> usize {
    (6 + number as usize).min(36)
}

fn wanted_grates(number: u32) -> usize {
    (3 + number as usize).min(22)
}

/// Longest spike wall allowed in the opening levels. Full room sides still
/// teach the hazard, but the first few levels avoid the long corridor
/// gauntlets that later levels use.
fn max_spike_wall_for_level(number: u32) -> usize {
    match number {
        1 => 5,
        2 => 6,
        3 => 7,
        _ => usize::MAX,
    }
}

/// Size of the slot reserved for one room. Rooms are placed near the centre of
/// their slot, so corridors between adjacent slots stay short.
const SLOT_WIDTH: i32 = 7;
const SLOT_HEIGHT: i32 = 7;

/// Room dimensions are chosen from this range. Every room is at least 3x3 so
/// an open room is always large enough to host a pufferfish.
const MIN_ROOM: i32 = 3;
const MAX_ROOM: i32 = 5;

/// Direction deltas used while growing the face polyomino.
const FACE_DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

/// Hue change between neighbouring nodes of the generation graph.
/// Coprime with 360 so nearby rooms do not share a tint.
const HUE_X_DEGREES: f32 = 29.0;
const HUE_Y_DEGREES: f32 = 17.0;

/// Extra cells of slack beyond the largest possible camera view. The camera can
/// lead a slide and scale changes round at their thresholds, so generation is
/// stricter than the literal 15-cell cap.
const VIEW_MARGIN_CELLS: f32 = 2.0;

/// The full-width HUD hides the top slice of the world. Its height is constant
/// in canvas texels at every upscale, so it can be converted to cells once.
const HUD_PANEL_CELLS: f32 =
    (HUD_PANEL_HEIGHT as f32 / MIN_UPSCALE as f32) / (CELL_SIZE / TILE_SCALE);

/// Half the camera view generation must account for, in world pixels. A slide
/// starts with no look-ahead, so this is how far a player can see when deciding
/// which way to go. Large windows can reveal up to [`MAX_VISIBLE_CELLS`] cells
/// per axis, but the full-width HUD covers part of the vertical view.
const VIEW_HALF_WIDTH: f32 = (MAX_VISIBLE_CELLS + VIEW_MARGIN_CELLS) * CELL_SIZE * 0.5;
const VIEW_HALF_HEIGHT: f32 =
    (MAX_VISIBLE_CELLS - HUD_PANEL_CELLS + VIEW_MARGIN_CELLS) * CELL_SIZE * 0.5;

type Point = (i32, i32);
type Edge = (Point, Point);
/// Slide impacts keyed by the landing cell and travel direction, with every
/// stopping position that can produce them.
type ImpactStarts = HashMap<(Point, Direction), Vec<Point>>;

/// Whether an instantly lethal hazard cell is fully on screen when a slide
/// begins at `from`.
///
/// The player cannot steer mid-slide, so pressing a direction is the only
/// chance to notice a grate or a pufferfish centre before hitting it. The view
/// bound covers the largest upscaled window, and reserving half a cell keeps the
/// whole hazard tile inside the frame.
fn hazard_visible(from: Point, hazard: Point) -> bool {
    let dx = (hazard.0 - from.0).unsigned_abs() as f32 * CELL_SIZE;
    let dy = (hazard.1 - from.1).unsigned_abs() as f32 * CELL_SIZE;
    dx <= VIEW_HALF_WIDTH - CELL_SIZE * 0.5 && dy <= VIEW_HALF_HEIGHT - CELL_SIZE * 0.5
}

/// A generated level skeleton.
///
/// Each active lattice node gets a room placed somewhere inside its slot, so
/// rooms are jittered instead of sitting on a visible grid. A sparse subset of
/// the candidate connections is kept, producing a maze rather than a full grid
/// of corridors. Rooms can be open plazas or contain central furniture.
struct Layout {
    cells: HashSet<Point>,
    stops: HashSet<Point>,
    rooms: Vec<Room>,
    /// Generation-graph node (lattice point) owning each room cell.
    room_node_by_cell: HashMap<Point, Point>,
    /// Long walls along one side of each corridor. Each run spans between two
    /// direction-change cells, so it can become a full spike wall.
    corridor_walls: Vec<Vec<Point>>,
}

#[derive(Clone, Copy, Debug)]
struct Room {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Room {
    fn corners(self) -> [Point; 4] {
        [
            (self.x, self.y),
            (self.x + self.w - 1, self.y),
            (self.x, self.y + self.h - 1),
            (self.x + self.w - 1, self.y + self.h - 1),
        ]
    }
}

/// One procedurally generated level: terrain, hazards, collectibles, and a
/// spawn point.
pub struct Level {
    pub grid: Grid,
    pub coins: Coins,
    pub keys: Keys,
    pub spikes: Spikes,
    pub puffers: Puffers,
    pub grates: Grates,
    pub darts: Darts,
    pub effects: Effects,
    pub spawn: (i32, i32),
    pub number: u32,
    /// Hue of each reachable slide node, inherited from its generation-graph
    /// room node.
    node_hues: HashMap<Point, Hue>,
}

impl Level {
    /// Generates level `number` from a run seed.
    ///
    /// The same inputs always produce the same level, which keeps generation
    /// reproducible and easy to test. Layouts whose slide graph can strand the
    /// player are deterministically retried with a derived seed.
    pub fn generate(run_seed: u64, number: u32) -> Self {
        let base_seed = run_seed ^ (number as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let (face_width, face_height) = face_grid_for_level(number);

        for attempt in 0..32u64 {
            let seed = base_seed.wrapping_add(attempt.wrapping_mul(0xA24B_AED4_963E_E407));
            let mut rng = Rng::new(seed);

            let layout =
                generate_layout(&mut rng, face_width, face_height, faces_for_level(number));
            let grid = build_grid(&layout.cells);
            let spawn = choose_spawn(&layout, &grid, &mut rng);

            if safe_collectible_cells(&grid, spawn).is_none() {
                continue;
            }

            if let Some(level) = finish_level(&layout, grid, spawn, number, &mut rng, true) {
                return level;
            }
        }

        // Retry without grates if the grate placements consistently make the
        // safe slide component too small. This keeps generation robust while
        // still giving almost every level the new hazard.
        for attempt in 0..32u64 {
            let seed = base_seed.wrapping_add(attempt.wrapping_mul(0xA24B_AED4_963E_E407));
            let mut rng = Rng::new(seed);

            let layout =
                generate_layout(&mut rng, face_width, face_height, faces_for_level(number));
            let grid = build_grid(&layout.cells);
            let spawn = choose_spawn(&layout, &grid, &mut rng);

            if safe_collectible_cells(&grid, spawn).is_none() {
                continue;
            }

            if let Some(level) = finish_level(&layout, grid, spawn, number, &mut rng, false) {
                return level;
            }
        }

        // Extremely unlikely: fall back to the base layout without the strict
        // hazard checks so generation still produces a playable level.
        let mut rng = Rng::new(base_seed);
        let layout = generate_layout(&mut rng, face_width, face_height, faces_for_level(number));
        let grid = build_grid(&layout.cells);
        let spawn = choose_spawn(&layout, &grid, &mut rng);
        finish_level_unchecked(&layout, grid, spawn, number, &mut rng)
    }

    /// Builds a hand-authored level from its parts.
    ///
    /// Tutorial levels use this instead of the procedural generator: their maps
    /// are tiny, each one introduces exactly one idea, and every cell keeps a
    /// single calm hue so the teaching art does not compete with the hazard.
    pub fn from_parts(
        grid: Grid,
        coins: impl IntoIterator<Item = Point>,
        keys: impl IntoIterator<Item = Point>,
        grates: HashMap<Point, GrateFaces>,
        darts: HashMap<Point, Direction>,
        spawn: Point,
        number: u32,
    ) -> Self {
        let hue = Hue::from_degrees(174.0);
        let node_hues = grid
            .walkable_cells()
            .into_iter()
            .map(|cell| (cell, hue))
            .collect();
        let seed = 0x5A17_5EED + number as u64;

        Self {
            spikes: Spikes::new(&grid, seed),
            puffers: Puffers::new(&grid, seed ^ 0xA5A5_0000),
            grates: Grates::new(grates, seed),
            darts: Darts::new(darts),
            effects: Effects::new(seed),
            grid,
            coins: Coins::new(coins),
            keys: Keys::new(keys),
            spawn,
            number,
            node_hues,
        }
    }

    /// Hue belonging to a stopping cell in the generation slide graph.
    pub fn hue_at(&self, node: (i32, i32)) -> Hue {
        self.node_hues.get(&node).copied().unwrap_or_else(|| {
            self.node_hues
                .get(&self.spawn)
                .copied()
                .unwrap_or(Hue::from_degrees(0.0))
        })
    }
}

fn finish_level(
    layout: &Layout,
    mut grid: Grid,
    spawn: Point,
    number: u32,
    rng: &mut Rng,
    grates_enabled: bool,
) -> Option<Level> {
    place_spikes(
        &mut grid,
        &layout.rooms,
        &layout.corridor_walls,
        spawn,
        rng,
        number,
    );

    let placements = if grates_enabled {
        let impacts = slide_impacts(&grid, spawn);
        place_grates(
            &grid,
            &layout.rooms,
            &layout.corridor_walls,
            spawn,
            &impacts,
            rng,
            number,
        )
    } else {
        HashMap::new()
    };
    if grates_enabled && placements.is_empty() {
        return None;
    }
    let grates = Grates::new(placements, rng.next_u64());

    // Grates make some slides permanently fatal. Use a hazard-aware graph so
    // coins and puffer placement are based on cells the player can reach
    // without dying to static hazards.
    let reachable_baseline = reachable_cells_with_grates(&grid, spawn, &grates);

    if place_puffers(&mut grid, spawn, &reachable_baseline, &grates, rng, number) == 0 {
        // Pufferfish are part of the intended hazard mix, but a placement that
        // blocks exploration/connectivity must not be accepted.
        return None;
    }

    // Pufferfish cells are always deadly on contact, so collectibles must come
    // from paths that do not require touching/entering a puffer cell.
    let safe = safe_collectible_cells_with_hazards(&grid, spawn, &grates)?;
    let reachable_after = reachable_cells_with_hazards(&grid, spawn, &grates);
    let reachable_plain = reachable_cells(&grid, spawn);

    // Avoid levels where hazards cut off most of the explorable dungeon.
    if reachable_baseline.len() >= 20
        && reachable_after.len() * 100 / reachable_baseline.len().max(1) < 45
    {
        return None;
    }
    if reachable_plain.len() >= 20
        && reachable_after.len() * 100 / reachable_plain.len().max(1) < 25
    {
        return None;
    }

    let mut coins = None;
    for _ in 0..8 {
        let candidate = choose_coins(&grid, spawn, &safe, rng, number);
        if candidate.is_empty() {
            return None;
        }
        if !has_coin_straight_run(&candidate, 4) {
            coins = Some(candidate);
            break;
        }
        coins = Some(candidate);
    }
    let coins = coins?;
    if has_coin_straight_run(&coins, 4) {
        return None;
    }

    // Turrets go last so every other hazard's placement and every solvability
    // check sees exactly the layout it was designed for. Placement validates
    // the final grid instead.
    let dart_placements = place_darts(&mut grid, spawn, &reachable_after, &grates, rng, number);

    let spikes = Spikes::new(&grid, rng.next_u64());
    let puffers = Puffers::new(&grid, rng.next_u64());
    let darts = Darts::new(dart_placements);
    let effects = Effects::new(rng.next_u64());
    // Door placement uses hazard-aware reachability; pass grates as empty for simplicity.
    let (mut keys, mut door_placements) =
        place_keys_and_doors(&mut grid, spawn, &coins, &grates, rng, number);

    let doors_valid = |grid: &mut Grid, spawn: Point, grates: &Grates, doors: &[Point]| -> bool {
        if safe_collectible_cells_with_hazards(grid, spawn, grates).is_none() {
            return false;
        }
        let before = reachable_cells_with_grates(grid, spawn, grates);
        let plain = reachable_cells(grid, spawn);
        let open = reachable_cells_with_hazards_doors_passable(grid, spawn, grates);
        if before.len() >= 20 && open.len() * 100 / before.len() < 45 {
            return false;
        }
        if plain.len() >= 20 && open.len() * 100 / plain.len() < 25 {
            return false;
        }
        // Keys have to be collectible without spending any of them, and every
        // door must lock away at least one coin on its own.
        let closed = reachable_cells_with_hazards_blocking_doors(grid, spawn, grates);
        if keys.cells().any(|c| !closed.contains(&c)) {
            return false;
        }
        if !doors
            .iter()
            .copied()
            .all(|door| door_is_required(grid, spawn, grates, &open, &coins, door))
        {
            return false;
        }
        let reachable = puffer_targets_with_doors_passable(grid, spawn, grates);
        for y in 0..grid.height() as i32 {
            for x in 0..grid.width() as i32 {
                if grid.cell(x, y).is_some_and(|c| c.kind == CellType::Puffer) {
                    let hittable =
                        (-1..=1).any(|dy| (-1..=1).any(|dx| reachable.contains(&(x + dx, y + dy))));
                    if !hittable {
                        return false;
                    }
                }
            }
        }
        true
    };

    if !doors_valid(&mut grid, spawn, &grates, &door_placements) {
        for d in door_placements.drain(..) {
            grid.set(d.0, d.1, CellType::Air);
        }
        keys = Keys::new(Vec::new());
    }
    let node_hues = build_node_hues(&grid, spawn, layout);

    Some(Level {
        grid,
        coins,
        keys,
        spikes,
        puffers,
        grates,
        darts,
        effects,
        spawn,
        number,
        node_hues,
    })
}

/// Last-resort level builder used only if every retry fails. It skips the
/// strict solvability gate so generation cannot fail outright.
fn finish_level_unchecked(
    layout: &Layout,
    mut grid: Grid,
    spawn: Point,
    number: u32,
    rng: &mut Rng,
) -> Level {
    place_spikes(
        &mut grid,
        &layout.rooms,
        &layout.corridor_walls,
        spawn,
        rng,
        number,
    );
    let grates = Grates::new(HashMap::new(), rng.next_u64());
    let reachable = reachable_cells(&grid, spawn);
    place_puffers(&mut grid, spawn, &reachable, &grates, rng, number);

    let safe = safe_collectible_cells_with_hazards(&grid, spawn, &grates).unwrap_or_default();
    let mut coins = choose_coins(&grid, spawn, &safe, rng, number);
    for _ in 0..4 {
        if !has_coin_straight_run(&coins, 4) {
            break;
        }
        coins = choose_coins(&grid, spawn, &safe, rng, number);
    }
    let dart_placements = place_darts(&mut grid, spawn, &reachable, &grates, rng, number);
    let spikes = Spikes::new(&grid, rng.next_u64());
    let puffers = Puffers::new(&grid, rng.next_u64());
    let darts = Darts::new(dart_placements);
    let effects = Effects::new(rng.next_u64());
    let node_hues = build_node_hues(&grid, spawn, layout);

    Level {
        grid,
        coins,
        keys: Keys::new(Vec::new()),
        spikes,
        puffers,
        grates,
        darts,
        effects,
        spawn,
        number,
        node_hues,
    }
}

fn has_coin_straight_run(coins: &Coins, run: i32) -> bool {
    if run <= 1 {
        return !coins.is_empty();
    }
    for (x, y) in coins.cells() {
        // Check only run starts to avoid duplicate work.
        if !coins.contains((x - 1, y)) {
            let mut ok = true;
            for d in 0..run {
                if !coins.contains((x + d, y)) {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        if !coins.contains((x, y - 1)) {
            let mut ok = true;
            for d in 0..run {
                if !coins.contains((x, y + d)) {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
    }
    false
}

/// Chooses coin cells from the safe collectible set, biasing placement toward
/// exploration: farther reaches, dead ends, and less central areas are favored
/// while still keeping coins spread out across the level.
fn choose_coins(
    grid: &Grid,
    spawn: Point,
    safe: &HashSet<Point>,
    rng: &mut Rng,
    number: u32,
) -> Coins {
    // Open 3x3 plazas can contain cells that no wall-to-wall slide ever
    // crosses. Coins must live on cells the player can actually touch, so
    // filter the distance map through the real movement graph.
    let spawn_distances = grid.distances_from(spawn);
    let mut candidates: Vec<(Point, u32, i32)> = spawn_distances
        .iter()
        .filter_map(|(&cell, &distance)| {
            if cell == spawn
                || !safe.contains(&cell)
                || !grid
                    .cell(cell.0, cell.1)
                    .is_some_and(|cell| cell.kind != CellType::Puffer)
            {
                return None;
            }

            let neighbors = grid.walkable_neighbor_count(cell.0, cell.1) as i32;
            let dead_end_bonus: i32 = match neighbors {
                1 => 14,
                2 => 6,
                _ => 0,
            };
            // Prefer cells that sit away from junction-heavy/main areas.
            let openness_penalty = neighbors.saturating_sub(2) * 2;
            let score = distance as i32 * 4 + dead_end_bonus - openness_penalty;
            Some((cell, distance, score))
        })
        .collect();

    // When enough options exist, avoid very-near cells to promote exploration.
    if candidates.len() > 8 {
        let mut ds: Vec<u32> = candidates.iter().map(|&(_, d, _)| d).collect();
        ds.sort_unstable();
        let near_cutoff = ds[ds.len() / 5]; // drop closest 20% when possible
        let filtered: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|&(_, d, _)| d > near_cutoff)
            .collect();
        if filtered.len() >= wanted_coins(number).min(8) {
            candidates = filtered;
        }
    }

    // Rank by exploration score first, while keeping deterministic ties.
    candidates.sort_by_key(|&(cell, distance, score)| (Reverse(score), Reverse(distance), cell));

    let wanted = wanted_coins(number).min(candidates.len());
    if wanted == 0 {
        return Coins::new(Vec::new());
    }
    if wanted == candidates.len() {
        let mut chosen: Vec<Point> = candidates.iter().map(|&(cell, _, _)| cell).collect();
        rng.shuffle(&mut chosen);
        return Coins::new(chosen);
    }

    let candidate_cells: Vec<Point> = candidates.iter().map(|&(cell, _, _)| cell).collect();
    let candidate_scores: HashMap<Point, i32> = candidates
        .iter()
        .map(|&(cell, _, score)| (cell, score))
        .collect();
    let mut min_sep: HashMap<Point, u32> = candidate_cells
        .iter()
        .map(|&cell| {
            (
                cell,
                (cell.0 - spawn.0).unsigned_abs() + (cell.1 - spawn.1).unsigned_abs(),
            )
        })
        .collect();

    // Greedy farthest-point-style selection: prefer exploratory candidates that
    // are also far from already chosen coins, so coins spread across different
    // paths/areas instead of clustering in one main route.
    let mut chosen: Vec<Point> = Vec::with_capacity(wanted);
    let mut chosen_set: HashSet<Point> = HashSet::new();

    for _ in 0..wanted {
        let best_sep = candidate_cells
            .iter()
            .filter(|cell| !chosen_set.contains(cell))
            .map(|&cell| *min_sep.get(&cell).unwrap_or(&0))
            .max()
            .unwrap_or(0);
        let sep_threshold = best_sep.saturating_mul(3) / 4;

        let mut best_cell = None;
        let mut best_key = (i32::MIN, i32::MIN, 0u32, (i32::MIN, i32::MIN));

        for &cell in &candidate_cells {
            if chosen_set.contains(&cell) {
                continue;
            }
            let sep = *min_sep.get(&cell).unwrap_or(&0);
            let effective_sep = if sep >= sep_threshold { sep } else { 0 };
            let score = *candidate_scores.get(&cell).unwrap_or(&0);
            let dist = *spawn_distances.get(&cell).unwrap_or(&0);
            let jitter = rng.range(12) as i32;
            let key = (effective_sep as i32, score + jitter, dist, cell);
            if best_cell.is_none() || key > best_key {
                best_cell = Some(cell);
                best_key = key;
            }
        }

        let Some(pick) = best_cell.or_else(|| {
            candidate_cells
                .iter()
                .copied()
                .find(|cell| !chosen_set.contains(cell))
        }) else {
            break;
        };

        chosen.push(pick);
        chosen_set.insert(pick);

        for &cell in &candidate_cells {
            if chosen_set.contains(&cell) {
                continue;
            }
            let d = (cell.0 - pick.0).unsigned_abs() + (cell.1 - pick.1).unsigned_abs();
            let entry = min_sep.entry(cell).or_insert(u32::MAX);
            if d < *entry {
                *entry = d;
            }
        }
    }

    rng.shuffle(&mut chosen);
    Coins::new(chosen)
}

/// Places spike traps on room walls and along corridor sides.
///
/// There are two cases:
/// - a single spike in a room corner, where the player can change direction;
/// - a full wall, spanning from one direction-change cell to the other. Long
///   corridor walls are preferred so levels get proper spike gauntlets.
fn place_spikes(
    grid: &mut Grid,
    rooms: &[Room],
    corridor_walls: &[Vec<Point>],
    spawn: Point,
    rng: &mut Rng,
    number: u32,
) {
    let mut corners = Vec::new();
    let mut walls = Vec::new();

    for room in rooms {
        let sides = [
            // Top, bottom, left, right walls of the room.
            (0..room.w)
                .map(|d| (room.x + d, room.y - 1))
                .collect::<Vec<_>>(),
            (0..room.w)
                .map(|d| (room.x + d, room.y + room.h))
                .collect::<Vec<_>>(),
            (0..room.h)
                .map(|d| (room.x - 1, room.y + d))
                .collect::<Vec<_>>(),
            (0..room.h)
                .map(|d| (room.x + room.w, room.y + d))
                .collect::<Vec<_>>(),
        ];

        for side in sides {
            for &cell in &side {
                if spike_candidate(grid, cell, spawn) {
                    corners.push(cell);
                }
            }

            if side.iter().all(|&cell| spike_candidate(grid, cell, spawn)) {
                walls.push(side);
            }
        }
    }

    for wall in corridor_walls {
        if wall.iter().all(|&cell| spike_candidate(grid, cell, spawn)) {
            walls.push(wall.clone());
        }
    }

    corners.sort_unstable();
    corners.dedup();
    walls.sort_unstable();
    walls.dedup();
    walls.retain(|wall| wall.len() <= max_spike_wall_for_level(number));

    rng.shuffle(&mut corners);
    rng.shuffle(&mut walls);

    // Longest walls first: the whole point is to avoid two- and three-cell
    // stubs when a corridor side can be turned into a real gauntlet.
    walls.sort_by_key(|wall| Reverse(wall.len()));

    let budget = wanted_spikes(number);
    let mut placed = 0;
    let mut used = HashSet::new();

    // Leave room for at least one corner spike, then spend the rest on full
    // walls. A wall is only placed when it fits the remaining budget, so a long
    // corridor cannot double the hazard count of an early level.
    let wall_target = budget.saturating_sub(1);
    for wall in &walls {
        if placed >= wall_target {
            break;
        }
        if wall.len() > budget - placed {
            continue;
        }
        if wall.iter().all(|cell| !used.contains(cell)) {
            for &cell in wall {
                used.insert(cell);
                grid.set(cell.0, cell.1, CellType::Spike);
                placed += 1;
            }
        }
    }

    // Ensure the corner case appears, then top up if there is budget left.
    let mut corners_placed = 0;
    for &cell in &corners {
        if placed >= budget && corners_placed > 0 {
            break;
        }
        if used.insert(cell) {
            grid.set(cell.0, cell.1, CellType::Spike);
            placed += 1;
            corners_placed += 1;
        }
    }
}

/// Places directional grates on room walls and corridor sides.
///
/// Grates use the same full-wall distribution as spikes: whole room sides and
/// corridor walls are preferred, with individual wall cells filling the
/// remaining budget. A face is only activated when a reachable slide can slam
/// into it and every such slide starts with the wall already on screen, so no
/// grate can kill a player who never got a chance to see it.
fn place_grates(
    grid: &Grid,
    rooms: &[Room],
    corridor_walls: &[Vec<Point>],
    spawn: Point,
    impacts: &ImpactStarts,
    rng: &mut Rng,
    number: u32,
) -> HashMap<Point, GrateFaces> {
    let mut corners = Vec::new();
    let mut walls = Vec::new();

    for room in rooms {
        let sides = [
            (0..room.w)
                .map(|d| (room.x + d, room.y - 1))
                .collect::<Vec<_>>(),
            (0..room.w)
                .map(|d| (room.x + d, room.y + room.h))
                .collect::<Vec<_>>(),
            (0..room.h)
                .map(|d| (room.x - 1, room.y + d))
                .collect::<Vec<_>>(),
            (0..room.h)
                .map(|d| (room.x + room.w, room.y + d))
                .collect::<Vec<_>>(),
        ];

        for side in sides {
            for &cell in &side {
                if grate_candidate(grid, cell, spawn, impacts) {
                    corners.push(cell);
                }
            }

            if side
                .iter()
                .all(|&cell| grate_candidate(grid, cell, spawn, impacts))
            {
                walls.push(side);
            }
        }
    }

    for wall in corridor_walls {
        if wall
            .iter()
            .all(|&cell| grate_candidate(grid, cell, spawn, impacts))
        {
            walls.push(wall.clone());
        }
    }

    corners.sort_unstable();
    corners.dedup();
    walls.sort_unstable();
    walls.dedup();

    rng.shuffle(&mut corners);
    rng.shuffle(&mut walls);

    // Longest walls first, mirroring the spike gauntlets.
    walls.sort_by_key(|wall| Reverse(wall.len()));

    let budget = wanted_grates(number);
    let mut placed = HashMap::new();

    // Spend most of the budget on intact walls, then top up with single cells.
    let wall_target = budget.saturating_sub(1);
    for wall in &walls {
        if placed.len() >= wall_target {
            break;
        }
        if wall.len() > budget - placed.len() {
            continue;
        }
        if wall.iter().all(|cell| !placed.contains_key(cell)) {
            for &cell in wall {
                let valid = valid_faces(grid, cell, impacts);
                debug_assert!(!valid.is_empty());
                placed.insert(cell, choose_grate_faces(&valid, rng));
            }
        }
    }

    for cell in corners {
        if placed.len() >= budget {
            break;
        }
        if placed.contains_key(&cell) {
            continue;
        }

        let valid = valid_faces(grid, cell, impacts);
        if valid.is_empty() {
            continue;
        }

        placed.insert(cell, choose_grate_faces(&valid, rng));
    }

    placed
}

fn grate_candidate(grid: &Grid, cell: Point, spawn: Point, impacts: &ImpactStarts) -> bool {
    grid.cell(cell.0, cell.1)
        .is_some_and(|cell| cell.kind == CellType::Wall)
        && (cell.0 - spawn.0).abs() + (cell.1 - spawn.1).abs() > 2
        && !valid_faces(grid, cell, impacts).is_empty()
}

fn valid_faces(grid: &Grid, cell: Point, impacts: &ImpactStarts) -> Vec<Direction> {
    Direction::ALL
        .into_iter()
        .filter(|&dir| face_is_hittable(grid, impacts, cell, dir))
        .collect()
}

/// Whether the player can slam into `face` of the wall at `cell` from a slide
/// that already shows the wall on screen.
///
/// The adjacent cell must be walkable, some reachable slide must end there
/// while travelling straight at the wall, and every stopping position that can
/// start such a slide must be able to see the whole wall tile. A face that only
/// borders a pocket, or waits at the end of a longer stretch of corridor than
/// the camera can show, is never activated.
fn face_is_hittable(grid: &Grid, impacts: &ImpactStarts, cell: Point, face: Direction) -> bool {
    let (dx, dy) = face.delta();
    let target = (cell.0 + dx, cell.1 + dy);

    grid.is_walkable(target.0, target.1)
        && impacts
            .get(&(target, face.opposite()))
            .is_some_and(|starts| starts.iter().all(|&from| hazard_visible(from, cell)))
}

/// Picks a uniformly random non-empty subset of the valid faces.
fn choose_grate_faces(valid: &[Direction], rng: &mut Rng) -> GrateFaces {
    debug_assert!(!valid.is_empty());

    let choices = 1usize << valid.len();
    let choice = 1 + rng.range(choices - 1);
    let mut faces = GrateFaces::empty();

    for (index, &dir) in valid.iter().enumerate() {
        if choice & (1 << index) != 0 {
            faces.insert(dir);
        }
    }

    faces
}

/// Number of pufferfish a level would like to place.
fn wanted_puffers(number: u32) -> usize {
    (1 + number as usize / 2).min(6)
}

/// Cells that can host a pufferfish: an empty 3x3 floor area with at least one
/// cell the player can actually reach, and whose centre is visible from every
/// slide that could carry the player onto it. Without the reachability check a
/// puffer could sit in an interior pocket that no slide ever crosses; without
/// the visibility check a long slide could end on an unseen fish.
fn puffer_candidates(
    grid: &Grid,
    spawn: Point,
    reachable: &HashSet<Point>,
    starts_through: &HashMap<Point, Vec<Point>>,
) -> Vec<Point> {
    let width = grid.width() as i32;
    let height = grid.height() as i32;
    let mut candidates = Vec::new();

    for cy in 1..height - 1 {
        for cx in 1..width - 1 {
            // Keep the spawn comfortably outside the puffer's danger zone.
            if (cx - spawn.0).abs() + (cy - spawn.1).abs() <= 3 {
                continue;
            }

            let empty = (-1..=1).all(|dy| (-1..=1).all(|dx| grid.is_walkable(cx + dx, cy + dy)));
            let hittable =
                (-1..=1).any(|dy| (-1..=1).any(|dx| reachable.contains(&(cx + dx, cy + dy))));
            // A fish whose centre is never centred on cannot kill on contact;
            // only slides that actually cross it need a clear view of it.
            let telegraphed = starts_through
                .get(&(cx, cy))
                .is_none_or(|starts| starts.iter().all(|&from| hazard_visible(from, (cx, cy))));

            if empty && hittable && telegraphed {
                candidates.push((cx, cy));
            }
        }
    }

    candidates
}

/// Places pufferfish only in empty 3x3 floor areas the player can actually
/// enter, whose centre is on screen before any slide reaches it. A puffer whose
/// danger zone is never crossed by a slide would be a decorative fish rather
/// than a hazard, and one at the end of a long unseen stretch would be an
/// unavoidable death. Placements that would cut off safe
/// exploration/collectibility (considering that puffer cells are deadly on
/// contact) are rejected.
fn place_puffers(
    grid: &mut Grid,
    spawn: Point,
    reachable: &HashSet<Point>,
    grates: &Grates,
    rng: &mut Rng,
    number: u32,
) -> usize {
    let starts_through = slide_starts_through(&slide_graph_with_grates(grid, spawn, grates));
    let mut candidates = puffer_candidates(grid, spawn, reachable, &starts_through);
    candidates.sort_unstable();
    rng.shuffle(&mut candidates);

    let wanted = wanted_puffers(number);
    let mut selected: Vec<Point> = Vec::new();

    for &(cx, cy) in &candidates {
        if selected.len() >= wanted {
            break;
        }
        if selected
            .iter()
            .any(|&(sx, sy)| (sx - cx).abs() <= 2 && (sy - cy).abs() <= 2)
        {
            continue;
        }
        selected.push((cx, cy));
        grid.set(cx, cy, CellType::Puffer);
    }

    // Ensure the chosen set preserves a valid hazard-aware collectible area.
    // If not, backtrack by removing the most recently added puffers.
    while !selected.is_empty() && safe_collectible_cells_with_hazards(grid, spawn, grates).is_none()
    {
        if let Some((cx, cy)) = selected.pop() {
            grid.set(cx, cy, CellType::Air);
        }
    }

    selected.len()
}

/// Number of air tiles from `from` up to the first blocking tile in `dir`.
///
/// A dart is destroyed by anything that is not plain air, so this is also the
/// exact distance one dart can travel from a turret.
fn free_tiles_ahead(grid: &Grid, from: Point, dir: Direction) -> i32 {
    let (dx, dy) = dir.delta();
    let mut cell = from;
    let mut count = 0;

    while grid
        .cell(cell.0 + dx, cell.1 + dy)
        .is_some_and(|tile| tile.kind == CellType::Air)
    {
        cell = (cell.0 + dx, cell.1 + dy);
        count += 1;
    }

    count
}

/// Whether the straight dart path from `from` in `dir` crosses `spawn`.
fn corridor_hits_spawn(grid: &Grid, from: Point, dir: Direction, spawn: Point) -> bool {
    let (dx, dy) = dir.delta();
    let mut cell = from;

    while grid
        .cell(cell.0 + dx, cell.1 + dy)
        .is_some_and(|tile| tile.kind == CellType::Air)
    {
        cell = (cell.0 + dx, cell.1 + dy);
        if cell == spawn {
            return true;
        }
    }

    false
}

fn wanted_keys(number: u32) -> usize {
    if number <= 1 {
        0
    } else if number <= 2 {
        1
    } else {
        (1 + (number as usize - 2) / 3).min(MAX_HELD_KEYS)
    }
}

/// Minimum Manhattan gap between a door and its key. A dash covers several
/// cells at once, so a key only four cells away still reads as "right there".
const MIN_KEY_DOOR_DISTANCE: i32 = 6;

/// Whether a key sits far enough from this door and any already placed one.
fn key_far_from_doors(grid: &Grid, key: Point, door: Point, doors: &[Point]) -> bool {
    std::iter::once(door).chain(doors.iter().copied()).all(|d| {
        (key.0 - d.0).abs() + (key.1 - d.1).abs() >= MIN_KEY_DOOR_DISTANCE
            && !key_on_slide_from_door(grid, d, key)
    })
}

/// Whether a key lies on one straight slide starting at the door cell. Even a
/// distant key feels adjacent when a single dash reaches it.
fn key_on_slide_from_door(grid: &Grid, door: Point, key: Point) -> bool {
    for dir in Direction::ALL {
        let (dx, dy) = dir.delta();
        let mut cell = door;
        loop {
            let next = (cell.0 + dx, cell.1 + dy);
            let passable = grid.cell(next.0, next.1).is_some_and(|c| {
                matches!(c.kind, CellType::Air | CellType::Puffer | CellType::Door)
            });
            if !passable {
                break;
            }
            cell = next;
            if cell == key {
                return true;
            }
        }
    }
    false
}

fn place_keys_and_doors(
    grid: &mut Grid,
    spawn: Point,
    coins: &Coins,
    grates: &Grates,
    rng: &mut Rng,
    number: u32,
) -> (Keys, Vec<Point>) {
    let wanted = wanted_keys(number);
    if wanted == 0 {
        return (Keys::new(Vec::new()), Vec::new());
    }

    // Candidate doors: air cells on straight corridor segments, not spawn/coin, with
    // air on both sides along axis and walls on sides? Simpler: any air cell whose removal
    // splits reachable walkable area into components, with at least one coin in non-spawn component.
    let mut candidates: Vec<Point> = Vec::new();
    for y in 1..grid.height() as i32 - 1 {
        for x in 1..grid.width() as i32 - 1 {
            let p = (x, y);
            if p == spawn || coins.contains(p) {
                continue;
            }
            if grid.cell(x, y).is_some_and(|c| c.kind == CellType::Air) {
                candidates.push(p);
            }
        }
    }
    rng.shuffle(&mut candidates);

    let mut doors = Vec::new();
    let mut key_cells = Vec::new();
    let coins_set: HashSet<Point> = coins.cells().collect();

    let try_place = |p: Point,
                     strict: bool,
                     doors: &mut Vec<Point>,
                     key_cells: &mut Vec<Point>,
                     grid: &mut Grid| {
        if doors.len() >= wanted || key_cells.contains(&p) || doors.contains(&p) {
            return;
        }
        // A later door must not land beside a key placed for an earlier one.
        if !key_cells
            .iter()
            .all(|&key| key_far_from_doors(grid, key, p, doors))
        {
            return;
        }
        let ncount = grid.walkable_neighbor_count(p.0, p.1);
        if strict && ncount != 2 {
            return;
        }
        if !strict && ncount < 2 {
            return;
        }
        let near_puffer = (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                grid.cell(p.0 + dx, p.1 + dy)
                    .is_some_and(|c| c.kind == CellType::Puffer)
            })
        });
        if near_puffer {
            return;
        }
        let in_dart_corridor = Direction::ALL.iter().any(|&dir| {
            let (dx, dy) = dir.delta();
            let mut c = p;
            for _ in 0..=MAX_FREE_TILES {
                c = (c.0 - dx, c.1 - dy);
                match grid.cell(c.0, c.1).map(|cell| cell.kind) {
                    Some(CellType::Dart) => return true,
                    Some(CellType::Air) | Some(CellType::Door) => {}
                    _ => break,
                }
            }
            false
        });
        if in_dart_corridor {
            return;
        }

        let reach_before = reachable_cells_with_hazards_blocking_doors(grid, spawn, grates);
        grid.set(p.0, p.1, CellType::Door);
        let reach = reachable_cells_with_hazards_blocking_doors(grid, spawn, grates);
        // The door has to be what cuts a coin off. A door that gates nothing can
        // be ignored entirely, so it must not consume a key.
        let gates_coin = coins_set
            .iter()
            .copied()
            .any(|c| reach_before.contains(&c) && !reach.contains(&c));
        if !gates_coin {
            grid.set(p.0, p.1, CellType::Air);
            return;
        }
        // Earlier keys must stay reachable before any door is opened.
        if key_cells.iter().any(|k| !reach.contains(k)) {
            grid.set(p.0, p.1, CellType::Air);
            return;
        }
        let mut key_candidates: Vec<Point> = reach
            .iter()
            .copied()
            .filter(|&c| c != spawn && !coins_set.contains(&c) && !key_cells.contains(&c) && c != p)
            .filter(|&c| {
                grid.cell(c.0, c.1)
                    .is_some_and(|cell| cell.kind == CellType::Air)
            })
            .filter(|&c| key_far_from_doors(grid, c, p, doors))
            .collect();
        // Pick the farthest reachable floor: the player should have to fetch
        // the key and come back, not trip over it next to the locked door.
        key_candidates.sort_unstable_by_key(|&c| {
            let door_d = (c.0 - p.0).abs() + (c.1 - p.1).abs();
            let spawn_d = (c.0 - spawn.0).abs() + (c.1 - spawn.1).abs();
            (Reverse(door_d), Reverse(spawn_d), c)
        });
        let pick = key_candidates.first().copied();
        if let Some(key) = pick {
            doors.push(p);
            key_cells.push(key);
        } else {
            grid.set(p.0, p.1, CellType::Air);
        }
    };

    let baseline_reach = reachable_cells_with_hazards_doors_passable(grid, spawn, grates);
    let baseline_grate_reach = reachable_cells_with_grates(grid, spawn, grates);

    let puffer_zones_ok = |grid: &Grid| -> bool {
        let reachable = puffer_targets_with_doors_passable(grid, spawn, grates);
        for y in 0..grid.height() as i32 {
            for x in 0..grid.width() as i32 {
                if grid.cell(x, y).is_some_and(|c| c.kind == CellType::Puffer) {
                    let hittable =
                        (-1..=1).any(|dy| (-1..=1).any(|dx| reachable.contains(&(x + dx, y + dy))));
                    if !hittable {
                        return false;
                    }
                }
            }
        }
        true
    };

    let reachable_cells_treating_doors_as_air = |grid: &Grid, grates: &Grates| -> HashSet<Point> {
        // Reuse doors-passable hazard graph for "after hazards" and slide_target-like walk for grates/plain.
        let mut seen = HashSet::from([spawn]);
        let mut queue = VecDeque::from([spawn]);
        while let Some(from) = queue.pop_front() {
            for direction in Direction::ALL {
                let (dx, dy) = direction.delta();
                let mut current = from;
                loop {
                    let next = (current.0 + dx, current.1 + dy);
                    match grid.cell(next.0, next.1).map(|c| c.kind) {
                        Some(CellType::Air) | Some(CellType::Puffer) | Some(CellType::Door) => {
                            current = next
                        }
                        _ => break,
                    }
                }
                if current != from && !grates.blocks(current, direction) && seen.insert(current) {
                    queue.push_back(current);
                }
            }
        }
        let mut cells = HashSet::new();
        let mut q = VecDeque::from([spawn]);
        let mut seen2 = HashSet::from([spawn]);
        cells.insert(spawn);
        while let Some(from) = q.pop_front() {
            for direction in Direction::ALL {
                let (dx, dy) = direction.delta();
                let mut current = from;
                loop {
                    let next = (current.0 + dx, current.1 + dy);
                    match grid.cell(next.0, next.1).map(|c| c.kind) {
                        Some(CellType::Air) | Some(CellType::Puffer) | Some(CellType::Door) => {
                            current = next;
                            cells.insert(current);
                        }
                        _ => break,
                    }
                }
                if current != from && !grates.blocks(current, direction) && seen2.insert(current) {
                    q.push_back(current);
                }
            }
        }
        let _ = seen;
        cells
    };

    let plain_reach_treating_doors_as_air = |grid: &Grid| -> HashSet<Point> {
        let mut cells = HashSet::from([spawn]);
        let mut seen = HashSet::from([spawn]);
        let mut q = VecDeque::from([spawn]);
        while let Some(from) = q.pop_front() {
            for direction in Direction::ALL {
                let (dx, dy) = direction.delta();
                let mut current = from;
                loop {
                    let next = (current.0 + dx, current.1 + dy);
                    match grid.cell(next.0, next.1).map(|c| c.kind) {
                        Some(CellType::Air) | Some(CellType::Puffer) | Some(CellType::Door) => {
                            current = next;
                            cells.insert(current);
                        }
                        _ => break,
                    }
                }
                if current != from && seen.insert(current) {
                    q.push_back(current);
                }
            }
        }
        cells
    };

    let baseline_plain = plain_reach_treating_doors_as_air(grid);

    let cutoff_ok = |grid: &Grid| -> bool {
        let after = reachable_cells_with_hazards_doors_passable(grid, spawn, grates);
        let baseline_count = baseline_reach.len().max(1);
        let kept = after.len() as f32 / baseline_count as f32;
        let after_grates = reachable_cells_treating_doors_as_air(grid, grates);
        let grate_base = baseline_grate_reach.len().max(1);
        let kept_grates = after_grates.len() as f32 / grate_base as f32;
        let after_plain = plain_reach_treating_doors_as_air(grid);
        let plain_base = baseline_plain.len().max(1);
        let kept_plain = after_plain.len() as f32 / plain_base as f32;
        kept >= 0.45 && kept_grates >= 0.45 && kept_plain >= 0.25
    };

    let try_place_validated = |p: Point,
                               strict: bool,
                               doors: &mut Vec<Point>,
                               key_cells: &mut Vec<Point>,
                               grid: &mut Grid| {
        let before_keys = key_cells.clone();
        let before_doors = doors.clone();
        try_place(p, strict, doors, key_cells, grid);
        if doors.len() != before_doors.len() && (!puffer_zones_ok(grid) || !cutoff_ok(grid)) {
            // revert
            if let Some(&d) = doors.last() {
                grid.set(d.0, d.1, CellType::Air);
            }
            *doors = before_doors;
            *key_cells = before_keys;
        }
    };

    for &p in &candidates {
        if doors.len() >= wanted {
            break;
        }
        try_place_validated(p, true, &mut doors, &mut key_cells, grid);
    }
    if doors.len() < wanted {
        for &p in &candidates {
            if doors.len() >= wanted {
                break;
            }
            try_place_validated(p, false, &mut doors, &mut key_cells, grid);
        }
    }

    // Make sure doors that didn't get paired are restored (shouldn't happen), and dedupe keys.
    key_cells.sort_unstable();
    key_cells.dedup();
    if key_cells.len() != doors.len() {
        // If mismatch, keep only matching prefix by revalidating simply: drop extra doors.
        let keep = key_cells.len().min(doors.len());
        for &d in &doors[keep..] {
            grid.set(d.0, d.1, CellType::Air);
        }
        doors.truncate(keep);
    }
    (Keys::new(key_cells), doors)
}

/// Places solid dart turrets on existing wall cells.
///
/// Replacing a wall with a turret keeps the slide graph unchanged, so every
/// hazard and collectible invariant from the rest of generation still holds.
/// The first two levels get one turret; later levels get one or two, chosen
/// from the seeded RNG. A turret fires into an air corridor of at least
/// `MIN_FREE_TILES` and at most `MAX_FREE_TILES` cells, so the player can cross
/// it in half a firing interval. Corridors containing the spawn are rejected.
fn place_darts(
    grid: &mut Grid,
    spawn: Point,
    reachable: &HashSet<Point>,
    grates: &Grates,
    rng: &mut Rng,
    number: u32,
) -> HashMap<Point, Direction> {
    // The opening levels introduce turrets one at a time.
    let wanted = if number <= 2 {
        1
    } else {
        rng.range_inclusive(1, 2)
    };
    let mut candidates: Vec<(Point, Direction)> = Vec::new();

    for y in 1..grid.height() as i32 - 1 {
        for x in 1..grid.width() as i32 - 1 {
            let cell = (x, y);
            if grid
                .cell(x, y)
                .is_none_or(|tile| tile.kind != CellType::Wall)
                || grates.contains(cell)
                || (cell.0 - spawn.0).abs() + (cell.1 - spawn.1).abs() <= 3
            {
                continue;
            }

            for dir in Direction::ALL {
                let (dx, dy) = dir.delta();
                let first = (cell.0 + dx, cell.1 + dy);
                if !reachable.contains(&first) {
                    continue;
                }

                let free = free_tiles_ahead(grid, cell, dir);
                if (MIN_FREE_TILES..=MAX_FREE_TILES).contains(&free)
                    && !corridor_hits_spawn(grid, cell, dir, spawn)
                {
                    candidates.push((cell, dir));
                }
            }
        }
    }
    rng.shuffle(&mut candidates);

    let mut selected: Vec<(Point, Direction)> = Vec::new();
    for (cell, dir) in candidates {
        if selected.len() >= wanted {
            break;
        }
        if selected
            .iter()
            .any(|&(other, _)| (other.0 - cell.0).abs() <= 3 && (other.1 - cell.1).abs() <= 3)
        {
            continue;
        }

        // Earlier turrets replaced walls, so the corridor cannot have changed,
        // but rechecking keeps the placement rule local and explicit.
        let free = free_tiles_ahead(grid, cell, dir);
        if !(MIN_FREE_TILES..=MAX_FREE_TILES).contains(&free)
            || corridor_hits_spawn(grid, cell, dir, spawn)
        {
            continue;
        }

        grid.set(cell.0, cell.1, CellType::Dart);
        selected.push((cell, dir));
    }

    selected.into_iter().collect()
}

fn spike_candidate(grid: &Grid, cell: (i32, i32), spawn: (i32, i32)) -> bool {
    grid.cell(cell.0, cell.1)
        .is_some_and(|cell| cell.kind == CellType::Wall)
        && (cell.0 - spawn.0).abs() + (cell.1 - spawn.1).abs() > 2
        && grid.walkable_neighbor_count(cell.0, cell.1) > 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoomStyle {
    /// Plain open room.
    Open,
    /// Empty room reserved for pufferfish plazas.
    Plaza,
    /// Open outer ring around a solid central block.
    Ring,
    /// Vertical divider with passages above and below it.
    DividerV,
    /// Horizontal divider with passages to its left and right.
    DividerH,
    /// Two diagonal pillars, for larger rooms only.
    TwoPillars,
    /// A single notch in one outer edge, breaking straight slides across the
    /// room without isolating any corner.
    Notch,
    /// A central block plus a notch in one outer edge.
    RingNotch,
}

fn choose_room_style(rng: &mut Rng) -> RoomStyle {
    match rng.range(100) {
        0..=24 => RoomStyle::Open,
        25..=44 => RoomStyle::Ring,
        45..=59 => RoomStyle::DividerV,
        60..=74 => RoomStyle::DividerH,
        75..=84 => RoomStyle::TwoPillars,
        85..=94 => RoomStyle::Notch,
        _ => RoomStyle::RingNotch,
    }
}

/// Internal walls for a room template, in room-relative coordinates.
///
/// Corners are deliberately left clear so corridors can always attach there.
/// A notch may sit on an outer edge between two corners; it breaks a straight
/// slide across the room without isolating the corners.
fn room_internal_walls(w: i32, h: i32, style: RoomStyle, node: Point) -> Vec<Point> {
    match style {
        RoomStyle::Open | RoomStyle::Plaza => Vec::new(),
        RoomStyle::Ring => ring_walls(w, h),
        RoomStyle::DividerV => {
            let mid = if w % 2 == 0 {
                if (node.0 + node.1).rem_euclid(2) == 0 {
                    w / 2 - 1
                } else {
                    w / 2
                }
            } else {
                w / 2
            };
            (1..h - 1).map(|y| (mid, y)).collect()
        }
        RoomStyle::DividerH => {
            let mid = if h % 2 == 0 {
                if (node.0 + node.1).rem_euclid(2) == 0 {
                    h / 2 - 1
                } else {
                    h / 2
                }
            } else {
                h / 2
            };
            (1..w - 1).map(|x| (x, mid)).collect()
        }
        RoomStyle::TwoPillars => {
            if w >= 4 && h >= 4 {
                vec![(1, 1), (w - 2, h - 2)]
            } else {
                Vec::new()
            }
        }
        RoomStyle::Notch => vec![notch_wall(w, h, node)],
        RoomStyle::RingNotch => {
            let mut walls = ring_walls(w, h);
            walls.push(notch_wall(w, h, node));
            walls
        }
    }
}

fn ring_walls(w: i32, h: i32) -> Vec<Point> {
    let mut walls = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            walls.push((x, y));
        }
    }
    walls
}

/// A single wall cell in the middle of one outer edge. It is never a corner.
fn notch_wall(w: i32, h: i32, node: Point) -> Point {
    match (node.0 + node.1).rem_euclid(4) {
        0 => (w / 2, 0),
        1 => (w / 2, h - 1),
        2 => (0, h / 2),
        _ => (w - 1, h / 2),
    }
}

/// Grows a connected set of faces, then places a jittered room inside each
/// active slot and connects a sparse maze-like subset of them.
fn generate_layout(rng: &mut Rng, face_width: usize, face_height: usize, n_faces: usize) -> Layout {
    debug_assert!(face_width > 0 && face_height > 0);

    let n_faces = n_faces.min(face_width * face_height);
    debug_assert!(n_faces > 0);

    // 1. Grow n edge-adjacent faces.
    let start = (rng.range(face_width) as i32, rng.range(face_height) as i32);
    let mut faces = HashSet::new();
    let mut frontier = vec![start];

    while faces.len() < n_faces {
        let index = rng.range(frontier.len());
        let last = frontier.len() - 1;
        frontier.swap(index, last);
        let face = frontier.pop().expect("frontier is non-empty");

        if faces.contains(&face) {
            continue;
        }

        faces.insert(face);
        let (x, y) = face;
        for (dx, dy) in FACE_DIRS {
            let nx = x + dx;
            let ny = y + dy;
            if nx >= 0 && ny >= 0 && (nx as usize) < face_width && (ny as usize) < face_height {
                frontier.push((nx, ny));
            }
        }
    }

    // 2. The candidate graph is the set of sides of the chosen faces.
    let mut edges = HashSet::new();
    for &(x, y) in &faces {
        edges.insert(canonical_edge((x, y), (x + 1, y)));
        edges.insert(canonical_edge((x, y + 1), (x + 1, y + 1)));
        edges.insert(canonical_edge((x, y), (x, y + 1)));
        edges.insert(canonical_edge((x + 1, y), (x + 1, y + 1)));
    }

    let mut nodes = BTreeSet::new();
    for &(u, v) in &edges {
        nodes.insert(u);
        nodes.insert(v);
    }

    // 3. Keep a sparse maze-like subset of the candidate connections.
    let mut all_edges: Vec<Edge> = edges.into_iter().collect();
    all_edges.sort_unstable();
    let selected_edges = select_maze_edges(&nodes, &all_edges, rng);

    // 4. Place a jittered room inside each active slot. Force several open
    //    plazas for pufferfish, one large room for variety, and one compact
    //    spawn room.
    let mut order: Vec<Point> = nodes.iter().copied().collect();
    rng.shuffle(&mut order);

    let forced_open: HashSet<Point> = order.iter().copied().take(3).collect();
    let forced_large = order.get(3).copied();
    let forced_small = order.get(4).copied();

    let mut rooms = Vec::new();
    let mut room_by_node = HashMap::new();
    let mut room_node_by_cell = HashMap::new();
    let mut room_walls = HashSet::new();

    for &node in &nodes {
        let slot_x = node.0 * SLOT_WIDTH;
        let slot_y = node.1 * SLOT_HEIGHT;

        let (mut w, mut h) = if forced_open.contains(&node) {
            // A 3x3 open room only exposes its perimeter to slides, so a
            // puffer in the middle could never reach the player. Keep the
            // puffer plazas large enough to have a hittable edge.
            (
                rng.range_inclusive(4, MAX_ROOM as usize) as i32,
                rng.range_inclusive(4, MAX_ROOM as usize) as i32,
            )
        } else if Some(node) == forced_large {
            (5, 5)
        } else if Some(node) == forced_small {
            (3, 3)
        } else {
            (
                rng.range_inclusive(MIN_ROOM as usize, MAX_ROOM as usize) as i32,
                rng.range_inclusive(MIN_ROOM as usize, MAX_ROOM as usize) as i32,
            )
        };

        w = w.clamp(MIN_ROOM, SLOT_WIDTH - 2);
        h = h.clamp(MIN_ROOM, SLOT_HEIGHT - 2);

        let margin_x = (SLOT_WIDTH - w) / 2;
        let margin_y = (SLOT_HEIGHT - h) / 2;
        let jitter_x = rng.range(3) as i32 - 1;
        let jitter_y = rng.range(3) as i32 - 1;
        let min_x = slot_x + 1;
        let max_x = slot_x + SLOT_WIDTH - w - 1;
        let min_y = slot_y + 1;
        let max_y = slot_y + SLOT_HEIGHT - h - 1;
        let x = (slot_x + margin_x + jitter_x).clamp(min_x, max_x);
        let y = (slot_y + margin_y + jitter_y).clamp(min_y, max_y);

        let style = if forced_open.contains(&node) {
            RoomStyle::Plaza
        } else {
            choose_room_style(rng)
        };

        let room = Room { x, y, w, h };
        rooms.push(room);
        room_by_node.insert(node, room);

        for dx in 0..w {
            for dy in 0..h {
                room_node_by_cell.insert((x + dx, y + dy), node);
            }
        }

        for (dx, dy) in room_internal_walls(w, h, style, node) {
            room_walls.insert((x + dx, y + dy));
        }
    }

    let mut stops = HashSet::new();
    for room in &rooms {
        for dx in 0..room.w {
            for dy in 0..room.h {
                let cell = (room.x + dx, room.y + dy);
                if !room_walls.contains(&cell) {
                    stops.insert(cell);
                }
            }
        }
    }

    let mut cells = stops.clone();
    let mut segments = Vec::new();
    let mut used_corners: HashMap<Point, HashSet<Point>> = HashMap::new();

    for &((i, j), (k, l)) in &selected_edges {
        let source = room_by_node[&(i, j)];
        let dest = room_by_node[&(k, l)];
        carve_corridor(
            (i, j),
            (k, l),
            source,
            dest,
            l == j,
            rng,
            &mut cells,
            &mut segments,
            &mut used_corners,
        );
    }

    let level_width = (face_width + 1) as i32 * SLOT_WIDTH;
    let level_height = (face_height + 1) as i32 * SLOT_HEIGHT;
    let mut corridor_walls = Vec::new();
    for segment in &segments {
        collect_corridor_walls(
            *segment,
            &cells,
            level_width,
            level_height,
            &mut corridor_walls,
        );
    }

    Layout {
        cells,
        stops,
        rooms,
        room_node_by_cell,
        corridor_walls,
    }
}

#[derive(Clone, Copy, Debug)]
enum Segment {
    Horizontal { x1: i32, x2: i32, y: i32 },
    Vertical { x: i32, y1: i32, y2: i32 },
}

/// Builds a random spanning tree over the room graph, then adds a few extra
/// edges so the result is a maze with occasional loops rather than a pure tree.
fn select_maze_edges(nodes: &BTreeSet<Point>, all_edges: &[Edge], rng: &mut Rng) -> Vec<Edge> {
    let mut edges = all_edges.to_vec();
    rng.shuffle(&mut edges);

    let mut parent: HashMap<Point, Point> = nodes.iter().map(|&node| (node, node)).collect();
    let mut selected = Vec::new();

    for &(u, v) in &edges {
        let ru = find_root(&mut parent, u);
        let rv = find_root(&mut parent, v);
        if ru != rv {
            parent.insert(ru, rv);
            selected.push((u, v));
        }
    }

    let extra = edges.len() / 5;
    let target = nodes.len().saturating_sub(1) + extra;
    for &(u, v) in &edges {
        if selected.len() >= target {
            break;
        }
        if !selected.contains(&(u, v)) {
            selected.push((u, v));
        }
    }

    selected
}

fn find_root(parent: &mut HashMap<Point, Point>, node: Point) -> Point {
    // Iterative path compression: levels can contain hundreds of slide nodes,
    // so recursive union-find is a real stack-depth risk in embedded builds.
    let mut root = node;
    while parent[&root] != root {
        root = parent[&root];
    }
    let mut current = node;
    while parent[&current] != current {
        let next = parent[&current];
        parent.insert(current, root);
        current = next;
    }
    root
}

/// Counts how many already-used corners of a room share a row or column with
/// `corner`. Such a pair would let the player slide straight through the room
/// instead of being forced to turn.
fn corner_conflicts(corner: Point, used: &HashSet<Point>) -> usize {
    used.iter()
        .filter(|&&other| other != corner && (other.0 == corner.0 || other.1 == corner.1))
        .count()
}

fn add_horizontal(
    cells: &mut HashSet<Point>,
    segments: &mut Vec<Segment>,
    x1: i32,
    x2: i32,
    y: i32,
) {
    if x1 > x2 {
        return;
    }
    for x in x1..=x2 {
        cells.insert((x, y));
    }
    segments.push(Segment::Horizontal { x1, x2, y });
}

fn add_vertical(cells: &mut HashSet<Point>, segments: &mut Vec<Segment>, x: i32, y1: i32, y2: i32) {
    if y1 > y2 {
        return;
    }
    for y in y1..=y2 {
        cells.insert((x, y));
    }
    segments.push(Segment::Vertical { x, y1, y2 });
}

/// Carves a short Z- or L-shaped corridor between two rooms. The corridor
/// starts just outside a corner of the source room and ends just outside a
/// corner of the destination room, so it always meets a stopping corner.
///
/// Corner choice avoids putting two connections on the same row or column of
/// a room when possible, and prefers a bent connection over a straight one.
/// Both rules keep the player from sliding through several rooms in a row.
#[allow(clippy::too_many_arguments)]
fn carve_corridor(
    source_node: Point,
    dest_node: Point,
    source: Room,
    dest: Room,
    horizontal: bool,
    rng: &mut Rng,
    cells: &mut HashSet<Point>,
    segments: &mut Vec<Segment>,
    used_corners: &mut HashMap<Point, HashSet<Point>>,
) {
    let (source_corners, dest_corners) = if horizontal {
        (
            [
                (source.x + source.w - 1, source.y),
                (source.x + source.w - 1, source.y + source.h - 1),
            ],
            [(dest.x, dest.y), (dest.x, dest.y + dest.h - 1)],
        )
    } else {
        (
            [
                (source.x, source.y + source.h - 1),
                (source.x + source.w - 1, source.y + source.h - 1),
            ],
            [(dest.x, dest.y), (dest.x + dest.w - 1, dest.y)],
        )
    };

    let used_source = used_corners.get(&source_node).cloned().unwrap_or_default();
    let used_dest = used_corners.get(&dest_node).cloned().unwrap_or_default();

    let mut best: Option<(Point, Point, (usize, usize, i32))> = None;
    for &a in &source_corners {
        for &b in &dest_corners {
            let conflicts = corner_conflicts(a, &used_source) + corner_conflicts(b, &used_dest);
            let straight = if horizontal { a.1 == b.1 } else { a.0 == b.0 };
            let distance = (a.0 - b.0).abs() + (a.1 - b.1).abs();
            let score = (conflicts, usize::from(straight), distance);

            let better = match best {
                None => true,
                Some((_, _, best_score)) => score < best_score,
            };
            if better {
                best = Some((a, b, score));
            }
        }
    }

    let (a, b, _) = best.expect("at least one corner pair");
    used_corners.entry(source_node).or_default().insert(a);
    used_corners.entry(dest_node).or_default().insert(b);

    if horizontal {
        let start_x = a.0 + 1;
        let end_x = b.0 - 1;
        if start_x > end_x {
            return;
        }

        let mid_x = if start_x == end_x {
            start_x
        } else {
            rng.range_inclusive(start_x as usize, end_x as usize) as i32
        };

        add_horizontal(cells, segments, start_x, mid_x, a.1);
        if a.1 != b.1 {
            let (y1, y2) = if a.1 < b.1 { (a.1, b.1) } else { (b.1, a.1) };
            add_vertical(cells, segments, mid_x, y1, y2);
        }
        if mid_x < end_x {
            add_horizontal(cells, segments, mid_x, end_x, b.1);
        }
    } else {
        let start_y = a.1 + 1;
        let end_y = b.1 - 1;
        if start_y > end_y {
            return;
        }

        let mid_y = if start_y == end_y {
            start_y
        } else {
            rng.range_inclusive(start_y as usize, end_y as usize) as i32
        };

        add_vertical(cells, segments, a.0, start_y, mid_y);
        if a.0 != b.0 {
            let (x1, x2) = if a.0 < b.0 { (a.0, b.0) } else { (b.0, a.0) };
            add_horizontal(cells, segments, x1, x2, mid_y);
        }
        if mid_y < end_y {
            add_vertical(cells, segments, b.0, mid_y, end_y);
        }
    }
}

fn collect_corridor_walls(
    segment: Segment,
    cells: &HashSet<Point>,
    width: i32,
    height: i32,
    walls: &mut Vec<Vec<Point>>,
) {
    match segment {
        Segment::Horizontal { x1, x2, y } => {
            collect_wall_line(
                (x1..=x2).map(|x| (x, y - 1)).collect(),
                cells,
                width,
                height,
                walls,
            );
            collect_wall_line(
                (x1..=x2).map(|x| (x, y + 1)).collect(),
                cells,
                width,
                height,
                walls,
            );
        }
        Segment::Vertical { x, y1, y2 } => {
            collect_wall_line(
                (y1..=y2).map(|y| (x - 1, y)).collect(),
                cells,
                width,
                height,
                walls,
            );
            collect_wall_line(
                (y1..=y2).map(|y| (x + 1, y)).collect(),
                cells,
                width,
                height,
                walls,
            );
        }
    }
}

fn collect_wall_line(
    line: Vec<Point>,
    cells: &HashSet<Point>,
    width: i32,
    height: i32,
    walls: &mut Vec<Vec<Point>>,
) {
    let mut run = Vec::new();

    for cell in line {
        let in_bounds = cell.0 >= 0 && cell.1 >= 0 && cell.0 < width && cell.1 < height;
        if in_bounds && !cells.contains(&cell) {
            run.push(cell);
        } else if !run.is_empty() {
            if run.len() >= 2 {
                walls.push(std::mem::take(&mut run));
            } else {
                run.clear();
            }
        }
    }

    if run.len() >= 2 {
        walls.push(run);
    }
}

/// Picks a spawn on a corner of a compact room.
///
/// Open room middles are not stopping positions under slide movement. Starting
/// there would make "return to spawn" meaningless, so keep the spawn on a room
/// corner and prefer a cell that is a real stopping position.
fn choose_spawn(layout: &Layout, grid: &Grid, rng: &mut Rng) -> Point {
    let mut compact = Vec::new();

    for room in &layout.rooms {
        if room.w <= 3 && room.h <= 3 {
            for corner in room.corners() {
                if layout.cells.contains(&corner) {
                    compact.push(corner);
                }
            }
        }
    }

    if compact.is_empty() {
        for room in &layout.rooms {
            for corner in room.corners() {
                if layout.cells.contains(&corner) {
                    compact.push(corner);
                }
            }
        }
    }

    // Prefer a corner-like cell. Cells in the open middle of a room can be
    // transient pockets that are reachable from the spawn but cannot be
    // returned to.
    let mut cells: Vec<Point> = compact
        .iter()
        .copied()
        .filter(|&cell| {
            is_slide_stop(grid, cell) && 4 - grid.walkable_neighbor_count(cell.0, cell.1) >= 2
        })
        .collect();

    if cells.is_empty() {
        cells = compact
            .iter()
            .copied()
            .filter(|&cell| is_slide_stop(grid, cell))
            .collect();
    }
    if cells.is_empty() {
        cells = compact;
    }
    if cells.is_empty() {
        cells.extend(layout.stops.iter().copied());
    }

    cells.sort_unstable();
    cells[rng.range(cells.len())]
}

/// Whether the player can come to rest on `cell` after sliding.
fn is_slide_stop(grid: &Grid, cell: Point) -> bool {
    for (dx, dy) in FACE_DIRS {
        let behind = (cell.0 - dx, cell.1 - dy);
        let ahead = (cell.0 + dx, cell.1 + dy);

        if grid.is_walkable(behind.0, behind.1) && !grid.is_walkable(ahead.0, ahead.1) {
            return true;
        }
    }

    false
}

/// Cells the player can collect coins from while staying inside the largest
/// mutually reachable slide component, or `None` when that component can leak
/// into a one-way sink.
///
/// Wide plazas can create source or sink pockets under "slide until a wall".
/// Restricting coins to the main strongly connected component keeps every
/// collectible mutually reachable, even though the spawn itself may sit in a
/// small source pocket.
fn safe_collectible_cells(grid: &Grid, spawn: Point) -> Option<HashSet<Point>> {
    safe_collectible_cells_from_graph(&slide_graph(grid, spawn))
}

#[allow(dead_code)]
fn safe_collectible_cells_with_grates(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> Option<HashSet<Point>> {
    safe_collectible_cells_from_graph(&slide_graph_with_grates(grid, spawn, grates))
}

fn safe_collectible_cells_with_hazards(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> Option<HashSet<Point>> {
    // Doors are passable in solvability analysis because keys are placed to open them.
    safe_collectible_cells_from_graph(&slide_graph_with_hazards_doors_passable(
        grid, spawn, grates,
    ))
}

fn safe_collectible_cells_from_graph(
    graph: &HashMap<Point, Vec<(Point, Vec<Point>)>>,
) -> Option<HashSet<Point>> {
    let component = largest_scc(graph);

    // A tiny main component means the layout degenerated into pockets. Retry
    // generation rather than shipping a level with almost nowhere to go.
    if component.len() < 4 {
        return None;
    }

    let main: HashSet<Point> = component.iter().copied().collect();

    // Every reachable resting position must be able to get back into the main
    // component. Otherwise the player can slide into a one-way sink with coins
    // still on the board.
    let mut reverse: HashMap<Point, Vec<Point>> = HashMap::new();
    for (&from, edges) in graph {
        for (to, _) in edges {
            reverse.entry(*to).or_default().push(from);
        }
    }

    let mut can_reach_main = main.clone();
    let mut queue: VecDeque<Point> = main.iter().copied().collect();
    while let Some(pos) = queue.pop_front() {
        if let Some(previous) = reverse.get(&pos) {
            for &from in previous {
                if can_reach_main.insert(from) {
                    queue.push_back(from);
                }
            }
        }
    }

    if can_reach_main.len() != graph.len() {
        return None;
    }

    let mut cells = main.clone();
    for from in &component {
        if let Some(edges) = graph.get(from) {
            for (to, passed) in edges {
                if main.contains(to) {
                    cells.extend(passed.iter().copied());
                    cells.insert(*to);
                }
            }
        }
    }

    Some(cells)
}

/// Directed graph of stopping positions and the cells passed on each slide.
fn slide_graph(grid: &Grid, spawn: Point) -> HashMap<Point, Vec<(Point, Vec<Point>)>> {
    slide_graph_with(grid, spawn, |_, _| false)
}

/// Hue of one node in the generation graph.
///
/// Neighbouring lattice nodes differ by only a small angle, so moving between
/// adjacent rooms shifts the tint gently instead of recalculating it from the
/// player's raw coordinates.
fn hue_for_generation_node(node: Point) -> Hue {
    Hue::from_degrees(node.0 as f32 * HUE_X_DEGREES + node.1 as f32 * HUE_Y_DEGREES)
}

/// Maps each slide-graph node to the hue of the generation-graph room it
/// belongs to. Corridor cells are assigned to their closest room node.
fn build_node_hues(grid: &Grid, spawn: Point, layout: &Layout) -> HashMap<Point, Hue> {
    let room_nodes: Vec<Point> = layout.room_node_by_cell.values().copied().collect();

    slide_graph(grid, spawn)
        .keys()
        .map(|&cell| {
            let room_node = layout
                .room_node_by_cell
                .get(&cell)
                .copied()
                .unwrap_or_else(|| {
                    room_nodes
                        .iter()
                        .copied()
                        .min_by_key(|&node| {
                            (cell.0 - node.0 * SLOT_WIDTH).abs()
                                + (cell.1 - node.1 * SLOT_HEIGHT).abs()
                        })
                        .expect("a level has at least one room")
                });
            (cell, hue_for_generation_node(room_node))
        })
        .collect()
}

/// Like [`slide_graph`], but omits slides that end on an active grate face.
fn slide_graph_with_grates(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashMap<Point, Vec<(Point, Vec<Point>)>> {
    slide_graph_with(grid, spawn, |target, dir| grates.blocks(target, dir))
}

/// Hazard-aware slide graph: omits slides ending on active grate faces and
/// treats pufferfish cells as deadly obstacles. Closed doors block.
fn slide_graph_with_hazards(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashMap<Point, Vec<(Point, Vec<Point>)>> {
    slide_graph_with_hazards_impl(grid, spawn, grates, false)
}

fn slide_graph_with_hazards_doors_passable(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashMap<Point, Vec<(Point, Vec<Point>)>> {
    slide_graph_with_hazards_impl(grid, spawn, grates, true)
}

fn slide_graph_with_hazards_impl(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
    doors_passable: bool,
) -> HashMap<Point, Vec<(Point, Vec<Point>)>> {
    let mut graph = HashMap::new();
    let mut seen = HashSet::from([spawn]);
    let mut queue = VecDeque::from([spawn]);

    while let Some(pos) = queue.pop_front() {
        let mut edges = Vec::new();

        for direction in Direction::ALL {
            let Some((target, passed)) =
                slide_path_avoiding_puffers(grid, pos, direction, doors_passable)
            else {
                continue;
            };
            if target == pos || grates.blocks(target, direction) {
                continue;
            }

            if seen.insert(target) {
                queue.push_back(target);
            }
            edges.push((target, passed));
        }

        graph.insert(pos, edges);
    }

    graph
}

fn slide_path_avoiding_puffers(
    grid: &Grid,
    from: Point,
    direction: Direction,
    doors_passable: bool,
) -> Option<(Point, Vec<Point>)> {
    let (dx, dy) = direction.delta();
    let mut current = from;
    let mut passed = Vec::new();

    loop {
        let next = (current.0 + dx, current.1 + dy);
        let Some(cell) = grid.cell(next.0, next.1) else {
            return Some((current, passed));
        };

        match cell.kind {
            crate::grid::CellType::Air => {
                current = next;
                passed.push(next);
            }
            crate::grid::CellType::Door if doors_passable => {
                current = next;
                passed.push(next);
            }
            // Pufferfish cells are always lethal on contact.
            crate::grid::CellType::Puffer => return None,
            // Solid blocks stop slides.
            crate::grid::CellType::Wall
            | crate::grid::CellType::Spike
            | crate::grid::CellType::Dart
            | crate::grid::CellType::Door => return Some((current, passed)),
        }
    }
}

fn slide_graph_with<F>(
    grid: &Grid,
    spawn: Point,
    blocked: F,
) -> HashMap<Point, Vec<(Point, Vec<Point>)>>
where
    F: Fn(Point, Direction) -> bool,
{
    let mut graph = HashMap::new();
    let mut seen = HashSet::from([spawn]);
    let mut queue = VecDeque::from([spawn]);

    while let Some(pos) = queue.pop_front() {
        let mut edges = Vec::new();

        for direction in Direction::ALL {
            let target = grid.slide_target(pos, direction);
            if target == pos || blocked(target, direction) {
                continue;
            }

            let (dx, dy) = direction.delta();
            let mut passed = Vec::new();
            let mut cell = pos;
            while cell != target {
                cell = (cell.0 + dx, cell.1 + dy);
                passed.push(cell);
            }

            if seen.insert(target) {
                queue.push_back(target);
            }
            edges.push((target, passed));
        }

        graph.insert(pos, edges);
    }

    graph
}

/// Every `(cell, direction)` pair where a reachable slide ends at `cell` while
/// travelling in `direction`, together with all the cells such a slide can
/// start from. A grate face can only be placed if all of those starts can see
/// the wall it is mounted on.
fn slide_impacts(grid: &Grid, spawn: Point) -> ImpactStarts {
    let mut impacts: ImpactStarts = HashMap::new();
    let mut seen = HashSet::from([spawn]);
    let mut queue = VecDeque::from([spawn]);

    while let Some(from) = queue.pop_front() {
        for direction in Direction::ALL {
            let target = grid.slide_target(from, direction);
            if target == from {
                continue;
            }

            impacts.entry((target, direction)).or_default().push(from);
            if seen.insert(target) {
                queue.push_back(target);
            }
        }
    }

    impacts
}

#[cfg(test)]
fn slide_impacts_doors_passable(grid: &Grid, spawn: Point) -> ImpactStarts {
    let mut impacts: ImpactStarts = HashMap::new();
    let mut seen = HashSet::from([spawn]);
    let mut queue = VecDeque::from([spawn]);

    while let Some(from) = queue.pop_front() {
        for direction in Direction::ALL {
            let (dx, dy) = direction.delta();
            let mut current = from;
            loop {
                let next = (current.0 + dx, current.1 + dy);
                match grid.cell(next.0, next.1).map(|c| c.kind) {
                    Some(CellType::Air) | Some(CellType::Puffer) | Some(CellType::Door) => {
                        current = next
                    }
                    _ => break,
                }
            }
            if current == from {
                continue;
            }
            impacts.entry((current, direction)).or_default().push(from);
            if seen.insert(current) {
                queue.push_back(current);
            }
        }
    }

    impacts
}

fn puffer_targets_with_doors_passable(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashSet<Point> {
    let graph = slide_graph_with_hazards_doors_passable(grid, spawn, grates);
    let mut targets = HashSet::new();
    for edges in graph.values() {
        for (target, passed) in edges {
            targets.insert(*target);
            targets.extend(passed.iter().copied());
        }
    }
    targets
}

/// Maps every cell crossed by a safe slide to the stopping positions that can
/// start that slide. Used to keep pufferfish centres off slides whose start is
/// too far away to see them.
fn slide_starts_through(
    graph: &HashMap<Point, Vec<(Point, Vec<Point>)>>,
) -> HashMap<Point, Vec<Point>> {
    let mut through: HashMap<Point, Vec<Point>> = HashMap::new();

    for (&from, edges) in graph {
        through.entry(from).or_default().push(from);
        for (to, passed) in edges {
            through.entry(*to).or_default().push(from);
            for &cell in passed {
                through.entry(cell).or_default().push(from);
            }
        }
    }

    through
}

/// Every cell the player can occupy during a slide from the spawn, including
/// stopping positions and cells passed through on the way.
fn reachable_cells(grid: &Grid, spawn: Point) -> HashSet<Point> {
    reachable_cells_from_graph(&slide_graph(grid, spawn))
}

fn reachable_cells_with_grates(grid: &Grid, spawn: Point, grates: &Grates) -> HashSet<Point> {
    reachable_cells_from_graph(&slide_graph_with_grates(grid, spawn, grates))
}

fn reachable_cells_with_hazards(grid: &Grid, spawn: Point, grates: &Grates) -> HashSet<Point> {
    reachable_cells_from_graph(&slide_graph_with_hazards_doors_passable(
        grid, spawn, grates,
    ))
}

fn reachable_cells_with_hazards_blocking_doors(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashSet<Point> {
    reachable_cells_from_graph(&slide_graph_with_hazards(grid, spawn, grates))
}

fn reachable_cells_with_hazards_doors_passable(
    grid: &Grid,
    spawn: Point,
    grates: &Grates,
) -> HashSet<Point> {
    reachable_cells_from_graph(&slide_graph_with_hazards_doors_passable(
        grid, spawn, grates,
    ))
}

/// Opens one door at a time to check that it alone locks away a coin. The door
/// is restored before returning, so the caller's grid is unchanged.
fn door_is_required(
    grid: &mut Grid,
    spawn: Point,
    grates: &Grates,
    open: &HashSet<Point>,
    coins: &Coins,
    door: Point,
) -> bool {
    grid.set(door.0, door.1, CellType::Air);
    let without_door = reachable_cells_with_hazards_blocking_doors(grid, spawn, grates);
    grid.set(door.0, door.1, CellType::Door);
    coins
        .cells()
        .any(|c| open.contains(&c) && !without_door.contains(&c))
}

fn reachable_cells_from_graph(graph: &HashMap<Point, Vec<(Point, Vec<Point>)>>) -> HashSet<Point> {
    let mut cells = HashSet::new();

    for (from, edges) in graph {
        cells.insert(*from);
        for (_, passed) in edges {
            cells.extend(passed.iter().copied());
        }
    }

    cells
}

fn largest_scc(graph: &HashMap<Point, Vec<(Point, Vec<Point>)>>) -> Vec<Point> {
    let mut nodes: Vec<Point> = graph.keys().copied().collect();
    nodes.sort_unstable();

    let mut visited = HashSet::new();
    let mut order = Vec::new();
    for &node in &nodes {
        if !visited.contains(&node) {
            dfs_order(node, graph, &mut visited, &mut order);
        }
    }

    let mut reverse: HashMap<Point, Vec<Point>> = HashMap::new();
    for (&from, edges) in graph {
        for (to, _) in edges {
            reverse.entry(*to).or_default().push(from);
        }
    }

    let mut assigned = HashSet::new();
    let mut components = Vec::new();
    for &node in order.iter().rev() {
        if assigned.contains(&node) {
            continue;
        }

        let mut component = Vec::new();
        dfs_component(node, &reverse, &mut assigned, &mut component);
        component.sort_unstable();
        components.push(component);
    }

    components.sort_by_key(|component| (component.len(), Reverse(component[0])));
    components.pop().unwrap_or_default()
}

fn dfs_order(
    start: Point,
    graph: &HashMap<Point, Vec<(Point, Vec<Point>)>>,
    visited: &mut HashSet<Point>,
    order: &mut Vec<Point>,
) {
    // Explicit stack mirrors the recursive DFS's edge order without growing
    // the task stack once per slide-graph node.
    let mut stack = vec![(start, 0usize)];
    visited.insert(start);

    while let Some((node, edge_index)) = stack.pop() {
        let Some(edges) = graph.get(&node) else {
            order.push(node);
            continue;
        };

        let next = edges
            .iter()
            .enumerate()
            .skip(edge_index)
            .find(|(_, (to, _))| !visited.contains(to))
            .map(|(index, (to, _))| (index, *to));

        if let Some((index, to)) = next {
            stack.push((node, index + 1));
            visited.insert(to);
            stack.push((to, 0));
        } else {
            order.push(node);
        }
    }
}

fn dfs_component(
    start: Point,
    reverse: &HashMap<Point, Vec<Point>>,
    assigned: &mut HashSet<Point>,
    component: &mut Vec<Point>,
) {
    let mut stack = vec![start];
    assigned.insert(start);

    while let Some(node) = stack.pop() {
        component.push(node);

        if let Some(neighbors) = reverse.get(&node) {
            for &next in neighbors {
                if !assigned.contains(&next) {
                    assigned.insert(next);
                    stack.push(next);
                }
            }
        }
    }
}

/// Orders an edge so its endpoints are stable regardless of insertion order.
/// The first endpoint is always the left/top room.
fn canonical_edge(a: Point, b: Point) -> Edge {
    if a <= b { (a, b) } else { (b, a) }
}

/// Carves the walkable cells into a grid.
///
/// Generated layouts always leave a solid margin on the left and top, but the
/// extremal walkable cells sit right on the right/bottom boundary. One extra
/// wall column and row give those boundary air cells a real wall neighbour, so
/// the normal border pass draws their outline. Everything past that ring is
/// painted with the same wall fill, which makes the masonry look infinite.
fn build_grid(cells: &HashSet<Point>) -> Grid {
    let max_x = cells.iter().map(|point| point.0).max().unwrap_or(0);
    let max_y = cells.iter().map(|point| point.1).max().unwrap_or(0);
    let width = (max_x + 2) as usize;
    let height = (max_y + 2) as usize;

    let mut grid = Grid::filled(width, height, CellType::Wall, Vec2::new(0.0, 0.0));

    for &(x, y) in cells {
        debug_assert!(x >= 1 && y >= 1, "layouts keep a left/top wall margin");
        grid.set(x, y, CellType::Air);
    }

    grid
}

/// A tiny deterministic RNG so level generation has no external dependency.
/// This is SplitMix64.
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        debug_assert!(upper > 0);
        (self.next_u64() % upper as u64) as usize
    }

    fn range_inclusive(&mut self, low: usize, high: usize) -> usize {
        debug_assert!(low <= high);
        low + self.range(high - low + 1)
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.range(i + 1);
            items.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashSet, VecDeque};
    use std::sync::{Mutex, OnceLock};

    use super::*;
    use crate::grid::Direction;

    /// Returns a shared, read-only level for `(seed, number)`.
    ///
    /// Generation is intentionally expensive (it retries layouts until the
    /// hazard-aware slide graph is safe), and many tests sample the same
    /// seeds. Generating each level once keeps the suite fast without
    /// weakening any of the checks.
    fn cached_level(seed: u64, number: u32) -> &'static Level {
        static CACHE: OnceLock<Mutex<HashMap<(u64, u32), &'static Level>>> = OnceLock::new();

        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(&level) = cache.lock().unwrap().get(&(seed, number)) {
            return level;
        }

        // Generate without holding the lock so tests for different seeds can
        // still run in parallel. A concurrent request for the same key may
        // generate twice, but that is harmless and rare.
        let level: &'static Level = Box::leak(Box::new(Level::generate(seed, number)));
        let mut cache = cache.lock().unwrap();
        cache.entry((seed, number)).or_insert(level)
    }

    fn walkable_signature(level: &Level) -> Vec<(i32, i32)> {
        let mut cells = level.grid.walkable_cells();
        cells.sort_unstable();
        cells
    }

    #[test]
    fn early_levels_ramp_up_to_full_complexity() {
        let slots = |number| {
            let (width, height) = face_grid_for_level(number);
            width * height
        };

        assert!(slots(1) < slots(2));
        assert!(slots(2) < slots(3));
        assert!(slots(3) <= slots(4));
        assert_eq!(faces_for_level(1), 6);
        assert_eq!(faces_for_level(4), FACES_PER_LEVEL);

        assert!(wanted_coins(1) < wanted_coins(5));
        assert!(wanted_spikes(1) < wanted_spikes(5));
        assert!(wanted_grates(1) < wanted_grates(5));
        assert!(wanted_puffers(1) < wanted_puffers(5));
        assert!(max_spike_wall_for_level(1) < max_spike_wall_for_level(4));
    }

    #[test]
    fn hues_come_from_generation_graph_nodes() {
        let level = cached_level(1, 1);
        let graph = slide_graph(&level.grid, level.spawn);

        // Every reachable stop has a hue, and each hue is one of the hues
        // assigned to a node of the room graph rather than to a raw cell.
        let nodes: HashSet<Point> = graph.keys().copied().collect();
        assert_eq!(
            level.node_hues.keys().copied().collect::<HashSet<_>>(),
            nodes
        );

        let (face_width, face_height) = face_grid_for_level(1);
        let room_hues: HashSet<Hue> = (0..=face_width)
            .flat_map(|x| {
                (0..=face_height).map(move |y| hue_for_generation_node((x as i32, y as i32)))
            })
            .collect();
        assert!(level.node_hues.values().all(|hue| room_hues.contains(hue)));
        assert!(room_hues.contains(&level.hue_at(level.spawn)));
    }

    fn coin_signature(level: &Level) -> Vec<(i32, i32)> {
        let mut coins: Vec<_> = level.coins.cells().collect();
        coins.sort_unstable();
        coins
    }

    fn cell_signature(level: &Level, kind: CellType) -> Vec<(i32, i32)> {
        let mut cells = Vec::new();
        for y in 0..level.grid.height() as i32 {
            for x in 0..level.grid.width() as i32 {
                if level.grid.cell(x, y).is_some_and(|cell| cell.kind == kind) {
                    cells.push((x, y));
                }
            }
        }
        cells
    }

    fn grate_signature(level: &Level) -> Vec<((i32, i32), GrateFaces)> {
        let mut grates: Vec<_> = level.grates.placements().collect();
        grates.sort_unstable_by_key(|(cell, _)| *cell);
        grates
    }

    #[test]
    fn layout_has_rooms_and_connectivity() {
        for seed in [1, 42, 0xDEAD_BEEF, u64::MAX] {
            let mut rng = Rng::new(seed);
            let layout = generate_layout(&mut rng, FACE_WIDTH, FACE_HEIGHT, FACES_PER_LEVEL);
            let grid = build_grid(&layout.cells);
            let spawn = choose_spawn(&layout, &grid, &mut rng);

            assert!(layout.stops.is_subset(&layout.cells));
            assert!(layout.stops.contains(&spawn));

            // Every cell must be reachable from the spawn through open cells.
            let mut reached = HashSet::from([spawn]);
            let mut queue = VecDeque::from([spawn]);

            while let Some(pos) = queue.pop_front() {
                for (dx, dy) in FACE_DIRS {
                    let next = (pos.0 + dx, pos.1 + dy);
                    if layout.cells.contains(&next) && reached.insert(next) {
                        queue.push_back(next);
                    }
                }
            }

            assert_eq!(reached, layout.cells, "seed {seed}");
        }
    }

    #[test]
    fn grids_have_a_solid_ring_for_boundary_outlines() {
        for seed in [1, 42, 0xDEAD_BEEF, u64::MAX] {
            let mut rng = Rng::new(seed);
            let layout = generate_layout(&mut rng, FACE_WIDTH, FACE_HEIGHT, FACES_PER_LEVEL);
            let grid = build_grid(&layout.cells);
            let w = grid.width() as i32;
            let h = grid.height() as i32;
            let kind = |x, y| grid.cell(x, y).map(|cell| cell.kind);

            // All four drawn edges are solid so they blend into the wall-coloured
            // clear without a seam.
            for y in 0..h {
                assert_eq!(kind(0, y), Some(CellType::Wall), "seed {seed}");
                assert_eq!(kind(w - 1, y), Some(CellType::Wall), "seed {seed}");
            }
            for x in 0..w {
                assert_eq!(kind(x, 0), Some(CellType::Wall), "seed {seed}");
                assert_eq!(kind(x, h - 1), Some(CellType::Wall), "seed {seed}");
            }

            // Extremal air cells must still face a real wall tile, otherwise
            // the border pass has nothing to draw their outline with.
            assert!(
                (0..h).any(|y| matches!(kind(w - 2, y), Some(CellType::Air))),
                "seed {seed} has no air cell against the right wall ring"
            );
            assert!(
                (0..w).any(|x| matches!(kind(x, h - 2), Some(CellType::Air))),
                "seed {seed} has no air cell against the bottom wall ring"
            );
        }
    }

    #[test]
    fn layouts_include_large_rooms_and_plazas() {
        for seed in [1, 42, 0xDEAD_BEEF, u64::MAX] {
            let mut rng = Rng::new(seed);
            let layout = generate_layout(&mut rng, FACE_WIDTH, FACE_HEIGHT, FACES_PER_LEVEL);

            assert!(
                layout.rooms.iter().any(|room| room.w >= 4 || room.h >= 4),
                "seed {seed} has no large room"
            );
            let plazas = layout
                .rooms
                .iter()
                .filter(|room| room.w >= 3 && room.h >= 3)
                .count();
            assert!(plazas >= 2, "seed {seed} has fewer than two 3x3 rooms");
        }
    }

    #[test]
    fn room_templates_keep_the_corners_clear() {
        let styles = [
            RoomStyle::Open,
            RoomStyle::Plaza,
            RoomStyle::Ring,
            RoomStyle::DividerV,
            RoomStyle::DividerH,
            RoomStyle::TwoPillars,
            RoomStyle::Notch,
            RoomStyle::RingNotch,
        ];

        for w in 3..=5 {
            for h in 3..=5 {
                for style in styles {
                    for node in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        for (x, y) in room_internal_walls(w, h, style, node) {
                            assert!(
                                x >= 0 && y >= 0 && x < w && y < h,
                                "size {w}x{h} {style:?} at {node:?} put a wall outside the room: ({x}, {y})"
                            );
                            let on_corner = (x == 0 || x == w - 1) && (y == 0 || y == h - 1);
                            assert!(
                                !on_corner,
                                "size {w}x{h} {style:?} at {node:?} blocked a corner: ({x}, {y})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn generation_is_deterministic() {
        for seed in [1, 42, 0xDEAD_BEEF, u64::MAX] {
            let a = Level::generate(seed, 3);
            let b = Level::generate(seed, 3);

            assert_eq!(a.spawn, b.spawn);
            assert_eq!(walkable_signature(&a), walkable_signature(&b));
            assert_eq!(coin_signature(&a), coin_signature(&b));
            assert_eq!(
                cell_signature(&a, CellType::Spike),
                cell_signature(&b, CellType::Spike)
            );
            assert_eq!(
                cell_signature(&a, CellType::Puffer),
                cell_signature(&b, CellType::Puffer)
            );
            assert_eq!(grate_signature(&a), grate_signature(&b));
        }
    }

    #[test]
    fn generated_levels_are_solvable() {
        for seed in 0..24u64 {
            for number in 1..=6 {
                let level = cached_level(seed, number);
                assert!(
                    level.grid.is_walkable(level.spawn.0, level.spawn.1),
                    "spawn is inside a wall for seed {seed}, level {number}"
                );
                assert!(!level.coins.is_empty());

                let collectible = collectible_cells(level);
                let passable: HashSet<_> = level
                    .grid
                    .walkable_cells()
                    .into_iter()
                    .chain((0..level.grid.width() as i32).flat_map(|x| {
                        (0..level.grid.height() as i32).filter_map(move |y| {
                            level
                                .grid
                                .cell(x, y)
                                .is_some_and(|c| c.kind == CellType::Door)
                                .then_some((x, y))
                        })
                    }))
                    .collect();
                assert!(
                    collectible.is_subset(&passable),
                    "slide path left the walkable floor for seed {seed}, level {number}"
                );

                let safe =
                    safe_collectible_cells_with_hazards(&level.grid, level.spawn, &level.grates)
                        .expect("generated level has no safe hazard-aware slide component");
                assert!(
                    !safe.is_empty(),
                    "no safe collectible cells for seed {seed}, level {number}"
                );

                for coin in level.coins.cells() {
                    assert!(
                        collectible.contains(&coin),
                        "uncollectible coin at {coin:?} for seed {seed}, level {number}"
                    );
                    assert!(
                        safe.contains(&coin),
                        "coin outside the safe hazard-aware component at {coin:?} for seed {seed}, level {number}"
                    );
                }
            }
        }
    }

    /// Simulates actual slide movement from the spawn and returns every cell the
    /// player can pass through without touching deadly static hazards (grate
    /// impact faces and puffer cells).
    fn collectible_cells(level: &Level) -> HashSet<(i32, i32)> {
        let grid = &level.grid;
        let mut reached_stops = HashSet::from([level.spawn]);
        let mut passed_cells = HashSet::new();
        let mut queue = VecDeque::from([level.spawn]);

        while let Some(pos) = queue.pop_front() {
            for direction in Direction::ALL {
                let Some((target, passed)) =
                    slide_path_avoiding_puffers(grid, pos, direction, true)
                else {
                    continue;
                };
                if target == pos || level.grates.blocks(target, direction) {
                    continue;
                }

                passed_cells.extend(passed);

                if reached_stops.insert(target) {
                    queue.push_back(target);
                }
            }
        }

        passed_cells
    }

    #[test]
    fn spawn_is_walkable_and_in_bounds() {
        for seed in 0..16u64 {
            let level = cached_level(seed, 1);
            let width = level.grid.width() as i32;
            let height = level.grid.height() as i32;

            assert!(level.grid.is_walkable(level.spawn.0, level.spawn.1));
            assert!(level.spawn.0 >= 0 && level.spawn.1 >= 0);
            assert!(level.spawn.0 < width && level.spawn.1 < height);
        }
    }

    #[test]
    fn placement_uses_corner_and_full_wall_cases() {
        for seed in 0..16u64 {
            let mut grid = Grid::filled(12, 12, CellType::Wall, Vec2::new(0.0, 0.0));
            let rooms = [
                Room {
                    x: 1,
                    y: 1,
                    w: 2,
                    h: 2,
                },
                Room {
                    x: 7,
                    y: 7,
                    w: 2,
                    h: 2,
                },
            ];

            for room in &rooms {
                for dx in 0..room.w {
                    for dy in 0..room.h {
                        grid.set(room.x + dx, room.y + dy, CellType::Air);
                    }
                }
            }

            let mut rng = Rng::new(seed);
            place_spikes(&mut grid, &rooms, &[], (1, 1), &mut rng, 1);

            let mut spike_count = 0;
            let mut full_walls = 0;
            let mut corners = 0;

            for y in 0..12 {
                for x in 0..12 {
                    if grid.cell(x, y).unwrap().kind == CellType::Spike {
                        spike_count += 1;
                    }
                }
            }

            for room in &rooms {
                let sides = [
                    ((room.x, room.y - 1), (room.x + room.w - 1, room.y - 1)),
                    (
                        (room.x, room.y + room.h),
                        (room.x + room.w - 1, room.y + room.h),
                    ),
                    ((room.x - 1, room.y), (room.x - 1, room.y + room.h - 1)),
                    (
                        (room.x + room.w, room.y),
                        (room.x + room.w, room.y + room.h - 1),
                    ),
                ];

                for (a, b) in sides {
                    let a_spike = grid.cell(a.0, a.1).unwrap().kind == CellType::Spike;
                    let b_spike = grid.cell(b.0, b.1).unwrap().kind == CellType::Spike;

                    if a_spike && b_spike {
                        full_walls += 1;
                    } else if a_spike || b_spike {
                        corners += 1;
                    }
                }
            }

            assert!(spike_count >= 3, "seed {seed} placed {spike_count} spikes");
            assert!(full_walls >= 1, "seed {seed} has no full spike wall");
            assert!(corners >= 1, "seed {seed} has no corner spike");
        }
    }

    #[test]
    fn levels_contain_adjacent_spike_traps() {
        for seed in 0..16u64 {
            let level = cached_level(seed, 1);
            let mut spike_count = 0;

            for y in 0..level.grid.height() as i32 {
                for x in 0..level.grid.width() as i32 {
                    if level
                        .grid
                        .cell(x, y)
                        .is_some_and(|cell| cell.kind == CellType::Spike)
                    {
                        spike_count += 1;
                        assert!(!level.grid.is_walkable(x, y));
                        assert!(level.grid.walkable_neighbor_count(x, y) > 0);
                    }
                }
            }

            assert!(spike_count >= 2, "seed {seed} has {spike_count} spikes");
        }
    }

    #[test]
    fn levels_contain_long_spike_walls() {
        for seed in 0..16u64 {
            let level = cached_level(seed, 1);
            let mut longest = 0;

            for y in 0..level.grid.height() as i32 {
                let mut run = 0;
                for x in 0..level.grid.width() as i32 {
                    if level
                        .grid
                        .cell(x, y)
                        .is_some_and(|cell| cell.kind == CellType::Spike)
                    {
                        run += 1;
                        longest = longest.max(run);
                    } else {
                        run = 0;
                    }
                }
            }

            for x in 0..level.grid.width() as i32 {
                let mut run = 0;
                for y in 0..level.grid.height() as i32 {
                    if level
                        .grid
                        .cell(x, y)
                        .is_some_and(|cell| cell.kind == CellType::Spike)
                    {
                        run += 1;
                        longest = longest.max(run);
                    } else {
                        run = 0;
                    }
                }
            }

            assert!(
                longest >= 4,
                "seed {seed} only has a {longest}-cell spike run"
            );
        }
    }

    #[test]
    fn generated_levels_do_not_have_four_coins_in_a_straight_line() {
        for seed in 0..32u64 {
            for number in 1..=7 {
                let level = cached_level(seed, number);
                assert!(
                    !has_coin_straight_run(&level.coins, 4),
                    "seed {seed}, level {number} has 4 coins in a straight line"
                );
            }
        }
    }

    #[test]
    fn hazards_do_not_cut_off_most_of_the_level() {
        for seed in 0..32u64 {
            for number in 1..=7 {
                let level = cached_level(seed, number);
                let before = reachable_cells_with_grates(&level.grid, level.spawn, &level.grates);
                let plain = reachable_cells(&level.grid, level.spawn);
                let after = reachable_cells_with_hazards_doors_passable(
                    &level.grid,
                    level.spawn,
                    &level.grates,
                );
                if before.len() >= 20 {
                    assert!(
                        after.len() * 100 / before.len() >= 45,
                        "seed {seed}, level {number} cut off too much vs grates baseline: {} -> {}",
                        before.len(),
                        after.len()
                    );
                }
                if plain.len() >= 20 {
                    assert!(
                        after.len() * 100 / plain.len() >= 25,
                        "seed {seed}, level {number} cut off too much overall: {} -> {}",
                        plain.len(),
                        after.len()
                    );
                }
            }
        }
    }

    #[test]
    fn coins_are_spread_across_the_safe_level() {
        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let distances = level.grid.distances_from(level.spawn);
                let safe =
                    safe_collectible_cells_with_hazards(&level.grid, level.spawn, &level.grates)
                        .expect("generated level has no safe slide component");

                let mut safe_distances: Vec<u32> = safe
                    .iter()
                    .filter(|cell| **cell != level.spawn)
                    .filter_map(|cell| distances.get(cell).copied())
                    .collect();
                safe_distances.sort_unstable();
                assert!(!safe_distances.is_empty());

                let mut coin_distances: Vec<u32> = level
                    .coins
                    .cells()
                    .filter_map(|cell| distances.get(&cell).copied())
                    .collect();
                coin_distances.sort_unstable();
                assert!(!coin_distances.is_empty());

                // Coins should promote exploration: they must reach far areas and
                // not all cluster in one narrow band/main spot.
                let third = safe_distances.len() / 3;
                let far_limit = safe_distances[2 * third];
                let mid_limit = safe_distances[third];

                assert!(
                    coin_distances.iter().any(|&distance| distance >= far_limit),
                    "no far coin for seed {seed}, level {number}"
                );

                let spread = coin_distances.last().copied().unwrap_or(0)
                    >= coin_distances.first().copied().unwrap_or(0) + 2;
                let covers_mid = coin_distances
                    .iter()
                    .any(|&distance| distance <= mid_limit * 2);
                assert!(
                    spread && covers_mid,
                    "coins are too clustered for seed {seed}, level {number}: {coin_distances:?}"
                );
            }
        }
    }

    #[test]
    fn every_grate_face_can_be_hit_by_a_reachable_slide() {
        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let impacts = slide_impacts_doors_passable(&level.grid, level.spawn);

                for (wall, faces) in level.grates.placements() {
                    for face in faces.iter() {
                        let (dx, dy) = face.delta();
                        let target = (wall.0 + dx, wall.1 + dy);

                        assert!(
                            level.grid.is_walkable(target.0, target.1),
                            "grate at {wall:?} face {face:?} borders a non-walkable cell for seed {seed}, level {number}"
                        );
                        let starts = impacts.get(&(target, face.opposite())).unwrap_or_else(|| {
                            panic!(
                                "grate at {wall:?} face {face:?} cannot be hit by a reachable slide for seed {seed}, level {number}"
                            )
                        });
                        assert!(
                            starts.iter().all(|&from| hazard_visible(from, wall)),
                            "grate at {wall:?} face {face:?} can be hit from an unseen slide for seed {seed}, level {number}: {starts:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hazard_visibility_covers_the_largest_upscaled_view() {
        let from = (10, 10);
        let reach_x = (VIEW_HALF_WIDTH / CELL_SIZE - 0.5) as i32;
        let reach_y = (VIEW_HALF_HEIGHT / CELL_SIZE - 0.5) as i32;

        const {
            assert!(VIEW_HALF_WIDTH >= MAX_VISIBLE_CELLS * CELL_SIZE * 0.5);
            assert!(HUD_PANEL_CELLS > 0.0);
            assert!(VIEW_HALF_HEIGHT < VIEW_HALF_WIDTH);
        }
        assert!(hazard_visible(from, (from.0 + reach_x, from.1)));
        assert!(hazard_visible(from, (from.0, from.1 + reach_y)));
        assert!(!hazard_visible(from, (from.0 + reach_x + 1, from.1)));
        assert!(!hazard_visible(from, (from.0, from.1 + reach_y + 1)));
        assert!(!hazard_visible(from, (from.0 - reach_x - 1, from.1)));
    }

    #[test]
    fn puffer_centres_are_visible_from_every_slide_that_reaches_them() {
        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let starts_through = slide_starts_through(&slide_graph_with_grates(
                    &level.grid,
                    level.spawn,
                    &level.grates,
                ));

                for y in 0..level.grid.height() as i32 {
                    for x in 0..level.grid.width() as i32 {
                        if !level
                            .grid
                            .cell(x, y)
                            .is_some_and(|cell| cell.kind == CellType::Puffer)
                        {
                            continue;
                        }

                        if let Some(starts) = starts_through.get(&(x, y)) {
                            assert!(
                                starts.iter().all(|&from| hazard_visible(from, (x, y))),
                                "puffer at ({x}, {y}) can be reached from an unseen slide for seed {seed}, level {number}: {starts:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dart_turrets_are_solid_and_guard_valid_corridors() {
        let mut placed = 0;

        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let distances = level.grid.distances_from(level.spawn);
                let turrets: Vec<_> = level.darts.placements().collect();
                assert!(
                    (1..=2).contains(&turrets.len()),
                    "seed {seed}, level {number} generated {} turrets",
                    turrets.len()
                );
                placed += turrets.len();

                for (cell, dir) in turrets {
                    assert_eq!(
                        level.grid.cell(cell.0, cell.1).map(|tile| tile.kind),
                        Some(CellType::Dart),
                        "turret cell {cell:?} does not match its placement for seed {seed}"
                    );
                    assert!(
                        !level.grid.is_walkable(cell.0, cell.1),
                        "turret at {cell:?} is not solid for seed {seed}"
                    );
                    assert!(
                        Direction::ALL.iter().any(|&dir| {
                            let (dx, dy) = dir.delta();
                            distances.contains_key(&(cell.0 + dx, cell.1 + dy))
                        }),
                        "turret at {cell:?} has no reachable neighbour for seed {seed}, level {number}"
                    );

                    let free = free_tiles_ahead(&level.grid, cell, dir);
                    assert!(
                        (MIN_FREE_TILES..=MAX_FREE_TILES).contains(&free),
                        "turret at {cell:?} guards {free} tiles for seed {seed}, level {number}"
                    );
                    assert!(
                        !corridor_hits_spawn(&level.grid, cell, dir, level.spawn),
                        "turret at {cell:?} fires through the spawn for seed {seed}, level {number}"
                    );
                }
            }
        }

        assert!(placed > 0, "no dart turrets were generated");
    }

    #[test]
    fn levels_can_contain_full_grate_walls() {
        let mut found_full_wall = false;

        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let grates: HashSet<_> = level.grates.placements().map(|(cell, _)| cell).collect();

                for &(x, y) in &grates {
                    let horizontal = (0..3).all(|d| grates.contains(&(x + d, y)));
                    let vertical = (0..3).all(|d| grates.contains(&(x, y + d)));
                    if horizontal || vertical {
                        found_full_wall = true;
                    }
                }
            }
        }

        assert!(found_full_wall, "no level generated a full grate wall");
    }

    #[test]
    fn levels_contain_wall_mounted_directional_grates() {
        let mut with_grates = 0;
        for seed in 0..16u64 {
            for number in 1..=5 {
                let level = cached_level(seed, number);
                let grates: Vec<_> = level.grates.placements().collect();
                if grates.is_empty() {
                    continue;
                }
                with_grates += 1;

                for (cell, faces) in grates {
                    assert!(
                        !level.grid.is_walkable(cell.0, cell.1),
                        "grate at {cell:?} is not on a solid wall for seed {seed}, level {number}"
                    );
                    assert!(
                        !faces.is_empty(),
                        "grate at {cell:?} has no active faces for seed {seed}, level {number}"
                    );

                    for dir in faces.iter() {
                        let (dx, dy) = dir.delta();
                        assert!(
                            level.grid.is_walkable(cell.0 + dx, cell.1 + dy),
                            "grate at {cell:?} faces {dir:?} into a non-walkable cell for seed {seed}, level {number}"
                        );
                    }
                }
            }
        }
        assert!(
            with_grates > 0,
            "no sampled level generated wall-mounted grates"
        );
    }

    #[test]
    fn grates_do_not_replace_spikes() {
        for seed in 0..16u64 {
            let level = cached_level(seed, 1);
            for (cell, _) in level.grates.placements() {
                assert_ne!(
                    level.grid.cell(cell.0, cell.1).unwrap().kind,
                    CellType::Spike,
                    "grate overlapped a spike at {cell:?} for seed {seed}"
                );
            }
        }
    }

    #[test]
    fn active_grate_faces_remove_fatal_slides_from_the_safe_graph() {
        let mut grid = Grid::filled(9, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        for x in 1..=7 {
            grid.set(x, 1, CellType::Air);
        }
        let spawn = (1, 1);

        let mut left_face = GrateFaces::empty();
        left_face.insert(Direction::Left);
        let fatal = Grates::new(HashMap::from([((8, 1), left_face)]), 1);

        let basic = slide_graph(&grid, spawn);
        let hazard = slide_graph_with_grates(&grid, spawn, &fatal);
        assert!(
            basic[&spawn].iter().any(|(target, _)| *target == (7, 1)),
            "the basic graph should contain the corridor slide"
        );
        assert!(
            !hazard[&spawn].iter().any(|(target, _)| *target == (7, 1)),
            "the fatal slide into the grate should be removed"
        );

        let mut right_face = GrateFaces::empty();
        right_face.insert(Direction::Right);
        let safe = Grates::new(HashMap::from([((8, 1), right_face)]), 1);
        let hazard = slide_graph_with_grates(&grid, spawn, &safe);
        assert!(
            hazard[&spawn].iter().any(|(target, _)| *target == (7, 1)),
            "a grate facing away from the corridor must not block the slide"
        );
    }

    #[test]
    fn generated_levels_have_a_closed_slide_component() {
        for seed in 0..16u64 {
            for number in 1..=6 {
                let level = cached_level(seed, number);
                assert!(
                    safe_collectible_cells_with_hazards(&level.grid, level.spawn, &level.grates)
                        .is_some(),
                    "seed {seed}, level {number} has a one-way slide sink"
                );
            }
        }
    }

    #[test]
    fn pufferfish_live_in_empty_3x3_areas() {
        for seed in 0..16u64 {
            for number in 1..=6 {
                let level = cached_level(seed, number);
                let mut puffers = Vec::new();

                for y in 0..level.grid.height() as i32 {
                    for x in 0..level.grid.width() as i32 {
                        if level
                            .grid
                            .cell(x, y)
                            .is_some_and(|cell| cell.kind == CellType::Puffer)
                        {
                            puffers.push((x, y));

                            for dy in -1..=1 {
                                for dx in -1..=1 {
                                    assert!(
                                        level.grid.is_walkable(x + dx, y + dy),
                                        "puffer at ({x}, {y}) is not in a 3x3 area for seed {seed}, level {number}"
                                    );
                                }
                            }
                        }
                    }
                }

                let wanted = wanted_puffers(number);
                assert!(
                    !puffers.is_empty(),
                    "seed {seed}, level {number} generated no pufferfish"
                );
                assert!(
                    puffers.len() <= wanted,
                    "seed {seed}, level {number} generated {} puffers, more than {wanted}",
                    puffers.len()
                );

                for &(x, y) in &puffers {
                    let spawn_distance = (x - level.spawn.0).abs() + (y - level.spawn.1).abs();
                    assert!(
                        spawn_distance > 3,
                        "puffer at ({x}, {y}) is too close to the spawn for seed {seed}, level {number}"
                    );
                }

                for i in 0..puffers.len() {
                    for j in (i + 1)..puffers.len() {
                        let dx = (puffers[i].0 - puffers[j].0).abs();
                        let dy = (puffers[i].1 - puffers[j].1).abs();
                        assert!(
                            dx > 2 || dy > 2,
                            "puffer danger zones overlap for seed {seed}, level {number}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pufferfish_danger_zones_are_reachable() {
        let seeds = (0..32u64).chain([0x6AF2_3FBC]);
        for seed in seeds {
            for number in 1..=9 {
                let level = cached_level(seed, number);
                let reachable = {
                    // Doors are passable once keys are collected.
                    let mut cells = HashSet::from([level.spawn]);
                    let mut seen = HashSet::from([level.spawn]);
                    let mut q = VecDeque::from([level.spawn]);
                    while let Some(from) = q.pop_front() {
                        for direction in Direction::ALL {
                            let (dx, dy) = direction.delta();
                            let mut current = from;
                            loop {
                                let next = (current.0 + dx, current.1 + dy);
                                match level.grid.cell(next.0, next.1).map(|c| c.kind) {
                                    Some(CellType::Air)
                                    | Some(CellType::Puffer)
                                    | Some(CellType::Door) => {
                                        current = next;
                                        cells.insert(current);
                                    }
                                    _ => break,
                                }
                            }
                            if current != from
                                && !level.grates.blocks(current, direction)
                                && seen.insert(current)
                            {
                                q.push_back(current);
                            }
                        }
                    }
                    cells
                };

                for y in 0..level.grid.height() as i32 {
                    for x in 0..level.grid.width() as i32 {
                        if !level
                            .grid
                            .cell(x, y)
                            .is_some_and(|cell| cell.kind == CellType::Puffer)
                        {
                            continue;
                        }

                        let hittable = (-1..=1)
                            .any(|dy| (-1..=1).any(|dx| reachable.contains(&(x + dx, y + dy))));
                        assert!(
                            hittable,
                            "puffer at ({x}, {y}) can never hit the player for seed {seed}, level {number}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn keys_and_doors_gate_required_coins() {
        for seed in 0..64u64 {
            for number in 2..=8 {
                let level = cached_level(seed, number);
                if level.keys.total() == 0 {
                    continue;
                }
                // Every key must be on a walkable/collectible floor cell.
                for (x, y) in level.keys.cells() {
                    assert!(
                        level.grid.is_walkable(x, y),
                        "key at ({x},{y}) not walkable seed {seed} level {number}"
                    );
                }
                let mut doors = Vec::new();
                for y in 0..level.grid.height() as i32 {
                    for x in 0..level.grid.width() as i32 {
                        if level
                            .grid
                            .cell(x, y)
                            .is_some_and(|c| c.kind == CellType::Door)
                        {
                            doors.push((x, y));
                        }
                    }
                }
                assert_eq!(
                    doors.len(),
                    level.keys.total(),
                    "door/key count mismatch seed {seed} level {number}"
                );
                for key in level.keys.cells() {
                    for door in &doors {
                        let distance = (key.0 - door.0).abs() + (key.1 - door.1).abs();
                        assert!(
                            distance >= MIN_KEY_DOOR_DISTANCE,
                            "key {key:?} is only {distance} cells from door {door:?} seed {seed} level {number}"
                        );
                        assert!(
                            !key_on_slide_from_door(&level.grid, *door, key),
                            "key {key:?} is one slide from door {door:?} seed {seed} level {number}"
                        );
                    }
                }
                // With doors closed, every key is still collectible. Opening
                // one door at a time must unlock a coin that door alone gates.
                let closed = reachable_cells_with_hazards_blocking_doors(
                    &level.grid,
                    level.spawn,
                    &level.grates,
                );
                let open = reachable_cells_with_hazards_doors_passable(
                    &level.grid,
                    level.spawn,
                    &level.grates,
                );
                for key in level.keys.cells() {
                    assert!(
                        closed.contains(&key),
                        "key {key:?} needs a door to be opened seed {seed} level {number}"
                    );
                }
                let mut grid = level.grid.clone();
                for door in &doors {
                    assert!(
                        door_is_required(
                            &mut grid,
                            level.spawn,
                            &level.grates,
                            &open,
                            &level.coins,
                            *door,
                        ),
                        "door {door:?} is optional seed {seed} level {number}"
                    );
                }
                // With doors passable in analysis, coins must be safe/collectible; our safe graph treats doors as passable.
                let safe =
                    safe_collectible_cells_with_hazards(&level.grid, level.spawn, &level.grates)
                        .expect("level should be solvable");
                for (x, y) in level.coins.cells() {
                    assert!(
                        safe.contains(&(x, y)),
                        "coin ({x},{y}) not in safe set seed {seed} level {number}"
                    );
                }
            }
        }
    }

    #[test]
    fn placement_skips_unreachable_puffer_areas() {
        let mut grid = Grid::filled(16, 8, CellType::Wall, Vec2::new(0.0, 0.0));

        // A reachable corridor: the player slides along its top and bottom
        // rows, so the puffer zones near its centre are hittable.
        for y in 1..=3 {
            for x in 1..=7 {
                grid.set(x, y, CellType::Air);
            }
        }

        // A sealed 3x3 room that no slide can ever enter.
        for y in 1..=3 {
            for x in 10..=12 {
                grid.set(x, y, CellType::Air);
            }
        }

        let reachable = reachable_cells(&grid, (1, 1));
        let grates = Grates::new(HashMap::new(), 1);
        let mut rng = Rng::new(1);
        place_puffers(&mut grid, (1, 1), &reachable, &grates, &mut rng, 9);

        for y in 1..=3 {
            for x in 10..=12 {
                assert_ne!(
                    grid.cell(x, y).unwrap().kind,
                    CellType::Puffer,
                    "puffer placed in an unreachable room at ({x}, {y})"
                );
            }
        }

        let reachable_puffers = (1..=7)
            .flat_map(|x| (1..=3).map(move |y| (x, y)))
            .filter(|&(x, y)| grid.cell(x, y).unwrap().kind == CellType::Puffer)
            .count();
        assert!(
            reachable_puffers > 0,
            "no puffer was placed in the reachable corridor"
        );
    }
}
