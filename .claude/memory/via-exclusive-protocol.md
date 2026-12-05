---
name: via-exclusive-protocol
description: Issue #699, the VIA `exclusive` single-peer protocol: plan in plan/via-exclusive-protocol-plan.md, user decisions, unit status
metadata:
  type: project
---

Issue #699 adds a third VIA peer protocol, `exclusive`: one peer over `pipe:` only, with a byte-level SR exchange. Plan: `plan/via-exclusive-protocol-plan.md`, 4 units (codec, session, shift exchange, wiki). Status (2026-12-05): Unit 1 (codec, branch `via-exclusive-codec`) in review; Units 2–4 not started. Unit 1 notes: the exclusive decoder is `ViaBinaryProtocolDecoder::new_exclusive()` (an `exclusive` flag on the binary decoder); `apply_message` ignores the new variants until Unit 2.

User decisions (2026-12-05):
- the name is `exclusive`;
- external-clock SR modes go to a follow-up issue;
- `pipe:` only: pty was dropped rather than solving hangup detection;
- an SR access that finds a shift's reply still due waits for it inside the access, with emulated time stopped. This also covers firmware that waits a fixed number of cycles instead of polling IFR2, such as Chickadee's;
- the wait times out after 100 ms: an error is reported, the shift is treated as not driven, and the late reply is discarded.

Separate issue #700: the existing SR runs at twice the hardware rate and uses the 16-bit T2 latch.

**Why:** the edge-based SR protocol sleeps 500 µs per half-clock and goes wrong with a slow peer. Chickadee's SPI EEPROM block I/O took about 10 s.
**How to apply:** work unit by unit per [[multi-unit-plan-workflow]]; update the status line here as units merge.
