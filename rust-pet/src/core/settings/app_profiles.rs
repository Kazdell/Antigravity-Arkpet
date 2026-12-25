//! Smart Foreground App Profiles: maps active app exe/title to non-destructive runtime overrides.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForegroundAppKind {
    VideoMeeting,
    Ide,
    FullscreenGame,
    #[default]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppProfileOverride {
    pub kind: ForegroundAppKind,
    /// Temporary DND managed strictly by foreground app profiles (never mutates user `manual_dnd`).
    pub profile_auto_dnd: bool,
    /// Optional temporary override for `social_frequency` (e.g. `Some("calm")` in IDEs).
    pub social_frequency: Option<&'static str>,
    /// Temporary hide when a borderless/fullscreen game is focused.
    pub temp_hide: bool,
}

const MEETING_EXES: &[&str] = &["zoom.exe", "ms-teams.exe", "teams.exe"];
const MEETING_TITLES: &[&str] = &["zoom meeting", "microsoft teams", "google meet"];
const IDE_EXES: &[&str] = &["code.exe", "antigravity.exe", "cursor.exe", "devenv.exe", "idea64.exe"];
const IDE_TITLES: &[&str] = &[
    "visual studio code",
    "antigravity",
    "cursor",
    "microsoft visual studio",
    "intellij idea",
];

fn normalize_exe_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let leaf = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    leaf.to_ascii_lowercase()
}

/// Resolves a foreground window's exe name & title into a temporary `AppProfileOverride`.
/// Falls back to matching `window_title` when `exe_name` is empty (elevated process) or UWP `ApplicationFrameHost.exe`.
#[allow(dead_code)]
pub fn resolve_app_profile(
    exe_name: &str,
    window_title: &str,
    is_borderless_fullscreen: bool,
) -> AppProfileOverride {
    let exe = normalize_exe_name(exe_name);
    let title = window_title.trim().to_ascii_lowercase();
    let needs_title_fallback = exe.is_empty() || exe == "applicationframehost.exe";

    let is_meeting = MEETING_EXES.contains(&exe.as_str())
        || MEETING_TITLES.iter().any(|kw| title.contains(kw));
    if is_meeting {
        return AppProfileOverride {
            kind: ForegroundAppKind::VideoMeeting,
            profile_auto_dnd: true,
            social_frequency: None,
            temp_hide: false,
        };
    }

    let is_ide = IDE_EXES.contains(&exe.as_str())
        || (needs_title_fallback && IDE_TITLES.iter().any(|kw| title.contains(kw)));
    if is_ide {
        return AppProfileOverride {
            kind: ForegroundAppKind::Ide,
            profile_auto_dnd: false,
            social_frequency: Some("calm"),
            temp_hide: false,
        };
    }

    if is_borderless_fullscreen {
        return AppProfileOverride {
            kind: ForegroundAppKind::FullscreenGame,
            profile_auto_dnd: false,
            social_frequency: None,
            temp_hide: true,
        };
    }

    AppProfileOverride::default()
}

/// Combines user-controlled `manual_dnd` with temporary `profile_auto_dnd` without ever
/// overwriting or clearing `manual_dnd` when leaving a meeting app.
#[allow(dead_code)]
pub const fn effective_dnd(manual_dnd: bool, profile_auto_dnd: bool) -> bool {
    manual_dnd || profile_auto_dnd
}

/// Returns the active `social_frequency` after applying any temporary foreground profile override.
#[allow(dead_code)]
pub fn effective_social_frequency<'a>(
    configured: &'a str,
    profile: &AppProfileOverride,
) -> &'a str {
    profile.social_frequency.unwrap_or(configured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_case_insensitive_exe_profiles() {
        let zoom = resolve_app_profile("C:\\Users\\Doc\\ZOOM.EXE", "", false);
        assert_eq!(zoom.kind, ForegroundAppKind::VideoMeeting);
        assert!(zoom.profile_auto_dnd);
        assert!(!zoom.temp_hide);

        let teams = resolve_app_profile("Ms-Teams.exe", "Chat", false);
        assert_eq!(teams.kind, ForegroundAppKind::VideoMeeting);
        assert!(teams.profile_auto_dnd);

        let ide = resolve_app_profile("Code.EXE", "main.rs", false);
        assert_eq!(ide.kind, ForegroundAppKind::Ide);
        assert_eq!(ide.social_frequency, Some("calm"));
        assert!(!ide.profile_auto_dnd);
        assert_eq!(effective_social_frequency("lively", &ide), "calm");

        let agy = resolve_app_profile("ANTIGRAVITY.EXE", "Workspace", false);
        assert_eq!(agy.kind, ForegroundAppKind::Ide);
        assert_eq!(agy.social_frequency, Some("calm"));
    }

    #[test]
    fn test_uwp_and_elevated_title_fallback() {
        let meet = resolve_app_profile("", "Standup - Google Meet - Chrome", false);
        assert_eq!(meet.kind, ForegroundAppKind::VideoMeeting);
        assert!(meet.profile_auto_dnd);

        let uwp_teams = resolve_app_profile("ApplicationFrameHost.exe", "Microsoft Teams", false);
        assert_eq!(uwp_teams.kind, ForegroundAppKind::VideoMeeting);
        assert!(uwp_teams.profile_auto_dnd);

        let uwp_ide = resolve_app_profile("ApplicationFrameHost.exe", "Visual Studio Code", false);
        assert_eq!(uwp_ide.kind, ForegroundAppKind::Ide);
        assert_eq!(uwp_ide.social_frequency, Some("calm"));

        let game = resolve_app_profile("Arknights.exe", "Arknights", true);
        assert_eq!(game.kind, ForegroundAppKind::FullscreenGame);
        assert!(game.temp_hide);
    }

    #[test]
    fn test_leaving_meeting_preserves_manual_dnd() {
        let manual_dnd = true;
        let in_meeting = resolve_app_profile("zoom.exe", "Zoom Meeting", false);
        assert!(effective_dnd(manual_dnd, in_meeting.profile_auto_dnd));

        let back_to_desktop = resolve_app_profile("explorer.exe", "Desktop", false);
        assert!(!back_to_desktop.profile_auto_dnd);
        assert!(effective_dnd(manual_dnd, back_to_desktop.profile_auto_dnd));
        assert!(!effective_dnd(false, back_to_desktop.profile_auto_dnd));
    }
}
