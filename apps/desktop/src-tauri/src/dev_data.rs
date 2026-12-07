//! Keeps development builds (`pnpm tauri dev`) off the installed app's data.
//!
//! Debug builds run under a separate bundle identifier, so they get their own app data
//! directory (database, blobs, daemon lock, settings) and their own single-instance slot.
//! Migrations under development therefore never touch the database the installed KingsCode
//! uses. On the first dev launch, the installed app's database is snapshotted into the dev
//! directory so the same projects and threads show up. Delete the dev directory to re-seed.

use std::fs;
use std::path::Path;

use kingscode_core::CoreDb;
use kingscode_core::db::DB_FILENAME;

const DEV_IDENTIFIER_SUFFIX: &str = ".dev";
const DEV_PRODUCT_NAME: &str = "KingsCode Dev";

/// Loose files copied alongside the database when seeding. Everything else is either
/// regenerated at runtime or owned by the running instance (locks, caches, diagnostics).
const SEED_FILES: &[&str] = &["keybindings.json"];
/// Directories whose contents are referenced by database rows and must travel with it.
const SEED_DIRS: &[&str] = &["blobs"];

/// Switches the Tauri config to the dev identity. Returns the release identifier.
pub fn apply_dev_identity(config: &mut tauri::Config) -> String {
    let release_identifier = config.identifier.clone();
    if !release_identifier.ends_with(DEV_IDENTIFIER_SUFFIX) {
        config.identifier = format!("{release_identifier}{DEV_IDENTIFIER_SUFFIX}");
    }
    config.product_name = Some(DEV_PRODUCT_NAME.to_string());
    release_identifier
}

pub fn window_title() -> &'static str {
    DEV_PRODUCT_NAME
}

/// Seeds `dev_data_dir` from the installed app's data directory if it has no database yet.
/// Failures are logged and the dev build starts with a fresh database instead.
pub fn seed_from_release(
    runtime: &tokio::runtime::Handle,
    dev_data_dir: &Path,
    release_identifier: &str,
) {
    tracing::info!(dir = %dev_data_dir.display(), "KingsCode dev build using separate data directory");

    let dev_db = dev_data_dir.join(DB_FILENAME);
    if dev_db.exists() {
        return;
    }
    let release_dir = match dev_data_dir.parent() {
        Some(parent) => parent.join(release_identifier),
        None => return,
    };
    if release_dir == dev_data_dir {
        return;
    }
    let release_db = release_dir.join(DB_FILENAME);
    if !release_db.exists() {
        tracing::info!("No installed KingsCode database found; dev build starts empty");
        return;
    }
    if let Err(err) = fs::create_dir_all(dev_data_dir) {
        tracing::warn!(error = %err, "Could not create dev data directory; skipping seed");
        return;
    }

    for name in SEED_DIRS {
        let src = release_dir.join(name);
        if src.is_dir()
            && let Err(err) = copy_dir_recursive(&src, &dev_data_dir.join(name))
        {
            tracing::warn!(dir = name, error = %err, "Could not copy directory into dev data");
        }
    }
    for name in SEED_FILES {
        let src = release_dir.join(name);
        if src.is_file()
            && let Err(err) = fs::copy(&src, dev_data_dir.join(name))
        {
            tracing::warn!(file = name, error = %err, "Could not copy file into dev data");
        }
    }

    // Database last: its presence marks the dev directory as seeded.
    match runtime.block_on(CoreDb::seed_development_database(&release_db, dev_data_dir)) {
        Ok(()) => tracing::info!(
            from = %release_db.display(),
            "Seeded dev database from installed KingsCode"
        ),
        Err(err) => tracing::warn!(
            error = %err,
            "Could not snapshot installed KingsCode database; dev build starts empty"
        ),
    }
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    if let Err(err) = fs::create_dir_all(dest) {
        return Err(err);
    }
    let entries = match fs::read_dir(src) {
        Ok(entries) => entries,
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => return Err(err),
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) => return Err(err),
        };
        let target = dest.join(entry.file_name());
        let result = if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target).map(|_| ())
        } else {
            Ok(())
        };
        if let Err(err) = result {
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_identity_appends_suffix_once() {
        let mut config = tauri::Config {
            identifier: "com.kingscode.app".to_string(),
            ..Default::default()
        };
        assert_eq!(apply_dev_identity(&mut config), "com.kingscode.app");
        assert_eq!(config.identifier, "com.kingscode.app.dev");
        assert_eq!(config.product_name.as_deref(), Some(DEV_PRODUCT_NAME));

        apply_dev_identity(&mut config);
        assert_eq!(config.identifier, "com.kingscode.app.dev");
    }
}
