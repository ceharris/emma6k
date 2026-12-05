---
name: open-issues
description: Open GitHub issues with context worth knowing — the Memory Variables epic (#646), its follow-on stories (#656–659), and frontend test coverage (#559, #560)
metadata:
  type: project
---

Checked 2026-11-26; still open:

- **#646, Memory Variables Panel epic.** The MVP is fully merged (PRs #649, #650, #652, #654, #655), but the epic stays open. Ask before closing it. Its MVP design, `plan/memory-variables-panel-plan.md`, is frozen ([[plan-frozen-doc-current]]); plan the follow-ons separately.
- **#656–659, follow-on stories**, each filed with design questions for a planning agent:
  - #656 fixed-length arrays. Needs a schema change, and some local profiles already hold an older schema.
  - #657 structs with scalar-type fields.
  - #658 byte-sized bit-sets with named fields, generalizing `RegisterPanel.tsx`'s P-flag editing.
  - #659 variable-length arrays. Requires #656 first, and breaks the assumption that `ResolvedAddrCache` binds a fixed byte range.
  - #657 and #658 share an open question: define a type once and reuse it, or declare it inline per variable. Settle it the same way for both.
- **#559, #560: frontend test coverage** for `WatchpointPanel` and `SymbolsPanel`, follow-ups from #482. The xterm/canvas-heavy panels (Terminal, Display, LED Matrix, Memory, Assembler) were deliberately left out because jsdom can't render them. Tests for a hook throwing outside its provider should use `src/test/expectHookThrows.ts`, which keeps CI logs clean (#567).

- **#667, unmapped-write warnings in the debugger** (filed 2026-11-26). Memory edit, fill, load and assembly into unmapped space silently do nothing: `Bus::patch` drops them, and so does `Bus::write` under the default `unmapped-policy = "ignore"`. The proposal is a debugger-side warning, per [[consumer-side-device-logging]]. **If the user reports that "writes have no effect", check the profile's memory map first.** Snake, for example, has only 4 KB of RAM, so nothing is mapped at `$1000–$DFFF`.

- **#688, 6502 assembler error for WDC-only instructions** (filed 2026-11-28). Under the 65C02, `STP`, `WAI`, `RMBn`/`SMBn`/`BBRn`/`BBSn` report "addressing mode not supported by …"; the proposal is to say the instruction needs `.setcpu "wdc65c02"` when only the WDC table has the mnemonic. Pre-existing, so it stayed out of step 3 Unit 4 (#687).

- **#704, pipe transport logs "transport shut down" as an Error at exit** (filed 2026-12-05). When the emulator exits while a `pipe:` child is still running, `pipe.rs`'s I/O task breaks on `shutdown_rx` with an `Interrupted` error and still calls `on_exit`, which `pipe_exit_reporter` turns into a `TransportError::Io` event. Whether it appears depends on timing. Found in the VIA exclusive Unit 3 end-to-end run with `--delay-ms`. It's not a VIA bug; don't chase it in VIA work.

**Why:** several older notes said to "ask before closing" issues that turned out to be closed already. This list holds only what was actually open on 2026-11-26.
**How to apply:** re-check an issue's state before acting on it. Don't close an epic without asking.
