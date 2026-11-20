use raylib::prelude::*;

use crate::grid::{CELL_SIZE, Direction, Grid};
use crate::palette::{Hue, PALETTE};

/// How fast the player glides, measured in cells per second.
const CELLS_PER_SECOND: f32 = 30.0;

/// From/to slide-graph nodes and the `0..=1` progress between them.
type SlideTransition = ((i32, i32), (i32, i32), f32);

/// The player piece. It lives on a grid cell but is rendered at a smooth,
/// interpolated pixel position while sliding.
pub struct Player {
    cell: (i32, i32),
    from_cell: (i32, i32),
    target: (i32, i32),
    from_pos: Vector2,
    to_pos: Vector2,
    pos: Vector2,
    /// Length of the current slide, in cells.
    distance: f32,
    /// How far along the current slide we are, in cells.
    traveled: f32,
    moving: bool,
    /// The wall cell and slide direction of the most recently completed slide.
    impact: Option<((i32, i32), Direction)>,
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
            moving: false,
            impact: None,
            visited: Vec::new(),
        }
    }

    /// Start sliding in `dir` until the last walkable cell in that direction.
    /// Input is ignored while a slide is already in progress.
    pub fn press(&mut self, dir: Direction, grid: &Grid) {
        if self.moving {
            return;
        }

        let target = grid.slide_target(self.cell, dir);
        if target == self.cell {
            return;
        }

        self.from_pos = grid.cell_center(self.cell);
        self.to_pos = grid.cell_center(target);
        self.from_cell = self.cell;
        self.target = target;
        self.distance = (target.0 - self.cell.0).unsigned_abs() as f32
            + (target.1 - self.cell.1).unsigned_abs() as f32;
        self.traveled = 0.0;
        self.moving = true;
        self.impact = None;
    }

    /// Advance the current slide at a constant [`CELLS_PER_SECOND`].
    pub fn update(&mut self, dt: f32) {
        if !self.moving {
            return;
        }

        self.traveled = (self.traveled + CELLS_PER_SECOND * dt).min(self.distance);

        // Commit each cell boundary as it is crossed so pickups can react
        // during the slide rather than only at the destination.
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
        self.pos = Vector2::new(
            self.from_pos.x + (self.to_pos.x - self.from_pos.x) * t,
            self.from_pos.y + (self.to_pos.y - self.from_pos.y) * t,
        );

        if t >= 1.0 {
            self.cell = self.target;
            self.pos = self.to_pos;
            self.moving = false;

            if self.target != self.from_cell {
                let dx = (self.target.0 - self.from_cell.0).signum();
                let dy = (self.target.1 - self.from_cell.1).signum();
                let dir = match (dx, dy) {
                    (0, -1) => Direction::Up,
                    (0, 1) => Direction::Down,
                    (-1, 0) => Direction::Left,
                    (1, 0) => Direction::Right,
                    _ => unreachable!("a completed slide always has a cardinal direction"),
                };
                self.impact = Some(((self.target.0 + dx, self.target.1 + dy), dir));
            }
        }
    }

    /// Returns and clears the wall cell hit by the most recently completed
    /// slide, together with the slide direction.
    pub fn take_impact(&mut self) -> Option<((i32, i32), Direction)> {
        self.impact.take()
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
    pub fn pos(&self) -> Vector2 {
        self.pos
    }

    /// Unit direction of the current slide, or zero when standing still.
    pub fn direction(&self) -> Vector2 {
        let dx = self.to_pos.x - self.from_pos.x;
        let dy = self.to_pos.y - self.from_pos.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            Vector2::new(0.0, 0.0)
        } else {
            Vector2::new(dx / len, dy / len)
        }
    }

    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// Endpoints and `0..=1` progress of the current slide, when moving.
    ///
    /// The endpoints are stopping cells, i.e. nodes of the level's slide graph.
    pub fn slide_transition(&self) -> Option<SlideTransition> {
        self.moving.then_some((
            self.from_cell,
            self.target,
            (self.traveled / self.distance).clamp(0.0, 1.0),
        ))
    }

    /// Draws the player as a simple square.
    pub fn draw(&self, d: &mut impl RaylibDraw, hue: Hue) {
        let half = CELL_SIZE * 0.35;
        d.draw_rectangle(
            (self.pos.x - half) as i32,
            (self.pos.y - half) as i32,
            (half * 2.0) as i32,
            (half * 2.0) as i32,
            hue.tint(PALETTE.player),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::CellType;

    #[test]
    fn slide_reports_every_crossed_cell() {
        let mut grid = Grid::filled(7, 3, CellType::Wall, Vector2::new(0.0, 0.0));
        for x in 1..=5 {
            grid.set(x, 1, CellType::Air);
        }
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(0.05);
        assert_eq!(player.take_visited(), vec![(2, 1)]);
        assert!(player.is_moving());

        player.update(1.0);
        assert_eq!(player.take_visited(), vec![(3, 1), (4, 1), (5, 1)]);
        assert!(!player.is_moving());
    }

    #[test]
    fn slide_reports_its_graph_transition() {
        let mut grid = Grid::filled(7, 3, CellType::Wall, Vector2::new(0.0, 0.0));
        for x in 1..=5 {
            grid.set(x, 1, CellType::Air);
        }
        let mut player = Player::new((1, 1), &grid);

        assert_eq!(player.slide_transition(), None);

        player.press(Direction::Right, &grid);
        player.update(0.05);
        let (from, to, progress) = player
            .slide_transition()
            .expect("a moving player has a transition");
        assert_eq!((from, to), ((1, 1), (5, 1)));
        assert!((progress - 0.375).abs() < 0.001);

        player.update(1.0);
        assert_eq!(player.slide_transition(), None);
    }

    #[test]
    fn slide_reports_the_wall_it_hit() {
        let mut grid = Grid::filled(7, 3, CellType::Wall, Vector2::new(0.0, 0.0));
        for x in 1..=5 {
            grid.set(x, 1, CellType::Air);
        }
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);
        player.update(1.0);

        assert!(!player.is_moving());
        assert_eq!(player.take_impact(), Some(((6, 1), Direction::Right)));
        assert_eq!(player.take_impact(), None);
    }

    #[test]
    fn blocked_press_does_not_report_an_impact() {
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vector2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Air);
        let mut player = Player::new((1, 1), &grid);

        player.press(Direction::Right, &grid);

        assert!(!player.is_moving());
        assert_eq!(player.take_impact(), None);
    }
}
