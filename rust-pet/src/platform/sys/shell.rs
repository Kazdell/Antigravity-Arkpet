use super::*;

pub(super) fn find_agy_in_local_app() -> Option<PathBuf> {
    let local_app = std::env::var("LOCALAPPDATA").ok().or_else(|| {
        std::env::var("USERPROFILE")
            .ok()
            .map(|p| format!(r"{p}\AppData\Local"))
    })?;
    let cand = PathBuf::from(local_app).join("agy").join("bin").join("agy.exe");
    cand.is_file().then_some(cand)
}

pub(super) fn find_agy_in_path() -> Option<PathBuf> {
    let path_var = std::env::var("PATH").ok()?;
    for dir in std::env::split_paths(&path_var) {
        for name in ["agy.exe", "agy.cmd"] {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn find_agy_executable() -> Option<PathBuf> {
    find_agy_in_local_app().or_else(find_agy_in_path)
}

pub(super) fn extract_frontmatter_block(head: &str) -> Option<&str> {
    let after_start = head.strip_prefix("---")?;
    let rest = after_start.trim_start_matches(['\r', '\n']);
    let end_idx = rest.find("\n---")?;
    Some(&rest[..end_idx])
}

pub(super) fn strip_yaml_quotes(val: &str) -> Option<String> {
    let clean = val.trim().trim_matches(|c| c == '\'' || c == '"');
    (!clean.is_empty()).then(|| clean.to_string())
}

pub(super) fn parse_skill_frontmatter(skill_md: &Path) -> (String, String) {
    let fallback_name = skill_md
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_string();
    let Ok(raw) = std::fs::read_to_string(skill_md) else {
        return (fallback_name, String::new());
    };
    let head: String = raw.chars().take(1800).collect();
    let mut name = fallback_name;
    let mut desc = String::new();

    if let Some(block) = extract_frontmatter_block(&head) {
        for line in block.lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("name:") {
                name = strip_yaml_quotes(v).unwrap_or(name);
            } else if let Some(v) = l.strip_prefix("description:") {
                desc = strip_yaml_quotes(v).unwrap_or(desc);
            }
        }
    }

    if desc.chars().count() > 54 {
        let truncated: String = desc.chars().take(53).collect();
        desc = format!("{truncated}…");
    }
    (name, desc)
}

pub(super) fn collect_skill_roots(cwd: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if !cwd.trim().is_empty() {
        roots.push(Path::new(cwd).join(".agents").join("skills"));
    }
    let Ok(profile) = std::env::var("USERPROFILE") else {
        return roots;
    };
    let home = PathBuf::from(profile);
    roots.push(home.join(".gemini").join("antigravity").join("builtin").join("skills"));
    let plugins_dir = home.join(".gemini").join("config").join("plugins");
    if let Ok(rd) = std::fs::read_dir(plugins_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                roots.push(p.join("skills"));
            }
        }
    }
    roots
}

pub(super) fn scan_skill_root(
    root: &Path,
    seen_keys: &std::collections::HashSet<String>,
    disk: &mut BTreeMap<String, String>,
) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let md = p.join("SKILL.md");
        if !p.is_dir() || !md.is_file() {
            continue;
        }
        let (name, desc) = parse_skill_frontmatter(&md);
        let key = name.to_ascii_lowercase();
        if !seen_keys.contains(&key) && !disk.contains_key(&key) {
            disk.insert(name, desc);
        }
    }
}

pub fn discover_skills(cwd: &str) -> Vec<(String, String)> {
    let mut builtins: Vec<(String, String)> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();
    for (cmd, desc) in BUILTIN_SLASH_COMMANDS {
        builtins.push(((*cmd).to_string(), (*desc).to_string()));
        seen_keys.insert(cmd.to_ascii_lowercase());
    }

    let mut disk: BTreeMap<String, String> = BTreeMap::new();
    for root in collect_skill_roots(cwd) {
        scan_skill_root(&root, &seen_keys, &mut disk);
    }

    let mut rest: Vec<(String, String)> = disk.into_iter().collect();
    rest.sort_by_key(|a| a.0.to_ascii_lowercase());
    builtins.extend(rest);
    builtins.truncate(30);
    builtins
}

/// Open an existing local directory in Windows Explorer without invoking a shell.
pub fn open_folder_in_explorer(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let p = Path::new(trimmed);
    if !p.exists() {
        return false;
    }
    Command::new("explorer.exe").arg(p).spawn().is_ok()
}

