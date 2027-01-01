//! Lightweight shared 2D vector props rendered on the click-through PRTS overlay.

use tiny_skia::{Color, FillRule, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::engine::physics::WindowBarrier;
use crate::platform::gfx::{draw_line, fill_circle};

pub const PROP_GRAVITY_PX_S2: f32 = 980.0;
pub const PROP_RESTITUTION: f32 = 0.55;
pub const PROP_IDLE_TTL_SECS: f32 = 25.0;
const MAX_ACTIVE_PROPS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropKind {
    Ball,
    OriginitePrime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropEntity {
    pub id: u64,
    pub kind: PropKind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub angle_rad: f32,
    pub idle_secs: f32,
    pub grounded: bool,
}

impl PropEntity {
    pub fn new(id: u64, kind: PropKind, x: f32, y: f32, vx: f32, vy: f32) -> Self {
        let radius = match kind {
            PropKind::Ball => 13.0,
            PropKind::OriginitePrime => 14.0,
        };
        Self {
            id,
            kind,
            x,
            y,
            vx,
            vy,
            radius,
            angle_rad: 0.0,
            idle_secs: 0.0,
            grounded: false,
        }
    }

    /// Kicks the prop away when an energetic pet bats it back.
    pub fn bounce_back_from(&mut self, pet_x: f32) {
        let dir = if self.x >= pet_x { 1.0 } else { -1.0 };
        self.vx = dir * 240.0;
        self.vy = -290.0;
        self.grounded = false;
        self.idle_secs = 0.0;
    }

    /// Advances physics by `dt` seconds within `work_rect = (left, top, right, bottom)`.
    /// Returns `false` once the prop expires after `PROP_IDLE_TTL_SECS`.
    pub fn step(&mut self, dt: f32, work_rect: (i32, i32, i32, i32), barriers: &[WindowBarrier]) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let (wl, wt, wr, wb) = work_rect;
        let (min_x, max_x) = (wl as f32 + self.radius, (wr as f32 - self.radius).max(wl as f32 + self.radius));
        let (min_y, floor_y) = (wt as f32 + self.radius, (wb as f32 - self.radius).max(wt as f32 + self.radius));

        let prev_y = self.y;
        self.vy += PROP_GRAVITY_PX_S2 * dt;
        self.x += self.vx * dt;
        self.y += self.vy * dt;
        self.grounded = false;

        if self.vy > 0.0 {
            for b in barriers.iter().filter(|b| b.landable) {
                let b_top = b.top as f32;
                if self.x >= b.left as f32
                    && self.x <= b.right as f32
                    && prev_y + self.radius <= b_top + 6.0
                    && self.y + self.radius >= b_top
                {
                    self.y = b_top - self.radius;
                    self.apply_vertical_bounce();
                    break;
                }
            }
        }

        if self.y >= floor_y {
            self.y = floor_y;
            self.apply_vertical_bounce();
        } else if self.y < min_y {
            self.y = min_y;
            self.vy = self.vy.abs() * PROP_RESTITUTION;
        }

        if self.x < min_x {
            self.x = min_x;
            self.vx = self.vx.abs() * PROP_RESTITUTION;
        } else if self.x > max_x {
            self.x = max_x;
            self.vx = -self.vx.abs() * PROP_RESTITUTION;
        }

        if self.grounded {
            let damp = (1.0 - 3.2 * dt).clamp(0.05, 1.0);
            self.vx *= damp;
            if self.vx.abs() < 4.0 {
                self.vx = 0.0;
            }
        }
        self.angle_rad = (self.angle_rad + (self.vx * dt) / self.radius.max(1.0)) % std::f32::consts::TAU;
        self.idle_secs += dt;
        self.idle_secs + 1e-3 < PROP_IDLE_TTL_SECS
    }

    fn apply_vertical_bounce(&mut self) {
        if self.vy.abs() < 40.0 {
            self.vy = 0.0;
            self.grounded = true;
        } else {
            self.vy = -self.vy * PROP_RESTITUTION;
        }
    }
}

#[derive(Debug, Default)]
pub struct PropManager {
    props: Vec<PropEntity>,
    next_id: u64,
    retarget_generation: u64,
}

impl PropManager {
    pub fn spawn(&mut self, kind: PropKind, x: f32, y: f32, vx: f32, vy: f32) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.retarget_generation = self.retarget_generation.wrapping_add(1);
        let id = self.next_id;
        if self.props.len() >= MAX_ACTIVE_PROPS {
            self.props.remove(0);
        }
        self.props.push(PropEntity::new(id, kind, x, y, vx, vy));
        id
    }

    #[cfg(test)]
    pub fn retarget_generation(&self) -> u64 {
        self.retarget_generation
    }

    /// Pushes a snapshot of all live props to the annotation overlay.
    pub fn push_to_overlay(&self, overlay: &super::AnnotationOverlayHandle, bounds: crate::platform::desktop_ctl::CaptureRect) {
        overlay.set_props(bounds, self.props.clone());
    }

    pub fn active_prop(&self) -> Option<&PropEntity> {
        self.props.last()
    }

    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }

    pub fn step_all(&mut self, dt: f32, work_rect: (i32, i32, i32, i32), barriers: &[WindowBarrier]) {
        self.props.retain_mut(|p| p.step(dt, work_rect, barriers));
    }

    pub fn bounce_back_near(&mut self, pet_x: f32, pet_y: f32, reach_px: f32) -> bool {
        let mut bounced = false;
        let reach_sq = reach_px * reach_px;
        for p in &mut self.props {
            let dx = p.x - pet_x;
            let dy = p.y - pet_y;
            if dx * dx + dy * dy <= reach_sq {
                p.bounce_back_from(pet_x);
                bounced = true;
            }
        }
        bounced
    }
}

