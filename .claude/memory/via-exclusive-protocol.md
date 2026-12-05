---
name: via-exclusive-protocol
description: Issue #699, the VIA `exclusive` single-peer protocol: plan in plan/via-exclusive-protocol-plan.md, user decisions, unit status
metadata:
  type: project
---

Issue #699 adds a third VIA peer protocol, `exclusive`: one peer over `pipe:` only, with a byte-level SR exchange. Plan: `plan/via-exclusive-protocol-plan.md`, 4 units. Status (2026-12-05): Units 1–3 merged (#701 codec, #702 session, #703 shift exchange); Unit 4 (wiki, branch `via-exclusive-docs`, `Closes #699`) in review. The wiki page is `doc/src/appendix-via-exclusive-protocol.md`; it names `util/via_exclusive_peer.py` (the example peer, `--delay-ms` to test the wait) since that's a user tool, not internals. Follow-up: #706, external-clock SR modes (`011`/`111`) as byte exchanges, filed 2026-12-05 with a sketch (the peer initiates; the VIA answers a clock-out with the SR byte) and open questions for planning.

Beyond the plan, in #703: the 100 ms timeout also runs on the tick path once a shift's duration is over (else firmware polling IFR2 hangs on a silent peer), and an SR access that finishes a free-running rotation doesn't also auto-start one. The exclusive decoder is `ViaBinaryProtocolDecoder::new_exclusive()`. #704 (pipe shutdown logged as an error at exit) showed up in Unit 3's end-to-end run; it isn't a VIA bug.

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
