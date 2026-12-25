#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

const GSMTC_POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaPlaybackState {
    Playing,
    Paused,
    #[default]
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaSnapshot {
    pub state: MediaPlaybackState,
    pub title: Option<String>,
    pub artist: Option<String>,
}

struct MonitorShared {
    active: AtomicBool,
    stop: AtomicBool,
    latest: Mutex<MediaSnapshot>,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
}

pub struct GsmtcMonitor {
    shared: Arc<MonitorShared>,
    worker: Option<JoinHandle<()>>,
}

impl Default for GsmtcMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl GsmtcMonitor {
    pub fn new() -> Self {
        let shared = Arc::new(MonitorShared {
            active: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            latest: Mutex::new(MediaSnapshot::default()),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
        });
        let bg = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("gsmtc-monitor".into())
            .spawn(move || run_gsmtc_loop(&bg))
            .ok();
        Self { shared, worker }
    }

    pub fn set_active(&self, active: bool) {
        let prev = self.shared.active.swap(active, Ordering::SeqCst);
        if !active {
            if let Ok(mut guard) = self.shared.latest.lock() {
                *guard = MediaSnapshot::default();
            }
        }
        if prev != active {
            self.shared.wake_cv.notify_all();
        }
    }

    pub fn snapshot(&self) -> MediaSnapshot {
        if !self.shared.active.load(Ordering::SeqCst) {
            return MediaSnapshot::default();
        }
        self.shared
            .latest
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Drop for GsmtcMonitor {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.active.store(false, Ordering::SeqCst);
        self.shared.wake_cv.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct ComMtaGuard {
    initialized: bool,
}

impl ComMtaGuard {
    fn new() -> Self {
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        Self { initialized }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

fn run_gsmtc_loop(shared: &MonitorShared) {
    let _com = ComMtaGuard::new();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        if shared.active.load(Ordering::SeqCst) {
            let snap = query_gsmtc_snapshot();
            if shared.active.load(Ordering::SeqCst) {
                if let Ok(mut guard) = shared.latest.lock() {
                    *guard = snap;
                }
            }
        }
        if let Ok(guard) = shared.wake_lock.lock() {
            if shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let _ = shared.wake_cv.wait_timeout(guard, GSMTC_POLL_INTERVAL);
        } else {
            thread::sleep(GSMTC_POLL_INTERVAL);
        }
    }
}

fn query_gsmtc_snapshot() -> MediaSnapshot {
    let Ok(mgr_op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return MediaSnapshot::default();
    };
    let Ok(mgr) = mgr_op.get() else {
        return MediaSnapshot::default();
    };
    let Ok(session) = mgr.GetCurrentSession() else {
        return MediaSnapshot::default();
    };
    let Ok(info) = session.GetPlaybackInfo() else {
        return MediaSnapshot::default();
    };
    let state = match info.PlaybackStatus() {
        Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) => {
            MediaPlaybackState::Playing
        }
        Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused) => {
            MediaPlaybackState::Paused
        }
        _ => MediaPlaybackState::Stopped,
    };

    let (title, artist) = if state == MediaPlaybackState::Stopped {
        (None, None)
    } else if let Some(props) = session
        .TryGetMediaPropertiesAsync()
        .ok()
        .and_then(|op| op.get().ok())
    {
        let t = props
            .Title()
            .ok()
            .map(|h| h.to_string())
            .filter(|s| !s.trim().is_empty());
        let a = props
            .Artist()
            .ok()
            .map(|h| h.to_string())
            .filter(|s| !s.trim().is_empty());
        (t, a)
    } else {
        (None, None)
    };

    MediaSnapshot {
        state,
        title,
        artist,
    }
}

/// Resolves effective beat energy (`0.0..=1.0`): uses opt-in WASAPI RMS energy when active,
/// otherwise falls back cleanly to GSMTC playback state.
pub fn effective_beat_energy(
    snap: &MediaSnapshot,
    wasapi_energy: f32,
    wasapi_active: bool,
) -> f32 {
    if wasapi_active {
        wasapi_energy.clamp(0.0, 1.0)
    } else if snap.state == MediaPlaybackState::Playing {
        0.6
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gsmtc_monitor_inactive_returns_stopped_and_drops_cleanly() {
        let mon = GsmtcMonitor::new();
        assert_eq!(mon.snapshot(), MediaSnapshot::default());
        mon.set_active(false);
        assert_eq!(mon.snapshot().state, MediaPlaybackState::Stopped);
    }
}
