---
name: via-exclusive-protocol
description: Issue #699, the VIA `exclusive` single-peer protocol: plan in plan/via-exclusive-protocol-plan.md, user decisions, unit status
metadata:
  type: project
---

Issue #699 adds a third VIA peer protocol, `exclusive`: one peer over `pipe:` only, with a byte-level SR exchange. Plan: `plan/via-exclusive-protocol-plan.md`, 4 units (codec, session, shift exchange, wiki). Status (2026-12-05): Unit 1 (codec) merged in #701; Unit 2 (session) merged in #702; Unit 3 (shift exchange, branch `via-exclusive-shift`) in review; Unit 4 (wiki) not started. Unit 3 deviations from the plan, both in its PR: the 100 ms timeout also runs on the tick path once a shift's duration is over (else firmware polling IFR2 hangs on a silent peer), and an SR access that finishes a free-running rotation doesn't also auto-start one (no duplicate Shift Out). Unit 3 cost +0.3% host instructions per emulated cycle (shift work is `#[inline(never)]` behind one `shift.is_some()` per tick). Unit 2 also added the stub `util/via_exclusive_peer.py` (Hello and logging only), since its UAT needs it; Unit 3 completes it. A `ShiftReply` is reported as a protocol error ("no shift pending") until Unit 3 adds shifts. Unit 1 notes: the exclusive decoder is `ViaBinaryProtocolDecoder::new_exclusive()` (an `exclusive` flag on the binary decoder); `apply_message` ignores the new variants until Unit 2.

User decisions (2026-12-05):
- the name is `exclusive`;
- external-clock SR modes go to a follow-up issue;
- `pipe:` only: pty was dropped rather than solving hangup detection;
- an SR access that finds a shift's reply still due waits for it inside the access, with emulated time stopped. This also covers firmware that waits a fixed number of cycles instead of polling IFR2, such as Chickadee's;
- the wait times out after 100 ms: an error is reported, the shift is treated as not driven, and the late reply is discarded.

Separate issue #700: the existing SR runs at twice the hardware rate and uses the 16-bit T2 latch.

**Keep `poll_transports` small (Linux, 2026-12-05).** `tick` calls it twice per emulated cycle. Turning `Option<ProtocolManager>` into the three-variant `Peer` enum put the work inline and cost +4.7% host instructions per emulated cycle on the default template (306 vs 293); boxing the exclusive peer didn't help. Splitting it into an `#[inline]` pending check plus an `#[inline(never)]` `service_peer`, with the exclusive pipe's `is_connected` (a dyn call) checked once per `tick`, gave 266 instructions per emulated cycle and 46–47 MHz unthrottled against main's 43.4–43.7. Keep Unit 3's shift tick out of that inline path too.

**Why:** the edge-based SR protocol sleeps 500 µs per half-clock and goes wrong with a slow peer. Chickadee's SPI EEPROM block I/O took about 10 s.
**How to apply:** work unit by unit per [[multi-unit-plan-workflow]]; update the status line here as units merge.
