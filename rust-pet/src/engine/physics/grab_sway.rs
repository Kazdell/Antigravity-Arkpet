//! Second-order damped spring physics for grab sway and directional tilt.

const OMEGA_GRAB: f32 = 16.5;
const ZETA_GRAB: f32 = 0.48;
const OMEGA_SETTLE: f32 = 19.0;
const ZETA_SETTLE: f32 = 0.85;

const K_VEL: f32 = 0.042;
const K_ACCEL: f32 = 0.0036;
const K_AIRBORNE_VEL: f32 = 0.015;

const MAX_FORWARD_DEG: f32 = 38.0;
const MAX_BACKWARD_DEG: f32 = 28.0;
const MAX_AIRBORNE_DEG: f32 = 18.0;
const BACKWARD_STIFFNESS_MUL: f32 = 0.88;

const VX_DEADZONE_PX_SEC: f32 = 28.0;
const STILL_IDLE_MS: u128 = 35;
const STILL_DECAY_RATE: f32 = 16.0;

const AUTO_FLIP_VX_THRESHOLD: f32 = 680.0;
const AUTO_FLIP_HOLD_SECS: f32 = 0.14;
const AUTO_FLIP_COOLDOWN_SECS: f32 = 0.35;

const ACTIVE_EPSILON_DEG: f32 = 0.05;
const MAX_SUBSTEP_DT: f32 = 1.0 / 60.0;

/// Screen-space tilt simulator for grab-and-shake motion.
///
/// Sign convention: negative `< 0` leans LEFT on screen; positive `> 0` leans RIGHT on screen.
#[derive(Debug, Clone, Default)]
pub struct GrabSwayState {
    angle_deg: f32,
    ang_vel: f32,
    prev_vx: f32,
    flip_hold_secs: f32,
    flip_cooldown_secs: f32,
}

impl GrabSwayState {
    /// Current screen-space tilt angle in degrees (negative = lean LEFT, positive = lean RIGHT).
    pub fn tilt_deg(&self) -> f32 {
        self.angle_deg
    }

    /// Returns true while the sway angle is visually noticeable (`|tilt_deg| >= 0.05`).
    pub fn is_active(&self) -> bool {
        self.tilt_deg().abs() >= ACTIVE_EPSILON_DEG
    }

    /// Exponentially decays horizontal drag velocity when the cursor has been stationary.
    pub fn decay_still_vx(vx: &mut f32, idle_ms: u128, dt: f32) {
        if idle_ms > STILL_IDLE_MS && dt > 0.0 && dt.is_finite() {
            *vx *= (-STILL_DECAY_RATE * dt).exp();
            if vx.abs() < 0.5 {
                *vx = 0.0;
            }
        }
    }

    /// Advances grab-sway spring while the pet is actively held by the cursor.
    pub fn step_grab(&mut self, vx: f32, dt: f32, facing_left: &mut bool) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        let dt = dt.min(0.1);
        let raw_vx = if vx.is_finite() { vx } else { 0.0 };
        let eff_vx = if raw_vx.abs() < VX_DEADZONE_PX_SEC { 0.0 } else { raw_vx };
        let ax = ((eff_vx - self.prev_vx) / dt.max(1e-4)).clamp(-8000.0, 8000.0);
        self.prev_vx = eff_vx;

        self.flip_cooldown_secs = (self.flip_cooldown_secs - dt).max(0.0);
        let pulling_opposite = (*facing_left && eff_vx >= AUTO_FLIP_VX_THRESHOLD)
            || (!*facing_left && eff_vx <= -AUTO_FLIP_VX_THRESHOLD);
        if self.flip_cooldown_secs <= 0.0 && pulling_opposite {
            self.flip_hold_secs += dt;
            if self.flip_hold_secs >= AUTO_FLIP_HOLD_SECS {
                *facing_left = eff_vx < 0.0;
                self.flip_hold_secs = 0.0;
                self.flip_cooldown_secs = AUTO_FLIP_COOLDOWN_SECS;
            }
        } else {
            self.flip_hold_secs = 0.0;
        }

