use std::collections::HashSet;

use raylib::prelude::*;

use crate::grid::{CELL_SIZE, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Hue, PALETTE};

/// Number of taper steps in one half of a gem. Each half is `GEM_HALF_STEPS + 1`
/// texel rows tall, so the whole gem spans ten of the sixteen texture rows.
const GEM_HALF_STEPS: i32 = 4;
/// Widest point of the gem, measured in texels from the centre column.
const GEM_HALF_WIDTH: i32 = 4;
/// Texel column the gem is centred on.
const GEM_CENTER: i32 = (TILE_TEXTURE_SIZE * 0.5) as i32;

/// A sparse set of coins living on grid cells. Coins sit on top of air tiles
/// rather than being part of the terrain, so collecting one only removes it
/// from this layer.
pub struct Coins {
    cells: HashSet<(i32, i32)>,
}

/// Texel-space origin of one cell's sprite, used to keep gem art snapped to the
/// same 16x16 grid as the walls and hazards.
struct Sprite {
    left: f32,
    top: f32,
}

impl Sprite {
    fn cell(grid: &Grid, cell: (i32, i32)) -> Self {
        let center = grid.cell_center(cell);
        let half = CELL_SIZE * 0.5;
        Self {
            left: center.x - half,
            top: center.y - half,
        }
    }

    /// Fills a whole number of texture pixels, upscaled by [`TILE_SCALE`].
    fn rect(&self, d: &mut impl RaylibDraw, x: i32, y: i32, w: i32, color: Color) {
        d.draw_rectangle_rec(
            Rectangle::new(
                self.left + x as f32 * TILE_SCALE,
                self.top + y as f32 * TILE_SCALE,
                w as f32 * TILE_SCALE,
                TILE_SCALE,
            ),
            color,
        );
    }
}

/// Half-width of a gem row `row` steps away from its apex.
///
/// Integer rounding keeps the steps even and deterministic, so a half widens
/// out to exactly `half_width` on its final row.
fn gem_row_extent(row: i32, half_steps: i32, half_width: i32) -> i32 {
    (half_width * row + half_steps / 2) / half_steps
}

/// Draws one triangular half of a gem. `from_apex` tapers from a point to the
/// widest row; otherwise the rows narrow from the shared middle down to a
/// point. Every row is an odd number of texels centred on `center`.
fn draw_gem_half(
    d: &mut impl RaylibDraw,
    sprite: &Sprite,
    center: i32,
    first_y: i32,
    from_apex: bool,
    half_width: i32,
    color: Color,
) {
    for row in 0..=GEM_HALF_STEPS {
        let taper = gem_row_extent(row, GEM_HALF_STEPS, half_width);
        let extent = if from_apex { taper } else { half_width - taper };
        let y = first_y + row;

        sprite.rect(d, center - extent, y, extent * 2 + 1, color);
    }
}

/// Draws a coin as a two-tone gem: a light top triangle above a darker bottom
/// triangle. The two widest rows touch, so the seam reads as a clean diagonal
/// split once upscaled into chunky screen pixels.
fn draw_gem(d: &mut impl RaylibDraw, grid: &Grid, cell: (i32, i32), half_width: i32, hue: Hue) {
    let sprite = Sprite::cell(grid, cell);
    let top = GEM_CENTER - GEM_HALF_STEPS - 1;

    draw_gem_half(
        d,
        &sprite,
        GEM_CENTER,
        top,
        true,
        half_width,
        hue.tint(PALETTE.gem_light),
    );
    draw_gem_half(
        d,
        &sprite,
        GEM_CENTER,
        top + GEM_HALF_STEPS + 1,
        false,
        half_width,
        hue.tint(PALETTE.gem_shadow),
    );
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

    /// Draws any coins left in the level. A gentle pulse flips the gem between
    /// nine and seven texels wide; because the size is quantised in texture
    /// pixels it stays crisp instead of shimmering at fractional positions.
    pub fn draw(&self, d: &mut impl RaylibDraw, grid: &Grid, time: f32, hue: Hue) {
        for &cell in &self.cells {
            let phase = time * 3.0 + (cell.0 * 7 + cell.1 * 11) as f32;
            let half_width = if phase.sin() > 0.0 {
                GEM_HALF_WIDTH
            } else {
                GEM_HALF_WIDTH - 1
            };

            draw_gem(d, grid, cell, half_width, hue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gem_rows_form_symmetric_triangles() {
        let extents: Vec<_> = (0..=GEM_HALF_STEPS)
            .map(|row| gem_row_extent(row, GEM_HALF_STEPS, GEM_HALF_WIDTH))
            .collect();

        assert_eq!(extents, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn gem_shades_are_light_above_dark() {
        const { assert!(PALETTE.gem_light > PALETTE.gem_shadow) };
    }

    #[test]
    fn gem_fits_inside_one_cell() {
        let top = GEM_CENTER - GEM_HALF_STEPS - 1;
        let bottom = top + 2 * (GEM_HALF_STEPS + 1) - 1;

        assert!(top >= 0);
        assert!(bottom < TILE_TEXTURE_SIZE as i32);
        const {
            assert!(GEM_CENTER - GEM_HALF_WIDTH >= 0);
            assert!(GEM_CENTER + GEM_HALF_WIDTH < TILE_TEXTURE_SIZE as i32);
        }
    }
}
