//! macOS App Nap suppression guard holding an `NSProcessInfo` user-initiated
//! activity assertion while any agent turn is running.

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    use parking_lot::Mutex;

    struct ActivityToken(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    // Apple's `NSProcessInfo endActivity:` accepts any token returned by `beginActivityWithOptions:reason:`
    // across threads as long as synchronized with a mutex.
    unsafe impl Send for ActivityToken {}

    pub struct AppNapGuard {
        token: Mutex<Option<ActivityToken>>,
    }

    impl AppNapGuard {
        pub fn new() -> Self {
            Self {
                token: Mutex::new(None),
            }
        }

        pub fn set_active_turns(&self, active_turns: usize) {
            let mut guard = self.token.lock();
            if active_turns > 0 && guard.is_none() {
                let info = NSProcessInfo::processInfo();
                let reason = NSString::from_str("KingsCode active agent turn in progress");
                let token = info.beginActivityWithOptions_reason(
                    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                    &reason,
                );
                *guard = Some(ActivityToken(token));
            } else if active_turns == 0
                && let Some(token) = guard.take()
            {
                let info = NSProcessInfo::processInfo();
                // SAFETY: `token.0` was returned by `beginActivityWithOptions_reason` on the same
                // shared `NSProcessInfo` instance and is ended at most once.
                unsafe {
                    info.endActivity(&token.0);
                }
            }
        }
    }

    impl Drop for AppNapGuard {
        fn drop(&mut self) {
            self.set_active_turns(0);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub struct AppNapGuard;

    impl AppNapGuard {
        pub fn new() -> Self {
            Self
        }

        pub fn set_active_turns(&self, _active_turns: usize) {}
    }
}

pub use imp::AppNapGuard;
