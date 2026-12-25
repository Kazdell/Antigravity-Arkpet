#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{compiler_fence, AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Media::Audio::{
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
    waveOutWrite, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE,
};

const MMSYSERR_NOERROR: u32 = 0;

#[derive(Debug, Clone)]
pub struct WavPcm {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub data: Vec<u8>,
}

pub fn parse_wav_pcm(bytes: &[u8]) -> Option<WavPcm> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut fmt_ok = false;
    let mut data: Option<Vec<u8>> = None;

    while pos + 8 <= bytes.len() {
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        pos += 8;
        if pos + chunk_size > bytes.len() {
            break;
        }
        let payload = &bytes[pos..pos + chunk_size];
        if chunk_id == b"fmt " && payload.len() >= 16 {
            let audio_format = u16::from_le_bytes([payload[0], payload[1]]);
            channels = u16::from_le_bytes([payload[2], payload[3]]);
            sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);
            fmt_ok = audio_format == 1
                && (channels == 1 || channels == 2)
                && (bits_per_sample == 8 || bits_per_sample == 16)
                && sample_rate > 0;
        } else if chunk_id == b"data" {
            data = Some(payload.to_vec());
        }
        pos += chunk_size + (chunk_size & 1);
    }

    if !fmt_ok {
        return None;
    }
    let data = data?;
    if data.is_empty() {
        return None;
    }
    Some(WavPcm {
        channels,
        sample_rate,
        bits_per_sample,
        data,
    })
}

pub fn scale_pcm_samples(pcm: &[u8], bits_per_sample: u16, volume: u8) -> Vec<u8> {
    let gain = (volume.min(100) as f32) / 100.0;
    if bits_per_sample == 16 {
        let mut out = Vec::with_capacity(pcm.len());
        for chunk in pcm.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
            let scaled = (sample as f32 * gain)
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            out.extend_from_slice(&scaled.to_le_bytes());
        }
        out
    } else if bits_per_sample == 8 {
        pcm.iter()
            .map(|&b| {
                let centered = (b as f32) - 128.0;
                (centered * gain + 128.0).round().clamp(0.0, 255.0) as u8
            })
            .collect()
    } else {
        pcm.to_vec()
    }
}

pub fn list_voice_wavs(assets_dir: &Path, pet_id: &str) -> Vec<PathBuf> {
    let clean = pet_id
        .trim()
        .strip_prefix("ark:")
        .unwrap_or(pet_id.trim())
        .split('#')
        .next()
        .unwrap_or("")
        .trim();
    if clean.is_empty() {
        return Vec::new();
    }
    let dir = assets_dir.join("voices").join(clean);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut wavs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        })
        .collect();
    wavs.sort();
    wavs
}

#[derive(Debug, Clone, Default)]
pub struct VoicePlayer {
    active_handle: Arc<Mutex<usize>>,
    hard_muted: Arc<AtomicBool>,
    play_gen: Arc<AtomicU64>,
    playback_lock: Arc<Mutex<()>>,
}

impl VoicePlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_hard_mute(&self, muted: bool) {
        self.hard_muted.store(muted, Ordering::SeqCst);
        if muted {
            self.stop_now();
        }
    }

    pub fn is_hard_muted(&self) -> bool {
        self.hard_muted.load(Ordering::SeqCst)
    }

    fn reset_active_handle(&self) {
        if let Ok(guard) = self.active_handle.lock() {
            let raw = *guard;
            if raw != 0 {
                unsafe {
                    waveOutReset(raw as HWAVEOUT);
                }
            }
        }
    }

    pub fn stop_now(&self) {
        self.play_gen.fetch_add(1, Ordering::SeqCst);
        self.reset_active_handle();
    }

    pub fn play_wav(
        &self,
        path: &Path,
        voice_volume: u8,
        meeting_dnd: bool,
        focus_silent: bool,
    ) -> bool {
        if meeting_dnd || focus_silent || self.is_hard_muted() || voice_volume == 0 {
            self.stop_now();
            return false;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        let Some(wav) = parse_wav_pcm(&bytes) else {
            return false;
        };
        let scaled = scale_pcm_samples(&wav.data, wav.bits_per_sample, voice_volume);
        if scaled.is_empty() {
            return false;
        }

        let my_gen = self.play_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.reset_active_handle();
        let active_handle = Arc::clone(&self.active_handle);
        let hard_muted = Arc::clone(&self.hard_muted);
        let play_gen = Arc::clone(&self.play_gen);
        let playback_lock = Arc::clone(&self.playback_lock);
        let _ = thread::Builder::new()
            .name("voice-waveout".into())
            .spawn(move || {
                play_pcm_blocking(&wav, scaled, &active_handle, &hard_muted, &play_gen, my_gen, &playback_lock);
            });
        true
    }
}