        let (min_deg, max_deg) = if *facing_left {
            (-MAX_FORWARD_DEG, MAX_BACKWARD_DEG)
        } else {
            (-MAX_BACKWARD_DEG, MAX_FORWARD_DEG)
        };
        let target = (K_VEL * eff_vx + K_ACCEL * ax).clamp(min_deg, max_deg);
        let is_still = eff_vx == 0.0 && target.abs() < 0.1;
        let leaning_backward = (*facing_left && target > 0.0) || (!*facing_left && target < 0.0);
        let (omega, zeta) = if is_still {
            (OMEGA_SETTLE, ZETA_SETTLE)
        } else if leaning_backward {
            (OMEGA_GRAB * BACKWARD_STIFFNESS_MUL, ZETA_GRAB)
        } else {
            (OMEGA_GRAB, ZETA_GRAB)
        };

        self.integrate_spring(target, omega, zeta, dt, min_deg, max_deg);
    }

    /// Smoothly carries residual tilt while airborne and settles rapidly to `0°` upon landing.
    pub fn step_release(&mut self, vx: f32, airborne: bool, just_landed: bool, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        let dt = dt.min(0.1);
        self.prev_vx = 0.0;
        self.flip_hold_secs = 0.0;
        self.flip_cooldown_secs = (self.flip_cooldown_secs - dt).max(0.0);

        if airborne && !just_landed {
            let safe_vx = if vx.is_finite() { vx } else { 0.0 };
            let target = (K_AIRBORNE_VEL * safe_vx).clamp(-MAX_AIRBORNE_DEG, MAX_AIRBORNE_DEG);
            self.integrate_spring(target, OMEGA_GRAB, ZETA_GRAB, dt, -MAX_FORWARD_DEG, MAX_FORWARD_DEG);
        } else {
            self.integrate_spring(0.0, OMEGA_SETTLE, ZETA_SETTLE, dt, -MAX_FORWARD_DEG, MAX_FORWARD_DEG);
            if self.angle_deg.abs() < 0.02 && self.ang_vel.abs() < 0.1 {
                self.angle_deg = 0.0;
                self.ang_vel = 0.0;
            }
        }
    }

    fn integrate_spring(&mut self, target: f32, omega: f32, zeta: f32, dt: f32, min_deg: f32, max_deg: f32) {
        let mut rem = dt;
        while rem > 0.0 {
            let h = rem.min(MAX_SUBSTEP_DT);
            rem -= h;
            let acc = omega * omega * (target - self.angle_deg) - 2.0 * zeta * omega * self.ang_vel;
            self.ang_vel += acc * h;
            self.angle_deg += self.ang_vel * h;
            if self.angle_deg < min_deg {
                self.angle_deg = min_deg;
                if self.ang_vel < 0.0 {
                    self.ang_vel = 0.0;
                }
            } else if self.angle_deg > max_deg {
                self.angle_deg = max_deg;
                if self.ang_vel > 0.0 {
                    self.ang_vel = 0.0;
                }
            }
        }
    }
}

