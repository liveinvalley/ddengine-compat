// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! The Windows-only modules. Everything else in the crate builds and is
//! unit-tested on any host.

pub mod cursor;
pub mod desktop;
pub mod engine;
pub mod exports;
pub mod gdi;
pub mod output;
pub mod shared;
pub mod util;

/// Sends panic reports to ddengine.log instead of stderr (which winvnc, a
/// service, does not have) and skips the backtrace. Installed once, by the
/// first export call (not in DllMain: the hook takes a lock and allocates).
pub fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let at = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            crate::dlog!("panic at {}: {}", at, msg);
        }));
    });
}

/// The message of a caught panic, for the log.
pub fn panic_message(p: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}
