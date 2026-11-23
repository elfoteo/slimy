use crate::grid::TILE_SCALE;
use crate::palette::{Gray, Hue, PALETTE};
use crate::render::{Renderer, Vec2};

/// Number of texel-sized motes in one lethal-hit burst.
const BURST_PARTICLES: usize = 28;

/// Drag applied to all transient particles.
const PARTICLE_DRAG: f32 = 3.0;

/// Half-angle of the backward spray used for dart impacts. The cone never
/// points into the wall the dart just hit.
const CONE_HALF_ANGLE: f32 = std::f32::consts::FRAC_PI_6;
/// Dart motes fade a little sooner than the radial hazard bursts.
const CONE_LIFE_MIN: f32 = 0.25;
const CONE_LIFE_MAX: f32 = 0.6;

/// Motes thrown from the jelly when the player dies.
const DEATH_PARTICLES: usize = 20;
const DEATH_LIFE_MIN: f32 = 0.35;
const DEATH_LIFE_MAX: f32 = 0.8;

/// Bright gem motes thrown when the last coin is collected.
const CLEAR_PARTICLES: usize = 36;
const CLEAR_LIFE_MIN: f32 = 0.5;
const CLEAR_LIFE_MAX: f32 = 1.0;

/// One shared, pixel-art particle system for every lethal hazard.
///
/// Puffers, spikes, and grates all spawn the same burst when they kill the
/// player. There is deliberately no expanding square or ring: the effect is
/// just square motes that fly outward and fade, using the same texel grid as
/// the rest of the art. Their brightness comes from the central palette and
/// their colour from the current hue.
pub struct Effects {
    particles: Vec<Particle>,
    rng: Sparks,
}

struct Particle {
    pos: Vec2,
    vel: Vec2,
    life: f32,
    max_life: f32,
    gray: Gray,
    size: f32,
}

impl Effects {
    pub fn new(seed: u64) -> Self {
        Self {
            particles: Vec::new(),
            rng: Sparks::new(seed),
        }
    }

    /// Spawns the unified lethal-hit burst at a world-space position.
    pub fn burst(&mut self, pos: Vec2) {
        self.spawn_burst(pos, None);
    }

    /// Spawns jelly-coloured motes for the player's death splat.
    pub fn death_burst(&mut self, pos: Vec2) {
        for i in 0..DEATH_PARTICLES {
            let angle = self.rng.range(0.0, std::f32::consts::TAU);
            let speed = self.rng.range(40.0, 150.0);
            let life = self.rng.range(DEATH_LIFE_MIN, DEATH_LIFE_MAX);
            let gray = PALETTE.jelly[i % PALETTE.jelly.len()];
            let size = self.rng.range(1.0, 3.0);

            self.spawn(
                pos,
                Vec2::new(angle.cos() * speed, angle.sin() * speed),
                life,
                gray,
                size,
            );
        }
    }

    /// Spawns gem-coloured motes for a completed level.
    pub fn clear_burst(&mut self, pos: Vec2) {
        for i in 0..CLEAR_PARTICLES {
            let angle = std::f32::consts::TAU * i as f32 / CLEAR_PARTICLES as f32
                + self.rng.range(-0.12, 0.12);
            let speed = self.rng.range(60.0, 180.0);
            let life = self.rng.range(CLEAR_LIFE_MIN, CLEAR_LIFE_MAX);
            let gray = if i % 2 == 0 {
                PALETTE.gem_light
            } else {
                PALETTE.gem_shadow
            };
            let size = self.rng.range(1.0, 3.0);

            self.spawn(
                pos,
                Vec2::new(angle.cos() * speed, angle.sin() * speed),
                life,
                gray,
                size,
            );
        }
    }

    /// Spawns a burst that sprays back along `direction`.
    ///
    /// Dart impacts use this so the motes stay in the corridor instead of
    /// passing through the wall that stopped the projectile.
    pub fn burst_in_cone(&mut self, pos: Vec2, direction: Vec2) {
        self.spawn_burst(pos, Some(direction.y.atan2(direction.x)));
    }

