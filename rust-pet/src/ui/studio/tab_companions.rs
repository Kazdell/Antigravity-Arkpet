use crate::platform::gfx::{fill_rr, stroke_top_rim, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{BG_CARD, HAIRLINE, INK_MUTED, INK_PRIMARY, INK_SECONDARY};

use super::widgets::BtnTone;
use super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_tab_companions(&mut self, _content: RectI) {
        let l = self.layouts().companions;
        let max_c = self.settings.swarm_max_companions.clamp(1, 5);
        let sub_hdr = match self.lang_code() {
            "en" => format!("Up to {max_c} Companion Pets roaming together on Desktop"),
            "zh" => format!("最多 {max_c} 只副宠在桌面协同漫游"),
            _ => format!("Nuôi tối đa {max_c} Pet phụ chạy cùng trên Desktop"),
        };
        self.draw_text(self.font_h2, &sub_hdr, l.action_row.x, l.action_row.y + 2, INK_SECONDARY);
        let b_add = RectI::new(l.action_row.x, l.action_row.y + 26, 178, 30);
        let b_clr = RectI::new(l.action_row.x + 188, l.action_row.y + 26, 118, 30);
        let b_gather = RectI::new(l.action_row.x + 316, l.action_row.y + 26, 168, 30);
        self.draw_pill_btn(&b_add, self.tr("+ Thả Pet ngẫu nhiên", "+ Random Companion", "+ 随机添加副宠"), BtnTone::PrimaryCta, Some(IconKind::Paw));
        self.draw_pill_btn(&b_clr, self.tr("Gỡ tất cả", "Clear All", "全部移除"), BtnTone::Secondary, None);
        self.draw_pill_btn(&b_gather, self.tr("Triệu hồi gần Main", "Gather Near Main", "召集到主宠旁"), BtnTone::AccentOutline, Some(IconKind::Target));
        self.zone(b_add, HitCmd::AddRandCompanion);
        self.zone(b_clr, HitCmd::ClearCompanions);
        self.zone(b_gather, HitCmd::GatherCompanions);

        for (i, slot) in l.slots.iter().enumerate() {
            self.with_pm(|pm| {
                fill_rr(pm, (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32), 10.0, BG_CARD);
                stroke_top_rim(pm, (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32), 10.0, HAIRLINE);
            });
            self.draw_text(self.font_badge, &format!("SLOT {}", i + 1), slot.x + 14, slot.y + 12, INK_MUTED);
            if let Some(pid) = self.settings.companion_pets.get(i).cloned() {
                let nm = self.catalog.as_ref().and_then(|c| c.by_id.get(&pid)).map(|v| v.name.clone()).unwrap_or_else(|| pid.clone());
                let tr = self.truncate(self.font_h2, &nm, slot.w - 28);
                self.draw_text(self.font_h2, &tr, slot.x + 14, slot.y + 38, INK_PRIMARY);
                let rem_r = RectI::new(slot.x + 14, slot.y + slot.h - 40, slot.w - 28, 28);
                self.draw_pill_btn(&rem_r, self.tr("Gỡ Pet này", "Remove Pet", "移除副宠"), BtnTone::Secondary, Some(IconKind::Trash));
                self.zone(rem_r, HitCmd::RemoveCompanion(pid));
            } else {
                self.draw_text(self.font_small, self.tr("Trống — chọn từ Kho", "Empty — pick from Catalog", "空槽位 — 从角色库选择"), slot.x + 14, slot.y + 48, INK_MUTED);
            }
        }

        let sw = l.swarm_card;
        self.with_pm(|pm| {
            fill_rr(pm, (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32), 10.0, BG_CARD);
            stroke_top_rim(pm, (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32), 10.0, HAIRLINE);
        });
        self.draw_text_clipped(self.font_h2, self.tr("Tùy chọn & QOL Swarm Companions", "Swarm Companions QOL & Options", "Swarm 副宠协同选项"), sw.x + 16, sw.y + 14, INK_PRIMARY, sw);
        let worker_lbl = match self.lang_code() {
            "en" => format!("{} active workers", self.metrics.active_swarms.len()),
            "zh" => format!("{} 个活跃 Worker", self.metrics.active_swarms.len()),
            _ => format!("{} worker hoạt động", self.metrics.active_swarms.len()),
        };
        self.draw_text_clipped(self.font_small, &worker_lbl, sw.x + 16, sw.y + 36, INK_SECONDARY, sw);

        let shuf_r = RectI::new(sw.x + sw.w - 260, sw.y + 16, 140, 30);
        self.draw_pill_btn(&shuf_r, self.tr("Đổi Skin Swarm", "Shuffle Skins", "随机更换皮肤"), BtnTone::AccentOutline, Some(IconKind::Shuffle));
        self.zone(shuf_r, HitCmd::ShuffleSwarmModels);

        let sw_r = RectI::new(sw.x + sw.w - 112, sw.y + 16, 96, 30);
        let sw_lbl = if self.settings.swarm_companions {
            self.tr("Swarm: BẬT", "Swarm: ON", "Swarm: 开启")
        } else {
            self.tr("Swarm: TẮT", "Swarm: OFF", "Swarm: 关闭")
        };
        self.draw_pill_btn(
            &sw_r,
            sw_lbl,
            if self.settings.swarm_companions { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
        );
        self.zone(sw_r, HitCmd::ToggleSwarmCompanions);

        let max_n = self.settings.swarm_max_companions;
        self.draw_settings_seg_compact(
            RectI::new(sw.x + 4, sw.y + 58, sw.w - 8, 28),
            sw,
            self.tr("Số Swarm Pet tối đa", "Max Swarm Pets", "Swarm 最大副宠数"),
            324,
            &[
                ("1", max_n == 1, HitCmd::SetSwarmMax(1)),
                ("2", max_n == 2, HitCmd::SetSwarmMax(2)),
                ("3", max_n == 3, HitCmd::SetSwarmMax(3)),
                ("5", max_n == 5, HitCmd::SetSwarmMax(5)),
            ],
        );

        let toggles = [
            (self.tr("Đứng yên khi worker đang chạy (khóa đi lại)", "Stand still while worker is running (lock roam)", "Worker 运行时保持站立（锁定走动）"), self.settings.swarm_stand_still_when_working, "swarmStandStillWhenWorking"),
            (self.tr("Lặp động tác làm việc (work/interact) khi đang chạy", "Loop work/interact animation while running", "运行时循环播放工作/互动动作"), self.settings.swarm_lock_interact_when_working, "swarmLockInteractWhenWorking"),
            (self.tr("Đổi động tác theo phase worker (coding / thinking)", "Sync animation with worker phase (coding / thinking)", "按 Worker 阶段同步动作（编码 / 思考）"), self.settings.swarm_sync_main_phase, "swarmSyncMainPhase"),
            (self.tr("Hiện thẻ tên & chấm trạng thái trên pet Swarm", "Show name badge & status dot on Swarm pets", "显示 Swarm 宠物名称与状态圆点"), self.settings.swarm_show_badges, "swarmShowBadges"),
        ];
        let mut ty = sw.y + 98;
        for (lbl, val, key) in toggles {
            self.draw_toggle_row(RectI::new(sw.x + 4, ty, sw.w - 8, 32), sw, lbl, val, HitCmd::ToggleSetting(key));
            ty += 32;
        }

        let summary_y = ty + 8;
        if summary_y + 18 <= sw.y + sw.h - 6 {
            if self.metrics.active_swarms.is_empty() {
                self.draw_text_clipped(self.font_small, self.tr("Chưa có Swarm worker đang chạy.", "No active Swarm workers running.", "暂无运行中的 Swarm Worker。"), sw.x + 16, summary_y, INK_MUTED, sw);
            } else {
                let joined = self.metrics.active_swarms.iter()
                    .map(|(_, lbl, st)| format!("{lbl} ({st})"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let line = format!("• {joined}");
                let tr = self.truncate(self.font_small, &line, sw.w - 32);
                self.draw_text_clipped(self.font_small, &tr, sw.x + 16, summary_y, INK_SECONDARY, sw);
            }
        }
    }
}
