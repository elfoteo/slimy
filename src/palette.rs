use crate::render::Color;

/// One brightness step in the central palette: 0 is black, 255 is white.
///
/// Palette entries never carry colour. The active [`Hue`] provides all colour
/// by multiplying a gray value when something is drawn.
pub type Gray = u8;

/// The reference's seven-step hazard ramp. The HTML tints these grays through
/// an HSL lookup table rather than a plain RGB multiply, so the dark fang and
/// projectile steps stay saturated hues instead of reading as black. Wall and
/// turret outlines use steps 3 and 5 from this same ramp.
pub const HAZARD_GRAYS: [Gray; 7] = [12, 38, 64, 104, 136, 164, 192];

/// Brightness of the six parts of the puffer sprite.
#[derive(Clone, Copy, Debug)]
pub struct FishGrays {
    pub outline: Gray,
    pub body: Gray,
    pub belly: Gray,
    pub spike: Gray,
    pub eye: Gray,
    pub pupil: Gray,
}

/// The one central palette for the whole game.
///
/// Walls, hazards, effects, UI, the player and the fish all read brightness
/// from this table. The pufferfish is only one entry here; no other palette
/// entry is derived from its colours.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub background: Gray,
    /// Outer step of the air-facing outline (next to the floor). This is
    /// hazard-ramp step 5, not a plain multiplicative gray.
    pub wall_outline: Gray,
    /// Inner step of the same outline, kept grayer for depth. This is
    /// hazard-ramp step 3.
    pub wall_outline_inner: Gray,
    /// Six gray steps for the jelly sprite: outline/pupils, four body shades,
    /// glint. The body steps stay bright because tinting is multiplicative;
    /// the first step is deliberately dark for the edge and pupils.
    pub jelly: [Gray; 6],
    /// Bright upper half of a coin gem.
    pub gem_light: Gray,
    /// Shaded lower half of a coin gem.
    pub gem_shadow: Gray,
    pub hud_score: Gray,
    pub hud_info: Gray,
    pub hud_seed: Gray,

    pub fish_idle: FishGrays,
    pub fish_warning: FishGrays,
    pub fish_expanded: FishGrays,
    pub warning_particle: Gray,
    pub burst_light: Gray,
    pub burst_mid: Gray,
    pub burst_dark: Gray,

    pub grate_light: Gray,
    pub grate_shadow: Gray,
    /// Grate frames keep their original plain-tinted white edge; they are not
    /// part of the wall/hazard outline ramp.
    pub grate_frame: Gray,
    pub spike_body: Gray,
    pub spike_highlight: Gray,
    pub spike_slot: Gray,
    pub spike_warning: Gray,

    /// HUD panel drop shadow. Kept separate from the hazard ramp now that the
    /// darts use the reference's tinted palette.
    pub hud_shadow: Gray,
}

pub const PALETTE: Palette = Palette {
    background: 0,
    wall_outline: HAZARD_GRAYS[5],
    wall_outline_inner: HAZARD_GRAYS[3],
    jelly: [70, 165, 195, 225, 245, 255],
    gem_light: 250,
    gem_shadow: 145,
    hud_score: 235,
    hud_info: 200,
    hud_seed: 130,

    fish_idle: FishGrays {
        outline: 120,
        body: 215,
        belly: 240,
        spike: 175,
        eye: 255,
        pupil: 25,
    },
    fish_warning: FishGrays {
        outline: 150,
        body: 230,
        belly: 250,
        spike: 195,
        eye: 255,
        pupil: 25,
    },
    fish_expanded: FishGrays {
        outline: 140,
        body: 225,
        belly: 250,
        spike: 190,
        eye: 255,
        pupil: 25,
    },
    warning_particle: 190,
    burst_light: 245,
    burst_mid: 190,
    burst_dark: 125,

    grate_light: 240,
    grate_shadow: 150,
    grate_frame: 255,
    spike_body: 135,
    spike_highlight: 255,
    spike_slot: 45,
    spike_warning: 225,

    hud_shadow: 60,
};

