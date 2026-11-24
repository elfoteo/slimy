//! Six tiny, hand-authored levels that introduce one idea at a time.
//!
//! The tutorial is deliberately separate from the procedural generator. Each
//! map is only a few cells across, uses one calm hue, and puts the hazard right
//! where the player will notice it, so a new mechanic is never mixed with an
//! unfamiliar layout.

use std::collections::HashMap;

use crate::grates::GrateFaces;
use crate::grid::{CellType, Direction, Grid};
use crate::level::Level;
use crate::render::Vec2;

pub const COUNT: usize = 7;

pub struct TutorialLevel {
    pub title: &'static str,
    map: &'static [&'static str],
}

pub const LEVELS: [TutorialLevel; COUNT] = [
    TutorialLevel {
        title: "Coins",
        map: &["#######", "#.....#", "#@...o#", "#.....#", "#######"],
    },
    TutorialLevel {
        title: "Loops",
        map: &[
            "########", "#o....o#", "#.####.#", "#......#", "###@####", "########",
        ],
    },
    TutorialLevel {
        title: "Spikes",
        map: &["########", "#@..#o.#", "#...##.#", "#......s", "########"],
    },
    TutorialLevel {
        title: "Grates",
        map: &["########", "#.o.o.o<", "#@####o#", "#.o.o.o#", "########"],
    },
    TutorialLevel {
        title: "Puffer",
        map: &[
            "##########",
            "####...###",
            "##...#...#",
            "#..p.#.p.#",
            "#@...#o..#",
            "##########",
        ],
    },
    TutorialLevel {
        title: "Darts",
        map: &[
            "##########",
            "R........#",
            "#...#....#",
            "#...#...o#",
            "#@..#....#",
            "##########",
        ],
    },
    TutorialLevel {
        title: "Keys & Doors",
        map: &[
            "##########",
            "####....k#",
            "#@...#####",
            "####..d.o#",
            "##########",
        ],
    },
];

pub fn get(index: usize) -> Option<&'static TutorialLevel> {
    LEVELS.get(index)
}

