//! `workspace.app_icon`: converts a native macOS app's `.icns` icon to a cached PNG the UI can
//! load through `attachment.create_asset_url`. Other platforms have no `.app` bundles, so they
//! report no icon.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kingscode_protocol::{WorkspaceAppIconParams, WorkspaceAppIconResult};
use tokio::process::Command;

/// Edge length of the cached PNG; the UI shows icons at up to 32px on 2x screens.
const ICON_SIZE_PX: &str = "128";

/// The `.app` bundle the params name, if it exists.
async fn resolve_app_bundle(params: &WorkspaceAppIconParams) -> Option<PathBuf> {
    let non_empty = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    if let Some(path) = non_empty(&params.app_path) {
        let path = PathBuf::from(path);
        return is_app_bundle(&path).then_some(path);
    }
    if let Some(app_id) = non_empty(&params.app_id) {
        // Only bundle-id characters, so the Spotlight query cannot be broken out of.
        if !app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return None;
        }
        let query = format!("kMDItemCFBundleIdentifier == '{app_id}'");
        let Some(output) = run_with_timeout(Command::new("mdfind").arg(query)).await else {
            return None;
        };
        return output
            .lines()
            .map(PathBuf::from)
            .find(|path| is_app_bundle(path));
    }
    let Some(name) = non_empty(&params.display_name) else {
        return None;
    };
    if name.contains('/') || name.contains("..") {
        return None;
    }
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
        PathBuf::from("/Applications/Utilities"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    roots
        .into_iter()
        .map(|root| root.join(format!("{name}.app")))
        .find(|path| is_app_bundle(path))
}

fn is_app_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "app") && path.join("Contents").is_dir()
}

async fn run_with_timeout(command: &mut Command) -> Option<String> {
    let output = command.kill_on_drop(true).output();
    match tokio::time::timeout(Duration::from_secs(10), output).await {
        Ok(Ok(out)) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into()),
        _ => None,
    }
}

/// The bundle's `.icns` file: `CFBundleIconFile` from Info.plist, with or without extension.
async fn icon_file(bundle: &Path) -> Option<PathBuf> {
    let plist = bundle.join("Contents/Info");
    let name = run_with_timeout(
        Command::new("defaults")
            .arg("read")
            .arg(&plist)
            .arg("CFBundleIconFile"),
    )
    .await;
    let resources = bundle.join("Contents/Resources");
    if let Some(name) = name.map(|text| text.trim().to_string())
        && !name.is_empty()
    {
        let file = if name.ends_with(".icns") {
            name
        } else {
            format!("{name}.icns")
        };
        let path = resources.join(file);
        if path.is_file() {
            return Some(path);
        }
    }
    // Apps that only ship an asset catalog often still include AppIcon.icns.
    let fallback = resources.join("AppIcon.icns");
    fallback.is_file().then_some(fallback)
}

/// A file name for the cached PNG, stable per icon file and its modification time.
pub fn cached_icon_name(icon: &Path, modified_secs: u64) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    icon.hash(&mut hasher);
    modified_secs.hash(&mut hasher);
    format!("app-icon-{:016x}.png", hasher.finish())
}

/// Finds the app, converts its icon with `sips` into `<data_dir>/app-icons`, and returns where.
pub async fn app_icon(data_dir: &Path, params: &WorkspaceAppIconParams) -> WorkspaceAppIconResult {
    let none = WorkspaceAppIconResult {
        cwd: None,
        path: None,
    };
    if !cfg!(target_os = "macos") {
        return none;
    }
    let Some(bundle) = resolve_app_bundle(params).await else {
        return none;
    };
    let Some(icon) = icon_file(&bundle).await else {
        return none;
    };
    let modified_secs = match std::fs::metadata(&icon)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
    {
        Some(elapsed) => elapsed.as_secs(),
        None => 0,
    };
    let cache_dir = data_dir.join("app-icons");
    let name = cached_icon_name(&icon, modified_secs);
    let target = cache_dir.join(&name);
    if !target.is_file() {
        if std::fs::create_dir_all(&cache_dir).is_err() {
            return none;
        }
        let converted = run_with_timeout(
            Command::new("sips")
                .args(["-s", "format", "png", "-Z", ICON_SIZE_PX])
                .arg(&icon)
                .arg("--out")
                .arg(&target),
        )
        .await;
        if converted.is_none() || !target.is_file() {
            return none;
        }
    }
    WorkspaceAppIconResult {
        cwd: Some(cache_dir.to_string_lossy().into_owned()),
        path: Some(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_name_changes_with_the_icon_and_its_revision() {
        let icon = Path::new("/Applications/Safari.app/Contents/Resources/AppIcon.icns");
        let first = cached_icon_name(icon, 1);
        assert!(first.starts_with("app-icon-") && first.ends_with(".png"));
        assert_eq!(first, cached_icon_name(icon, 1));
        assert_ne!(first, cached_icon_name(icon, 2));
    }

    #[test]
    fn only_app_bundles_count() {
        assert!(!is_app_bundle(Path::new("/tmp/not-an-app")));
        assert!(!is_app_bundle(Path::new("/tmp/Missing.app")));
    }

    #[tokio::test]
    async fn rejects_names_that_escape_the_applications_folders() {
        let params = WorkspaceAppIconParams {
            app_path: None,
            app_id: None,
            display_name: Some("../../etc/passwd".to_string()),
        };
        assert_eq!(resolve_app_bundle(&params).await, None);
        let injected = WorkspaceAppIconParams {
            app_path: None,
            app_id: Some("x' || kMDItemFSName == '*".to_string()),
            display_name: None,
        };
        assert_eq!(resolve_app_bundle(&injected).await, None);
    }
}
