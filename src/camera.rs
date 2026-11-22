use crate::player::Player;
use crate::render::{Camera, Rect, Vec2};

/// How far ahead of the player the camera tries to look while sliding, in pixels.
const LOOKAHEAD: f32 = 60.0;
/// How quickly the look-ahead offset eases in once a slide starts.
const LEAD_EASE: f32 = 5.0;
/// How quickly the camera itself eases toward its target.
const FOLLOW_EASE: f32 = 16.0;
/// Once the player has stopped, finish within this many world pixels instead
/// of letting the exponential ease crawl toward the target forever. One world
/// pixel is half an upscaled canvas texel, so the final step is sub-texel.
const SETTLE_SNAP: f32 = 1.0;

/// A smooth-follow camera with a look-ahead offset while the player slides.
///
/// While moving, two stages of easing happen every frame:
/// 1. the look-ahead offset eases toward the current slide direction, then
/// 2. the camera position eases toward the player plus that offset.
///
/// As soon as the slide ends the look-ahead is dropped and the camera eases
/// back onto the player. The exponential ease is kept right up to the end (so
/// catch-up starts at full speed), but it is snapped exactly onto the player
/// once it gets close enough to avoid a lone pixel moving long afterwards.
pub struct FollowCamera {
    pos: Vec2,
    lead: Vec2,
    last_dir: Vec2,
}

impl FollowCamera {
    pub fn new(player_pos: Vec2) -> Self {
        Self {
            pos: player_pos,
            lead: Vec2::new(0.0, 0.0),
            last_dir: Vec2::new(0.0, 0.0),
        }
    }

    pub fn update(&mut self, player: &Player, dt: f32) {
        let moving = player.is_moving();
        if moving {
            let dir = player.direction();
            if dir.x != 0.0 || dir.y != 0.0 {
                self.last_dir = dir;
            }

            // First ease: the lead vector follows the slide direction.
            let lead_t = 1.0 - (-LEAD_EASE * dt).exp();
            self.lead.x += (self.last_dir.x * LOOKAHEAD - self.lead.x) * lead_t;
            self.lead.y += (self.last_dir.y * LOOKAHEAD - self.lead.y) * lead_t;
        } else {
            // No look-ahead once the player has stopped.
            self.lead = Vec2::new(0.0, 0.0);
        }

        // Second ease: the camera follows the player, offset by the lead.
        let player_pos = player.pos();
        let target = player_pos + self.lead;
        let follow_t = 1.0 - (-FOLLOW_EASE * dt).exp();
        self.pos.x += (target.x - self.pos.x) * follow_t;
        self.pos.y += (target.y - self.pos.y) * follow_t;

        if !moving && (self.pos.x - target.x).abs() < SETTLE_SNAP {
            self.pos.x = target.x;
        }
        if !moving && (self.pos.y - target.y).abs() < SETTLE_SNAP {
            self.pos.y = target.y;
        }
    }

    /// Unsnapped camera position, for effects that need smooth sub-texel motion.
    pub fn pos(&self) -> Vec2 {
        self.pos
    }

    /// World-space rectangle currently visible in a window of `screen_size`.
    pub fn view_rect(&self, screen_size: Vec2) -> Rect {
        Rect::new(
            self.pos.x - screen_size.x / 2.0,
            self.pos.y - screen_size.y / 2.0,
            screen_size.x,
            screen_size.y,
        )
    }

    /// Builds the renderer-agnostic camera for the game canvas.
    ///
    /// `canvas_size` is the low-resolution target and `zoom` compensates for the
    /// later upscale, so one world texel still lands on one texel of that canvas.
    ///
    /// The target is rounded to whole canvas texels. That keeps every tile edge
    /// on a texel boundary; the remaining smooth offset is applied to the blit
    /// in the composition root so motion still reads at full window resolution.
    pub fn camera(&self, canvas_size: Vec2, zoom: f32) -> Camera {
        let texel = 1.0 / zoom;
        let target = Vec2::new(
            (self.pos.x / texel).round() * texel,
            (self.pos.y / texel).round() * texel,
        );
        Camera {
            offset: canvas_size * 0.5,
            target,
            zoom,
        }
    }
}
