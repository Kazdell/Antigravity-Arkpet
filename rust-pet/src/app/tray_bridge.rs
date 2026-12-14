use serde_json::json;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, LoadIconW, PostMessageW, HICON, ICONINFO, ICON_BIG,
    ICON_SMALL, IDI_APPLICATION, WM_SETICON,
};

use crate::app::AppState;
use crate::core::settings::is_windows_startup_pointing_here;
use crate::platform::gfx::wide_null;
use crate::ui::tray_menu::{render_tray_icon_rgba, TrayMenuSnapshot, TrayPetItem};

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

impl AppState {
    pub(crate) fn push_mcp_pet_status(&self) {
        self.mcp.set_pet_status(json!({
            "petId": self.settings.pet_id,
            "name": self.player.id_label(),
            "phase": self.metrics.phase,
            "action": self.metrics.action,
            "bubble": self.metrics.bubble,
            "antigravityOpen": self.antigravity_open,
            "quotaPct": self.metrics.quota_pct,
            "ctxPct": self.metrics.ctx_pct,
            "cachePct": self.metrics.cache_pct,
            "petCount": self.settings.pet_count,
            "pendingReminders": self.assistant.pending_count(),
        }));
    }

    pub(crate) fn sync_studio_shared(&mut self) {
        self.studio_win.sync_live(
            &self.settings,
            &self.metrics,
            self.antigravity_open,
            self.user_visible && !self.hidden_by_fullscreen,
        );
    }

    pub(crate) fn resolve_pet_display(&self, pet_id: &str) -> String {
        if let Some(v) = self.catalog_entries.iter().find(|v| v.id == pet_id) {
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
            return 0;
        }
        let side = w.min(h);
        let x0 = (w - side) / 2;
        tmp_out.resize(side * side * 4, 0);
        for y in 0..side {
            let src_off = (y * w + x0) * 4;
            let dst_off = y * side * 4;
            tmp_out[dst_off..dst_off + side * 4].copy_from_slice(&self.sprite_rgba[src_off..src_off + side * 4]);
        }
        side
    }

    fn update_tray_icon(&mut self) -> bool {
        let mut tmp_rgba = Vec::new();
        let src_side = if self.sprite_w > 0 && self.sprite_w == self.sprite_h && self.sprite_rgba.len() >= self.sprite_w * self.sprite_h * 4 {
            self.sprite_h
        } else {
            let cropped = self.current_square_avatar(&mut tmp_rgba);
            if cropped > 0 {
                cropped
            } else {
                self.player
                    .step_and_render_rgba("idle", 0.016, false, 64, 64, &mut tmp_rgba);
                64
            }
        };
        let src_rgba: &[u8] = if tmp_rgba.is_empty() { &self.sprite_rgba } else { &tmp_rgba };
        let icon_rgba = render_tray_icon_rgba(src_rgba, src_side, self.antigravity_open);
        let new_hicon = create_hicon_from_rgba(&icon_rgba, 32, 32);
        if new_hicon.is_null() {
            return false;
        }
        unsafe {
            if !self.tray_hicon.is_null() {
                DestroyIcon(self.tray_hicon);
            }
            self.tray_hicon = new_hicon;
            self.tray_nid.hIcon = new_hicon;
            PostMessageW(self.hwnd, WM_SETICON, ICON_SMALL as usize, new_hicon as isize);
            PostMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, new_hicon as isize);
        }
        true
    }

    fn format_tray_tip(&self) -> String {
        let name = self.resolve_pet_display(&self.settings.pet_id);
        if !self.antigravity_open {
            return format!("Antigravity Pet · {name} (Offline)");
        }
        if let Some(q) = self.metrics.quota_pct {
            return format!("{name} (Online) · {} {:.0}%", self.metrics.quota_label, q);
        }
        format!("Antigravity Pet · {name} (Online)")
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

    pub(crate) fn refresh_tray_badge(&mut self, force_icon: bool) {
        let cur_key = (self.settings.pet_id.clone(), self.antigravity_open);
        let changed_icon = if force_icon || cur_key != self.last_tray_icon_key {
            self.last_tray_icon_key = cur_key;
            self.update_tray_icon()
        } else {
            false
        };
        let tip_str = self.format_tray_tip();
        if changed_icon || tip_str != self.last_tray_tip {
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
        let profiles = self
            .profile_list
            .iter()
            .map(|(k, lbl)| {
                let id = format!("ark:{k}");
                TrayPetItem {
                    active: id == self.settings.pet_id,
                    id,
                    label: lbl.clone(),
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

        TrayMenuSnapshot {
            pet_display_name: self.resolve_pet_display(&self.settings.pet_id),
            online: self.antigravity_open,
            visible: self.user_visible && !self.hidden_by_fullscreen,
            metrics_line: parts.join(" · "),
            hotkey: self.settings.global_hotkey.clone(),
            focus_active: self.focus_until.is_some(),
            all_models_count: self.all_models.len(),
            favorites,
            profiles,
            companions,
            free_roam: self.settings.free_roam,
            window_physics: self.settings.window_physics,
            show_bubble: self.settings.show_bubble,
            ghost_mode: self.settings.ghost_mode,
            always_on_top: self.settings.always_on_top,
            auto_hide_fullscreen: self.settings.auto_hide_fullscreen,
            windows_startup: is_windows_startup_pointing_here(),
            pet_size: self.pet_size,
            hud_style: self.settings.desktop_hud_style.clone(),
            avatar_rgba,
            avatar_side,
        }
    }

    pub(crate) fn show_context_menu(&mut self) {
        let snap = self.build_tray_snapshot();
        self.tray_menu.open_at_cursor(snap);
    }
}
