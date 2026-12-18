use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::core::persona::{ParticleKind, ReactionParticle};
use crate::platform::gfx::fill_circle;
use crate::ui::theme::{
    PARTICLE_ANGER_MARK_RGB, PARTICLE_DARK_SIGIL_INNER_RGB, PARTICLE_DARK_SIGIL_OUTER_RGB,
    PARTICLE_ELLIPSIS_RGB, PARTICLE_EXCLAIM_RGB, PARTICLE_HEART_RGB, PARTICLE_MUSIC_NOTE_RGB,
    PARTICLE_SPARKLE_RGB, PARTICLE_SWEAT_DROP_RGB, PARTICLE_SWEAT_HIGHLIGHT_RGB,
    PARTICLE_TECH_PULSE_RGB,
};

#[inline]
const fn rgba_with_alpha(rgb: [u8; 3], alpha: u8) -> [u8; 4] {
    [rgb[0], rgb[1], rgb[2], alpha]
}

pub fn draw_reaction_particles(
    rgba: &mut [u8],
    csize: (usize, usize),
    particles: &[ReactionParticle],
) {
    if csize.0 == 0 || csize.1 == 0 || particles.is_empty() {
        return;
    }
    let Some(mut pm) = PixmapMut::from_bytes(rgba, csize.0 as u32, csize.1 as u32) else {
        return;
    };

    for p in particles {
        if p.alpha <= 0.02 {
            continue;
        }
        let a_f = p.alpha.clamp(0.0, 1.0);
        let a = (a_f * 255.0).round() as u8;
        let s = 0.72 + 0.28 * a_f;
        draw_particle_icon(&mut pm, p.x, p.y, s, a, a_f, p.kind);
    }
}

