// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! ddtest: drives ddengine(64).dll the way winvnc's DeskDupEngine does,
//! without UltraVNC.
//!
//!   ddtest.exe [dllpath] [seconds]      capture run (default 60 s)
//!   ddtest.exe --api-walk [dllpath]     public API state transitions
//!   ddtest.exe --api-walk-child exit|cycle|race dllpath
//!                                       one step of --api-walk in its own process
//!
//! Capture run: every second it prints the change counter and the share of
//! pure black pixels, and writes a ddtest_NNN.bmp snapshot. Run it as SYSTEM
//! in the user's session (e.g. `psexec -s -i 1 ddtest.exe`) and trigger UAC /
//! Win+L while it runs: the black share must not stay near 100 %.
//!
//! API walk: calls the exports in the orders winvnc may use and prints one
//! line per step. Steps that end or may crash the process run in a child
//! process that the walk times:
//!   API-04  Running -> exit without StopW8: the child must be gone within
//!           10 s (DLL_PROCESS_DETACH may only request the stop).
//!   API-06a StartW8V2 / StopW8 100 times, no other thread (control for
//!           API-06): the child must not crash.
//!   API-06  LockW8 / UnlockW8 every 1 ms on another thread while StartW8V2 /
//!           StopW8 run 100 times: the child must not crash.
//!
//! See docs/testing.md for how to run it and what to expect.

// On other systems only the portable parts are built (for their unit tests);
// what they offer is used by the Windows side.
#![cfg_attr(not(windows), allow(dead_code))]

mod contract;
mod image;
#[cfg(windows)]
mod win;

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Capture { dll: String, seconds: u32 },
    ApiWalk { dll: String },
    ApiWalkChild { mode: String, dll: String },
}

const DEFAULT_SECONDS: u32 = 60;

/// winvnc loads ddengine64.dll when it is a 64-bit process, ddengine.dll otherwise.
fn default_dll() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "ddengine64.dll"
    } else {
        "ddengine.dll"
    }
}

/// `args` without the program name. A seconds argument that is not a number
/// counts as 0, like C's atoi.
fn parse(args: &[String]) -> Command {
    let dll_at = |i: usize| args.get(i).cloned().unwrap_or_else(|| default_dll().into());
    match args.first().map(String::as_str) {
        Some("--api-walk") => Command::ApiWalk { dll: dll_at(1) },
        Some("--api-walk-child") if args.len() >= 3 => Command::ApiWalkChild {
            mode: args[1].clone(),
            dll: args[2].clone(),
        },
        _ => Command::Capture {
            dll: dll_at(0),
            seconds: args
                .get(1)
                .map_or(DEFAULT_SECONDS, |s| s.trim().parse().unwrap_or(0)),
        },
    }
}

#[cfg(windows)]
fn run(cmd: Command) -> i32 {
    match cmd {
        Command::Capture { dll, seconds } => win::capture_run(&dll, seconds),
        Command::ApiWalk { dll } => win::api_walk(&dll),
        Command::ApiWalkChild { mode, dll } => win::api_walk_child(&mode, &dll),
    }
}

#[cfg(not(windows))]
fn run(_cmd: Command) -> i32 {
    eprintln!("ddtest loads a Windows DLL and runs on Windows only");
    2
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // exit() instead of returning: the "exit" child must leave with the engine
    // still running, and the exit code is the result of every mode.
    std::process::exit(run(parse(&args)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_is_a_60_second_capture_with_the_default_dll() {
        assert_eq!(
            parse(&[]),
            Command::Capture {
                dll: default_dll().into(),
                seconds: 60
            }
        );
    }

    #[test]
    fn capture_takes_a_dll_path_and_seconds() {
        assert_eq!(
            parse(&args(&["C:\\x\\ddengine64.dll", "120"])),
            Command::Capture {
                dll: "C:\\x\\ddengine64.dll".into(),
                seconds: 120
            }
        );
        // not a number: 0 seconds, as with atoi
        assert_eq!(
            parse(&args(&["a.dll", "abc"])),
            Command::Capture {
                dll: "a.dll".into(),
                seconds: 0
            }
        );
    }

    #[test]
    fn api_walk_with_and_without_a_dll_path() {
        assert_eq!(
            parse(&args(&["--api-walk"])),
            Command::ApiWalk {
                dll: default_dll().into()
            }
        );
        assert_eq!(
            parse(&args(&["--api-walk", "d.dll"])),
            Command::ApiWalk {
                dll: "d.dll".into()
            }
        );
    }

    #[test]
    fn api_walk_child_needs_mode_and_dll() {
        assert_eq!(
            parse(&args(&["--api-walk-child", "race", "d.dll"])),
            Command::ApiWalkChild {
                mode: "race".into(),
                dll: "d.dll".into()
            }
        );
        // incomplete: falls through to a capture run, as the first argument is taken as the dll
        assert!(matches!(
            parse(&args(&["--api-walk-child", "race"])),
            Command::Capture { .. }
        ));
    }
}
