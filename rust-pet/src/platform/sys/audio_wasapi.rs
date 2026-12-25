//! Opt-in WASAPI loopback RMS beat-energy monitor (isolated MTA worker thread).
//! Default mode `"gsmtc"` performs zero COM initialization.

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::HRESULT;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const WINDOW_POLL_MS: u64 = 50;
const BUFFER_DURATION_100NS: i64 = 500_000; // 50ms
const BUFFER_FLAG_SILENT: u32 = 0x2;
const DEVICE_RETRY_BACKOFF: Duration = Duration::from_secs(3);

/// Returns `true` only when WASAPI loopback is explicitly opted-in and not gated off.
pub fn should_run_wasapi(
    audio_beat_mode: &str,
    music_react_enabled: bool,
    meeting_dnd: bool,
) -> bool {
    music_react_enabled
        && !meeting_dnd
        && audio_beat_mode.trim().eq_ignore_ascii_case("wasapi_opt_in")
}

/// Identifies recoverable WASAPI endpoint/service errors that must release `IAudioClient`
/// and fall back cleanly to GSMTC without spinning CPU.
pub fn is_recoverable_wasapi_device_error(hr: HRESULT) -> bool {
    hr == AUDCLNT_E_DEVICE_INVALIDATED || hr == AUDCLNT_E_SERVICE_NOT_RUNNING
}

/// Computes normalized RMS energy `0.0..=1.0` from raw PCM bytes (32-bit float or 16-bit signed).
pub fn compute_pcm_rms_energy(bytes: &[u8], bits_per_sample: u16) -> f32 {
    if bytes.is_empty() {
        return 0.0;
    }
    let (sum_sq, count) = match bits_per_sample {
        32 => {
            let mut acc = 0.0f64;
            let mut n = 0usize;
            for chunk in bytes.as_chunks::<4>().0 {
                let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                if s.is_finite() {
                    let v = (s as f64).clamp(-1.0, 1.0);
                    acc += v * v;
                    n += 1;
                }
            }
            (acc, n)
        }
        16 => {
            let mut acc = 0.0f64;
            let mut n = 0usize;
            for chunk in bytes.as_chunks::<2>().0 {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64 / 32768.0;
                acc += s * s;
                n += 1;
            }
            (acc, n)
        }
        _ => return 0.0,
    };
    if count == 0 {
        return 0.0;
    }
    let rms = (sum_sq / count as f64).sqrt() as f32;
    (rms * 2.5).clamp(0.0, 1.0)
}

struct ComMtaGuard(bool);

impl ComMtaGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct SharedState {
    stop: AtomicBool,
    energy_bits: AtomicU32,
    fallback_gsmtc: AtomicBool,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
}

/// Opt-in WASAPI loopback monitor. Lazy-starts its MTA worker thread only when explicitly enabled.
#[derive(Default)]
pub struct WasapiLoopbackMonitor {
    shared: Option<Arc<SharedState>>,
    worker: Option<JoinHandle<()>>,
}

