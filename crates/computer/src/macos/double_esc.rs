//! Passive macOS double-Escape monitor using a listen-only `CGEventTap`.
//!
//! Because `CGEventTapOptions::ListenOnly` is purely observational, normal single Escape presses
//! pass straight through to the frontmost app untouched. Synthetic events posted by KingsCode or
//! other processes carry a non-zero `EventSourceUnixProcessID` and are ignored.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::double_esc::DoubleEscDetector;

/// macOS virtual key code for Escape (`kVK_Escape`).
const ESCAPE_KEYCODE: i64 = 0x35;
/// Run-loop slice so Drop stops promptly even if called before the run-loop handle is stored.
const RUN_LOOP_SLICE_SECONDS: f64 = 0.05;

struct SendRunLoop(CFRetained<CFRunLoop>);

// SAFETY: `CFRunLoopStop` is explicitly documented by Apple as thread-safe to call from any thread.
unsafe impl Send for SendRunLoop {}

pub(crate) struct DoubleEscHandle {
    stop: Arc<AtomicBool>,
    run_loop: Arc<Mutex<Option<SendRunLoop>>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DoubleEscHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.run_loop.lock()
            && let Some(rl) = guard.as_ref()
        {
            rl.0.stop();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct TapContext {
    detector: DoubleEscDetector,
    on_trigger: Arc<dyn Fn() + Send + Sync>,
    tap: Option<CFRetained<CFMachPort>>,
}

unsafe extern "C-unwind" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let raw_event = event.as_ptr();
    if user_info.is_null() {
        return raw_event;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `user_info` is an owned heap allocation created via `Box::into_raw` on the
        // monitor thread and only reclaimed after the tap is disabled, removed from the run loop,
        // and invalidated.
        let context = unsafe { &mut *(user_info.cast::<TapContext>()) };

        if event_type == CGEventType::TapDisabledByTimeout
            || event_type == CGEventType::TapDisabledByUserInput
        {
            if let Some(tap) = context.tap.as_deref() {
                CGEvent::tap_enable(tap, true);
            }
            return;
        }

        if event_type != CGEventType::KeyDown {
            return;
        }

        // SAFETY: `event` is a valid non-null `CGEvent` for the duration of the callback.
        let event_ref = unsafe { event.as_ref() };
        // Physical hardware keyboard events carry source PID 0; synthetic events posted by
        // KingsCode or other apps carry their sender PID.
        let source_pid =
            CGEvent::integer_value_field(Some(event_ref), CGEventField::EventSourceUnixProcessID);
        if source_pid != 0 {
            return;
        }
        let is_autorepeat =
            CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventAutorepeat);
        if is_autorepeat != 0 {
            return;
        }
        let keycode =
            CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventKeycode);
        if keycode == ESCAPE_KEYCODE {
            if context.detector.record_escape_press(Instant::now()) {
                (context.on_trigger)();
            }
        } else {
            context.detector.reset();
        }
    }));
    raw_event
}

pub(crate) fn start_double_esc_monitor(
    on_trigger: Arc<dyn Fn() + Send + Sync>,
) -> Option<DoubleEscHandle> {
    let stop = Arc::new(AtomicBool::new(false));
    let run_loop_slot: Arc<Mutex<Option<SendRunLoop>>> = Arc::new(Mutex::new(None));
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();

    let thread_stop = Arc::clone(&stop);
    let thread_rl_slot = Arc::clone(&run_loop_slot);
    let thread = match std::thread::Builder::new()
        .name("kingscode-double-esc".to_string())
        .spawn(move || {
            let ctx_ptr: *mut TapContext = Box::into_raw(Box::new(TapContext {
                detector: DoubleEscDetector::default(),
                on_trigger,
                tap: None,
            }));
            let mask: CGEventMask = 1u64 << (CGEventType::KeyDown.0 as u64);
            // SAFETY: `ctx_ptr` stays exclusively owned until reclaimed below after the tap is
            // removed from the run loop and invalidated. `ListenOnly` never modifies or consumes
            // events.
            let Some(tap) = (unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::HIDEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::ListenOnly,
                    mask,
                    Some(event_tap_callback),
                    ctx_ptr.cast::<c_void>(),
                )
            }) else {
                // SAFETY: tap was never created, so no callback can ever access `ctx_ptr`.
                let _ = unsafe { Box::from_raw(ctx_ptr) };
                let _ = ready_tx.send(false);
                return;
            };
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&tap), 0) else {
                tap.invalidate();
                // SAFETY: tap is invalidated and was never added to a run loop.
                let _ = unsafe { Box::from_raw(ctx_ptr) };
                let _ = ready_tx.send(false);
                return;
            };
            let Some(run_loop) = CFRunLoop::current() else {
                tap.invalidate();
                // SAFETY: tap is invalidated and was never added to a run loop.
                let _ = unsafe { Box::from_raw(ctx_ptr) };
                let _ = ready_tx.send(false);
                return;
            };
            // SAFETY: tap has not been added to the run loop yet, so this thread has exclusive
            // mutable access to `ctx_ptr`.
            unsafe {
                (*ctx_ptr).tap = Some(tap.clone());
            }
            // SAFETY: `kCFRunLoopCommonModes` and `kCFRunLoopDefaultMode` are immutable static
            // CoreFoundation mode strings. Adding the source to common modes includes the default
            // mode, and `run_in_mode` MUST run in a real mode (`kCFRunLoopDefaultMode`) rather
            // than the pseudo-mode `kCFRunLoopCommonModes` (which returns immediately).
            let common_modes = unsafe { kCFRunLoopCommonModes };
            let default_mode = unsafe { kCFRunLoopDefaultMode };
            run_loop.add_source(Some(&source), common_modes);
            CGEvent::tap_enable(&tap, true);

            if let Ok(mut guard) = thread_rl_slot.lock() {
                *guard = Some(SendRunLoop(run_loop.clone()));
            }
            let _ = ready_tx.send(true);

            while !thread_stop.load(Ordering::Acquire) {
                CFRunLoop::run_in_mode(default_mode, RUN_LOOP_SLICE_SECONDS, false);
            }

            if let Ok(mut guard) = thread_rl_slot.lock() {
                *guard = None;
            }
            CGEvent::tap_enable(&tap, false);
            run_loop.remove_source(Some(&source), common_modes);
            tap.invalidate();
            // SAFETY: the tap is disabled, removed from this thread's run loop, and invalidated,
            // so `event_tap_callback` cannot run again and `ctx_ptr` can be freed cleanly.
            let _ = unsafe { Box::from_raw(ctx_ptr) };
        }) {
        Ok(thread) => thread,
        Err(_) => return None,
    };

    match ready_rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(true) => Some(DoubleEscHandle {
            stop,
            run_loop: run_loop_slot,
            thread: Some(thread),
        }),
        _ => {
            stop.store(true, Ordering::SeqCst);
            let _ = thread.join();
            None
        }
    }
}