/// The current colour tint, stored as an RGB multiplier for palette grays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hue {
    degrees: u16,
    r: u8,
    g: u8,
    b: u8,
}

impl Hue {
    /// A fully saturated hue at `degrees` on the colour wheel.
    pub fn from_degrees(degrees: f32) -> Self {
        let degrees = degrees.rem_euclid(360.0);
        let h = degrees / 60.0;
        let sector = (h.floor() as u8).min(5);
        let f = h - h.floor();

        let (r, g, b) = match sector {
            0 => (1.0, f, 0.0),
            1 => (1.0 - f, 1.0, 0.0),
            2 => (0.0, 1.0, f),
            3 => (0.0, 1.0 - f, 1.0),
            4 => (f, 0.0, 1.0),
            _ => (1.0, 0.0, 1.0 - f),
        };

        Self {
            degrees: degrees.round() as u16 % 360,
            r: (r * 255.0).round() as u8,
            g: (g * 255.0).round() as u8,
            b: (b * 255.0).round() as u8,
        }
    }

    /// Blends two hues along the shorter arc of the colour wheel.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let delta = (other.degrees as i32 - self.degrees as i32) as f32;
        let delta = if delta > 180.0 {
            delta - 360.0
        } else if delta < -180.0 {
            delta + 360.0
        } else {
            delta
        };

        Self::from_degrees(self.degrees as f32 + delta * t)
    }

    /// Final colour for a palette gray: gray * hue, channel by channel.
    pub fn tint(self, gray: Gray) -> Color {
        self.tint_alpha(gray, 255)
    }

    /// Same as [`Hue::tint`], with the alpha used by translucent effects.
    pub fn tint_alpha(self, gray: Gray, alpha: u8) -> Color {
        Color::new(
            multiply(gray, self.r),
            multiply(gray, self.g),
            multiply(gray, self.b),
            alpha,
        )
    }

    /// Reference-style tint for one step of [`HAZARD_GRAYS`].
    ///
    /// The HTML's `lutFor(h)` shifts hue, saturation and lightness with the
    /// gray value. Using it for darts keeps their darkest outline a coloured
    /// edge rather than the near-black a plain multiply produces.
    ///
    /// # Panics
    /// Panics in debug builds if `step` is outside `0..HAZARD_GRAYS.len()`.
    pub fn tint_hazard(self, step: usize) -> Color {
        self.tint_hazard_gray(HAZARD_GRAYS[step])
    }

    /// Reference-style tint for an arbitrary gray, used by the turret slit that
    /// sits between the hazard-ramp steps.
    pub fn tint_hazard_gray(self, gray: Gray) -> Color {
        let t = gray as f32 / 255.0;
        let hue = self.degrees as f32 + (t - 0.5) * 40.0;
        let saturation = 0.8 - 0.25 * t;
        let lightness = 0.06 + 0.6 * t;
        hsl_to_rgb(hue, saturation, lightness)
    }

    /// Bright outer step of an air-facing outline. Uses the reference ramp so
    /// the line stays a muted cyan/green instead of the pure hue at gray 255.
    pub fn tint_wall_outline(self) -> Color {
        self.tint_hazard_gray(PALETTE.wall_outline)
    }

    /// Darker inner step of an air-facing outline.
    pub fn tint_wall_outline_inner(self) -> Color {
        self.tint_hazard_gray(PALETTE.wall_outline_inner)
    }
}

fn multiply(gray: Gray, channel: u8) -> u8 {
    ((gray as u16 * channel as u16 + 127) / 255) as u8
}