/// Renders all active 2D props onto `pm` relative to the overlay `origin = (x, y)`.
pub fn draw_props(pm: &mut PixmapMut, origin: (i32, i32), props: &[PropEntity]) {
    let (ox, oy) = (origin.0 as f32, origin.1 as f32);
    for p in props {
        let (cx, cy) = (p.x - ox, p.y - oy);
        match p.kind {
            PropKind::Ball => draw_ball(pm, cx, cy, p.radius, p.angle_rad),
            PropKind::OriginitePrime => draw_originite_prime(pm, cx, cy, p.radius, p.angle_rad),
        }
    }
}

fn draw_ball(pm: &mut PixmapMut, cx: f32, cy: f32, r: f32, angle: f32) {
    fill_circle(pm, cx, cy + r * 0.85, r * 0.72, [0, 0, 0, 68]);
    fill_circle(pm, cx, cy, r, [18, 28, 38, 245]);
    fill_circle(pm, cx, cy, r - 2.0, [0, 229, 255, 235]);
    fill_circle(pm, cx, cy, r * 0.56, [18, 28, 38, 235]);
    let (s, c) = angle.sin_cos();
    draw_line(pm, (cx - c * (r - 2.5), cy - s * (r - 2.5)), (cx + c * (r - 2.5), cy + s * (r - 2.5)), 2.0, [0, 229, 255, 245]);
    fill_circle(pm, cx - r * 0.32, cy - r * 0.32, (r * 0.2).max(2.0), [255, 255, 255, 210]);
}

