// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

// Export exactly the seven functions winvnc resolves, with undecorated names.
// rustc already writes such a list for MSVC; for the GNU targets the list is
// given explicitly (when linking through zig the generated one is not used,
// and every Rust symbol would be exported).
fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rerun-if-changed=ddengine.def");
    if target.contains("windows-gnu") {
        println!("cargo:rustc-cdylib-link-arg={dir}/ddengine.def");
    }
}
