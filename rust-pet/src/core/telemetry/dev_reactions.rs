#![allow(dead_code)]

const BUILD_PASS_COOLDOWN_SECS: f64 = 30.0;
const LONG_AI_RUN_THRESHOLD_SECS: f32 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevReactionKind {
    BuildPass,
    BuildFail,
    LongAiRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevReactionEvent {
    pub kind: DevReactionKind,
    pub bubble: Option<String>,
}

#[derive(Debug, Default)]
pub struct DevReactionState {
    last_build_pass_secs: Option<f64>,
    long_run_notified: bool,
}

fn is_build_or_test_command(tool_name: &str, command_line: &str) -> bool {
    let tool = tool_name.trim().to_ascii_lowercase();
    let non_shell_tool = !tool.is_empty()
        && !tool.contains("bash")
        && !tool.contains("shell")
        && !tool.contains("command")
        && !tool.contains("terminal")
        && !tool.contains("exec")
        && !tool.contains("run")
        && !tool.contains("posttooluse");
    if non_shell_tool {
        return false;
    }

    let cmd = command_line.trim().to_ascii_lowercase();
    if cmd.is_empty() {
        return false;
    }
    if cmd.contains("go test") {
        return true;
    }

    let tokens: Vec<&str> = cmd
        .split(|c: char| c.is_whitespace() || matches!(c, '&' | '|' | ';' | '"' | '\''))
        .filter(|s| !s.is_empty())
        .collect();

    tokens.iter().any(|tok| {
        let base = tok
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(tok)
            .trim_end_matches(".exe")
            .trim_end_matches(".cmd")
            .trim_end_matches(".bat");
        matches!(
            base,
            "cargo" | "npm" | "pytest" | "dotnet" | "vitest" | "jest" | "mvn" | "gradle" | "gradlew"
        )
    })
}

impl DevReactionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate_dev_reaction(
        &mut self,
        tool_name: &str,
        command_line: &str,
        has_error: bool,
        active_run_secs: f32,
        meeting_dnd: bool,
        now_secs: f64,
    ) -> Option<DevReactionEvent> {
        if active_run_secs <= LONG_AI_RUN_THRESHOLD_SECS {
            self.long_run_notified = false;
        }
        if meeting_dnd {
            return None;
        }

        if is_build_or_test_command(tool_name, command_line) {
            if has_error {
                return Some(DevReactionEvent {
                    kind: DevReactionKind::BuildFail,
                    bubble: Some("Build failed — let's check the error!".to_string()),
                });
            }
            if let Some(prev) = self.last_build_pass_secs {
                if (now_secs - prev) < BUILD_PASS_COOLDOWN_SECS {
                    return None;
                }
            }
            self.last_build_pass_secs = Some(now_secs);
            return Some(DevReactionEvent {
                kind: DevReactionKind::BuildPass,
                bubble: Some("Build green!".to_string()),
            });
        }

        if active_run_secs > LONG_AI_RUN_THRESHOLD_SECS && !self.long_run_notified {
            self.long_run_notified = true;
            return Some(DevReactionEvent {
                kind: DevReactionKind::LongAiRun,
                bubble: Some("Deep in thought...".to_string()),
            });
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ac2_build_pass_fail_filter_cooldown_long_run_and_dnd() {
        let mut st = DevReactionState::new();

        // Short non-build shell commands are ignored
        assert_eq!(
            st.evaluate_dev_reaction("Bash", "git status", false, 1.0, false, 100.0),
            None
        );
        assert_eq!(
            st.evaluate_dev_reaction("Bash", "ls -la", false, 1.0, false, 101.0),
            None
        );

        // BuildPass triggers on cargo / pytest / go test / npm / vitest / jest / dotnet / mvn / gradle
        let pass = st.evaluate_dev_reaction("Bash", "cargo test --all", false, 5.0, false, 200.0);
        assert_eq!(pass.as_ref().map(|e| e.kind), Some(DevReactionKind::BuildPass));

        // 30s cooldown suppresses immediate repeated BuildPass
        assert_eq!(
            st.evaluate_dev_reaction("Bash", "npm run build", false, 2.0, false, 215.0),
            None
        );
        // After 30s cooldown expires, BuildPass fires again
        let pass2 = st.evaluate_dev_reaction("Bash", "go test ./...", false, 2.0, false, 231.0);
        assert_eq!(pass2.as_ref().map(|e| e.kind), Some(DevReactionKind::BuildPass));

        // BuildFail fires immediately on error
        let fail = st.evaluate_dev_reaction("Bash", "pytest tests/", true, 2.0, false, 235.0);
        assert_eq!(fail.as_ref().map(|e| e.kind), Some(DevReactionKind::BuildFail));

        // LongAiRun fires once when active_run_secs > 30.0
        let long = st.evaluate_dev_reaction("Read", "", false, 35.0, false, 240.0);
        assert_eq!(long.as_ref().map(|e| e.kind), Some(DevReactionKind::LongAiRun));
        assert_eq!(
            st.evaluate_dev_reaction("Read", "", false, 45.0, false, 250.0),
            None
        );
        // Reset when run ends, then can trigger on next long run
        assert_eq!(
            st.evaluate_dev_reaction("Read", "", false, 0.0, false, 260.0),
            None
        );
        let long2 = st.evaluate_dev_reaction("Read", "", false, 31.0, false, 300.0);
        assert_eq!(long2.as_ref().map(|e| e.kind), Some(DevReactionKind::LongAiRun));

        // Meeting DND silences 100% of reactions (BuildPass, BuildFail, LongAiRun)
        assert_eq!(
            st.evaluate_dev_reaction("Bash", "cargo test", false, 5.0, true, 400.0),
            None
        );
        assert_eq!(
            st.evaluate_dev_reaction("Bash", "dotnet build", true, 5.0, true, 401.0),
            None
        );
        assert_eq!(
            st.evaluate_dev_reaction("Read", "", false, 0.0, true, 402.0),
            None
        );
        assert_eq!(
            st.evaluate_dev_reaction("Read", "", false, 40.0, true, 440.0),
            None
        );
    }
}
