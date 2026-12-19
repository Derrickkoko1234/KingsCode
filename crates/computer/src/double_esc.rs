//! Passive double-Escape detector for instantly stopping computer use without swallowing normal
//! Escape key presses in any application.
//!
//! Only real physical Escape presses are counted (agent-injected synthetic presses and keyboard
//! auto-repeat are filtered out by each platform backend).

use std::sync::Arc;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::time::{Duration, Instant};

use crate::backend;

/// Maximum interval between two physical Escape presses to trigger a stop.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) const DOUBLE_ESC_WINDOW: Duration = Duration::from_millis(400);

/// Pure timing state machine for detecting two physical Escape presses within
/// [`DOUBLE_ESC_WINDOW`].
#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Debug, Default)]
pub(crate) struct DoubleEscDetector {
    last_press: Option<Instant>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl DoubleEscDetector {
    /// Records a physical, non-autorepeat Escape key-down event at `now`.
    /// Returns `true` when this press completes a double-tap and resets the detector so a rapid
    /// third press does not fire a second trigger.
    pub(crate) fn record_escape_press(&mut self, now: Instant) -> bool {
        if let Some(previous) = self.last_press
            && now.saturating_duration_since(previous) <= DOUBLE_ESC_WINDOW
        {
            self.last_press = None;
            return true;
        }
        self.last_press = Some(now);
        false
    }

    /// Resets any pending single Escape press (e.g. when another key was pressed in between).
    pub(crate) fn reset(&mut self) {
        self.last_press = None;
    }
}

/// Active handle for the passive double-Escape monitor. Dropping it stops monitoring immediately.
pub struct DoubleEscGuard {
    _inner: backend::DoubleEscHandle,
}

/// Starts passively watching for two rapid physical Escape key presses (within 400ms) and invokes
/// `on_trigger` when detected.
///
/// Returns `None` on platforms without passive hardware-key monitoring (Linux) or when the OS
/// refuses the listener. Never blocks or swallows normal Escape presses.
pub fn start_double_esc_monitor(
    on_trigger: Arc<dyn Fn() + Send + Sync>,
) -> Option<DoubleEscGuard> {
    backend::start_double_esc_monitor(on_trigger).map(|inner| DoubleEscGuard { _inner: inner })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_presses_within_window_trigger_once_and_reset() {
        let mut detector = DoubleEscDetector::default();
        let start = Instant::now();
        assert!(!detector.record_escape_press(start));
        assert!(detector.record_escape_press(start + Duration::from_millis(200)));
        // A third press right after does not fire again on its own.
        assert!(!detector.record_escape_press(start + Duration::from_millis(300)));
        // A fourth press within the window of the third triggers again.
        assert!(detector.record_escape_press(start + Duration::from_millis(500)));
    }

    #[test]
    fn presses_outside_window_do_not_trigger() {
        let mut detector = DoubleEscDetector::default();
        let start = Instant::now();
        assert!(!detector.record_escape_press(start));
        assert!(!detector.record_escape_press(start + DOUBLE_ESC_WINDOW + Duration::from_millis(1)));
    }

    #[test]
    fn another_key_between_escapes_resets_detector() {
        let mut detector = DoubleEscDetector::default();
        let start = Instant::now();
        assert!(!detector.record_escape_press(start));
        detector.reset();
        assert!(!detector.record_escape_press(start + Duration::from_millis(100)));
    }
}
