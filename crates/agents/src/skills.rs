//! Skills an agent can use: `SKILL.md` folders in the agent's user and project skill
//! directories, read from their YAML frontmatter (`name`, `description`, and Claude's
//! `disable-model-invocation` / `user-invocable`).

use std::path::{Path, PathBuf};

use kingscode_protocol::{AcpAgentConfig, AgentSkill, ProviderKind};

/// Skill folders are not expected to nest deeper than this, and a scan stops at this many.
const MAX_SKILLS_PER_DIR: usize = 256;
const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;

/// Which family of skill folders an agent reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillFamily {
    Claude,
    Codex,
    OpenCode,
    Generic,
}

pub fn skill_family(agent: &AcpAgentConfig) -> SkillFamily {
    let program = agent.command.trim();
    let base = match program.rsplit(['/', '\\']).next() {
        Some(name) => name.to_ascii_lowercase(),
        None => program.to_ascii_lowercase(),
    };
    let id = agent.id.to_ascii_lowercase();
    if agent.provider == ProviderKind::ClaudeCode
        || base.starts_with("claude")
        || id.contains("claude")
    {
        SkillFamily::Claude
    } else if base.starts_with("codex") || id.contains("codex") {
        SkillFamily::Codex
    } else if base.starts_with("opencode") || id.contains("opencode") {
        SkillFamily::OpenCode
    } else {
        SkillFamily::Generic
    }
}

/// The folders `family` loads skills from, with their scope (`user` or `project`).
pub fn skill_dirs(
    family: SkillFamily,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Vec<(PathBuf, &'static str)> {
    let user: &[&str] = match family {
        SkillFamily::Claude => &[".claude/skills"],
        SkillFamily::Codex => &[".codex/skills", ".agents/skills"],
        SkillFamily::OpenCode => &[
            ".config/opencode/skill",
            ".config/opencode/skills",
            ".claude/skills",
        ],
        SkillFamily::Generic => &[".agents/skills"],
    };
    let project: &[&str] = match family {
        SkillFamily::Claude => &[".claude/skills"],
        SkillFamily::Codex => &[".codex/skills", ".agents/skills"],
        SkillFamily::OpenCode => &[".opencode/skill", ".opencode/skills", ".claude/skills"],
        SkillFamily::Generic => &[".agents/skills"],
    };
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.extend(user.iter().map(|rel| (home.join(rel), "user")));
    }
    if let Some(cwd) = cwd {
        dirs.extend(project.iter().map(|rel| (cwd.join(rel), "project")));
    }
    dirs
}

/// The YAML frontmatter fields KingsCode reads, as plain `key: value` lines.
pub fn parse_frontmatter(text: &str) -> Vec<(String, String)> {
    let mut lines = text.lines();
    match lines.next() {
        Some(first) if first.trim() == "---" => {}
        _ => return Vec::new(),
    }
    let mut fields = Vec::new();
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .trim()
            .to_string();
        fields.push((key.trim().to_string(), value));
    }
    fields
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
}

/// Reads every `<dir>/<skill>/SKILL.md`. Earlier folders win when two define the same name.
pub fn scan_skills(dirs: &[(PathBuf, &'static str)]) -> Vec<AgentSkill> {
    let mut skills: Vec<AgentSkill> = Vec::new();
    for (dir, scope) in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut folders: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        folders.sort();
        for folder in folders.into_iter().take(MAX_SKILLS_PER_DIR) {
            let file = folder.join("SKILL.md");
            let Ok(meta) = std::fs::metadata(&file) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_SKILL_FILE_BYTES {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let fields = parse_frontmatter(&text);
            let folder_name = match folder.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => continue,
            };
            let name = match field(&fields, "name") {
                Some(name) => name.to_string(),
                None => folder_name,
            };
            if skills.iter().any(|skill| skill.name == name) {
                continue;
            }
            skills.push(AgentSkill {
                description: field(&fields, "description").map(str::to_string),
                path: file.display().to_string(),
                scope: (*scope).to_string(),
                disable_model_invocation: field(&fields, "disable-model-invocation")
                    == Some("true"),
                user_invocable: field(&fields, "user-invocable") != Some("false"),
                name,
            });
        }
    }
    skills
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_skill_frontmatter_and_dedupes_by_name() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let user = dir.path().join("user");
        let project = dir.path().join("project");
        let _ = std::fs::create_dir_all(user.join("pdf"));
        let _ = std::fs::create_dir_all(project.join("pdf"));
        let _ = std::fs::create_dir_all(project.join("deploy"));
        let _ = std::fs::write(
            user.join("pdf/SKILL.md"),
            "---\nname: pdf\ndescription: \"Work with PDFs\"\nmetadata:\n  nested: x\n---\nBody",
        );
        let _ = std::fs::write(project.join("pdf/SKILL.md"), "---\nname: pdf\n---\n");
        let _ = std::fs::write(
            project.join("deploy/SKILL.md"),
            "---\ndescription: Ship it\ndisable-model-invocation: true\n---\n",
        );
        let skills = scan_skills(&[(user, "user"), (project, "project")]);
        assert_eq!(skills.len(), 2);
        let pdf = skills.iter().find(|s| s.name == "pdf");
        assert_eq!(pdf.map(|s| s.scope.as_str()), Some("user"));
        assert_eq!(
            pdf.and_then(|s| s.description.as_deref()),
            Some("Work with PDFs")
        );
        let deploy = skills.iter().find(|s| s.name == "deploy");
        assert_eq!(deploy.map(|s| s.disable_model_invocation), Some(true));
        assert_eq!(parse_frontmatter("no frontmatter"), Vec::new());
    }
}