    fn spawn_burst(&mut self, pos: Vec2, cone: Option<f32>) {
        for i in 0..BURST_PARTICLES {
            let (angle, life) = match cone {
                Some(base) => (
                    base + self.rng.range(-CONE_HALF_ANGLE, CONE_HALF_ANGLE),
                    self.rng.range(CONE_LIFE_MIN, CONE_LIFE_MAX),
                ),
                None => (
                    self.rng.range(0.0, std::f32::consts::TAU),
                    self.rng.range(0.3, 0.8),
                ),
            };
            let speed = self.rng.range(30.0, 170.0);
            let gray = match i % 3 {
                0 => PALETTE.burst_light,
                1 => PALETTE.burst_mid,
                _ => PALETTE.burst_dark,
            };

            let size = self.rng.range(1.0, 3.0);
            self.spawn(
                pos,
                Vec2::new(angle.cos() * speed, angle.sin() * speed),
                life,
                gray,
                size,
            );
        }
    }

    /// Adds one mote to the shared particle list.
    pub fn spawn(&mut self, pos: Vec2, vel: Vec2, life: f32, gray: Gray, size: f32) {
        self.particles.push(Particle {
            pos,
            vel,
            life,
            max_life: life,
            gray,
            size,
        });
    }

    pub fn update(&mut self, dt: f32) {
        let drag = (-PARTICLE_DRAG * dt).exp();

        for particle in &mut self.particles {
            particle.life -= dt;
            particle.pos += particle.vel * dt;
            particle.vel *= drag;
        }
        self.particles.retain(|particle| particle.life > 0.0);
    }

    pub fn draw(&self, d: &mut dyn Renderer, hue: Hue) {
        for particle in &self.particles {
            let t = (particle.life / particle.max_life).clamp(0.0, 1.0);
            let alpha = (255.0 * t) as u8;
            let size = (particle.size * (0.35 + 0.65 * t) * TILE_SCALE)
                .round()
                .max(1.0);

            d.rect(
                particle.pos.x.round(),
                particle.pos.y.round(),
                size,
                size,
                hue.tint_alpha(particle.gray, alpha),
            );
        }
    }
}

/// Small deterministic RNG shared by all transient visual effects.
pub struct Sparks {
    state: u64,
}

impl Sparks {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_only_creates_pixel_motes() {
        let mut effects = Effects::new(1);
        effects.burst(Vec2::new(10.0, 20.0));

        assert_eq!(effects.particles.len(), BURST_PARTICLES);
        assert!(
            effects
                .particles
                .iter()
                .all(|particle| particle.size >= 1.0)
        );
    }

    #[test]
    fn death_burst_uses_the_jelly_shades() {
        let mut effects = Effects::new(1);
        effects.death_burst(Vec2::new(5.0, 6.0));

        assert_eq!(effects.particles.len(), DEATH_PARTICLES);
        assert!(
            effects
                .particles
                .iter()
                .all(|particle| PALETTE.jelly.contains(&particle.gray))
        );
    }

    #[test]
    fn clear_burst_uses_the_gem_shades() {
        let mut effects = Effects::new(1);
        effects.clear_burst(Vec2::new(5.0, 6.0));

        assert_eq!(effects.particles.len(), CLEAR_PARTICLES);
        assert!(effects.particles.iter().all(|particle| {
            particle.gray == PALETTE.gem_light || particle.gray == PALETTE.gem_shadow
        }));
        assert!(effects
            .particles
            .iter()
            .all(|particle| particle.life >= CLEAR_LIFE_MIN));
    }

    #[test]
    fn cone_burst_sprays_back_opposite_the_projectile() {
        let mut effects = Effects::new(1);
        // A dart flying right should throw its motes back to the left.
        effects.burst_in_cone(Vec2::new(0.0, 0.0), Vec2::new(-1.0, 0.0));

        assert!(
            effects
                .particles
                .iter()
                .all(|particle| particle.vel.x <= 0.0)
        );
    }

    #[test]
    fn motes_eventually_expire() {
        let mut effects = Effects::new(1);
        effects.burst(Vec2::new(0.0, 0.0));

        for _ in 0..100 {
            effects.update(0.05);
        }
        assert!(effects.particles.is_empty());
    }
}
