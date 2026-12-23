// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! macOS only: route the Dock or app-switcher Quit and a logout through the
//! shared [`QuitGate`](crate::native_shell_surfaces) (spec 063 FR-039).
//!
//! tao's app delegate implements `applicationWillTerminate:` only, so `AppKit`
//! never asks the app before `terminate:` ends it. This adds
//! `applicationShouldTerminate:` to tao's delegate class at start-up. It
//! answers `NSTerminateLater` at once, lets the gate decide off the main
//! thread, and tells `AppKit` the outcome with
//! `replyToApplicationShouldTerminate:` (YES: terminate, NO: stay open).
//!
//! shortcut: this has only been compiled for macOS, never run on a Mac. The
//! decision logic (`QuitGate`) is under Linux-run tests; the `AppKit` wiring
//! here needs the check in `specs/063-clean-rebuild-contract` on a real Mac.

// The crate denies `unsafe_code`; this module is the one exception. Every
// `unsafe` block below is an Objective-C message send with a SAFETY note.
#![allow(unsafe_code)]

use std::ffi::c_char;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{class, msg_send, sel};
use tauri::{AppHandle, Wry};

const NS_TERMINATE_CANCEL: usize = 0;
const NS_TERMINATE_NOW: usize = 1;
const NS_TERMINATE_LATER: usize = 2;

/// `NSApplicationTerminateReply` (`NSUInteger`), the delegate (`@`), the
/// selector (`:`) and the sender (`@`).
const SHOULD_TERMINATE_ENCODING: &[u8] = b"Q@:@\0";

static APP: OnceLock<AppHandle<Wry>> = OnceLock::new();
/// A `terminate:` is waiting on the gate. `AppKit` expects one reply per
/// `NSTerminateLater`, so a second Quit meanwhile is refused.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Add `applicationShouldTerminate:` to the app delegate's class. Leaves the
/// delegate alone when it has none, or already answers the selector (a tao
/// that gains the hook), and logs why.
#[allow(
    clippy::cognitive_complexity,
    reason = "one unsafe block of Objective-C calls, each with its early return"
)]
pub fn install(app: &AppHandle<Wry>) {
    let _ = APP.set(app.clone());
    // SAFETY: called on the main thread from the Tauri setup; every message
    // below is a plain Objective-C call with the documented signature.
    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![ns_app, delegate];
        let Some(delegate) = delegate.as_ref() else {
            tracing::warn!("macOS Quit shim not installed: NSApp has no delegate");
            return;
        };
        let class: *const AnyClass = delegate.class();
        let selector = sel!(applicationShouldTerminate:);
        if (*class).instance_method(selector).is_some() {
            tracing::warn!("macOS Quit shim not installed: the delegate already answers it");
            return;
        }
        let imp: extern "C" fn(&AnyObject, Sel, &AnyObject) -> usize = should_terminate;
        // SAFETY: `Imp` is a type-erased function pointer; the encoding above
        // matches `should_terminate`'s signature.
        let imp: Imp =
            std::mem::transmute::<extern "C" fn(&AnyObject, Sel, &AnyObject) -> usize, Imp>(imp);
        let added = class_addMethod(
            class.cast_mut(),
            selector,
            imp,
            SHOULD_TERMINATE_ENCODING.as_ptr().cast::<c_char>(),
        );
        if !added.as_bool() {
            tracing::warn!("macOS Quit shim not installed: the runtime refused the method");
        }
    }
}

extern "C" fn should_terminate(_delegate: &AnyObject, _: Sel, _sender: &AnyObject) -> usize {
    let Some(app) = APP.get() else {
        return NS_TERMINATE_NOW;
    };
    if PENDING.swap(true, Ordering::SeqCst) {
        return NS_TERMINATE_CANCEL;
    }
    crate::native_shell_surfaces::request_terminate(app);
    NS_TERMINATE_LATER
}

/// Answer the pending `applicationShouldTerminate:`: `true` terminates,
/// `false` keeps the app open. Hops to the main thread, where `AppKit` wants it.
pub fn reply(app: &AppHandle<Wry>, proceed: bool) {
    let sent = app.run_on_main_thread(move || {
        PENDING.store(false, Ordering::SeqCst);
        // SAFETY: main thread; `replyToApplicationShouldTerminate:` takes a BOOL.
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![ns_app, replyToApplicationShouldTerminate: Bool::new(proceed)];
        }
    });
    if let Err(error) = sent {
        tracing::error!(%error, "the quit answer did not reach AppKit");
    }
}
