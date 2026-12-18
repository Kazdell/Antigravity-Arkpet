use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::core::constants::{FRAME_TIMER_ACTIVE_MS, FRAME_TIMER_HIDDEN_MS, FRAME_TIMER_IDLE_MS, FRAME_TIMER_STATIC_MS, TIMER_DND_MS};
use crate::platform::sys::is_antigravity_running;

static AGY_RUNNING_CACHE: OnceLock<Arc<AtomicBool>> = OnceLock::new();

pub(super) fn cached_antigravity_running() -> bool {
    let flag = AGY_RUNNING_CACHE.get_or_init(|| {
        let initial = is_antigravity_running();
        let state = Arc::new(AtomicBool::new(initial));
        let bg = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("agy-proc-poll".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                bg.store(is_antigravity_running(), Ordering::Relaxed);
            });
        state
    });
    flag.load(Ordering::Relaxed)
}

pub(crate) fn desired_frame_timer_ms(
    visible: bool,
    meeting_dnd: bool,
    is_active: bool,
    static_idle: bool,
) -> u32 {
    if meeting_dnd {
        TIMER_DND_MS
    } else if !visible {
        FRAME_TIMER_HIDDEN_MS
    } else if is_active {
        FRAME_TIMER_ACTIVE_MS
    } else if static_idle {
        FRAME_TIMER_STATIC_MS
    } else {
        FRAME_TIMER_IDLE_MS
    }
}

#[cfg(test)]
mod tests {
    use super::desired_frame_timer_ms;
    use crate::core::constants::{
        FRAME_TIMER_ACTIVE_MS, FRAME_TIMER_HIDDEN_MS, FRAME_TIMER_IDLE_MS, FRAME_TIMER_STATIC_MS,
        TIMER_DND_MS,
    };

    #[test]
    fn test_desired_frame_timer_ms_cadences() {
        assert_eq!(desired_frame_timer_ms(true, true, true, true), TIMER_DND_MS);
        assert_eq!(desired_frame_timer_ms(false, false, true, false), FRAME_TIMER_HIDDEN_MS);
        assert_eq!(desired_frame_timer_ms(true, false, true, true), FRAME_TIMER_ACTIVE_MS);
        assert_eq!(desired_frame_timer_ms(true, false, false, true), FRAME_TIMER_STATIC_MS);
        assert_eq!(desired_frame_timer_ms(true, false, false, false), FRAME_TIMER_IDLE_MS);
    }
}
