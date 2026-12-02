# Third-party notices

ddengine-compat itself is licensed under GPL-3.0-or-later (see `LICENSE`). Its binaries link the third-party components below, each under its own license.

Keep this file in step with `Cargo.lock`. To list the crates again:

```
cargo tree --target x86_64-pc-windows-msvc -e normal --prefix none
```

## 1. Linked into the released binaries

These Rust crates are compiled into `ddengine64.dll` / `ddengine.dll`. `ddtest64.exe` / `ddtest32.exe` link the `windows` crates only. All of them are offered under "MIT OR Apache-2.0" and used here under the MIT license, except `vstd` and `verus_builtin`, which are MIT only; the text of the MIT license is in section 3. (`vstd` and `verus_builtin` carry the Verus proofs; their proof code is erased when the DLL is built, so nothing of them runs in it.)

| Crate | Version | Copyright notice |
|---|---|---|
| lock_api | 0.5.0 | Copyright (c) 2016 The Rust Project Developers |
| parking_lot | 0.13.0 | Copyright (c) 2016 The Rust Project Developers |
| parking_lot_core | 0.10.0 | Copyright (c) 2016 The Rust Project Developers |
| scopeguard | 1.2.0 | Copyright (c) 2016-2019 Ulrik Sverdrup "bluss" and scopeguard developers |
| smallvec | 1.16.4 | Copyright (c) 2018 The Servo Project Developers |
| verus_builtin | 0.0.0-2026-11-22-0344 | Copyright (c) 2021 The Verus Contributors |
| vstd | 0.0.0-2026-11-29-0413 | Copyright (c) 2021 The Verus Contributors |
| windows | 0.62.2 | Copyright (c) Microsoft Corporation. |
| windows-collections | 0.3.2 | Copyright (c) Microsoft Corporation. |
| windows-core | 0.62.2 | Copyright (c) Microsoft Corporation. |
| windows-future | 0.3.2 | Copyright (c) Microsoft Corporation. |
| windows-link | 0.2.1 | Copyright (c) Microsoft Corporation. |
| windows-numerics | 0.3.1 | Copyright (c) Microsoft Corporation. |
| windows-result | 0.4.1 | Copyright (c) Microsoft Corporation. |
| windows-strings | 0.5.1 | Copyright (c) Microsoft Corporation. |
| windows-threading | 0.2.1 | Copyright (c) Microsoft Corporation. |

The binaries also contain the Rust standard library (MIT OR Apache-2.0, Copyright (c) The Rust Project Contributors) and the components bundled with it. Their notices are in the `COPYRIGHT` file distributed with the Rust toolchain used for the build.

## 2. Used at build time only (not part of any binary)

Procedural-macro crates that run inside the compiler, and the crates they use: convert_case, equivalent, hashbrown, indexmap, proc-macro2, quote, syn, synstructure, unicode-ident, verus_builtin_macros, verus_prettyplease, verus_state_machines_macros, verus_syn, windows-implement, windows-interface. All are MIT OR Apache-2.0 (unicode-ident additionally Unicode-3.0 for its data tables), except convert_case, synstructure, verus_builtin_macros and verus_state_machines_macros, which are MIT.

## 3. MIT License

```
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