fn fill_path_color(pm: &mut PixmapMut, pb: PathBuilder, col: [u8; 4]) {
    if let Some(path) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_path_color(pm: &mut PixmapMut, pb: PathBuilder, width: f32, col: [u8; 4]) {
    if let Some(path) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_particle_icon(
    pm: &mut PixmapMut,
    cx: f32,
    cy: f32,
    s: f32,
    a: u8,
    a_f: f32,
    kind: ParticleKind,
) {
    match kind {
        ParticleKind::Heart => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 1.8 * s);
            pb.cubic_to(
                cx - 1.6 * s,
                cy - 6.2 * s,
                cx - 7.5 * s,
                cy - 5.6 * s,
                cx - 7.0 * s,
                cy - 0.6 * s,
            );
            pb.cubic_to(
                cx - 6.6 * s,
                cy + 2.8 * s,
                cx - 2.2 * s,
                cy + 4.8 * s,
                cx,
                cy + 6.6 * s,
            );
            pb.cubic_to(
                cx + 2.2 * s,
                cy + 4.8 * s,
                cx + 6.6 * s,
                cy + 2.8 * s,
                cx + 7.0 * s,
                cy - 0.6 * s,
            );
            pb.cubic_to(
                cx + 7.5 * s,
                cy - 5.6 * s,
                cx + 1.6 * s,
                cy - 6.2 * s,
                cx,
                cy - 1.8 * s,
            );
            pb.close();
            fill_path_color(pm, pb, rgba_with_alpha(PARTICLE_HEART_RGB, a));
        }
        ParticleKind::Sparkle => {
            let r_out = 7.4 * s;
            let r_in = 3.1 * s;
            let mut pb = PathBuilder::new();
            for i in 0..10 {
                let r = if i % 2 == 0 { r_out } else { r_in };
                let ang = -90.0f32.to_radians() + i as f32 * 36.0f32.to_radians();
                let (px, py) = (cx + r * ang.cos(), cy + r * ang.sin());
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            fill_path_color(pm, pb, rgba_with_alpha(PARTICLE_SPARKLE_RGB, a));
        }
        ParticleKind::MusicNote => {
            let col = rgba_with_alpha(PARTICLE_MUSIC_NOTE_RGB, a);
            fill_circle(pm, cx - 2.2 * s, cy + 3.6 * s, 2.6 * s, col);
            let mut pb = PathBuilder::new();
            pb.move_to(cx + 0.1 * s, cy + 3.4 * s);
            pb.line_to(cx + 0.1 * s, cy - 5.6 * s);
            pb.quad_to(cx + 5.2 * s, cy - 4.0 * s, cx + 4.4 * s, cy - 0.6 * s);
            stroke_path_color(pm, pb, 1.8 * s, col);
        }
        ParticleKind::Ellipsis => {
            let col = rgba_with_alpha(PARTICLE_ELLIPSIS_RGB, a);
            for dx in [-4.4, 0.0, 4.4] {
                fill_circle(pm, cx + dx * s, cy, 1.65 * s, col);
            }
        }
        ParticleKind::SweatDrop => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 6.8 * s);
            pb.cubic_to(
                cx + 1.4 * s,
                cy - 3.2 * s,
                cx + 4.6 * s,
                cy - 0.2 * s,
                cx + 4.4 * s,
                cy + 2.6 * s,
            );
            pb.cubic_to(
                cx + 4.2 * s,
                cy + 5.2 * s,
                cx + 2.2 * s,
                cy + 6.4 * s,
                cx,
                cy + 6.4 * s,
            );
            pb.cubic_to(
                cx - 2.2 * s,
                cy + 6.4 * s,
                cx - 4.2 * s,
                cy + 5.2 * s,
                cx - 4.4 * s,
                cy + 2.6 * s,
            );
            pb.cubic_to(
                cx - 4.6 * s,
                cy - 0.2 * s,
                cx - 1.4 * s,
                cy - 3.2 * s,
                cx,
                cy - 6.8 * s,
            );
            pb.close();
            fill_path_color(pm, pb, rgba_with_alpha(PARTICLE_SWEAT_DROP_RGB, a));
            let hi_a = (a_f * 165.0).round() as u8;
            fill_circle(
                pm,
                cx - 1.4 * s,
                cy + 2.4 * s,
                1.1 * s,
                rgba_with_alpha(PARTICLE_SWEAT_HIGHLIGHT_RGB, hi_a),
            );
        }
        ParticleKind::AngerMark => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.8 * s, cy - 1.8 * s);
            pb.quad_to(cx - 1.6 * s, cy - 1.6 * s, cx - 1.8 * s, cy - 5.8 * s);
            pb.move_to(cx + 1.8 * s, cy - 5.8 * s);
            pb.quad_to(cx + 1.6 * s, cy - 1.6 * s, cx + 5.8 * s, cy - 1.8 * s);
            pb.move_to(cx + 5.8 * s, cy + 1.8 * s);
            pb.quad_to(cx + 1.6 * s, cy + 1.6 * s, cx + 1.8 * s, cy + 5.8 * s);
            pb.move_to(cx - 1.8 * s, cy + 5.8 * s);
            pb.quad_to(cx - 1.6 * s, cy + 1.6 * s, cx - 5.8 * s, cy + 1.8 * s);
            stroke_path_color(pm, pb, 1.9 * s, rgba_with_alpha(PARTICLE_ANGER_MARK_RGB, a));
        }
        ParticleKind::Exclaim => {
            let col = rgba_with_alpha(PARTICLE_EXCLAIM_RGB, a);
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 1.5 * s, cy - 6.2 * s);
            pb.line_to(cx + 1.5 * s, cy - 6.2 * s);
            pb.line_to(cx + 0.9 * s, cy + 1.6 * s);
            pb.line_to(cx - 0.9 * s, cy + 1.6 * s);
            pb.close();
            fill_path_color(pm, pb, col);
            fill_circle(pm, cx, cy + 4.8 * s, 1.55 * s, col);
        }
        ParticleKind::TechPulse => {
            let col = rgba_with_alpha(PARTICLE_TECH_PULSE_RGB, a);
            let r = 6.8 * s;
            let mut hex = PathBuilder::new();
            for i in 0..6 {
                let ang = (i as f32 * 60.0 - 90.0).to_radians();
                let px = cx + r * ang.cos();
                let py = cy + r * ang.sin();
                if i == 0 {
                    hex.move_to(px, py);
                } else {
                    hex.line_to(px, py);
                }
            }
            hex.close();
            stroke_path_color(pm, hex, 1.3 * s, col);

            let mut bolt = PathBuilder::new();
            bolt.move_to(cx + 1.1 * s, cy - 3.6 * s);
            bolt.line_to(cx - 1.9 * s, cy + 0.2 * s);
            bolt.line_to(cx + 0.4 * s, cy + 0.2 * s);
            bolt.line_to(cx - 1.1 * s, cy + 3.8 * s);
            stroke_path_color(pm, bolt, 1.5 * s, col);
        }
        ParticleKind::DarkSigil => {
            let mut outer = PathBuilder::new();
            outer.move_to(cx, cy - 7.0 * s);
            outer.line_to(cx + 5.8 * s, cy);
            outer.line_to(cx, cy + 7.0 * s);
            outer.line_to(cx - 5.8 * s, cy);
            outer.close();
            stroke_path_color(pm, outer, 1.5 * s, rgba_with_alpha(PARTICLE_DARK_SIGIL_OUTER_RGB, a));

            let mut inner = PathBuilder::new();
            inner.move_to(cx, cy - 3.5 * s);
            inner.line_to(cx + 2.9 * s, cy);
            inner.line_to(cx, cy + 3.5 * s);
            inner.line_to(cx - 2.9 * s, cy);
            inner.close();
            fill_path_color(pm, inner, rgba_with_alpha(PARTICLE_DARK_SIGIL_INNER_RGB, a));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_draw_reaction_particles_all_variants_non_zero() {
        let all_kinds = [
            ParticleKind::Heart,
            ParticleKind::Sparkle,
            ParticleKind::MusicNote,
            ParticleKind::Ellipsis,
            ParticleKind::SweatDrop,
            ParticleKind::AngerMark,
            ParticleKind::Exclaim,
            ParticleKind::TechPulse,
            ParticleKind::DarkSigil,
        ];
        for kind in all_kinds {
            let mut buf = vec![0u8; 32 * 32 * 4];
            let particles = [ReactionParticle::new(16.0, 16.0, 1.0, kind)];
            draw_reaction_particles(&mut buf, (32, 32), &particles);
            assert!(
                buf.iter().any(|&b| b != 0),
                "expected non-zero pixels for {kind:?}"
            );
        }
    }

    #[test]
    fn test_draw_reaction_particles_skips_faded_and_empty() {
        let mut buf = vec![0u8; 32 * 32 * 4];
        draw_reaction_particles(&mut buf, (32, 32), &[ReactionParticle::new(16.0, 16.0, 0.01, ParticleKind::Heart)]);
        assert!(buf.iter().all(|&b| b == 0));

        let mut empty = [];
        draw_reaction_particles(&mut empty, (0, 0), &[ReactionParticle::new(0.0, 0.0, 1.0, ParticleKind::Sparkle)]);
    }
}
