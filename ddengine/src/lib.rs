// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 ddengine-compat contributors
// See LICENSE for terms.

//! ddengine-compat: drop-in replacement for UltraVNC's ddengine(64).dll.
//! The design is described in docs/design/architecture.md, the contract with
//! winvnc in docs/spec/ultravnc-ddengine-contract.md.
//!
//! Portable modules (built and unit-tested on any host):
//!   abi, geometry, deadline, ring, region, slot, log
//! Windows modules (`win`): shared session, desktop, gdi, cursor overlay,
//! capture output (DXGI), engine, and the seven exports with DllMain.

// Verus (docs/testing.md §1.1) reads loop invariants from attributes on
// `while`; under Verus only, which builds with its own toolchain.
#![cfg_attr(verus_only, feature(proc_macro_hygiene))]
#![deny(unsafe_op_in_unsafe_fn)]
// Every unsafe block and impl carries a `// SAFETY:` comment saying why it is
// sound; the lint keeps that from being forgotten.
#![warn(clippy::undocumented_unsafe_blocks)]
// The portable modules forbid unsafe code entirely (`#![forbid(unsafe_code)]`
// in abi, geometry, deadline, slot); unsafe is confined to ring, region, win and the
// Windows half of log.

pub mod abi;
pub mod deadline;
pub mod geometry;
#[macro_use]
pub mod log;
pub mod region;
pub mod ring;
pub mod slot;
mod std_specs;

#[cfg(windows)]
pub mod win;
