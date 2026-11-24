use std::collections::HashSet;

use crate::grid::{CELL_SIZE, CellType, Grid, TILE_SCALE, TILE_TEXTURE_SIZE};
use crate::palette::{Hue, PALETTE};
use crate::render::{Color, Renderer};

const KEY_CENTER: i32 = (TILE_TEXTURE_SIZE * 0.5) as i32;
const KEY_TOP: i32 = 3;
const KEY_LEFT: i32 = 5;
pub const HUD_KEY_TEXELS: i32 = 6;
/// Generated levels never ask for more keys than the HUD can show in one row.
pub const MAX_HELD_KEYS: usize = 3;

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

    fn hud(x: i32, y: i32, scale: f32) -> Self {
        Self {
            left: x as f32 - KEY_LEFT as f32 * scale,
            top: y as f32 - KEY_TOP as f32 * scale,
            scale,
        }
    }

    fn rect(&self, d: &mut dyn Renderer, x: i32, y: i32, w: i32, h: i32, color: Color) {
        d.rect(
            self.left + x as f32 * self.scale,
            self.top + y as f32 * self.scale,
            w as f32 * self.scale,
            h as f32 * self.scale,
            color,
        );
    }
}

fn pulse(phase: f32) -> bool {
    phase.sin() > 0.0
}

fn draw_key(d: &mut dyn Renderer, sprite: &Sprite, bright: bool, light: Color, shadow: Color) {
    let c = if bright { light } else { shadow };
    // Bow (ring)
    sprite.rect(d, KEY_CENTER - 2, KEY_TOP, 4, 1, c);
    sprite.rect(d, KEY_CENTER - 3, KEY_TOP + 1, 2, 3, c);
    sprite.rect(d, KEY_CENTER + 1, KEY_TOP + 1, 2, 3, c);
    sprite.rect(d, KEY_CENTER - 2, KEY_TOP + 4, 4, 1, c);
    // Stem
    sprite.rect(d, KEY_CENTER - 1, KEY_TOP + 5, 2, 5, c);
    // Teeth
    sprite.rect(d, KEY_CENTER + 1, KEY_TOP + 8, 2, 1, c);
    sprite.rect(d, KEY_CENTER + 1, KEY_TOP + 10, 2, 1, c);
}

/// Collectible keys placed on floor cells. Picking one up gives the player a key
/// that can open a door.
pub struct Keys {
    cells: HashSet<(i32, i32)>,
    held: usize,
}

impl Keys {
    pub fn new(cells: impl IntoIterator<Item = (i32, i32)>) -> Self {
        let cells: HashSet<_> = cells.into_iter().collect();
        Self { cells, held: 0 }
    }

    pub fn collect(&mut self, cell: (i32, i32)) -> bool {
        if self.cells.remove(&cell) {
            self.held += 1;
            true
        } else {
            false
        }
    }

    pub fn held(&self) -> usize {
        self.held
    }

    #[allow(dead_code)]
    pub fn total(&self) -> usize {
        self.held + self.cells.len()
    }

    pub fn use_key(&mut self) -> bool {
        if self.held > 0 {
            self.held -= 1;
            true
        } else {
            false
        }
    }

    /// Spend a held key to unlock the door at `cell`, turning it into air.
    pub fn open_door(&mut self, cell: (i32, i32), grid: &mut Grid) -> bool {
        let is_door = grid
            .cell(cell.0, cell.1)
            .is_some_and(|c| c.kind == CellType::Door);
        if is_door && self.use_key() {
            grid.set(cell.0, cell.1, CellType::Air);
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.cells.iter().copied()
    }

    pub fn draw(&self, d: &mut dyn Renderer, grid: &Grid, time: f32, hue: Hue) {
        for &cell in &self.cells {
            let phase = time * 3.0 + (cell.0 * 5 + cell.1 * 13) as f32;
            let sprite = Sprite::cell(grid, cell);
            let bright = pulse(phase);
            draw_key(
                d,
                &sprite,
                bright,
                hue.tint(PALETTE.gem_light),
                hue.tint(PALETTE.gem_shadow),
            );
        }
    }

    /// Pixels the held-key row extends to the right of its HUD anchor.
    ///
    /// The HUD layout uses this to centre the drawn key row under the coin
    /// counter.
    pub fn hud_row_width(held: usize, scale: f32) -> i32 {
        if held == 0 {
            return 0;
        }
        let gap = (HUD_KEY_TEXELS as f32 * scale) + scale;
        // The rightmost key rect ends at KEY_CENTER + 3 texels.
        let trailing = (KEY_CENTER + 3 - KEY_LEFT) as f32 * scale;
        ((held - 1) as f32 * gap + trailing).ceil() as i32
    }

    pub fn draw_hud(&self, d: &mut dyn Renderer, x: i32, y: i32, time: f32, hue: Hue, scale: f32) {
        let gap = (HUD_KEY_TEXELS as f32 * scale) + scale;
        for i in 0..self.held {
            let sx = x + (i as f32 * gap) as i32;
            let sprite = Sprite::hud(sx, y, scale);
            let bright = pulse(time * 3.0 + i as f32 * 0.7);
            draw_key(
                d,
                &sprite,
                bright,
                hue.tint(PALETTE.gem_light),
                hue.tint(PALETTE.gem_shadow),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Vec2;

    #[test]
    fn collect_and_use_keys() {
        let mut keys = Keys::new([(1, 1), (2, 2)]);
        assert_eq!(keys.held(), 0);
        assert!(keys.collect((1, 1)));
        assert_eq!(keys.held(), 1);
        assert!(keys.use_key());
        assert_eq!(keys.held(), 0);
        assert!(!keys.use_key());
    }

    #[test]
    fn hud_row_width_covers_every_drawn_key() {
        assert_eq!(Keys::hud_row_width(0, 2.0), 0);
        assert_eq!(Keys::hud_row_width(1, 2.0), 12);
        assert_eq!(Keys::hud_row_width(3, 2.0), 40);
    }

    #[test]
    fn opening_a_door_spends_a_key_and_clears_the_cell() {
        let mut grid = Grid::filled(3, 3, CellType::Wall, Vec2::new(0.0, 0.0));
        grid.set(1, 1, CellType::Door);
        let mut keys = Keys::new([(0, 0)]);

        assert!(!keys.open_door((1, 1), &mut grid), "no key yet");
        assert!(keys.collect((0, 0)));
        assert!(keys.open_door((1, 1), &mut grid));
        assert_eq!(keys.held(), 0);
        assert_eq!(grid.cell(1, 1).unwrap().kind, CellType::Air);
        assert!(
            !keys.open_door((1, 1), &mut grid),
            "the door is already open"
        );
    }
}
