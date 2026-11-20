use raylib::prelude::*;

use crate::player::Player;

/// How far ahead of the player the camera tries to look while sliding, in pixels.
const LOOKAHEAD: f32 = 60.0;
/// How quickly the look-ahead offset eases in once a slide starts.
const LEAD_EASE: f32 = 5.0;
/// How quickly the camera itself eases toward its target.
const FOLLOW_EASE: f32 = 16.0;

/// A smooth-follow camera with a look-ahead offset while the player slides.
///
/// While moving, two stages of easing happen every frame:
/// 1. the look-ahead offset eases toward the current slide direction, then
/// 2. the camera position eases toward the player plus that offset.
///
/// The player pulls ahead of the camera when a slide starts, then the camera
/// catches up and settles slightly in front of the player. As soon as the slide
/// ends, the look-ahead is dropped and the camera eases back onto the player.
pub struct FollowCamera {
    pos: Vector2,
    lead: Vector2,
    last_dir: Vector2,
}

impl FollowCamera {
    pub fn new(player_pos: Vector2) -> Self {
        Self {
            pos: player_pos,
            lead: Vector2::new(0.0, 0.0),
            last_dir: Vector2::new(0.0, 0.0),
        }
    }

    pub fn update(&mut self, player: &Player, dt: f32) {
        if player.is_moving() {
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
            self.lead = Vector2::new(0.0, 0.0);
        }

        // Second ease: the camera follows the player, offset by the lead.
        let player_pos = player.pos();
        let target_x = player_pos.x + self.lead.x;
        let target_y = player_pos.y + self.lead.y;
        let follow_t = 1.0 - (-FOLLOW_EASE * dt).exp();
        self.pos.x += (target_x - self.pos.x) * follow_t;
        self.pos.y += (target_y - self.pos.y) * follow_t;
    }

    /// World-space rectangle currently visible in a window of `screen_size`.
    pub fn view_rect(&self, screen_size: Vector2) -> Rectangle {
        Rectangle::new(
            self.pos.x - screen_size.x / 2.0,
            self.pos.y - screen_size.y / 2.0,
            screen_size.x,
            screen_size.y,
        )
    }

    /// Builds the raylib camera that maps world space to the window.
    pub fn camera(&self, screen_size: Vector2) -> Camera2D {
        Camera2D {
            offset: Vector2::new(screen_size.x / 2.0, screen_size.y / 2.0),
            target: self.pos,
            rotation: 0.0,
            zoom: 1.0,
        }
    }
}
