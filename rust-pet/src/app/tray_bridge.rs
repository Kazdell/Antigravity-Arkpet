use serde_json::json;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, LoadIconW, LoadImageW, HICON, ICONINFO, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTCOLOR,
};

use crate::app::AppState;
use crate::platform::gfx::wide_null;
use crate::platform::sys::is_windows_startup_pointing_here;
use crate::ui::tray_menu::{render_tray_icon_rgba, TrayActionItem, TrayMenuSnapshot, TrayPetItem};

pub(crate) fn create_hicon_from_rgba(rgba: &[u8], w: i32, h: i32) -> HICON {
    if rgba.len() < (w * h * 4) as usize {
        return std::ptr::null_mut();
    }
    unsafe {
        let hdc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color =
            CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if hbm_color.is_null() || bits.is_null() {
            DeleteDC(hdc);
            return std::ptr::null_mut();
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (src, px) in rgba.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()) {
            let a = src[3];
            let (r, g, b) = if a > 0 && a < 255 {
                let af = a as u32;
                (
                    ((src[0] as u32 * 255) / af).min(255) as u8,
                    ((src[1] as u32 * 255) / af).min(255) as u8,
                    ((src[2] as u32 * 255) / af).min(255) as u8,
                )
            } else {
                (src[0], src[1], src[2])
            };
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = a;
        }
        let hbm_mask = CreateBitmap(w, h, 1, 1, std::ptr::null());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteDC(hdc);
        DeleteObject(hbm_color as _);
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask as _);
        }
        hicon
    }
}

/// Loads the embedded app logo icon (`assets/app.ico`, resource ID `1`) so the Windows
/// System Tray and main window match the Pet Studio taskbar icon.
pub(crate) fn load_app_icon(hinst: HINSTANCE, side: i32) -> HICON {
    unsafe {
        let app_icon_res = std::ptr::without_provenance::<u16>(1);
        let mut hicon =
            LoadImageW(hinst, app_icon_res, IMAGE_ICON, side, side, LR_DEFAULTCOLOR) as HICON;
        if hicon.is_null() {
            hicon = LoadIconW(hinst, app_icon_res);
        }
        if hicon.is_null() {
            let fb = render_tray_icon_rgba(&[], 0, false);
            hicon = create_hicon_from_rgba(&fb, 32, 32);
        }
        if hicon.is_null() {
            hicon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
        hicon
    }
}

pub(crate) fn add_tray_icon(
    hwnd: HWND,
    hicon: HICON,
    tip_text: &str,
    callback_msg: u32,
) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = callback_msg;
        nid.hIcon = if hicon.is_null() {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        } else {
            hicon
        };
        let tip = wide_null(tip_text);
        let n = tip.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        Shell_NotifyIconW(NIM_ADD, &nid);
        nid
    }
}

pub(crate) fn compute_dnd_remaining_min_from_rem(
    rem: Option<Option<std::time::Duration>>,
) -> Option<u32> {
    match rem {
        None => None,
        Some(None) => Some(0),
        Some(Some(d)) if d.is_zero() => None,
        Some(Some(d)) => Some(d.as_secs().div_ceil(60).max(1) as u32),
    }
}

pub(crate) fn compute_dnd_remaining_min(
    meeting_dnd_until: Option<Option<std::time::Instant>>,
    now: std::time::Instant,
) -> Option<u32> {
    compute_dnd_remaining_min_from_rem(
        meeting_dnd_until.map(|opt| opt.map(|deadline| deadline.saturating_duration_since(now))),
    )
}

impl AppState {
    pub(crate) fn push_mcp_pet_status(&mut self) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let pending_reminders = self.assistant.pending_count();
        let mut hasher = DefaultHasher::new();
        self.settings.pet_id.hash(&mut hasher);
        self.metrics.phase.hash(&mut hasher);
        self.metrics.action.hash(&mut hasher);
        self.metrics.bubble.hash(&mut hasher);
        self.antigravity_open.hash(&mut hasher);
        self.metrics.quota_pct.map(f32::to_bits).hash(&mut hasher);
        self.metrics.ctx_pct.map(f32::to_bits).hash(&mut hasher);
        self.metrics.cache_pct.map(f32::to_bits).hash(&mut hasher);
        self.settings.pet_count.hash(&mut hasher);
        pending_reminders.hash(&mut hasher);
        for c in self.metrics.recent_conversations.iter().take(10) {
            c.id.hash(&mut hasher);
            c.title.hash(&mut hasher);
            c.used.hash(&mut hasher);
        }
        let fp = hasher.finish();
        if fp == self.last_mcp_status_fp {
            return;
        }
        self.last_mcp_status_fp = fp;

