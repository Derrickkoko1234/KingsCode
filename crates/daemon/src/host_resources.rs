//! `system.host_resources`: machine-wide CPU, memory and disk usage for the sidebar meters.
//!
//! CPU usage is a delta between two refreshes, so one [`System`] lives for the daemon's lifetime
//! and each call measures the time since the previous one. Only the very first call waits
//! [`MINIMUM_CPU_UPDATE_INTERVAL`] to take a baseline; after that a sample costs a few syscalls.

use std::path::Path;
use std::sync::LazyLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use kingscode_protocol::{SystemHostDiskUsage, SystemHostResourcesResult};
use parking_lot::Mutex;
use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, System};

struct CpuSampler {
    system: System,
    last_refresh: Option<Instant>,
    last_utilization: Option<f64>,
}

static SAMPLER: LazyLock<Mutex<CpuSampler>> = LazyLock::new(|| {
    Mutex::new(CpuSampler {
        system: System::new(),
        last_refresh: None,
        last_utilization: None,
    })
});

/// Takes a sample. Blocking: call it from `spawn_blocking`.
pub fn sample(data_dir: &Path) -> SystemHostResourcesResult {
    let mut sampler = SAMPLER.lock();
    let cpu_utilization = refresh_cpu(&mut sampler);
    sampler.system.refresh_memory();
    let available_memory_bytes = sampler.system.available_memory();
    let total_memory_bytes = sampler.system.total_memory();
    drop(sampler);

    SystemHostResourcesResult {
        sampled_at_ms: now_ms(),
        cpu_utilization,
        cpu_count: cpu_count(),
        available_memory_bytes,
        total_memory_bytes,
        disk: disk_usage(data_dir),
    }
}

fn refresh_cpu(sampler: &mut CpuSampler) -> Option<f64> {
    match sampler.last_refresh {
        // Two refreshes closer than the minimum interval give a meaningless delta.
        Some(at) if at.elapsed() < MINIMUM_CPU_UPDATE_INTERVAL => {
            return sampler.last_utilization;
        }
        Some(_) => {}
        None => {
            sampler.system.refresh_cpu_usage();
            std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        }
    }
    sampler.system.refresh_cpu_usage();
    sampler.last_refresh = Some(Instant::now());
    let utilization = cpu_fraction(sampler.system.global_cpu_usage());
    sampler.last_utilization = utilization;
    utilization
}

/// sysinfo reports a percentage; the wire format is a 0 to 1 fraction.
fn cpu_fraction(percent: f32) -> Option<f64> {
    if !percent.is_finite() {
        return None;
    }
    Some((f64::from(percent) / 100.0).clamp(0.0, 1.0))
}

fn cpu_count() -> u32 {
    match std::thread::available_parallelism() {
        Ok(count) => match u32::try_from(count.get()) {
            Ok(count) => count,
            Err(_) => u32::MAX,
        },
        Err(_) => 0,
    }
}

fn disk_usage(path: &Path) -> Option<SystemHostDiskUsage> {
    // Windows reports the volume of a path that does not exist, so check it first.
    if !path.exists() {
        return None;
    }
    let stats = match fs4::statvfs(path) {
        Ok(stats) => stats,
        Err(_) => return None,
    };
    let total_bytes = stats.total_space();
    if total_bytes == 0 {
        return None;
    }
    Some(SystemHostDiskUsage {
        available_bytes: stats.available_space().min(total_bytes),
        total_bytes,
    })
}

fn now_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => match u64::try_from(elapsed.as_millis()) {
            Ok(ms) => ms,
            Err(_) => u64::MAX,
        },
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_fraction_converts_and_clamps() {
        assert_eq!(cpu_fraction(50.0), Some(0.5));
        assert_eq!(cpu_fraction(120.0), Some(1.0));
        assert_eq!(cpu_fraction(-1.0), Some(0.0));
        assert_eq!(cpu_fraction(f32::NAN), None);
    }

    #[test]
    fn sample_reports_memory_and_the_data_dir_volume() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir: {err}"),
        };
        let first = sample(dir.path());
        assert!(first.total_memory_bytes > 0);
        assert!(first.available_memory_bytes <= first.total_memory_bytes);
        assert!(first.cpu_count > 0);
        let Some(disk) = first.disk else {
            panic!("the temp dir's volume should be readable");
        };
        assert!(disk.available_bytes <= disk.total_bytes);
        // The first call takes a baseline, so CPU usage is already known.
        let Some(cpu) = first.cpu_utilization else {
            panic!("the first sample should include CPU usage");
        };
        assert!((0.0..=1.0).contains(&cpu));
    }

    #[test]
    fn disk_usage_is_none_for_a_missing_path() {
        assert_eq!(
            disk_usage(Path::new("/definitely/not/a/real/kingscode/path")),
            None
        );
    }
}
