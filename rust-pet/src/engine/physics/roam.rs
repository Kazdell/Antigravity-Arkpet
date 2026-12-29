use super::*;

impl PetPhysics {
    pub(super) fn contiguous_floor_span(scr: &ScreenMetrics) -> (i32, i32) {
        let (mut lo, mut hi) = (scr.work_left, scr.work_right);
        if !scr.multi_monitor || scr.monitor_count <= 1 {
            return (lo, hi);
        }
        for _ in 0..scr.monitor_count {
            for m in &scr.monitors[..scr.monitor_count] {
                if (m.bottom - scr.work_bottom).abs() <= 40 && m.right >= lo - 8 && m.left <= hi + 8 {
                    lo = lo.min(m.left);
                    hi = hi.max(m.right);
                }
            }
        }
        (lo, hi)
    }

    pub(super) fn roam_x_bounds(&self, scr: &ScreenMetrics, win_w: i32, pet_w: i32) -> (f32, f32) {
        let (span_lo, span_hi) = Self::contiguous_floor_span(scr);
        let scr_lo = span_lo as f32;
        let scr_hi = (span_hi - win_w).max(span_lo) as f32;
        if let Some(b) = self.standing_bar {
            let half_pad = (win_w - pet_w) / 2;
            // Intersect window-top bounds with the clamped screen span so maximized/edge windows still trigger turnaround.
            let lo = ((b.left + 20 - half_pad) as f32).clamp(scr_lo, scr_hi);
            let hi = ((b.right - 20 - win_w + half_pad) as f32).clamp(lo, scr_hi);
            (lo, hi)
        } else {
            (scr_lo, scr_hi)
        }
    }

    pub fn clamp_to_screen(&mut self, scr: &ScreenMetrics, win_w: i32, foot_off: i32) {
        let (span_lo, span_hi) = if self.airborne {
            (scr.work_left, scr.work_right)
        } else {
            Self::contiguous_floor_span(scr)
        };
        self.x = self.x.clamp(span_lo as f32, (span_hi - win_w).max(span_lo) as f32);
        if self.standing_hwnd != 0 {
            return;
        }
        let floor_y = (scr.work_bottom - foot_off) as f32;
        let min_y = (scr.work_top - 24) as f32;
        if self.y > floor_y {
            self.land_at(floor_y, None);
        } else if self.y < min_y {
            self.y = min_y;
            if self.vy < 0.0 {
                self.vy = 0.0;
            }
        }
    }

    pub(super) fn pick_walk_direction(&mut self, min_x: f32, max_x: f32) -> RoamMode {
        let go_left = if self.x - min_x < WALK_TURN_MARGIN_PX {
            false
        } else if max_x - self.x < WALK_TURN_MARGIN_PX {
            true
        } else {
            self.next_rand_f32() < 0.5
        };
        self.facing_left = go_left;
        if go_left { RoamMode::WalkLeft } else { RoamMode::WalkRight }
    }

    pub(super) fn select_roam_mode(&mut self, weights: RoamPhaseWeights, min_x: f32, max_x: f32) -> RoamMode {
        let [w_walk, w_idle, w_sit, w_sleep, w_int] = weights.as_array();
        let total = (w_walk + w_idle + w_sit + w_sleep + w_int).max(0.001);
        let mut r = self.next_rand_f32() * total;
        if r < w_walk {
            return self.pick_walk_direction(min_x, max_x);
        }
        r -= w_walk;
        if r < w_idle {
            return RoamMode::Idle;
        }
        r -= w_idle;
        if r < w_sit {
            return RoamMode::Sit;
        }
        r -= w_sit;
        if r < w_sleep { RoamMode::Sleep } else { RoamMode::Interact }
    }

    pub(super) fn roam_duration_for(&mut self, mode: RoamMode) -> f32 {
        let range = match mode {
            RoamMode::WalkLeft | RoamMode::WalkRight => ROAM_DURATION_WALK,
            RoamMode::Sit => ROAM_DURATION_SIT,
            RoamMode::Sleep => ROAM_DURATION_SLEEP,
            RoamMode::Interact => ROAM_DURATION_INTERACT,
            RoamMode::Idle => ROAM_DURATION_IDLE,
        };
        range.sample(self.next_rand_f32())
    }

