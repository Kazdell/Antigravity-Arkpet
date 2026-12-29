//! Process tree grouping, guarded termination, HKCU StartupApproved\Run,
//! safe %TEMP% Dry-Run/Clean, and allowlisted App Cache cleaners (Wave 10A/10B + 12C).

mod app_cache;
mod procs;
mod startup;
mod temp_clean;

pub use app_cache::{execute_app_cache_cleanup, scan_app_cache_preview, AppCachePreview};
#[cfg(test)]
pub use app_cache::AppCacheGroup;
pub use procs::{scan_top_process_groups, terminate_user_process_group, TopProcessGroup};
pub use startup::{list_hkcu_startup_entries, set_hkcu_startup_enabled, StartupEntry};
pub use temp_clean::{
    execute_temp_cleanup, scan_temp_cleanup_preview, TempCleanupItem, TempCleanupPreview,
    TempCleanupReport,
};
