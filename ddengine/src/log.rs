// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! Debug logging for the DLL (docs/logging.md).
//! Every line goes to OutputDebugString. When an empty file "ddengine.debug"
//! exists next to the module, lines are also appended to "ddengine.log" in the
//! same folder. Lines longer than ~740 bytes are truncated. Thread-safe.
//!
//! `dlog!` uses `format_args!`, so the compiler checks each format against
//! its arguments.

use std::fmt::{self, Write as _};

/// `dlog!("CreateThread failed {}", err)`. A newline is appended.
#[macro_export]
macro_rules! dlog {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}

const MAX_LINE: usize = 740;

pub fn write(args: fmt::Arguments<'_>) {
    let mut line = imp::prefix();
    let _ = line.write_fmt(args);
    if line.len() > MAX_LINE {
        let mut cut = MAX_LINE;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
    }
    line.push('\n');
    imp::emit(&line);
}

#[cfg(windows)]
pub use imp::init;

#[cfg(windows)]
mod imp {
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    use parking_lot::Mutex;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::Diagnostics::Debug::OutputDebugStringA;
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows::Win32::System::SystemInformation::GetLocalTime;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::core::PCSTR;

    /// Path of ddengine.log when file logging is on (set once by `init`).
    static LOG_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    static FILE_LOCK: Mutex<()> = Mutex::new(());

    /// Call once from DllMain(DLL_PROCESS_ATTACH) with the DLL's module handle.
    pub fn init(module: HMODULE) {
        let _ = LOG_PATH.set(log_path_for(module));
    }

    fn log_path_for(module: HMODULE) -> Option<PathBuf> {
        let mut buf = [0u16; 1024];
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        let dll = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        let dir = dll.parent()?;
        dir.join("ddengine.debug")
            .exists()
            .then(|| dir.join("ddengine.log"))
    }

    pub fn prefix() -> String {
        // SAFETY: no preconditions.
        let (st, tid) = unsafe { (GetLocalTime(), GetCurrentThreadId()) };
        format!(
            "[ddengine {:02}:{:02}:{:02}.{:03} T{}] ",
            st.wHour, st.wMinute, st.wSecond, st.wMilliseconds, tid
        )
    }

    pub fn emit(line: &str) {
        let mut bytes: Vec<u8> = line
            .bytes()
            .map(|b| if b == 0 { b'?' } else { b })
            .collect();
        bytes.push(0);
        // SAFETY: NUL-terminated buffer that outlives the call.
        unsafe { OutputDebugStringA(PCSTR(bytes.as_ptr())) };
        let Some(Some(path)) = LOG_PATH.get() else {
            return;
        };
        let _g = FILE_LOCK.lock();
        if let Ok(mut f) = OpenOptions::new().append(true).create(true).open(path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

#[cfg(not(windows))]
mod imp {
    // Native unit tests: log to stderr (captured by the test harness).
    pub fn prefix() -> String {
        String::from("[ddengine] ")
    }
    pub fn emit(line: &str) {
        eprint!("{line}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_lines_are_truncated_on_a_char_boundary() {
        // must not panic on multi-byte characters at the cut
        let s = "黒".repeat(400);
        crate::dlog!("{s}");
    }
}
