//! Discovers local SSH host suggestions and resolves them through OpenSSH.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use glob::{MatchOptions, Pattern};
use tokio::process::Command;

use crate::process::{COMMAND_TIMEOUT, checked, run};
use crate::{DiscoveredHost, HostSource, SshError, SshTarget};

const MAX_CONFIG_FILES_DEEP: usize = 16;
const RESOLVE_ACTION: &str = "resolve SSH host configuration";

enum ConfigLine {
    Host(Vec<HostPattern>),
    Match { is_unconditional: bool },
    Include(Vec<ConfigLine>),
    Hostname(String),
    Username(String),
    Port(u16),
}

struct HostPattern {
    pattern: Pattern,
    is_negated: bool,
    is_literal: bool,
}

#[derive(Default)]
struct ConfigHints<'a> {
    hostname: Option<&'a str>,
    username: Option<&'a str>,
    port: Option<u16>,
}

/// Returns literal host suggestions from `~/.ssh/config` and `~/.ssh/known_hosts`.
/// Unreadable files are skipped, and configuration aliases take precedence.
pub fn discover_hosts(home: &Path) -> Vec<DiscoveredHost> {
    let ssh_dir = home.join(".ssh");
    let mut aliases = Vec::new();
    let config = read_config(&ssh_dir.join("config"), home, &mut Vec::new(), &mut aliases);
    let mut config_aliases = HashSet::new();
    let mut hosts = Vec::new();

    for alias in aliases {
        let normalized_alias = alias.to_ascii_lowercase();
        if config_aliases.contains(&normalized_alias) {
            continue;
        }
        let mut hints = ConfigHints::default();
        if !match_config(&config, &alias, &mut hints) {
            continue;
        }
        config_aliases.insert(normalized_alias);
        let hostname = match hints.hostname {
            Some(hostname) if !hostname.contains('%') => hostname.to_owned(),
            _ => alias.clone(),
        };
        hosts.push(DiscoveredHost {
            target: SshTarget {
                alias,
                hostname,
                username: hints.username.map(str::to_owned),
                port: hints.port,
            },
            source: HostSource::SshConfig,
        });
    }

    if let Some(known_hosts) = read_regular_file(&ssh_dir.join("known_hosts")) {
        let mut seen_known_hosts = HashSet::new();
        for target in known_hosts.lines().flat_map(parse_known_hosts_line) {
            let alias = target.alias.to_ascii_lowercase();
            let port = match target.port {
                Some(port) => port,
                None => 22,
            };
            if !config_aliases.contains(&alias) && seen_known_hosts.insert((alias, port)) {
                hosts.push(DiscoveredHost {
                    target,
                    source: HostSource::KnownHosts,
                });
            }
        }
    }
    hosts
}

/// Checks that an alias can be passed as a bare SSH destination. Shell metacharacters
/// are excluded because OpenSSH can expand the destination in local command templates.
pub(crate) fn validate_alias(alias: &str) -> Result<(), SshError> {
    if alias.is_empty()
        || alias.starts_with('-')
        || !alias
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
    {
        return Err(SshError::InvalidAlias);
    }
    Ok(())
}

