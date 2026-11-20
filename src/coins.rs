use std::collections::HashSet;

use raylib::prelude::*;

use crate::grid::{CELL_SIZE, Grid};
use crate::palette::{Hue, PALETTE};

/// A sparse set of coins living on grid cells. Coins sit on top of air tiles
/// rather than being part of the terrain, so collecting one only removes it
/// from this layer.
pub struct Coins {
    cells: HashSet<(i32, i32)>,
}

impl Coins {
    pub fn new(cells: impl IntoIterator<Item = (i32, i32)>) -> Self {
        Self {
            cells: cells.into_iter().collect(),
        }
    }

    /// Removes a coin at `cell`, returning whether one was actually there.
    pub fn collect(&mut self, cell: (i32, i32)) -> bool {
        self.cells.remove(&cell)
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn remaining(&self) -> usize {
        self.cells.len()
    }

    pub fn contains(&self, cell: (i32, i32)) -> bool {
        self.cells.contains(&cell)
    }

    pub fn cells(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.cells.iter().copied()
    }

    /// Draws any coins left in the level.
    pub fn draw(&self, d: &mut impl RaylibDraw, grid: &Grid, time: f32, hue: Hue) {
        for &cell in &self.cells {
            let center = grid.cell_center(cell);
            let phase = time * 3.0 + (cell.0 * 7 + cell.1 * 11) as f32;
            let radius = CELL_SIZE * 0.18 + (phase.sin() * 0.5 + 0.5) * 1.5;

            d.draw_circle(
                center.x as i32,
                center.y as i32,
                radius,
                hue.tint(PALETTE.coin),
            );
        }
    }
}
