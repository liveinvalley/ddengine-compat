# ADR-0011: License under GPL-3.0-or-later

- Status: Accepted (2026-10-30)

## Context
The DLL is written against a contract read from winvnc (GPL-3.0) and is loaded by winvnc at run time. It uses no code of the original DLL, but the possibility that it is considered a derivative work of winvnc cannot be ruled out completely. Distributing it may therefore bring GPL obligations.

## Decision
- The license is GPL-3.0-or-later. `LICENSE` holds the full text; it is identical to the LICENSE file of the UltraVNC repository (the standard GPLv3 text, no additional terms). The winvnc source files carry `SPDX-License-Identifier: GPL-3.0-or-later`, the same identifier.
- Source files carry an SPDX identifier.
- Third-party components (the Rust crates linked into the binaries, under MIT OR Apache-2.0) are listed in `THIRD-PARTY-NOTICES.md`.
- The release zips include both files.

## Consequences
- Pro: even if the DLL is considered derivative, the license terms are met. The terms are the same as winvnc's, so combining the two raises no question.
- Con: anyone who modifies and distributes it must do so under the same terms (publishing the source).
- Note: the final legal judgement belongs to a professional. This record is a technical decision, not legal advice.