/// Resolves a bare SSH alias using the configured OpenSSH executable and its default files.
/// Returns an error if the alias is invalid or OpenSSH fails to report a complete target.
pub async fn resolve_host(ssh_program: &Path, alias: &str) -> Result<SshTarget, SshError> {
    let output = match resolve_config(ssh_program, None, alias, None, None).await {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    parse_resolved_host(alias, &output)
}

/// Returns the effective OpenSSH configuration for a destination, including CLI overrides.
pub(crate) async fn resolve_config(
    ssh_program: &Path,
    ssh_config_file: Option<&Path>,
    alias: &str,
    username: Option<&str>,
    port: Option<u16>,
) -> Result<Vec<u8>, SshError> {
    if let Err(error) = validate_alias(alias) {
        return Err(error);
    }
    let mut command = Command::new(ssh_program);
    command.arg("-G");
    if let Some(ssh_config_file) = ssh_config_file {
        command.arg("-F").arg(ssh_config_file);
    }
    if let Some(port) = port {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(username) = username {
        command.arg("-l").arg(username);
    }
    command.arg("--").arg(alias);
    let output = match run(command, RESOLVE_ACTION, COMMAND_TIMEOUT, None).await {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    let output = match checked(output, RESOLVE_ACTION) {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    Ok(output.stdout)
}

/// Accepts new keys automatically only when OpenSSH would otherwise ask for confirmation.
pub(crate) fn should_accept_new_host_key(output: &[u8]) -> bool {
    let output = match std::str::from_utf8(output) {
        Ok(output) => output,
        Err(_) => return false,
    };
    for line in output.lines() {
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if key == "stricthostkeychecking" {
            return value.trim().eq_ignore_ascii_case("ask");
        }
    }
    false
}

fn read_regular_file(path: &Path) -> Option<String> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => fs::read_to_string(path).ok(),
        _ => None,
    }
}

/// Loads includes in directive order. The canonical ancestor paths catch symlink cycles
/// while still allowing the same file to be included under separate host blocks.
fn read_config(
    path: &Path,
    home: &Path,
    ancestors: &mut Vec<PathBuf>,
    aliases: &mut Vec<String>,
) -> Vec<ConfigLine> {
    if ancestors.len() >= MAX_CONFIG_FILES_DEEP {
        return Vec::new();
    }
    let canonical_path = match path.canonicalize() {
        Ok(path) if !ancestors.contains(&path) => path,
        _ => return Vec::new(),
    };
    let Some(contents) = read_regular_file(&canonical_path) else {
        return Vec::new();
    };
    ancestors.push(canonical_path);
    let mut config = Vec::new();
    for line in contents.lines() {
        let line = line.trim_start();
        let Some((keyword, arguments)) =
            line.split_once(|character: char| character.is_ascii_whitespace() || character == '=')
        else {
            continue;
        };
        let arguments = arguments.trim_start();
        let arguments = match arguments.strip_prefix('=') {
            Some(arguments) => arguments,
            None => arguments,
        };
        let keyword = keyword.to_ascii_lowercase();
        if !matches!(
            keyword.as_str(),
            "host" | "match" | "include" | "hostname" | "user" | "port"
        ) {
            continue;
        }
        let Some(words) = shlex::split(arguments) else {
            continue;
        };
        match (keyword.as_str(), words.as_slice()) {
            ("host", patterns) => {
                let patterns = patterns.iter().filter_map(|selector| {
                    let pattern = parse_host_pattern(selector);
                    if let Some(pattern) = &pattern
                        && pattern.is_literal
                        && validate_alias(selector).is_ok()
                    {
                        aliases.push(selector.clone());
                    }
                    pattern
                }).collect();
                config.push(ConfigLine::Host(patterns));
            }
            ("match", conditions) => config.push(ConfigLine::Match {
                is_unconditional: matches!(conditions, [condition] if condition.eq_ignore_ascii_case("all")),
            }),
            ("include", patterns) => {
                for path in patterns.iter().flat_map(|pattern| expand_include(pattern, home)) {
                    let included = read_config(&path, home, ancestors, aliases);
                    if !included.is_empty() {
                        config.push(ConfigLine::Include(included));
                    }
                }
            }
            ("hostname", [hostname]) if is_single_value(hostname) => {
                config.push(ConfigLine::Hostname(hostname.clone()));
            }
            ("user", [username]) if is_single_value(username) => {
                config.push(ConfigLine::Username(username.clone()));
            }
            ("port", [port]) => {
                if let Some(port) = parse_port(port) {
                    config.push(ConfigLine::Port(port));
                }
            }
            _ => {}
        }
    }
    ancestors.pop();
    config
}

/// Expands OpenSSH-style path globs without treating consecutive stars as recursive globs.
fn expand_include(pattern: &str, home: &Path) -> Vec<PathBuf> {
    let pattern_path = Path::new(pattern);
    let expanded = if pattern_path.is_absolute() {
        collapse_stars(pattern)
    } else {
        let (base, relative) = if let Some(relative) = pattern.strip_prefix("~/") {
            (home.to_path_buf(), relative)
        } else if pattern.starts_with('~') {
            return Vec::new();
        } else {
            (home.join(".ssh"), pattern)
        };
        let Some(base) = base.to_str() else {
            return Vec::new();
        };
        format!("{}/{}", Pattern::escape(base), collapse_stars(relative))
    };
    let options = MatchOptions {
        require_literal_leading_dot: true,
        ..MatchOptions::new()
    };
    match glob::glob_with(&expanded, options) {
        Ok(paths) => paths.filter_map(Result::ok).collect(),
        Err(_) => Vec::new(),
    }
}

fn collapse_stars(pattern: &str) -> String {
    let mut collapsed = String::with_capacity(pattern.len());
    for character in pattern.chars() {
        if character != '*' || !collapsed.ends_with('*') {
            collapsed.push(character);
        }
    }
    collapsed
}

fn parse_host_pattern(selector: &str) -> Option<HostPattern> {
    let (pattern, is_negated) = match selector.strip_prefix('!') {
        Some(pattern) => (pattern, true),
        None => (selector, false),
    };
    // OpenSSH Host patterns only give special meaning to '*' and '?'.
    let glob_pattern = collapse_stars(pattern).replace('[', "[[]");
    Pattern::new(&glob_pattern)
        .ok()
        .map(|compiled| HostPattern {
            pattern: compiled,
            is_negated,
            is_literal: !is_negated && !pattern.contains(['*', '?']),
        })
}

/// Applies the first matching value for each hint. Returns whether an active `Host`
/// line explicitly names this alias. The caller's active block resumes after an include.
fn match_config<'a>(config: &'a [ConfigLine], alias: &str, hints: &mut ConfigHints<'a>) -> bool {
    let mut is_active = true;
    let mut declares_alias = false;
    let options = MatchOptions {
        case_sensitive: false,
        ..MatchOptions::new()
    };
    for line in config {
        match line {
            ConfigLine::Host(patterns) => {
                is_active = false;
                let mut matches_literal = false;
                for pattern in patterns {
                    if !pattern.pattern.matches_with(alias, options) {
                        continue;
                    }
                    if pattern.is_negated {
                        is_active = false;
                        break;
                    }
                    is_active = true;
                    matches_literal |= pattern.is_literal;
                }
                declares_alias |= is_active && matches_literal;
            }
            ConfigLine::Match { is_unconditional } => is_active = *is_unconditional,
            ConfigLine::Include(included) if is_active => {
                declares_alias |= match_config(included, alias, hints);
            }
            ConfigLine::Hostname(hostname) if is_active => {
                hints.hostname.get_or_insert(hostname);
            }
            ConfigLine::Username(username) if is_active => {
                hints.username.get_or_insert(username);
            }
            ConfigLine::Port(port) if is_active => {
                hints.port.get_or_insert(*port);
            }
            _ => {}
        }
    }
    declares_alias
}

fn parse_known_hosts_line(line: &str) -> impl Iterator<Item = SshTarget> + '_ {
    let mut fields = line.split_whitespace();
    let hosts = match (fields.next(), fields.next(), fields.next()) {
        (Some(hosts), Some(_), Some(_)) if !hosts.starts_with(['#', '@', '|']) => hosts,
        _ => "",
    };
    hosts.split(',').filter_map(|entry| {
        let (hostname, port) = if let Some(bracketed) = entry.strip_prefix('[') {
            let Some((hostname, port)) = bracketed.split_once("]:") else {
                return None;
            };
            let Some(port) = parse_port(port) else {
                return None;
            };
            (hostname, Some(port))
        } else {
            (entry, None)
        };
        if validate_alias(hostname).is_err() {
            return None;
        }
        Some(SshTarget {
            alias: hostname.to_owned(),
            hostname: hostname.to_owned(),
            username: None,
            port,
        })
    })
}

