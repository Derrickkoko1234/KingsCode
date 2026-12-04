//! Keeps the app's logs on disk.
//!
//! An app opened from Finder or the Dock has nowhere to send stderr, so without this every
//! warning and error the daemon logs is lost, including the ones that explain a hang. Logs go to
//! `<data dir>/logs/kingscode-YYYY-MM-DD.log` (UTC dates), one file per day, kept for
//! [`KEEP_DAYS`] days and capped at [`MAX_FILE_BYTES`] each.
//!
//! The tracing subscriber is installed before the data directory is known, so [`FileLogWriter`]
//! drops lines until [`init`] points it at a directory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use tracing_subscriber::fmt::MakeWriter;

/// Daily files older than this many days are deleted at startup.
const KEEP_DAYS: i64 = 7;
/// A day's file stops growing past this size, so a logging loop cannot fill the disk.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
const FILE_PREFIX: &str = "kingscode-";
const FILE_SUFFIX: &str = ".log";

struct DailyFile {
    dir: PathBuf,
    day: String,
    file: File,
    bytes: u64,
    capped: bool,
}

static SINK: Mutex<Option<DailyFile>> = Mutex::new(None);

/// Starts writing logs under `log_dir` and deletes daily files older than [`KEEP_DAYS`].
/// Failures are reported on stderr only; the app works without a log file.
pub fn init(log_dir: &Path) {
    if let Err(err) = fs::create_dir_all(log_dir) {
        eprintln!(
            "KingsCode: could not create log dir {}: {err}",
            log_dir.display()
        );
        return;
    }
    let today_days = days_since_epoch();
    prune_old_files(log_dir, &date_string(today_days - KEEP_DAYS));
    match open_day(log_dir, &date_string(today_days)) {
        Ok(daily) => *SINK.lock() = Some(daily),
        Err(err) => eprintln!("KingsCode: could not open log file: {err}"),
    }
}

fn open_day(dir: &Path, day: &str) -> io::Result<DailyFile> {
    let path = dir.join(format!("{FILE_PREFIX}{day}{FILE_SUFFIX}"));
    let file = match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => file,
        Err(err) => return Err(err),
    };
    let bytes = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(_) => 0,
    };
    Ok(DailyFile {
        dir: dir.to_path_buf(),
        day: day.to_string(),
        file,
        bytes,
        capped: false,
    })
}

/// Deletes `kingscode-YYYY-MM-DD.log` files dated before `cutoff_day` (`YYYY-MM-DD`).
fn prune_old_files(dir: &Path, cutoff_day: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(day) = name
            .strip_prefix(FILE_PREFIX)
            .and_then(|rest| rest.strip_suffix(FILE_SUFFIX))
        else {
            continue;
        };
        if day.len() == cutoff_day.len() && day < cutoff_day {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn write_line(buf: &[u8]) {
    let mut guard = SINK.lock();
    let Some(daily) = guard.as_mut() else {
        return;
    };
    let today = date_string(days_since_epoch());
    if today != daily.day {
        match open_day(&daily.dir.clone(), &today) {
            Ok(next) => *daily = next,
            Err(_) => return,
        }
    }
    if daily.capped {
        return;
    }
    if daily.bytes + buf.len() as u64 > MAX_FILE_BYTES {
        daily.capped = true;
        let _ = daily
            .file
            .write_all(b"--- log file size limit reached; further lines today are dropped ---\n");
        return;
    }
    if daily.file.write_all(buf).is_ok() {
        daily.bytes += buf.len() as u64;
    }
}

/// `MakeWriter` for the file layer of the tracing subscriber.
#[derive(Clone, Copy, Default)]
pub struct FileLogMakeWriter;

impl<'a> MakeWriter<'a> for FileLogMakeWriter {
    type Writer = FileLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        FileLogWriter
    }
}

/// Writes one formatted event to today's log file (or nowhere before [`init`]).
pub struct FileLogWriter;

impl Write for FileLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write_line(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn days_since_epoch() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (elapsed.as_secs() / 86_400) as i64,
        Err(_) => 0,
    }
}

/// `YYYY-MM-DD` for a count of days since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn date_string(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dates_from_epoch_days() {
        assert_eq!(date_string(0), "1970-01-01");
        assert_eq!(date_string(59), "1970-03-01");
        assert_eq!(date_string(11_016), "2000-02-29");
        assert_eq!(date_string(20_789), "2026-12-02");
    }

    #[test]
    fn prunes_only_old_log_files() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        for name in [
            "kingscode-2026-11-20.log",
            "kingscode-2026-11-27.log",
            "kingscode-2026-12-03.log",
            "notes.txt",
        ] {
            if fs::write(dir.path().join(name), b"x").is_err() {
                panic!("write {name}");
            }
        }
        prune_old_files(dir.path(), "2026-11-27");
        let mut left: Vec<String> = match fs::read_dir(dir.path()) {
            Ok(entries) => entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
                .collect(),
            Err(_) => panic!("read_dir"),
        };
        left.sort();
        assert_eq!(
            left,
            vec![
                "kingscode-2026-11-27.log".to_string(),
                "kingscode-2026-12-03.log".to_string(),
                "notes.txt".to_string(),
            ]
        );
    }
}