        let recent_conversations: Vec<serde_json::Value> = self
            .metrics
            .recent_conversations
            .iter()
            .take(10)
            .map(|c| {
                json!({
                    "id": c.id,
                    "title": c.title,
                    "used": c.used,
                })
            })
            .collect();
        let r1 = |v: Option<f32>| v.map(|x| (x * 10.0).round() / 10.0);
        let bubble_at = {
            static LAST: std::sync::Mutex<(Option<String>, f64)> = std::sync::Mutex::new((None, 0.0));
            let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
            let cur = Some(self.metrics.bubble.clone()).filter(|b| !b.is_empty());
            if g.0 != cur {
                g.1 = if cur.is_some() { crate::core::assistant::now_epoch_f64() * 1000.0 } else { 0.0 };
                g.0 = cur;
            }
            g.1
        };
        {
            static CAT_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let p = std::sync::Arc::as_ptr(&self.catalog) as usize;
            if CAT_PTR.swap(p, std::sync::atomic::Ordering::Relaxed) != p {
                let mut pets: Vec<&crate::engine::catalog::CatalogVariant> = self.catalog.by_id.values().collect();
                pets.sort_by(|a, b| a.id.cmp(&b.id));
                self.mcp.set_pet_catalog(serde_json::Value::Array(
                    pets.iter()
                        .map(|v| json!({ "id": v.id, "name": v.name, "series": v.series, "rarity": v.rarity }))
                        .collect(),
                ));
            }
        }
        self.mcp.set_pet_status(json!({
            "petId": self.settings.pet_id,
            "name": self.resolve_pet_display(&self.settings.pet_id),
            "phase": self.metrics.phase,
            "action": self.metrics.action,
            "bubble": self.metrics.bubble,
            "antigravityOpen": self.antigravity_open,
            "bubbleAt": bubble_at,
            "quotaPct": r1(self.metrics.quota_pct),
            "ctxPct": r1(self.metrics.ctx_pct),
            "cachePct": r1(self.metrics.cache_pct),
            "petCount": self.settings.pet_count,
            "pendingReminders": pending_reminders,
            "recentConversations": recent_conversations,
        }));
    }

    pub(crate) fn sync_studio_shared(&mut self) {
        self.studio_win.set_catalog(std::sync::Arc::clone(&self.catalog));
        self.studio_win.sync_live(
            &self.settings,
            &self.metrics,
            self.antigravity_open,
            self.user_visible && !self.hidden_by_fullscreen,
        );
    }

    pub(crate) fn find_catalog_entry(&self, pet_id: &str) -> Option<&crate::engine::catalog::CatalogVariant> {
        self.catalog.find_variant(pet_id)
    }

    pub(crate) fn resolve_pet_display(&self, pet_id: &str) -> String {
        if let Some(v) = self.find_catalog_entry(pet_id) {
            if !v.skin_label.is_empty() && !v.is_default {
                return format!("{} · {}", v.name, v.skin_label);
            }
            return v.name.clone();
        }
        pet_id.strip_prefix("ark:").unwrap_or(pet_id).to_string()
    }

    fn current_square_avatar(&self, tmp_out: &mut Vec<u8>) -> usize {
        let (w, h) = (self.sprite_w, self.sprite_h);
        if w == 0 || h == 0 || self.sprite_rgba.len() < w * h * 4 {
            if let Some(v) = self.find_catalog_entry(&self.settings.pet_id) {
                let fallback = v.avatar_path.as_deref().or(v.portrait_path.as_deref());
                if let Some(p) = fallback {
                    if let Some(px) = crate::ui::studio::decode_scaled_png_rgba_fit(p, 64, false) {
                        *tmp_out = px;
                        return 64;
                    }
                }
            }
            return 0;
        }
        let (vt, vb) = crate::platform::gfx::compute_visible_vbounds(&self.sprite_rgba, w, h);
        let vis_h = vb.saturating_sub(vt);
        let side = if vis_h > 0 { vis_h.max(w.min(h) * 3 / 4).min(w.min(h)) } else { w.min(h) };
        let x0 = (w - side) / 2;
        let y0 = if vis_h > 0 {
            vt.saturating_sub(side.saturating_sub(vis_h) / 2).min(h - side)
        } else {
            (h - side) / 2
        };
        tmp_out.resize(side * side * 4, 0);
        for y in 0..side {
            let src_off = ((y0 + y) * w + x0) * 4;
            let dst_off = y * side * 4;
            tmp_out[dst_off..dst_off + side * 4].copy_from_slice(&self.sprite_rgba[src_off..src_off + side * 4]);
        }
        side
    }

    fn format_tray_tip(&self) -> String {
        let name = self.resolve_pet_display(&self.settings.pet_id);
        let dnd_suffix = match compute_dnd_remaining_min(self.meeting_dnd_until, std::time::Instant::now()) {
            Some(0) => " · Meeting DND".to_string(),
            Some(m) => format!(" · DND {m}m"),
            None => String::new(),
        };
        if !self.antigravity_open {
            return format!("Antigravity Pet · {name} (Offline){dnd_suffix}");
        }
        if let Some(q) = self.metrics.quota_pct {
            return format!("{name} (Online) · {} {:.0}%{dnd_suffix}", self.metrics.quota_label, q);
        }
        format!("Antigravity Pet · {name} (Online){dnd_suffix}")
    }

    fn apply_tray_tip(&mut self, tip_str: &str) {
        self.last_tray_tip = tip_str.to_string();
        let tip = wide_null(tip_str);
        self.tray_nid.szTip.fill(0);
        let n = tip.len().min(self.tray_nid.szTip.len().saturating_sub(1));
        self.tray_nid.szTip[..n].copy_from_slice(&tip[..n]);
        unsafe {
            self.tray_nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            Shell_NotifyIconW(NIM_MODIFY, &self.tray_nid);
        }
    }

    pub(crate) fn refresh_tray_badge(&mut self, _force_icon: bool) {
        let tip_str = self.format_tray_tip();
        if tip_str != self.last_tray_tip {
            self.apply_tray_tip(&tip_str);
        }
    }

    pub(crate) fn build_tray_snapshot(&self) -> TrayMenuSnapshot {
        let mut parts: Vec<String> = Vec::new();
        if self.antigravity_open || !self.settings.hide_metrics_offline {
            if let Some(q) = self.metrics.quota_pct {
                parts.push(format!("{} {:.0}%", self.metrics.quota_label, q));
            }
            if let Some(c) = self.metrics.ctx_pct {
                parts.push(format!("{} {:.0}%", self.metrics.ctx_cap_label, c));
            }
            if let Some(ch) = self.metrics.cache_pct {
                parts.push(format!("CACHE {:.0}%", ch));
            }
        }

        let map_item = |pid: &String, is_comp: bool| TrayPetItem {
            id: pid.clone(),
            label: self.resolve_pet_display(pid),
            active: is_comp || pid == &self.settings.pet_id,
        };
        let favorites = self
            .settings
            .favorite_pets
            .iter()
            .map(|pid| map_item(pid, false))
            .collect();
        let actions = self
            .player
            .available_actions()
            .into_iter()
            .map(|(clip, raw, duration_sec)| {
                let active = self.pinned_action.as_deref() == Some(clip.as_str());
                let label = format_tray_action_label(&self.settings.language, &clip, &raw);
                TrayActionItem {
                    clip,
                    label,
                    duration_sec,
                    active,
                }
            })
            .collect();
        let companions = self
            .settings
            .companion_pets
            .iter()
            .map(|pid| map_item(pid, true))
            .collect();

        let mut avatar_rgba = Vec::new();
        let avatar_side = self.current_square_avatar(&mut avatar_rgba);

        let canonical_id = self
            .find_catalog_entry(&self.settings.pet_id)
            .map(|v| v.id.as_str())
            .unwrap_or(self.settings.pet_id.as_str());
        let current_is_favorite = self
            .settings
            .favorite_pets
            .iter()
            .any(|id| id == &self.settings.pet_id || id == canonical_id);

        TrayMenuSnapshot {
            lang: self.settings.language.clone(),
            pet_display_name: self.resolve_pet_display(&self.settings.pet_id),
            online: self.antigravity_open,
            visible: self.user_visible && !self.hidden_by_fullscreen,
            metrics_line: parts.join(" · "),
            hotkey: {
                let hk = self.settings.global_hotkey.trim();
                let off = hk.is_empty() || hk.eq_ignore_ascii_case("off") || hk.eq_ignore_ascii_case("none");
                if self.hotkey_ok && !off { self.settings.global_hotkey.clone() } else { String::new() }
            },
            focus_active: self.focus_until.is_some(),
            dnd_remaining_min: compute_dnd_remaining_min(
                self.meeting_dnd_until,
                std::time::Instant::now(),
            ),
            all_models_count: self.all_models.len(),
            current_is_favorite,
            favorites,
            pinned_action: self.pinned_action.clone(),
            actions,
            companions,
            max_companions: self
                .settings
                .swarm_max_companions
                .clamp(1, crate::core::constants::MAX_COMPANIONS as i32)
                as usize,
            free_roam: self.settings.free_roam,
            window_physics: self.settings.window_physics,
            show_bubble: self.settings.show_bubble,
            ghost_mode: self.settings.ghost_mode,
            always_on_top: self.settings.always_on_top,
            auto_hide_fullscreen: self.settings.auto_hide_fullscreen,
            capture_exclude_pet: self.settings.capture_exclude_pet,
            windows_startup: is_windows_startup_pointing_here(),
            pet_size: self.pet_size,
            hud_style: self.settings.desktop_hud_style.clone(),
            avatar_rgba,
            avatar_side,
            desktop_ctl_state: {
                use crate::core::desktop_control::SessionState as S;
                match self.desktop_ctl.status().state {
                    S::Running => Some("running".to_string()),
                    S::Reviewing => Some("reviewing".to_string()),
                    S::Paused => Some("paused".to_string()),
                    _ => None,
                }
            },
        }
    }

    pub(crate) fn show_context_menu(&mut self) {
        let snap = self.build_tray_snapshot();
        self.tray_menu.open_at_cursor(snap);
    }
}