/// Builds tutorial `index`. Every run gets a fresh level, so a death retries the
/// exact same lesson with all hazards reset to their idle phase.
pub fn build(index: usize) -> Level {
    let tutorial = &LEVELS[index];
    let mut grid = Grid::filled(
        tutorial.map[0].len(),
        tutorial.map.len(),
        CellType::Wall,
        Vec2::new(0.0, 0.0),
    );

    let mut spawn = None;
    let mut coins = Vec::new();
    let mut keys = Vec::new();
    let mut grates = HashMap::new();
    let mut darts = HashMap::new();

    for (y, row) in tutorial.map.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let cell = (x as i32, y as i32);
            match ch {
                '.' => grid.set(cell.0, cell.1, CellType::Air),
                '@' => {
                    grid.set(cell.0, cell.1, CellType::Air);
                    spawn = Some(cell);
                }
                'o' => {
                    grid.set(cell.0, cell.1, CellType::Air);
                    coins.push(cell);
                }
                'k' => {
                    grid.set(cell.0, cell.1, CellType::Air);
                    keys.push(cell);
                }
                'd' => grid.set(cell.0, cell.1, CellType::Door),
                's' => grid.set(cell.0, cell.1, CellType::Spike),
                'p' => grid.set(cell.0, cell.1, CellType::Puffer),
                '<' | '>' | '^' | 'v' => {
                    let face = match ch {
                        '<' => Direction::Left,
                        '>' => Direction::Right,
                        '^' => Direction::Up,
                        _ => Direction::Down,
                    };
                    let mut faces = GrateFaces::empty();
                    faces.insert(face);
                    grates.insert(cell, faces);
                }
                'U' | 'R' | 'D' | 'L' => {
                    let dir = match ch {
                        'U' => Direction::Up,
                        'R' => Direction::Right,
                        'D' => Direction::Down,
                        _ => Direction::Left,
                    };
                    grid.set(cell.0, cell.1, CellType::Dart);
                    darts.insert(cell, dir);
                }
                _ => {}
            }
        }
    }

    Level::from_parts(
        grid,
        coins,
        keys,
        grates,
        darts,
        spawn.expect(tutorial.title),
        index as u32 + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashSet, VecDeque};

    /// Every cell the player can touch by sliding, including cells crossed
    /// mid-slide. Coins/keys are collected along the path; doors open when a key
    /// was collected and the player slides into them.
    fn slide_reachable(level: &Level) -> HashSet<(i32, i32)> {
        let mut grid = {
            let mut g = Grid::filled(
                level.grid.width(),
                level.grid.height(),
                CellType::Wall,
                Vec2::new(0.0, 0.0),
            );
            for y in 0..level.grid.height() as i32 {
                for x in 0..level.grid.width() as i32 {
                    let kind = level
                        .grid
                        .cell(x, y)
                        .map(|c| c.kind)
                        .unwrap_or(CellType::Wall);
                    g.set(x, y, kind);
                }
            }
            g
        };
        let mut keys: HashSet<_> = level.keys.cells().collect();
        let mut coins: HashSet<_> = level.coins.cells().collect();
        let mut held = 0usize;

        for _ in 0..32 {
            let mut touched = HashSet::from([level.spawn]);
            let mut stops = HashSet::from([level.spawn]);
            let mut queue = VecDeque::from([level.spawn]);
            let mut opened_any = false;

            while let Some(cell) = queue.pop_front() {
                for dir in Direction::ALL {
                    let (dx, dy) = dir.delta();
                    let mut current = cell;
                    loop {
                        let next = (current.0 + dx, current.1 + dy);
                        match grid.cell(next.0, next.1).map(|c| c.kind) {
                            Some(CellType::Air) | Some(CellType::Puffer) => {
                                current = next;
                                touched.insert(current);
                                if keys.remove(&current) {
                                    held += 1;
                                }
                                coins.remove(&current);
                            }
                            Some(CellType::Door) if held > 0 => {
                                grid.set(next.0, next.1, CellType::Air);
                                held -= 1;
                                opened_any = true;
                                current = next;
                                touched.insert(current);
                            }
                            _ => break,
                        }
                    }
                    if stops.insert(current) {
                        queue.push_back(current);
                    }
                }
            }

            if !opened_any || coins.is_empty() {
                return touched;
            }
        }
        slide_reachable_simple(&grid, level.spawn)
    }

    fn slide_reachable_simple(grid: &Grid, spawn: (i32, i32)) -> HashSet<(i32, i32)> {
        let mut touched = HashSet::from([spawn]);
        let mut stops = HashSet::from([spawn]);
        let mut queue = VecDeque::from([spawn]);
        while let Some(cell) = queue.pop_front() {
            for dir in Direction::ALL {
                let (dx, dy) = dir.delta();
                let mut current = cell;
                loop {
                    let next = (current.0 + dx, current.1 + dy);
                    if !grid.is_walkable(next.0, next.1) {
                        break;
                    }
                    current = next;
                    touched.insert(current);
                }
                if stops.insert(current) {
                    queue.push_back(current);
                }
            }
        }
        touched
    }

    #[test]
    fn lessons_are_exactly_the_requested_seven() {
        let titles: Vec<_> = LEVELS.iter().map(|lesson| lesson.title).collect();
        assert_eq!(
            titles,
            [
                "Coins",
                "Loops",
                "Spikes",
                "Grates",
                "Puffer",
                "Darts",
                "Keys & Doors"
            ]
        );
    }

    #[test]
    fn every_lesson_has_a_rectangular_map_and_a_spawn() {
        assert_eq!(COUNT, 7);
        for lesson in &LEVELS {
            let width = lesson.map[0].len();
            assert!(width > 0, "{}", lesson.title);
            assert!(
                lesson.map.iter().all(|row| row.len() == width),
                "{}",
                lesson.title
            );
            assert!(
                lesson.map.iter().any(|row| row.contains('@')),
                "{}",
                lesson.title
            );
            assert!(
                lesson.map.iter().any(|row| row.contains('o')),
                "{}",
                lesson.title
            );
        }
    }

    #[test]
    fn every_lesson_has_its_named_feature() {
        let features = ['o', 'o', 's', '<', 'p', 'R', 'd'];
        for (lesson, feature) in LEVELS.iter().zip(features) {
            assert!(
                lesson.map.iter().any(|row| row.contains(feature)),
                "{} is missing {feature}",
                lesson.title
            );
        }
    }

    #[test]
    fn puffer_lesson_leaves_room_for_the_3x3_blast() {
        let level = build(4);
        let puffer = (1..level.grid.height() as i32 - 1)
            .flat_map(|y| (1..level.grid.width() as i32 - 1).map(move |x| (x, y)))
            .find(|&cell| {
                level
                    .grid
                    .cell(cell.0, cell.1)
                    .is_some_and(|tile| tile.kind == CellType::Puffer)
            })
            .expect("puffer lesson has no puffer");

        for dy in -1..=1 {
            for dx in -1..=1 {
                assert!(
                    level.grid.is_walkable(puffer.0 + dx, puffer.1 + dy),
                    "puffer blast is clipped at ({dx}, {dy})"
                );
            }
        }
    }

    #[test]
    fn dart_lesson_fires_into_an_open_lane() {
        let row = LEVELS[5]
            .map
            .iter()
            .find(|row| row.contains('R'))
            .expect("dart lesson has no turret");
        let muzzle = row.find('R').expect("turret column");
        assert!(
            row[muzzle + 1..]
                .chars()
                .take(3)
                .all(|ch| ch == '.' || ch == 'o'),
            "dart turret faces a wall"
        );
    }

    #[test]
    fn every_coin_can_be_reached_by_sliding() {
        for (index, lesson) in LEVELS.iter().enumerate() {
            let level = build(index);
            let reachable = slide_reachable(&level);
            assert!(
                level.coins.cells().all(|cell| reachable.contains(&cell)),
                "{} has an unreachable coin",
                lesson.title
            );
        }
    }
}