fn play_pcm_blocking(
    wav: &WavPcm,
    mut scaled: Vec<u8>,
    active_handle: &Mutex<usize>,
    hard_muted: &AtomicBool,
    play_gen: &AtomicU64,
    my_gen: u64,
    playback_lock: &Mutex<()>,
) {
    let _serial = playback_lock.lock().unwrap_or_else(|e| e.into_inner());
    if hard_muted.load(Ordering::SeqCst) || play_gen.load(Ordering::SeqCst) != my_gen {
        return;
    }
    let block_align = wav.channels * (wav.bits_per_sample / 8);
    let wfx = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: wav.channels,
        nSamplesPerSec: wav.sample_rate,
        nAvgBytesPerSec: wav.sample_rate * (block_align as u32),
        nBlockAlign: block_align,
        wBitsPerSample: wav.bits_per_sample,
        cbSize: 0,
    };

    let mut hwo: HWAVEOUT = std::ptr::null_mut();
    let res = unsafe { waveOutOpen(&mut hwo, WAVE_MAPPER, &wfx, 0, 0, 0) };
    if res != MMSYSERR_NOERROR || hwo.is_null() {
        return;
    }
    if let Ok(mut g) = active_handle.lock() {
        *g = hwo as usize;
    }

    let mut hdr = WAVEHDR {
        lpData: scaled.as_mut_ptr(),
        dwBufferLength: scaled.len() as u32,
        dwBytesRecorded: 0,
        dwUser: 0,
        dwFlags: 0,
        dwLoops: 0,
        lpNext: std::ptr::null_mut(),
        reserved: 0,
    };
    let hdr_size = std::mem::size_of::<WAVEHDR>() as u32;

    unsafe {
        if waveOutPrepareHeader(hwo, &mut hdr, hdr_size) == MMSYSERR_NOERROR {
            if waveOutWrite(hwo, &mut hdr, hdr_size) == MMSYSERR_NOERROR {
                loop {
                    compiler_fence(Ordering::SeqCst);
                    let flags = std::ptr::read_unaligned(std::ptr::addr_of!(hdr.dwFlags));
                    if (flags & WHDR_DONE) != 0 {
                        break;
                    }
                    if hard_muted.load(Ordering::SeqCst) || play_gen.load(Ordering::SeqCst) != my_gen {
                        waveOutReset(hwo);
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            waveOutUnprepareHeader(hwo, &mut hdr, hdr_size);
        }
        if let Ok(mut g) = active_handle.lock() {
            if *g == hwo as usize {
                *g = 0;
            }
        }
        waveOutClose(hwo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_wav_16bit(samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&1u16.to_le_bytes()); // mono
        buf.extend_from_slice(&22050u32.to_le_bytes());
        buf.extend_from_slice(&44100u32.to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        for &s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        buf
    }

    #[test]
    fn test_pcm_parse_and_volume_scaling() {
        let raw = synthetic_wav_16bit(&[1000, -2000, 30000]);
        let wav = parse_wav_pcm(&raw).expect("valid wav");
        assert_eq!(wav.channels, 1);
        assert_eq!(wav.bits_per_sample, 16);

        let half = scale_pcm_samples(&wav.data, 16, 50);
        let s0 = i16::from_le_bytes([half[0], half[1]]);
        let s1 = i16::from_le_bytes([half[2], half[3]]);
        assert_eq!(s0, 500);
        assert_eq!(s1, -1000);

        let zero = scale_pcm_samples(&wav.data, 16, 0);
        assert!(zero.iter().all(|&b| b == 0));

        let pcm8 = scale_pcm_samples(&[228, 28], 8, 50);
        assert_eq!(pcm8, vec![178, 78]);
    }

    #[test]
    fn test_hard_mute_guard_blocks_playback() {
        let player = VoicePlayer::new();
        let fake = Path::new("nonexistent.wav");
        assert!(!player.play_wav(fake, 80, true, false));
        assert!(!player.play_wav(fake, 80, false, true));
        assert!(!player.play_wav(fake, 0, false, false));
        player.set_hard_mute(true);
        assert!(player.is_hard_muted());
        assert!(!player.play_wav(fake, 80, false, false));
    }
}
