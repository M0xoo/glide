//! A listen-only event tap that reports the user's own input while Glide works, and the
//! push-to-talk key.

use super::ffi::*;
use super::input::GLIDE_MARK;
use crate::{DesktopError, UserSignal};
use glide_core::Point;
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

const ESCAPE_KEY: i64 = 53;
/// Right Option: hold to talk to Glide.
const TALK_KEY: i64 = 61;
/// `NX_DEVICERALTKEYMASK`: Right Option is down (the generic ⌥ flag can't tell left from right).
const RIGHT_ALT_DOWN: u64 = 0x40;
/// ⌥Space is Glide's own shortcut: pressing it mid-task means "let me talk to Glide", not
/// "I'm taking over".
const SPACE_KEY: i64 = 49;
/// `kCGEventFlagMaskAlternate`: either Option key is down.
const ALT_DOWN: u64 = 0x0008_0000;
const DOUBLE_PRESS: Duration = Duration::from_millis(450);

struct TapState {
    on_signal: Box<dyn Fn(UserSignal) + Send + Sync>,
    last_escape: Option<Instant>,
    port: CFMachPortRef,
}

impl TapState {
    fn key(&mut self, code: i64) -> UserSignal {
        if code != ESCAPE_KEY {
            return UserSignal::Keyboard;
        }
        let now = Instant::now();
        let twice = self.last_escape.is_some_and(|t| now.duration_since(t) < DOUBLE_PRESS);
        self.last_escape = (!twice).then_some(now);
        if twice {
            UserSignal::EscapeTwice
        } else {
            UserSignal::Keyboard
        }
    }
}

pub fn start(on_signal: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("glide-input-watch".into())
        .spawn(move || run(on_signal, &ready_tx))
        .map_err(|e| DesktopError::Failed(e.to_string()))?;
    ready_rx.recv().unwrap_or_else(|_| Err(DesktopError::Failed("input watcher died".into())))
}

fn run(on_signal: Box<dyn Fn(UserSignal) + Send + Sync>, ready: &std::sync::mpsc::Sender<Result<(), DesktopError>>) {
    let mask = [kCGEventLeftMouseDown, kCGEventRightMouseDown, kCGEventMouseMoved, kCGEventLeftMouseDragged, kCGEventKeyDown, kCGEventFlagsChanged, kCGEventScrollWheel]
        .iter()
        .fold(0u64, |m, t| m | (1 << t));
    // The state lives for the life of the thread (the run loop never returns).
    let state = Box::into_raw(Box::new(TapState { on_signal, last_escape: None, port: ptr::null_mut() }));
    // SAFETY: callback and user pointer stay valid for the tap's lifetime (this thread).
    unsafe {
        let port = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly, mask, callback, state.cast());
        if port.is_null() {
            drop(Box::from_raw(state));
            let _ = ready.send(Err(DesktopError::Permission("Accessibility (to notice when you take over)".into())));
            return;
        }
        (*state).port = port;
        let source = CFMachPortCreateRunLoopSource(ptr::null(), port, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(port, true);
        let _ = ready.send(Ok(()));
        CFRunLoopRun();
    }
}

extern "C" fn callback(_proxy: CGEventTapProxy, kind: u32, event: CGEventRef, user: *mut c_void) -> CGEventRef {
    // SAFETY: `user` is the TapState leaked in `run`, only touched on this thread.
    let state = unsafe { &mut *user.cast::<TapState>() };
    if kind == kCGEventTapDisabledByTimeout || kind == kCGEventTapDisabledByUserInput {
        // SAFETY: re-enable our own live tap.
        unsafe { CGEventTapEnable(state.port, true) };
        return event;
    }
    // SAFETY: `event` is live for the duration of the callback.
    if event.is_null() || unsafe { CGEventGetIntegerValueField(event, kCGEventSourceUserData) } == GLIDE_MARK {
        return event;
    }
    let signal = if kind == kCGEventFlagsChanged {
        // SAFETY: live event.
        let (key, flags) = unsafe { (CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode), CGEventGetFlags(event)) };
        if key != TALK_KEY {
            return event;
        }
        UserSignal::TalkKey(flags & RIGHT_ALT_DOWN != 0)
    } else if kind == kCGEventKeyDown {
        // SAFETY: live event.
        let (key, flags) = unsafe { (CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode), CGEventGetFlags(event)) };
        if key == SPACE_KEY && flags & ALT_DOWN != 0 {
            return event;
        }
        state.key(key)
    } else {
        // SAFETY: live event.
        let p = unsafe { CGEventGetLocation(event) };
        UserSignal::Pointer(Point { x: p.x, y: p.y })
    };
    (state.on_signal)(signal);
    event
}
