use std::collections::HashSet;

use crate::grid::{CELL_SIZE, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Hue, PALETTE};
use crate::render::{Color, Renderer};

/// Number of taper steps in one half of a gem. Each half is `GEM_HALF_STEPS + 1`
/// texel rows tall, so the whole gem spans ten of the sixteen texture rows.
const GEM_HALF_STEPS: i32 = 4;
/// Widest point of the gem, measured in texels from the centre column.
const GEM_HALF_WIDTH: i32 = 4;
/// Texel column the gem is centred on.
const GEM_CENTER: i32 = (TILE_TEXTURE_SIZE * 0.5) as i32;
/// First texel row occupied by the gem.
const GEM_TOP: i32 = GEM_CENTER - GEM_HALF_STEPS - 1;
/// First texel column occupied by the gem.
const GEM_LEFT: i32 = GEM_CENTER - GEM_HALF_WIDTH;
/// Visible width of the HUD coin, in sprite texels.
pub const HUD_COIN_TEXELS: i32 = GEM_HALF_WIDTH * 2 + 1;
/// The HUD coin keeps a fixed size in real window pixels, independent of the
/// game's current upscale factor.
pub const HUD_COIN_SCALE: f32 = 2.0;

/// A sparse set of coins living on grid cells. Coins sit on top of air tiles
/// rather than being part of the terrain, so collecting one only removes it
/// from this layer.
pub struct Coins {
    cells: HashSet<(i32, i32)>,
    /// Number of coins the level started with, kept for the HUD counter.
    total: usize,
}

/// Texel-space origin and pixel scale of one sprite, used to keep gem art
/// snapped to the same 16x16 grid as the walls and hazards. The HUD reuses the
/// same texel pattern at a larger scale.
struct Sprite {
    left: f32,
    top: f32,
    scale: f32,
}

impl Sprite {
    fn cell(grid: &Grid, cell: (i32, i32)) -> Self {
        let center = grid.cell_center(cell);
        let half = CELL_SIZE * 0.5;
        Self {
            left: center.x - half,
            top: center.y - half,
            scale: TILE_SCALE,
        }
    }

    /// Positions the gem by its visible top-left corner, hiding the empty
    /// texels around the sprite pattern from callers.
    fn hud(x: i32, y: i32, scale: f32) -> Self {
        Self {
            left: x as f32 - GEM_LEFT as f32 * scale,
            top: y as f32 - GEM_TOP as f32 * scale,
            scale,
        }
    }

    /// Fills a whole number of texture pixels, upscaled by this sprite's scale.
    fn rect(&self, d: &mut dyn Renderer, x: i32, y: i32, w: i32, color: Color) {
        d.rect(
            self.left + x as f32 * self.scale,
            self.top + y as f32 * self.scale,
            w as f32 * self.scale,
            self.scale,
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

/// Gem width for the shared coin pulse. World coins and the HUD coin both draw
/// through `draw_gem` with this quantised width, so their animation matches.
fn pulse_half_width(phase: f32) -> i32 {
    if phase.sin() > 0.0 {
        GEM_HALF_WIDTH
    } else {
        GEM_HALF_WIDTH - 1
    }
}

/// Draws one triangular half of a gem. `from_apex` tapers from a point to the
/// widest row; otherwise the rows narrow from the shared middle down to a
/// point. Every row is an odd number of texels centred on `center`.
fn draw_gem_half(
    d: &mut dyn Renderer,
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
fn draw_gem(d: &mut dyn Renderer, sprite: &Sprite, half_width: i32, light: Color, shadow: Color) {
    draw_gem_half(d, sprite, GEM_CENTER, GEM_TOP, true, half_width, light);
    draw_gem_half(
        d,
        sprite,
        GEM_CENTER,
        GEM_TOP + GEM_HALF_STEPS + 1,
        false,
        half_width,
        shadow,
    );
}

impl Coins {
    pub fn new(cells: impl IntoIterator<Item = (i32, i32)>) -> Self {
        let cells: HashSet<_> = cells.into_iter().collect();
        let total = cells.len();
        Self { cells, total }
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

    /// Number of coins collected so far, for the HUD counter.
    pub fn collected(&self) -> usize {
        self.total - self.remaining()
    }

    /// Number of coins the level started with, for the HUD counter.
    pub fn total(&self) -> usize {
        self.total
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
    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, time: f32, hue: Hue) {
        for &cell in &self.cells {
            let phase = time * 3.0 + (cell.0 * 7 + cell.1 * 11) as f32;
            let sprite = Sprite::cell(grid, cell);

            draw_gem(
                d,
                &sprite,
                pulse_half_width(phase),
                hue.tint(PALETTE.gem_light),
                hue.tint(PALETTE.gem_shadow),
            );
        }
    }

    /// Draws the enlarged coin beside the HUD counter through the same pulsing
    /// gem path as the collectibles. `scale` is the texel size in the target
    /// canvas, so the caller can move this sprite onto the upscaled game canvas.
    pub fn draw_hud(&self, d: &mut dyn Renderer, x: i32, y: i32, time: f32, hue: Hue, scale: f32) {
        let sprite = Sprite::hud(x, y, scale);

        draw_gem(
            d,
            &sprite,
            pulse_half_width(time * 3.0),
            hue.tint(PALETTE.gem_light),
            hue.tint(PALETTE.gem_shadow),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_counter_tracks_collected_and_total() {
        let mut coins = Coins::new([(0, 0), (1, 1), (2, 2)]);

        assert_eq!((coins.collected(), coins.total()), (0, 3));
        assert!(coins.collect((1, 1)));
        assert_eq!((coins.collected(), coins.total()), (1, 3));
        assert!(!coins.collect((1, 1)));
        assert_eq!(
            (coins.remaining(), coins.collected(), coins.total()),
            (2, 1, 3)
        );
    }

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
        const BOTTOM: i32 = GEM_TOP + 2 * (GEM_HALF_STEPS + 1) - 1;

        const {
            assert!(GEM_TOP >= 0);
            assert!(BOTTOM < TILE_TEXTURE_SIZE as i32);
            assert!(GEM_CENTER - GEM_HALF_WIDTH >= 0);
            assert!(GEM_CENTER + GEM_HALF_WIDTH < TILE_TEXTURE_SIZE as i32);
        }
    }

    #[test]
    fn gem_pulse_alternates_between_two_widths() {
        use std::f32::consts::FRAC_PI_2;

        assert_eq!(pulse_half_width(FRAC_PI_2), GEM_HALF_WIDTH);
        assert_eq!(pulse_half_width(3.0 * FRAC_PI_2), GEM_HALF_WIDTH - 1);
    }
}