fn draw_originite_prime(pm: &mut PixmapMut, cx: f32, cy: f32, r: f32, angle: f32) {
    fill_circle(pm, cx, cy + r * 0.85, r * 0.65, [0, 0, 0, 64]);
    let poly = |rad_x: f32, rad_y: f32| {
        let mut pb = PathBuilder::new();
        let verts = [(0.0, -rad_y), (rad_x, -rad_y * 0.32), (rad_x * 0.72, rad_y * 0.78), (0.0, rad_y), (-rad_x * 0.72, rad_y * 0.78), (-rad_x, -rad_y * 0.32)];
        let (s, c) = (angle * 0.35).sin_cos();
        for (i, &(vx, vy)) in verts.iter().enumerate() {
            let rx = cx + vx * c - vy * s;
            let ry = cy + vx * s + vy * c;
            if i == 0 { pb.move_to(rx, ry); } else { pb.line_to(rx, ry); }
        }
        pb.close();
        pb.finish()
    };
    let pal = crate::ui::theme::ThemePalette::for_theme(
        crate::ui::theme::CatppuccinFlavor::Mocha,
        crate::ui::theme::UiAccent::Auto,
    );
    if let Some(outer) = poly(r * 0.85, r) {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(pal.rarity_6[0], pal.rarity_6[1], pal.rarity_6[2], 245));
        fill.anti_alias = true;
        pm.fill_path(&outer, &fill, FillRule::Winding, Transform::identity(), None);
        let mut edge = Paint::default();
        edge.set_color(Color::from_rgba8(pal.status_warn[0], pal.status_warn[1], pal.status_warn[2], 240));
        edge.anti_alias = true;
        let st = Stroke { width: 1.4, ..Default::default() };
        pm.stroke_path(&outer, &edge, &st, Transform::identity(), None);
    }
    if let Some(inner) = poly(r * 0.45, r * 0.56) {
        let mut core = Paint::default();
        core.set_color(Color::from_rgba8(pal.rarity_5[0], pal.rarity_5[1], pal.rarity_5[2], 235));
        core.anti_alias = true;
        pm.fill_path(&inner, &core, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prop_gravity_and_restitution_bounce() {
        let mut p = PropEntity::new(1, PropKind::Ball, 200.0, 200.0, 0.0, 200.0);
        let work = (0, 0, 800, 220);
        // Step into floor: vy accelerates then bounces with restitution 0.55.
        assert!(p.step(0.04, work, &[]));
        assert!(p.vy < 0.0, "expected upward rebound velocity, got {}", p.vy);
        let expected = -((200.0 + PROP_GRAVITY_PX_S2 * 0.04) * PROP_RESTITUTION);
        assert!((p.vy - expected).abs() < 0.5, "got {} expected {}", p.vy, expected);
    }

    #[test]
    fn test_prop_lands_only_on_landable_barrier() {
        let non_landable = WindowBarrier { hwnd: 1, left: 100, right: 400, top: 300, bottom: 500, landable: false };
        let landable = WindowBarrier { hwnd: 2, left: 100, right: 400, top: 300, bottom: 500, landable: true };
        let work = (0, 0, 800, 600);

        let mut p1 = PropEntity::new(1, PropKind::Ball, 200.0, 285.0, 0.0, 150.0);
        p1.step(0.05, work, &[non_landable]);
        assert!(p1.y + p1.radius > 300.0, "non-landable barrier must not stop prop");

        let mut p2 = PropEntity::new(2, PropKind::Ball, 200.0, 285.0, 0.0, 150.0);
        p2.step(0.05, work, &[landable]);
        assert!((p2.y - (300.0 - p2.radius)).abs() < 0.01);
        assert!(p2.vy < 0.0);
    }

    #[test]
    fn test_prop_clamps_to_negative_work_rect() {
        let neg_work = (-1920, -1080, 0, 0);
        let mut p = PropEntity::new(1, PropKind::OriginitePrime, -1950.0, -1100.0, -300.0, -200.0);
        assert!(p.step(0.016, neg_work, &[]));
        assert!(p.x >= -1920.0 + p.radius);
        assert!(p.x <= 0.0 - p.radius);
        assert!(p.y >= -1080.0 + p.radius);
        assert!(p.y <= 0.0 - p.radius);
        assert!(p.vx > 0.0, "left wall bounce should invert vx");
    }

    #[test]
    fn test_prop_auto_despawns_after_25_secs() {
        let mut mgr = PropManager::default();
        mgr.spawn(PropKind::Ball, 100.0, 100.0, 0.0, 0.0);
        let work = (0, 0, 800, 600);
        for _ in 0..499 {
            mgr.step_all(0.05, work, &[]);
        }
        assert!(!mgr.is_empty());
        mgr.step_all(0.05, work, &[]);
        assert!(mgr.is_empty(), "prop should auto-despawn at 25.0s");
    }

    #[test]
    fn test_retarget_generation_bounce_back_and_draw() {
        let mut mgr = PropManager::default();
        assert_eq!(mgr.retarget_generation(), 0);
        mgr.spawn(PropKind::Ball, 80.0, 80.0, 0.0, 0.0);
        assert_eq!(mgr.retarget_generation(), 1);
        mgr.spawn(PropKind::OriginitePrime, 140.0, 80.0, 0.0, 0.0);
        assert_eq!(mgr.retarget_generation(), 2);

        assert!(mgr.bounce_back_near(70.0, 80.0, 25.0));
        assert!(mgr.props[0].vx > 0.0 && mgr.props[0].vy < 0.0);

        let mut buf = vec![0u8; 200 * 160 * 4];
        let mut pm = PixmapMut::from_bytes(&mut buf, 200, 160).unwrap();
        draw_props(&mut pm, (0, 0), &mgr.props);
        let alpha_sum: u64 = buf.iter().skip(3).step_by(4).map(|a| *a as u64).sum();
        assert!(alpha_sum > 0);
    }
}
