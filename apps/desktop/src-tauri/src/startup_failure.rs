// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! What a fatal start-up error does before the process ends: the user sees the
//! reason in a message box, and the process exits once they dismiss it. The
//! log line alone left a launch that closed in half a second with no window
//! and no trace outside the log file (astro_plan-dcj97).

/// Title of the message box.
pub(crate) const TITLE: &str = "PlateVault";

/// The text of the message box: a one-line summary above the specific reason.
pub(crate) fn dialog_text(reason: &str) -> String {
    format!("PlateVault could not start.\n\n{reason}")
}

/// Log the failure, show it, and exit after the user has seen it.
///
/// `show` receives the box text and a continuation that ends the process. It
/// may run the continuation later, from a dialog callback, so the caller's
/// thread (the main thread included) never blocks on the box.
pub(crate) fn report(
    reason: &str,
    show: impl FnOnce(&str, Box<dyn FnOnce() + Send>),
    exit: impl FnOnce() + Send + 'static,
) {
    tracing::error!("{reason}");
    show(&dialog_text(reason), Box::new(exit));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_user_sees_the_reason_before_the_process_exits() {
        let shown = Arc::new(Mutex::new(Vec::<String>::new()));
        let exited = Arc::new(AtomicBool::new(false));
        let exit_flag = Arc::clone(&exited);
        let sink = Arc::clone(&shown);
        report(
            "failed to connect to SQLite at sqlite://x.db: disk full",
            |text, exit| {
                sink.lock().unwrap().push(text.to_owned());
                assert!(!exited.load(Ordering::SeqCst), "exit ran before the box was shown");
                exit();
            },
            move || exit_flag.store(true, Ordering::SeqCst),
        );
        let shown = shown.lock().unwrap();
        assert_eq!(shown.len(), 1, "the failure is shown once");
        assert!(shown[0].contains("failed to connect to SQLite at sqlite://x.db: disk full"));
        assert!(exited.load(Ordering::SeqCst), "the process exits after the box is dismissed");
    }

    #[test]
    fn the_process_does_not_exit_while_the_box_is_open() {
        let exited = Arc::new(AtomicBool::new(false));
        let exit_flag = Arc::clone(&exited);
        report("boom", |_, _held| {}, move || exit_flag.store(true, Ordering::SeqCst));
        assert!(!exited.load(Ordering::SeqCst));
    }
}