fn format_tray_action_label(lang: &str, clip_id: &str, raw_name: &str) -> String {
    let lc = crate::core::i18n::I18nStore::normalize_lang(lang);
    let prefix = match clip_id {
        "idle" => crate::core::i18n::tr(lc, "Thư giãn", "Idle / Relax", "休闲待机"),
        "move" => crate::core::i18n::tr(lc, "Đi dạo", "Move / Walk", "走动"),
        "sit" => crate::core::i18n::tr(lc, "Ngồi nghỉ", "Sit", "坐下休息"),
        "sleep" => crate::core::i18n::tr(lc, "Ngủ", "Sleep", "睡觉"),
        "interact" => crate::core::i18n::tr(lc, "Tương tác", "Interact", "互动"),
        "special" => crate::core::i18n::tr(lc, "Đặc biệt", "Special", "特殊动作"),
        "grab" => crate::core::i18n::tr(lc, "Nhấc lên", "Grab", "拎起"),
        "fall" => crate::core::i18n::tr(lc, "Rơi xuống", "Fall", "下落"),
        _ => return raw_name.to_string(),
    };
    if raw_name.eq_ignore_ascii_case(clip_id) {
        prefix.to_string()
    } else {
        format!("{prefix} · {raw_name}")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::compute_dnd_remaining_min_from_rem;
    use crate::ui::tray_menu::render_tray_icon_rgba;

    #[test]
    fn test_compute_dnd_remaining_min() {
        assert_eq!(compute_dnd_remaining_min_from_rem(None), None);
        assert_eq!(compute_dnd_remaining_min_from_rem(Some(None)), Some(0));
        assert_eq!(
            compute_dnd_remaining_min_from_rem(Some(Some(Duration::from_secs(1)))),
            Some(1)
        );
        assert_eq!(
            compute_dnd_remaining_min_from_rem(Some(Some(Duration::from_secs(1800)))),
            Some(30)
        );
        assert_eq!(
            compute_dnd_remaining_min_from_rem(Some(Some(Duration::ZERO))),
            None
        );
    }

    #[test]
    fn test_tray_icon_rgba_dimensions_and_online_dot() {
        let offline = render_tray_icon_rgba(&[], 0, false);
        assert_eq!(offline.len(), 32 * 32 * 4);
        let online = render_tray_icon_rgba(&[], 0, true);
        assert_eq!(online.len(), 32 * 32 * 4);
        assert_ne!(offline, online);
    }
}