impl WasapiLoopbackMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync_gate(&mut self, audio_beat_mode: &str, music_react_enabled: bool, meeting_dnd: bool) {
        let want = should_run_wasapi(audio_beat_mode, music_react_enabled, meeting_dnd);
        if want && self.worker.is_none() {
            let shared = Arc::new(SharedState {
                stop: AtomicBool::new(false),
                energy_bits: AtomicU32::new(0.0f32.to_bits()),
                fallback_gsmtc: AtomicBool::new(false),
                wake_lock: Mutex::new(()),
                wake_cv: Condvar::new(),
            });
            let bg = Arc::clone(&shared);
            let worker = thread::Builder::new()
                .name("wasapi-loopback".into())
                .spawn(move || run_wasapi_worker(&bg))
                .ok();
            self.shared = Some(shared);
            self.worker = worker;
        } else if !want && self.worker.is_some() {
            self.stop_worker();
        }
    }

    pub fn is_active(&self) -> bool {
        self.worker.is_some()
            && self
                .shared
                .as_ref()
                .is_some_and(|s| !s.fallback_gsmtc.load(Ordering::Relaxed))
    }

    pub fn fell_back_to_gsmtc(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|s| s.fallback_gsmtc.load(Ordering::Relaxed))
    }

    pub fn beat_energy(&self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        self.shared
            .as_ref()
            .map_or(0.0, |s| f32::from_bits(s.energy_bits.load(Ordering::Relaxed)))
    }

    fn stop_worker(&mut self) {
        if let Some(shared) = self.shared.take() {
            shared.stop.store(true, Ordering::SeqCst);
            shared.energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
            shared.wake_cv.notify_all();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WasapiLoopbackMonitor {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

fn wait_interruptible(shared: &SharedState, dur: Duration) -> bool {
    if shared.stop.load(Ordering::SeqCst) {
        return false;
    }
    if let Ok(guard) = shared.wake_lock.lock() {
        if shared.stop.load(Ordering::SeqCst) {
            return false;
        }
        let _ = shared.wake_cv.wait_timeout(guard, dur);
    } else {
        thread::sleep(dur);
    }
    !shared.stop.load(Ordering::SeqCst)
}

fn run_wasapi_worker(shared: &SharedState) {
    let _com = ComMtaGuard::init();
    while !shared.stop.load(Ordering::SeqCst) {
        match run_capture_session(shared) {
            Ok(()) => break,
            Err(hr) => {
                shared.energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                shared.fallback_gsmtc.store(true, Ordering::Relaxed);
                if !is_recoverable_wasapi_device_error(hr) {
                    // Non-recoverable COM/audio failure: stay fallen back to GSMTC without spinning.
                    while wait_interruptible(shared, DEVICE_RETRY_BACKOFF) {}
                    break;
                }
                if !wait_interruptible(shared, DEVICE_RETRY_BACKOFF) {
                    break;
                }
            }
        }
    }
}

fn run_capture_session(shared: &SharedState) -> Result<(), HRESULT> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.code())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.code())?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| e.code())?;
        let pwfx = client.GetMixFormat().map_err(|e| e.code())?;
        let bits = (*pwfx).wBitsPerSample;
        let block_align = (*pwfx).nBlockAlign as usize;
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            BUFFER_DURATION_100NS,
            0,
            pwfx,
            None,
        );
        CoTaskMemFree(Some(pwfx as *const _));
        init_res.map_err(|e| e.code())?;

        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.code())?;
        client.Start().map_err(|e| e.code())?;
        shared.fallback_gsmtc.store(false, Ordering::Relaxed);

        let poll = Duration::from_millis(WINDOW_POLL_MS);
        while wait_interruptible(shared, poll) {
            let mut peak_energy = 0.0f32;
            loop {
                let pkt = capture.GetNextPacketSize().map_err(|e| e.code())?;
                if pkt == 0 {
                    break;
                }
                let mut ptr = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                capture
                    .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.code())?;
                if (flags & BUFFER_FLAG_SILENT) == 0 && !ptr.is_null() && frames > 0 && block_align > 0 {
                    let slice = std::slice::from_raw_parts(ptr, frames as usize * block_align);
                    peak_energy = peak_energy.max(compute_pcm_rms_energy(slice, bits));
                }
                capture.ReleaseBuffer(frames).map_err(|e| e.code())?;
            }
            shared.energy_bits.store(peak_energy.to_bits(), Ordering::Relaxed);
        }
        let _ = client.Stop();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_gsmtc_mode_never_spawns_wasapi() {
        let mut mon = WasapiLoopbackMonitor::new();
        mon.sync_gate("gsmtc", true, false);
        assert!(!mon.is_active());
        assert_eq!(mon.beat_energy(), 0.0);
        assert!(!should_run_wasapi("gsmtc", true, false));
        assert!(!should_run_wasapi("wasapi_opt_in", false, false));
        assert!(!should_run_wasapi("wasapi_opt_in", true, true));
        assert!(should_run_wasapi("wasapi_opt_in", true, false));
    }

    #[test]
    fn test_compute_pcm_rms_energy_float32_and_i16() {
        assert_eq!(compute_pcm_rms_energy(&[], 32), 0.0);
        let silence = [0.0f32; 8];
        let sil_bytes: Vec<u8> = silence.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(compute_pcm_rms_energy(&sil_bytes, 32), 0.0);

        let loud_f32: Vec<u8> = [0.5f32; 8].iter().flat_map(|v| v.to_le_bytes()).collect();
        let e32 = compute_pcm_rms_energy(&loud_f32, 32);
        assert!(e32 > 0.9 && e32 <= 1.0, "expected clamped high energy, got {e32}");

        let mid_i16: Vec<u8> = [8192i16; 8].iter().flat_map(|v| v.to_le_bytes()).collect();
        let e16 = compute_pcm_rms_energy(&mid_i16, 16);
        assert!((e16 - 0.625).abs() < 0.02, "expected ~0.625, got {e16}");
    }

    #[test]
    fn test_recoverable_wasapi_device_errors_recognized() {
        assert!(is_recoverable_wasapi_device_error(AUDCLNT_E_DEVICE_INVALIDATED));
        assert!(is_recoverable_wasapi_device_error(AUDCLNT_E_SERVICE_NOT_RUNNING));
        assert!(!is_recoverable_wasapi_device_error(HRESULT(0)));
    }
}