fn is_single_value(value: &str) -> bool {
    !value.is_empty()
        && !value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

fn parse_port(value: &str) -> Option<u16> {
    match value.parse() {
        Ok(port) if port != 0 => Some(port),
        _ => None,
    }
}

/// Parses the destination fields used by the UI from OpenSSH's effective configuration.
pub(crate) fn parse_resolved_host(alias: &str, output: &[u8]) -> Result<SshTarget, SshError> {
    let Ok(output) = std::str::from_utf8(output) else {
        return Err(SshError::InvalidResponse(RESOLVE_ACTION));
    };
    let mut hostname = None;
    let mut username = None;
    let mut port = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim_matches([' ', '\t']);
        match key {
            "hostname" if is_single_value(value) => hostname = Some(value),
            "user" if is_single_value(value) => username = Some(value),
            "port" => port = parse_port(value),
            _ => {}
        }
    }
    match (hostname, username, port) {
        (Some(hostname), Some(username), Some(port)) => Ok(SshTarget {
            alias: alias.to_owned(),
            hostname: hostname.to_owned(),
            username: Some(username.to_owned()),
            port: Some(port),
        }),
        _ => Err(SshError::InvalidResponse(RESOLVE_ACTION)),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn write_file(path: &Path, contents: &str) {
        let Some(parent) = path.parent() else {
            panic!("fixture path has no parent: {}", path.display());
        };
        assert!(fs::create_dir_all(parent).is_ok());
        assert!(fs::write(path, contents).is_ok());
    }

    #[test]
    fn discovers_config_aliases_with_matching_defaults_and_ordered_includes() {
        let Ok(home) = tempfile::tempdir() else {
            panic!("could not create SSH fixture directory");
        };
        let ssh_dir = home.path().join(".ssh");
        let absolute_include = home.path().join("absolute config");
        write_file(
            &ssh_dir.join("config"),
            &format!(
                "Include conf.d/*.conf ~/extra.conf \"{}\"\n\
                 Host Alpha alpha-alt\n\
                   HostName=alpha.example\n\
                   User ignored\n\
                   Include relative.conf\n\
                   Port 2299\n\
                 Host scoped\n\
                   Include relative.conf\n\
                   Port 2300\n\
                 Host * !excluded\n\
                   User fallback\n\
                   Port 22\n\
                 Host excluded\n\
                 Match host excluded\n\
                   User conditional\n",
                absolute_include.display()
            ),
        );
        write_file(
            &ssh_dir.join("conf.d/20-last.conf"),
            "Host a*\n  User later\n",
        );
        write_file(
            &ssh_dir.join("conf.d/10-first.conf"),
            "Host A*\n  User first # inline comment\n  Include nested.conf\n",
        );
        write_file(&ssh_dir.join("nested.conf"), "Port = 2200\n");
        write_file(
            &ssh_dir.join("relative.conf"),
            "Host unrelated\n  HostName unrelated.example\n",
        );
        write_file(&home.path().join("extra.conf"), "hOsT tilde-host\n");
        write_file(
            &absolute_include,
            "Host absolute-host !absolute-host\nHost actual-host\n",
        );

        let hosts = discover_hosts(home.path());
        let aliases: Vec<_> = hosts
            .iter()
            .map(|host| host.target.alias.as_str())
            .collect();
        assert_eq!(
            aliases,
            [
                "tilde-host",
                "actual-host",
                "Alpha",
                "alpha-alt",
                "scoped",
                "excluded"
            ]
        );
        assert_eq!(
            hosts.iter().find(|host| host.target.alias == "Alpha"),
            Some(&DiscoveredHost {
                target: SshTarget {
                    alias: "Alpha".to_owned(),
                    hostname: "alpha.example".to_owned(),
                    username: Some("first".to_owned()),
                    port: Some(2200),
                },
                source: HostSource::SshConfig,
            }),
        );
        assert!(hosts.iter().any(|host| {
            host.target.alias == "excluded"
                && host.target.username.is_none()
                && host.target.port.is_none()
        }));
        assert!(
            hosts
                .iter()
                .any(|host| host.target.alias == "scoped" && host.target.port == Some(2300))
        );
    }

    #[test]
    fn stops_include_cycles_and_excessive_nesting() {
        let Ok(home) = tempfile::tempdir() else {
            panic!("could not create SSH fixture directory");
        };
        let ssh_dir = home.path().join(".ssh");
        write_file(
            &ssh_dir.join("config"),
            "Include cycle level-1\nHost root\n",
        );
        assert!(symlink("config", ssh_dir.join("cycle")).is_ok());
        for level in 1..=MAX_CONFIG_FILES_DEEP {
            write_file(
                &ssh_dir.join(format!("level-{level}")),
                &format!("Include level-{}\nHost depth-{level}\n", level + 1),
            );
        }

        let hosts = discover_hosts(home.path());
        assert_eq!(hosts.len(), MAX_CONFIG_FILES_DEEP);
        assert!(hosts.iter().any(|host| host.target.alias == "root"));
        assert!(
            !hosts
                .iter()
                .any(|host| host.target.alias == format!("depth-{MAX_CONFIG_FILES_DEEP}"))
        );
    }

    #[test]
    fn discovers_known_hosts_by_address_and_port_with_config_precedence() {
        let Ok(home) = tempfile::tempdir() else {
            panic!("could not create SSH fixture directory");
        };
        let ssh_dir = home.path().join(".ssh");
        write_file(
            &ssh_dir.join("config"),
            "Host config\n  HostName config.example\n",
        );
        write_file(
            &ssh_dir.join("known_hosts"),
            "# example entries\n\
             CONFIG,[config]:2222,plain.example,[192.0.2.1]:2222 ssh-ed25519 key\n\
             [2001:db8::1]:2222,2001:db8::2 ssh-ed25519 key\n\
             PLAIN.example,[plain.example]:22,[plain.example]:2223 ssh-rsa key\n\
             |1|salt|hash ssh-ed25519 key\n\
             @revoked revoked.example ssh-ed25519 key\n\
             @cert-authority authority.example ssh-ed25519 key\n\
             !negated,*.example,[broken],[bad]:0,[overflow]:65536 ssh-ed25519 key\n",
        );

        let hosts = discover_hosts(home.path());
        let summaries: Vec<_> = hosts
            .iter()
            .map(|host| (host.target.alias.as_str(), host.target.port, host.source))
            .collect();
        assert_eq!(
            summaries,
            [
                ("config", None, HostSource::SshConfig),
                ("plain.example", None, HostSource::KnownHosts),
                ("192.0.2.1", Some(2222), HostSource::KnownHosts),
                ("2001:db8::1", Some(2222), HostSource::KnownHosts),
                ("2001:db8::2", None, HostSource::KnownHosts),
                ("plain.example", Some(2223), HostSource::KnownHosts),
            ]
        );
    }

    #[test]
    fn validates_bare_destinations() {
        for alias in ["dev-box_1.example", "192.0.2.1", "2001:db8::1"] {
            assert!(validate_alias(alias).is_ok(), "{alias:?}");
        }
        for alias in [
            "",
            "-oProxyCommand",
            "dev box",
            "dev\nbox",
            "dev\u{7f}",
            "dev\u{a0}box",
            "dev;id",
            "dev$(id)",
            "dev`id`",
            "dev|id",
            "dev'box",
            "dev\\box",
            "user@dev",
        ] {
            assert!(
                matches!(validate_alias(alias), Err(SshError::InvalidAlias)),
                "{alias:?}"
            );
        }
    }

    #[test]
    fn parses_complete_ssh_config_output() {
        let resolved = parse_resolved_host(
            "dev",
            b"host dev\nuser deploy\nhostname dev.example\nport 2222\nidentityfile /keys/my key\n",
        );
        assert!(matches!(resolved, Ok(target) if target == SshTarget {
            alias: "dev".to_owned(),
            hostname: "dev.example".to_owned(),
            username: Some("deploy".to_owned()),
            port: Some(2222),
        }));

        let invalid_outputs: &[&[u8]] = &[
            b"user deploy\nport 22\n",
            b"hostname dev.example\nport 22\n",
            b"hostname dev.example\nuser deploy\nport 0\n",
            b"hostname dev.example\nuser deploy\nport 65536\n",
            b"hostname dev example\nuser deploy\nport 22\n",
            b"hostname \xff\nuser deploy\nport 22\n",
        ];
        for output in invalid_outputs {
            assert!(matches!(
                parse_resolved_host("dev", output),
                Err(SshError::InvalidResponse(_))
            ));
        }
    }

    #[test]
    fn parses_effective_host_key_policy() {
        for policy in ["ask", "ASK"] {
            assert!(should_accept_new_host_key(
                format!("stricthostkeychecking {policy}\n").as_bytes()
            ));
        }
        for policy in [
            "yes",
            "true",
            "accept-new",
            "no",
            "false",
            "off",
            "unexpected",
        ] {
            assert!(!should_accept_new_host_key(
                format!("stricthostkeychecking {policy}\n").as_bytes()
            ));
        }
        assert!(!should_accept_new_host_key(b"user deploy\n"));
    }
}
