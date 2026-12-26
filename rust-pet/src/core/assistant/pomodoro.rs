#![allow(dead_code)]

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const POMODORO_STATE_FILE: &str = "pomodoro_state.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PomodoroPreset {
    #[default]
    Focus25Break5,
    Focus45Break10,
}

impl PomodoroPreset {
    fn focus_secs(self) -> u32 {
        match self {
            Self::Focus25Break5 => 25 * 60,
            Self::Focus45Break10 => 45 * 60,
        }
    }

    fn break_secs(self) -> u32 {
        match self {
            Self::Focus25Break5 => 5 * 60,
            Self::Focus45Break10 => 10 * 60,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PomodoroPhase {
    #[default]
    Idle,
    Focus {
        remaining_secs: u32,
        total_secs: u32,
    },
    Break {
        remaining_secs: u32,
        total_secs: u32,
    },
    Paused {
        was_focus: bool,
        remaining_secs: u32,
        total_secs: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PomodoroEvent {
    FocusCompleted,
    BreakCompleted,
}

#[derive(Debug, Serialize, Deserialize)]
struct PomodoroPersisted {
    preset: PomodoroPreset,
    phase: PomodoroPhase,
}

#[derive(Debug, Clone)]
pub struct PomodoroTimer {
    state_path: PathBuf,
    preset: PomodoroPreset,
    phase: PomodoroPhase,
    subsec_accum: f32,
}

impl PomodoroTimer {
    pub fn new(rt_dir: &Path) -> Self {
        let state_path = rt_dir.join(POMODORO_STATE_FILE);
        let mut timer = Self {
            state_path: state_path.clone(),
            preset: PomodoroPreset::Focus25Break5,
            phase: PomodoroPhase::Idle,
            subsec_accum: 0.0,
        };
        if let Ok(raw) = std::fs::read_to_string(&state_path) {
            if let Ok(saved) = serde_json::from_str::<PomodoroPersisted>(&raw) {
                timer.preset = saved.preset;
                timer.phase = saved.phase;
            }
        }
        timer
    }

    fn save(&self) {
        if self.state_path.as_os_str().is_empty() {
            return;
        }
        if let Some(parent) = self.state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = PomodoroPersisted {
            preset: self.preset,
            phase: self.phase.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let tmp = self.state_path.with_extension("json.tmp");
            if std::fs::write(&tmp, json.as_bytes()).is_ok()
                && std::fs::rename(&tmp, &self.state_path).is_err()
            {
                let _ = std::fs::write(&self.state_path, json.as_bytes());
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    pub fn start(&mut self, preset: PomodoroPreset) {
        self.preset = preset;
        let total = preset.focus_secs();
        self.phase = PomodoroPhase::Focus {
            remaining_secs: total,
            total_secs: total,
        };
        self.subsec_accum = 0.0;
        self.save();
    }

    fn toggle_pause(&mut self) {
        let next = match self.phase {
            PomodoroPhase::Focus {
                remaining_secs,
                total_secs,
            } => Some(PomodoroPhase::Paused {
                was_focus: true,
                remaining_secs,
                total_secs,
            }),
            PomodoroPhase::Break {
                remaining_secs,
                total_secs,
            } => Some(PomodoroPhase::Paused {
                was_focus: false,
                remaining_secs,
                total_secs,
            }),
            PomodoroPhase::Paused {
                was_focus,
                remaining_secs,
                total_secs,
            } => Some(if was_focus {
                PomodoroPhase::Focus {
                    remaining_secs,
                    total_secs,
                }
            } else {
                PomodoroPhase::Break {
                    remaining_secs,
                    total_secs,
                }
            }),
            PomodoroPhase::Idle => None,
        };
        if let Some(p) = next {
            self.phase = p;
            self.subsec_accum = 0.0;
            self.save();
        }
    }

    pub fn reset(&mut self) {
        self.phase = PomodoroPhase::Idle;
        self.subsec_accum = 0.0;
        self.save();
    }

    pub fn tick(&mut self, dt_secs: f32) -> Option<PomodoroEvent> {
        if dt_secs <= 0.0 {
            return None;
        }
        match self.phase {
            PomodoroPhase::Idle | PomodoroPhase::Paused { .. } => return None,
            PomodoroPhase::Focus { .. } | PomodoroPhase::Break { .. } => {}
        }

        self.subsec_accum += dt_secs;
        let whole_secs = self.subsec_accum.floor() as u32;
        if whole_secs == 0 {
            return None;
        }
        self.subsec_accum -= whole_secs as f32;

        match &mut self.phase {
            PomodoroPhase::Focus { remaining_secs, .. } => {
                if whole_secs >= *remaining_secs {
                    let brk = self.preset.break_secs();
                    self.phase = PomodoroPhase::Break {
                        remaining_secs: brk,
                        total_secs: brk,
                    };
                    self.subsec_accum = 0.0;
                    self.save();
                    return Some(PomodoroEvent::FocusCompleted);
                }
                *remaining_secs -= whole_secs;
                None
            }
            PomodoroPhase::Break { remaining_secs, .. } => {
                if whole_secs >= *remaining_secs {
                    self.phase = PomodoroPhase::Idle;
                    self.subsec_accum = 0.0;
                    self.save();
                    return Some(PomodoroEvent::BreakCompleted);
                }
                *remaining_secs -= whole_secs;
                None
            }
            PomodoroPhase::Idle | PomodoroPhase::Paused { .. } => None,
        }
    }

    /// Starts the default 25/5 preset from `Idle`, otherwise toggles pause/resume.
    pub fn toggle_or_start_default(&mut self) {
        match self.phase {
            PomodoroPhase::Idle => self.start(PomodoroPreset::Focus25Break5),
            _ => self.toggle_pause(),
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.phase, PomodoroPhase::Focus { .. } | PomodoroPhase::Break { .. })
    }

    pub fn is_focus(&self) -> bool {
        matches!(self.phase, PomodoroPhase::Focus { .. })
    }

    #[cfg(test)]
    pub fn phase(&self) -> &PomodoroPhase {
        &self.phase
    }

    pub fn progress_ratio(&self) -> Option<(f32, bool)> {
        match self.phase {
            PomodoroPhase::Idle => None,
            PomodoroPhase::Focus {
                remaining_secs,
                total_secs,
            } => Some((Self::ratio(remaining_secs, total_secs), true)),
            PomodoroPhase::Break {
                remaining_secs,
                total_secs,
            } => Some((Self::ratio(remaining_secs, total_secs), false)),
            PomodoroPhase::Paused {
                was_focus,
                remaining_secs,
                total_secs,
            } => Some((Self::ratio(remaining_secs, total_secs), was_focus)),
        }
    }

    fn ratio(remaining: u32, total: u32) -> f32 {
        if total == 0 {
            return 1.0;
        }
        let elapsed = total.saturating_sub(remaining) as f32;
        (elapsed / (total as f32)).clamp(0.0, 1.0)
    }

    fn is_focus_active(&self) -> bool {
        matches!(self.phase, PomodoroPhase::Focus { .. })
    }

    fn suggested_pose(&self) -> Option<&'static str> {
        self.is_focus_active().then_some("work")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pomodoro_presets_pause_resume_reset_and_persistence() {
        let dir = std::env::temp_dir().join("rust_pet_pomodoro_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut t = PomodoroTimer::new(&dir);
        assert_eq!(*t.phase(), PomodoroPhase::Idle);
        assert_eq!(t.progress_ratio(), None);
        assert!(!t.is_focus_active());
        assert_eq!(t.suggested_pose(), None);

        // Start 25/5 preset
        t.start(PomodoroPreset::Focus25Break5);
        assert!(t.is_focus_active());
        assert_eq!(t.suggested_pose(), Some("work"));
        assert_eq!(t.progress_ratio(), Some((0.0, true)));

        // Advance halfway through focus
        assert_eq!(t.tick(750.0), None);
        let (ratio, is_focus) = t.progress_ratio().unwrap();
        assert!(is_focus && (ratio - 0.5).abs() < 0.01);

        // Pause freezes timer and clears is_focus_active
        t.toggle_pause();
        assert!(!t.is_focus_active());
        assert_eq!(t.tick(60.0), None);
        assert_eq!(
            *t.phase(),
            PomodoroPhase::Paused {
                was_focus: true,
                remaining_secs: 750,
                total_secs: 1500
            }
        );

        // Persist & reload preserves Paused state
        let reloaded = PomodoroTimer::new(&dir);
        assert_eq!(reloaded.phase(), t.phase());

        // Resume and complete Focus -> Break
        t.toggle_pause();
        assert!(t.is_focus_active());
        assert_eq!(t.tick(750.0), Some(PomodoroEvent::FocusCompleted));
        assert!(!t.is_focus_active());
        assert_eq!(
            *t.phase(),
            PomodoroPhase::Break {
                remaining_secs: 300,
                total_secs: 300
            }
        );

        // Complete Break -> Idle
        assert_eq!(t.tick(300.0), Some(PomodoroEvent::BreakCompleted));
        assert_eq!(*t.phase(), PomodoroPhase::Idle);

        // 45/10 preset + Reset
        t.start(PomodoroPreset::Focus45Break10);
        assert_eq!(
            *t.phase(),
            PomodoroPhase::Focus {
                remaining_secs: 2700,
                total_secs: 2700
            }
        );
        t.reset();
        assert_eq!(*t.phase(), PomodoroPhase::Idle);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