/// Converts screen-space tilt (negative = lean LEFT, positive = lean RIGHT) to Spine 3.8 root rotation.
///
/// In `sp38_render`: `flip_x = false` (facing right) maps `+rot` to leaning LEFT;
/// `flip_x = true` (facing left) mirrors X so `+rot` maps to leaning RIGHT.
pub fn screen_tilt_to_spine_rot_deg(tilt_screen_deg: f32, facing_left: bool) -> f32 {
    if facing_left {
        tilt_screen_deg
    } else {
        -tilt_screen_deg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ac1_tilt_direction_and_spine_sign() {
        let mut sway = GrabSwayState::default();
        let mut facing_left = false;
        for _ in 0..12 {
            sway.step_grab(-500.0, 1.0 / 60.0, &mut facing_left);
        }
        assert!(sway.tilt_deg() < -1.0, "dragging left must lean left (< 0), got {}", sway.tilt_deg());

        let mut sway_r = GrabSwayState::default();
        let mut facing_r = false;
        for _ in 0..12 {
            sway_r.step_grab(500.0, 1.0 / 60.0, &mut facing_r);
        }
        assert!(sway_r.tilt_deg() > 1.0, "dragging right must lean right (> 0), got {}", sway_r.tilt_deg());

        assert_eq!(screen_tilt_to_spine_rot_deg(-12.5, false), 12.5);
        assert_eq!(screen_tilt_to_spine_rot_deg(-12.5, true), -12.5);
        assert_eq!(screen_tilt_to_spine_rot_deg(12.5, false), -12.5);
        assert_eq!(screen_tilt_to_spine_rot_deg(12.5, true), 12.5);
    }

    #[test]
    fn test_ac2_asymmetric_limits_and_auto_flip_hysteresis() {
        let mut sway_fwd = GrabSwayState::default();
        let mut facing_left = true;
        for _ in 0..90 {
            sway_fwd.step_grab(-1500.0, 1.0 / 60.0, &mut facing_left);
        }
        assert!(facing_left);
        assert!(
            sway_fwd.tilt_deg() <= -34.0 && sway_fwd.tilt_deg() >= -38.0,
            "forward lean should reach near -38 deg, got {}",
            sway_fwd.tilt_deg()
        );

        let mut sway_back = GrabSwayState::default();
        let mut facing_left_b = true;
        for _ in 0..90 {
            sway_back.step_grab(650.0, 1.0 / 60.0, &mut facing_left_b);
        }
        assert!(facing_left_b, "sub-threshold opposite drag must not flip facing_left");
        assert!(
            sway_back.tilt_deg() <= 28.0 && sway_back.tilt_deg() >= 24.0,
            "backward lean must cap at +28 deg, got {}",
            sway_back.tilt_deg()
        );

        // Hysteresis: requires >= 0.14s continuous drag at >= 680 px/s, then enforces 0.35s cooldown.
        let mut sway_flip = GrabSwayState::default();
        let mut fl = true;
        for _ in 0..6 {
            sway_flip.step_grab(750.0, 1.0 / 60.0, &mut fl);
        }
        assert!(fl, "0.10s opposite drag should not flip yet");
        for _ in 0..5 {
            sway_flip.step_grab(750.0, 1.0 / 60.0, &mut fl);
        }
        assert!(!fl, ">= 0.14s strong opposite drag must auto-flip facing_left to false");

        // Immediate reversal during 0.35s cooldown must NOT flip back.
        for _ in 0..12 {
            sway_flip.step_grab(-800.0, 1.0 / 60.0, &mut fl);
        }
        assert!(!fl, "cooldown must prevent immediate flip flicker");
    }

    #[test]
    fn test_ac3_still_hold_decay_and_release_settle() {
        let mut sway = GrabSwayState::default();
        let mut facing_left = false;
        let mut vx = 800.0f32;
        for _ in 0..20 {
            sway.step_grab(vx, 1.0 / 60.0, &mut facing_left);
        }
        assert!(sway.tilt_deg() > 10.0);

        // Hold mouse stationary for ~0.5s: vx decays and tilt settles near 0.
        for _ in 0..30 {
            GrabSwayState::decay_still_vx(&mut vx, 60, 1.0 / 60.0);
            sway.step_grab(vx, 1.0 / 60.0, &mut facing_left);
        }
        assert!(
            sway.tilt_deg().abs() < 0.5,
            "holding still > 0.3s must decay tilt below 0.5 deg, got {}",
            sway.tilt_deg()
        );

        // Build tilt again, then release airborne and land.
        for _ in 0..15 {
            sway.step_grab(900.0, 1.0 / 60.0, &mut facing_left);
        }
        let pre_release = sway.tilt_deg();
        assert!(pre_release > 10.0);
        sway.step_release(600.0, true, false, 1.0 / 60.0);
        assert!(
            sway.tilt_deg() > 1.0,
            "airborne release should not snap immediately to 0, got {}",
            sway.tilt_deg()
        );
        sway.step_release(0.0, false, true, 1.0 / 60.0);
        for _ in 0..60 {
            sway.step_release(0.0, false, false, 1.0 / 60.0);
        }
        assert!(!sway.is_active(), "grounded sway must settle to inactive, got {}", sway.tilt_deg());
        assert_eq!(sway.tilt_deg(), 0.0);
    }
}
