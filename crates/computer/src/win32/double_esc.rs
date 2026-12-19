//! Passive Windows double-Escape monitor using a low-level keyboard hook (`WH_KEYBOARD_LL`).
//!
//! Always calls `CallNextHookEx` so Escape is never swallowed. Injected events (`LLKHF_INJECTED`)
//! and held-key auto-repeats are ignored so only distinct physical Escape taps count.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use crate::double_esc::DoubleEscDetector;

/// Virtual key code for Escape (`VK_ESCAPE`).
const VK_ESCAPE: u32 = 0x1B;

struct HookState {
    detector: DoubleEscDetector,
    escape_down: bool,
    on_trigger: Arc<dyn Fn() + Send + Sync>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

pub(crate) struct DoubleEscHandle {
    stop: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DoubleEscHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: posting `WM_QUIT` to our own hook thread wakes `GetMessageW` cleanly; the
            // thread creates its Win32 message queue via `PeekMessageW` before signaling ready.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "system" fn keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if code >= 0 && lparam.0 != 0 {
            // SAFETY: for `WH_KEYBOARD_LL` with `code >= 0`, `lparam` points to `KBDLLHOOKSTRUCT`.
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let injected = (info.flags.0 & LLKHF_INJECTED.0) != 0;
            if !injected {
                let msg = wparam.0 as u32;
                HOOK_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(state) = borrow.as_mut() else {
                        return;
                    };
                    if info.vkCode == VK_ESCAPE {
                        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                            if !state.escape_down {
                                state.escape_down = true;
                                if state.detector.record_escape_press(Instant::now()) {
                                    (state.on_trigger)();
                                }
                            }
                        } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                            state.escape_down = false;
                        }
                    } else if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                        state.detector.reset();
                    }
                });
            }
        }
    }));
    // SAFETY: always pass through to the next hook so normal input is never swallowed.
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

pub(crate) fn start_double_esc_monitor(
    on_trigger: Arc<dyn Fn() + Send + Sync>,
) -> Option<DoubleEscHandle> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_id = Arc::new(AtomicU32::new(0));
    let (ready_tx, ready_rx) = mpsc::channel::<bool>();

    let thread_stop = Arc::clone(&stop);
    let thread_tid = Arc::clone(&thread_id);
    let thread = match std::thread::Builder::new()
        .name("kingscode-double-esc".to_string())
        .spawn(move || {
            // SAFETY: returns this OS thread's Win32 ID.
            let tid = unsafe { GetCurrentThreadId() };
            let mut msg = MSG::default();
            // Force creation of this thread's Win32 message queue BEFORE storing `tid` or
            // signaling ready so an immediate `PostThreadMessageW(WM_QUIT)` on Drop cannot be lost.
            // SAFETY: valid mutable `MSG` pointer on the current thread.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }
            thread_tid.store(tid, Ordering::Release);
            HOOK_STATE.with(|cell| {
                *cell.borrow_mut() = Some(HookState {
                    detector: DoubleEscDetector::default(),
                    escape_down: false,
                    on_trigger,
                });
            });
            // SAFETY: `keyboard_hook_proc` is a valid low-level hook callback; `None` module handle
            // is required for `WH_KEYBOARD_LL` outside a DLL.
            let hook = match unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0)
            } {
                Ok(hook) => hook,
                Err(_) => {
                    HOOK_STATE.with(|cell| {
                        *cell.borrow_mut() = None;
                    });
                    let _ = ready_tx.send(false);
                    return;
                }
            };
            let _ = ready_tx.send(true);

            while !thread_stop.load(Ordering::Acquire) {
                // SAFETY: pumps this thread's message queue required by `WH_KEYBOARD_LL`.
                let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if status.0 <= 0 {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            // SAFETY: unhooks the handle created above on the same thread.
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
            HOOK_STATE.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }) {
        Ok(thread) => thread,
        Err(_) => return None,
    };

    match ready_rx.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => Some(DoubleEscHandle {
            stop,
            thread_id,
            thread: Some(thread),
        }),
        _ => {
            stop.store(true, Ordering::SeqCst);
            let tid = thread_id.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            let _ = thread.join();
            None
        }
    }
}