    pub fn pick_next_roam(&mut self, scr: &ScreenMetrics, win_w: i32, pet_w: i32, phase: &str) {
        let can_sit = self.can_sit(scr);
        let can_sleep = self.can_sleep();
        let (min_x, max_x) = self.roam_x_bounds(scr, win_w, pet_w);
        let can_walk = (max_x - min_x) > WALK_MIN_SPAN_PX;

        let mut weights = RoamPhaseWeights::for_phase(phase);
        if !can_walk {
            weights.walk = 0.0;
        }
        if !can_sit {
            weights.walk += weights.sit * 0.55;
            weights.idle += weights.sit * 0.45;
            weights.sit = 0.0;
        }
        if !can_sleep {
            weights.walk += weights.sleep * 0.55;
            weights.idle += weights.sleep * 0.45;
            weights.sleep = 0.0;
        }
        match self.roam_mode {
            RoamMode::WalkLeft | RoamMode::WalkRight => weights.walk *= STREAK_DAMP_WALK,
            RoamMode::Idle => weights.idle *= STREAK_DAMP_IDLE,
            RoamMode::Sit => weights.sit *= STREAK_DAMP_SIT,
            RoamMode::Sleep => weights.sleep *= STREAK_DAMP_SLEEP,
            RoamMode::Interact => weights.interact *= STREAK_DAMP_INTERACT,
        }

        let mode = self.select_roam_mode(weights, min_x, max_x);
        self.last_roam_mode = self.roam_mode;
        self.roam_mode = mode;
        self.roam_elapsed = 0.0;
        self.roam_duration = self.roam_duration_for(mode);
    }

    pub(super) fn step_airborne(&mut self, ctx: &StepCtx<'_>) {
        let floor_y = self.effective_floor_y(ctx.floor_win_y) as f32;
        let edge_margin = (ctx.pet_w as f32 * 0.24).max(36.0);
        self.airborne = true;
        let prev_foot_y = self.y + ctx.foot_offset as f32;
        self.vy = (self.vy + 1480.0 * ctx.dt).min(980.0);
        self.vx *= (1.0 - 2.4 * ctx.dt).max(0.0);
        self.x = (self.x + self.vx * ctx.dt)
            .clamp(ctx.scr.work_left as f32, (ctx.scr.work_right - ctx.win_w).max(ctx.scr.work_left) as f32);
        self.y += self.vy * ctx.dt;
        let new_foot_y = self.y + ctx.foot_offset as f32;
        let cx = self.x + (ctx.win_w as f32) * 0.5;

        if ctx.window_physics && self.vy >= 0.0 {
            if let Some(b) = find_landing_barrier(ctx.barriers, cx, edge_margin, prev_foot_y, new_foot_y) {
                self.land_at((b.top - ctx.foot_offset) as f32, Some(b));
                return;
            }
        }

        if self.y >= floor_y {
            self.land_at(floor_y, None);
        } else {
            self.altitude = (floor_y - self.y).max(0.0);
        }
    }

    pub(super) fn step_roam(&mut self, ctx: &StepCtx<'_>) {
        self.altitude = 0.0;
        if (self.roam_mode == RoamMode::Sit && !self.can_sit(ctx.scr))
            || (self.roam_mode == RoamMode::Sleep && !self.can_sleep())
        {
            self.roam_mode = RoamMode::Idle;
        }
        if !ctx.free_roam || self.oneshot_clip.is_some() {
            return;
        }

        self.roam_elapsed += ctx.dt;
        if self.roam_elapsed >= self.roam_duration {
            self.pick_next_roam(ctx.scr, ctx.win_w, ctx.pet_w, ctx.phase);
        }

        let (min_x, max_x) = self.roam_x_bounds(ctx.scr, ctx.win_w, ctx.pet_w);
        if matches!(self.roam_mode, RoamMode::WalkLeft | RoamMode::WalkRight) && (max_x - min_x) < 4.0 {
            self.roam_mode = RoamMode::Idle;
            self.roam_elapsed = 0.0;
            return;
        }

        // Smoothstep ease-in / ease-out over WALK_EASE_SECS for natural walking starts & stops
        let rem = (self.roam_duration - self.roam_elapsed).max(0.0);
        let ramp = (self.roam_elapsed / WALK_EASE_SECS)
            .min(rem / WALK_EASE_SECS)
            .clamp(0.0, 1.0);
        let smooth = ramp * ramp * (3.0 - 2.0 * ramp);
        let speed = WALK_SPEED_PX_SEC * smooth;

        match self.roam_mode {
            RoamMode::WalkLeft => {
                self.facing_left = true;
                self.x -= speed * ctx.dt;
                if self.x <= min_x {
                    self.x = min_x;
                    self.roam_mode = RoamMode::WalkRight;
                    self.facing_left = false;
                }
            }
            RoamMode::WalkRight => {
                self.facing_left = false;
                self.x += speed * ctx.dt;
                if self.x >= max_x {
                    self.x = max_x;
                    self.roam_mode = RoamMode::WalkLeft;
                    self.facing_left = true;
                }
            }
            _ => {}
        }
    }
}