/// Standard HSL-to-RGB conversion, matching the reference tinter's colour
/// ramp. Hue is in degrees; saturation and lightness are `0..=1`.
fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> Color {
    let h = hue.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = lightness - c * 0.5;

    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    Color::new(
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
        255,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_multiplies_a_gray_by_the_hue() {
        // 30 degrees is a half-strength orange: (255, 128, 0).
        let color = Hue::from_degrees(30.0).tint(100);
        assert_eq!((color.r, color.g, color.b, color.a), (100, 50, 0, 255));
    }

    #[test]
    fn tint_alpha_keeps_the_requested_alpha() {
        let hue = Hue::from_degrees(30.0);
        let color = hue.tint_alpha(40, 160);
        assert_eq!(
            (color.r, color.g, color.b, color.a),
            (
                multiply(40, hue.r),
                multiply(40, hue.g),
                multiply(40, hue.b),
                160
            )
        );
    }

    #[test]
    fn hazard_outline_keeps_the_hue_instead_of_going_black() {
        // The reference HSL ramp maps its darkest hazard gray at hue 140 to a
        // dark green, not the near-black a multiplicative tint would produce.
        let color = Hue::from_degrees(140.0).tint_hazard(0);
        assert_eq!((color.r, color.g, color.b), (5, 40, 6));
        assert!(color.g > color.r && color.g > color.b);
    }

    #[test]
    fn wall_outline_steps_use_the_hazard_ramp_colours() {
        // At the cyan room hue these are the reference's #29AFBA and #17847B,
        // rather than the plain-multiplied #00FFFB and #009694 they replace.
        let hue = Hue::from_degrees(179.0);
        let outer = hue.tint_wall_outline();
        let inner = hue.tint_wall_outline_inner();
        assert_eq!((outer.r, outer.g, outer.b), (0x29, 0xAF, 0xBA));
        assert_eq!((inner.r, inner.g, inner.b), (0x17, 0x84, 0x7B));
    }

    #[test]
    fn hue_degrees_wrap_around_the_wheel() {
        let red = Hue::from_degrees(0.0);
        let green = Hue::from_degrees(120.0);
        let blue = Hue::from_degrees(240.0);

        assert_eq!(red, Hue::from_degrees(360.0));
        assert_eq!((red.r, red.g, red.b), (255, 0, 0));
        assert_eq!((green.r, green.g, green.b), (0, 255, 0));
        assert_eq!((blue.r, blue.g, blue.b), (0, 0, 255));
    }

    #[test]
    fn jelly_gray_resolves_to_the_current_hue() {
        let hue = Hue::from_degrees(200.0);
        let glint = hue.tint(PALETTE.jelly[5]);
        assert_eq!((glint.r, glint.g, glint.b), (hue.r, hue.g, hue.b));
    }

    #[test]
    fn jelly_shades_run_from_dark_to_bright() {
        const {
            assert!(PALETTE.jelly[0] < PALETTE.jelly[1]);
            assert!(PALETTE.jelly[1] < PALETTE.jelly[2]);
            assert!(PALETTE.jelly[2] < PALETTE.jelly[3]);
            assert!(PALETTE.jelly[3] < PALETTE.jelly[4]);
            assert!(PALETTE.jelly[4] < PALETTE.jelly[5]);
        }
    }

    #[test]
    fn jelly_body_stays_bright_and_outline_stays_dark() {
        const {
            assert!(PALETTE.jelly[0] <= 80);
            assert!(PALETTE.jelly[1] >= 160);
            assert!(PALETTE.jelly[4] >= 240);
        }
    }

    #[test]
    fn lerp_walks_between_two_hues() {
        let red = Hue::from_degrees(0.0);
        let green = Hue::from_degrees(120.0);

        assert_eq!(red.lerp(green, 0.0), red);
        assert_eq!(red.lerp(green, 1.0), green);
        assert_eq!(red.lerp(green, 0.5), Hue::from_degrees(60.0));
    }

    #[test]
    fn lerp_takes_the_short_way_around_the_wheel() {
        // 350 -> 10 is a 20-degree move, not a 340-degree one.
        let before = Hue::from_degrees(350.0);
        let after = Hue::from_degrees(10.0);
        assert_eq!(before.lerp(after, 0.5), Hue::from_degrees(0.0));
    }
}
