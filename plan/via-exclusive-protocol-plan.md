# VIA `exclusive` Peer Protocol — Plan

Status: plan only. Nothing in this document has been implemented. Written 2026-12-05 against
`main` at `934cd2f`, for issue #699.

## 1. Purpose and scope

Issue #699 adds a third VIA peer protocol, `exclusive`, alongside `ascii` and `binary`. It is for
exactly one peer, reached over a `pipe:` transport. Its main feature is a byte-level shift
register exchange: a shift is one message per byte, not one per CB1 edge, and nothing on the
shift path sleeps.

The issue is the specification; this plan says how to build it. Where this plan settles
something the issue left open, §2 records it.

Out of scope, as in the issue:

- the external-clock SR modes `011`/`111` as byte exchanges (a follow-up issue; §4.6 says how
  they behave meanwhile);
- the existing protocols' shift timing and their 500 µs sleep (#700);
- a general lockstep peer protocol.

## 2. Decisions

### 2.1 From the user (2026-12-05)

- The protocol is named `exclusive`.
- External-clock modes go to a follow-up issue.
- `pipe:` only. `pty:` is dropped rather than solving hangup detection; a closed pipe is
  detectable through `Transport::is_connected`.
- An SR access that finds the previous shift incomplete **waits for that shift's reply** inside
  the access, with emulated time stopped, then proceeds as if the shift had completed.
- The wait times out after **100 ms** of wall-clock time. On timeout the VIA reports an error,
  treats the shift as "not driven", and discards the next Shift Reply to arrive.

### 2.2 Settled by this plan (the user may overrule)

- **Free-running mode needs its own message.** The issue says mode `100` sends a Shift Out per
  rotation with no reply, but also that the peer answers every Shift Out. The peer can't tell the
  two apart, so free-running rotations get a separate message, **Shift Out (free-running)**,
  `11100010 bbbbbbbb`, which takes no reply. Issue #699 is updated to match.
- **The timeout is a fixed constant**, not a device attribute. A working peer replies in
  microseconds, so there's nothing for a user to tune. The device keeps it in a field so tests
  can shorten it.
- **A VIA-only protocol enum.** `ProtocolMessageEncoding` (`ascii`/`binary`) is shared with the
  MC6840, which mustn't accept `exclusive`. The VIA's `protocol` attribute gets its own enum,
  `ViaProtocol { Ascii, Binary, Exclusive }`, and `ProtocolMessageEncoding` doesn't change.
- **Peer protocol errors are device events.** A reply timeout, a "driven" reply to a Shift Out
  (bus conflict) and a Shift Reply with no shift pending are reported as a new
  `TransportError::Protocol(String)` inside the existing `DeviceEvent::TransportError`. The
  existing consumer, `log_device_event`, already logs that at Error level, which follows the
  consumer-side logging rule. Nothing matches `TransportError` exhaustively today. The VIA gets
  an `ErrorSender` from `InstantiationContext::error_sender` for this.
- **No ProtocolManager for the exclusive peer.** The manager is built around tagged multipoint
  relays. The exclusive peer is a small struct of its own holding the `Box<dyn Transport>`,
  the `ChannelRelay<u8>`, its codec, and the session state (§4.2).

## 3. Wire format

Unchanged from the existing binary protocol: Port State `1000`, Ctrl State `1001`, Reset Port
`1010`, Set Port `1011`, Reset Ctrl `1100`, Set Ctrl `1101`. New, using the free high nibbles:

| Message | Direction | Bytes | Reply |
|---|---|---|---|
| Hello | peer → VIA | `11110001` | the VIA sends a state dump |
| Goodbye | peer → VIA | `11110000` | — |
| Shift Out | VIA → peer | `11100000` `b` | exactly one Shift Reply |
| Shift In | VIA → peer | `11100001` | exactly one Shift Reply |
| Shift Out (free-running) | VIA → peer | `11100010` `b` | none |
| Shift Reply (driven) | peer → VIA | `11101000` `b` | — |
| Shift Reply (not driven) | peer → VIA | `11101001` | — |

The exclusive decoder ignores type bytes it doesn't know, and VIA → peer types arriving from the
peer, as the binary decoder does today.

## 4. Design

### 4.1 Codec (`core/src/device/protocol/via.rs`)

- New `ViaProtocolMessage` variants: `Hello`, `Goodbye`, `ShiftOut { data }`, `ShiftIn`,
  `ShiftOutFree { data }`, `ShiftReply { data: Option<u8> }`.
- The binary encoder encodes all of them. The ASCII encoder never receives them (only an
  exclusive VIA creates them); it ignores them, with a `debug_assert!`.
- The binary decoder state machine gains an `exclusive: bool`. With it false, the `1110`/`1111`
  nibbles stay ignored, so `binary` peers see no change. With it true, it decodes Hello, Goodbye
  and the two Shift Replies, including the data byte of a driven reply split across reads.
- New constructors `via::new_exclusive_encoder()` and `via::new_exclusive_decoder()`.
  `new_encoder`/`new_decoder` keep their signatures for the manager.
- Module docs: a section for the exclusive messages.

### 4.2 Device: peer and session (`core/src/device/via6522.rs`)

`protocol_manager: Option<ProtocolManager<_>>` becomes:

```rust
enum Peer {
    None,
    Multipoint(ProtocolManager<ViaProtocolMessage>),
    Exclusive(ExclusivePeer),
}

struct ExclusivePeer {
    transport: Box<dyn Transport>,
    relay: ChannelRelay<u8>,
    encoder: Box<dyn ProtocolMessageEncoder<ViaProtocolMessage>>,
    decoder: Box<dyn ProtocolMessageDecoder<ViaProtocolMessage>>,
    in_session: bool,
    /// Late replies still owed for timed-out or abandoned shifts.
    replies_to_discard: u32,
}
```

- New `attach_exclusive_transport(transport, relay: ChannelRelay<u8>)`. `attach_transport`
  stays for the multipoint protocols.
- `send_to_all` dispatches. For `Exclusive` it sends only while `in_session`, encoding each
  message and sending it with one `send_bytes`, so a message is never split.
- **Polling.** `poll_transports` for `Exclusive`: if `in_session` and
  `!transport.is_connected()`, end the session (below). Then, if the relay isn't empty, drain
  it through the decoder and apply each message in order. Both checks are cheap, which matters
  because `tick` polls twice per cycle.
- **Hello** sets `in_session`, resets `replies_to_discard` to 0, and sends `current_state()`.
  A pending shift still waiting for a reply completes as "not driven", since a restarted peer
  never saw it. A Hello while already in session starts a fresh session the same way.
- **Goodbye, or a closed pipe**, clears `in_session`. A pending shift waiting for a reply
  completes as "not driven", and `replies_to_discard` resets.
- **No echo.** For an exclusive peer, the VIA doesn't send back state the peer itself set:
  - the `PortState` sent from `update_port_a`/`update_port_b`;
  - the `CtrlState` sent from `update_port_{a,b}_ctrl`, `reset_port_{a,b}_ctrl` and
    `set_port_{a,b}_ctrl`.

  Route those sites through an `echo(msg)` helper that is a no-op for exclusive. Changes the VIA
  causes in response, such as a CA2/CB2 handshake released by a CA1/CB1 edge, are still sent.
- `reset()` sends its state dump only in session. A pending shift is dropped; if its reply is
  still due, `replies_to_discard` is incremented.

### 4.3 Device: shift exchange

This applies only to an exclusive VIA in modes `001`, `010`, `101`, `110` and `100`. A new field
holds the shift in progress:

```rust
struct PendingShift {
    shifting_out: bool,
    /// Emulated cycles left before the hardware duration has elapsed.
    cycles_left: u32,
    /// None while the reply is due; Some(data) once known (None = not driven).
    reply: Option<Option<u8>>,
}
```

The edge path's `sr_count` stays 0 for these shifts. That leaves the PHI2 loop in `tick`, with
its sleep, and the T2 branch of `tick_timer_2` inert without touching them. `sr_start` doesn't
set `t2_running` for an exclusive T2 shift, so the shift doesn't use T2's counter. This differs
from the chip, where T2's low byte counts the shift; it's the same gap #700 is to look at.

**Starting a shift** (`sr_start`, on any SR read or write):

1. If a shift is pending, *finish* it (below), waiting for its reply if needed. This happens
   whatever the ACR mode, so firmware that switches the SR off before collecting the last byte
   still gets it.
2. Clear IFR2. If the mode is `000` or external, stop here: external modes use the existing
   edge path (§4.6).
3. Set `cycles_left`: 16 for PHI2 modes, `16 * (N + 2)` for T2 modes, where N is `t2_latch_lo`.
   Set `cb1 = true`.
4. In session, send Shift Out `sr` (`101`, `110`), Shift In (`001`, `010`) or Shift Out
   (free-running) `sr` (`100`). The reply is due, except for free-running mode, which never
   waits for one. Out of session, the reply is "not driven" at once.

   If `send_bytes` fails because the pipe's ring is full, treat the reply as "not driven" at once
   rather than waiting for one that can't come. The transport reporter already counts the drop.

The read handler returns `self.sr` after `sr_start`, so an SR read returns the finished byte.

**Ticking.** `tick` subtracts its cycles from `cycles_left`, saturating, once per call, not per
half-cycle. When `cycles_left` reaches 0 and the reply is known, the shift completes:

- **Shift-in:** a driven reply loads `sr = data` and sets `cb2` to `data & 1`, the last bit the
  peer drove. Not driven loads `0xFF` or `0x00` from the held `cb2`.
- **Shift-out:** `cb2 = sr & 1`. The SR keeps its value, as the edge path's does today.
- IFR2 is set, except in free-running mode. There, the next rotation starts at once if the mode
  is still `100`, sending another Shift Out (free-running).

**Finishing a pending shift early** (step 1 above): if the reply is due, wait for it (§4.4).
Then complete it as above, whatever `cycles_left` is.

**Applying a Shift Reply** (in `poll_transports` or the wait):

- If `replies_to_discard > 0`, decrement it and drop the reply.
- Otherwise, if a shift is waiting for a reply, record the reply. A driven reply to a
  shift-out is a bus conflict: report it, then treat the reply as not driven.
- Otherwise there was no shift: report a protocol error and drop the reply.

### 4.4 The wait

`ExclusivePeer` gets a method that loops until the pending shift's reply is known:

- Drain the relay and apply every decoded message in order, including port messages that came
  before the reply.
- Stop if the reply is now known, or if Goodbye, Hello or a closed pipe ended or restarted the
  session; those complete the shift as "not driven".
- Stop after `reply_timeout` (`Duration::from_millis(100)`, measured with `Instant`). Report
  `TransportError::Protocol("no shift reply within 100 ms")`, treat the shift as not driven,
  and increment `replies_to_discard`.
- Otherwise `std::thread::yield_now()` and go round again. There's no `sleep`: the wait is for
  an event, and the timeout only guards against a stuck peer.

The borrow checker will want the wait written so it doesn't hold `&mut self.peer` while
`apply_message` needs `&mut self`. One way: decode a batch into a `Vec` and then apply it, as
`poll_transports` does today.

The wait runs on the CPU thread inside a bus read or write. While it runs, the run loop can't
see a stop request and the clock throttle falls behind and catches up afterwards. With a working
peer it lasts microseconds; the worst case is the 100 ms timeout. `peek` never waits.

### 4.5 Configuration (`core/src/config/via6522.rs`)

- `Via6522Attributes::protocol` becomes `Option<ViaProtocol>`. Parsing is case-insensitive, as
  now; the error message lists all three values.
- The transport rule is checked on the `TransportSpec` *before* the transport is built, so a pty
  isn't opened and no child is spawned just to be rejected:
  - `ascii`/`binary` with `pipe:` or `pty:`: the current error;
  - `exclusive` with `tcp:`, `unix:` or `pty:`: "via/6522 protocol `exclusive` requires a
    `pipe:` transport".
- `exclusive` with `pipe:` calls `attach_exclusive_transport` with the `Byte` relay, and passes
  `context.error_sender` to the device.
- The default stays `ascii`.

### 4.6 External-clock modes under `exclusive`

The follow-up issue will turn these modes into byte exchanges. Until then they keep the existing
edge behavior. The peer drives CB1 with Set/Reset Ctrl messages, `update_cb1` steps the SR, and
for shift-out the VIA sends CB2 changes. The no-echo rule (§4.2) means the peer doesn't get its
own CB1 edges back. The wiki says these modes work through edges under `exclusive`, for now.

## 5. Work units

Each unit is its own branch and PR, from `origin/main`. Each compiles and passes tests on its own:
Unit 1 only adds codec variants, which the device's `apply_message` ignores until Unit 2.

### Unit 1 — Codec (`via-exclusive-codec`)

- **Files:** `core/src/device/protocol/via.rs`; `core/src/device/via6522.rs`, only an
  `apply_message` arm ignoring the new variants.
- **Work:** §4.1.
- **Tests:** round trips for every new message through the exclusive encoder and decoder,
  including a driven reply split across two `feed` calls. The plain binary decoder ignores
  `0xE0`–`0xFF` type bytes. The exclusive decoder ignores Shift Out/In arriving from a peer, and
  unknown low nibbles.

### Unit 2 — Configuration and session (`via-exclusive-session`)

- **Files:** `core/src/device/via6522.rs`, `core/src/config/via6522.rs`, `core/src/device/mod.rs`
  (export `ViaProtocol` if it lives there), `core/src/transport/mod.rs`
  (`TransportError::Protocol`).
- **Work:** §4.2 and §4.5. In this unit, shifts under `exclusive` still use the edge path, sent
  to the peer in session, so the build stays fully working.
- **Tests:**
  - config: `exclusive` + `pipe:` accepted; `exclusive` + `tcp:`/`unix:`/`pty:` rejected;
    `ascii`/`binary` + `pipe:`/`pty:` still rejected; bad protocol names list three values;
  - device, using `InternalPipeTransport::pair_direct` and a hand-fed `ChannelRelay<u8>` as
    `r6551.rs`'s tests do:
    - nothing is sent before Hello;
    - Hello brings a state dump, and a second Hello another;
    - CPU port writes are sent in session;
    - the peer's port and control changes are applied and not echoed;
    - a CB1 edge from the peer that releases a CB2 handshake is still reported;
    - Goodbye and a disconnected transport end the session.

### Unit 3 — Shift exchange (`via-exclusive-shift`)

- **Files:** `core/src/device/via6522.rs`; a new `util/via_exclusive_peer.py`; the `util/` line
  in `CLAUDE.md`.
- **Work:** §4.3 and §4.4. `util/via_exclusive_peer.py` is a small scripted peer for manual
  testing: it sends Hello and logs every message to stderr. It answers Shift Out with "not
  driven", and answers Shift In with the last byte it was sent, or `0x00` if none. It has a
  `--delay-ms` option that holds each reply back, to exercise the wait and the timeout.
- **Tests:**
  - shift-out sends one Shift Out with the byte and no edge messages;
  - shift-in loads the replied byte;
  - IFR2 isn't set before 16 cycles for `010`/`110`, or before `16*(N+2)` for `001`/`101`, even
    with the reply already received; it is set on the cycle the duration ends;
  - IFR2 isn't set after the duration while the reply is still due;
  - a "not driven" reply, and no session at all, load `0xFF`/`0x00` from the held CB2;
  - an SR read after the duration with the reply in the relay but not yet polled: the read
    returns the replied byte. This is the fixed-cycle-wait case; feed the reply from a thread
    after a short delay so the wait really loops;
  - an SR access before the duration completes the pending shift first;
  - no reply: with the timeout shortened to a few ms, the shift completes as not driven, a
    `TransportError::Protocol` event is sent, and a late reply is discarded and not applied to
    the next shift;
  - Goodbye while a shift is pending completes it as not driven;
  - a driven reply to a Shift Out is reported as a bus conflict;
  - free-running mode sends Shift Out (free-running) once per `16*(N+2)` cycles, never waits for
    a reply, and never sets IFR2;
  - a `binary` VIA's shift tests (`sr_shift_out_phi2_sets_ifr_after_8_ticks`, …) still pass
    unchanged.
- **Burst check** (per the pipe-capacity memory): spawn `/bin/cat` through `PipeTransport` at
  the production capacity, run a state dump followed by a Shift Out back to back, and assert
  every `send_bytes` succeeds.

### Unit 4 — Wiki (`via-exclusive-docs`)

- `doc/src/appendix-via-exclusive-protocol.md` (new), listed under Wire Protocols in
  `SUMMARY.md`. It covers:
  - the `pipe:` transport, Hello/Goodbye and the session;
  - the no-echo rule and the message table;
  - the reply rule, including that free-running Shift Outs take no reply;
  - when a shift completes, with the cycle counts and the datasheet slack;
  - shift-in data and the held CB2 level;
  - the wait on an SR access and the 100 ms timeout;
  - external-clock modes using edges for now.

  Observable behavior only, per the wiki rules: no Rust names, no paths, no issue numbers.
- `doc/src/appendix-via-protocol.md`: a pointer to the new page for single-peer and shift
  register use. Its "Connection semantics" paragraph says `pipe:` is rejected; qualify that
  for `exclusive`.
- `doc/src/io-devices.md`: in the VIA section, the `protocol` values and the transport rule per
  protocol, with a recommendation that SR peers use `exclusive`; a `pipe:` config example.
- `doc/src/appendix-wire-protocols.md`, if it lists the protocols.

## 6. Verification for every unit

- `cargo test --workspace`
- CI's clippy commands with `-D warnings`
- `cargo fmt --all -- --check`
- Units 2 and 3 touch the VIA's `tick`, which runs on every CPU step for a configured VIA. Run a
  quick A/B of the default template (which has a VIA on a Unix socket) against same-day `main`,
  per the clock-bench memory. The multipoint path should be unchanged.

## 7. Manual UAT

- **Unit 2:** configure a VIA with `protocol = "exclusive"` and
  `transport = { pipe = { command = ["python3", "util/via_exclusive_peer.py"] } }`. (In Unit 2,
  the script is a stub that only sends Hello and logs; Unit 3 completes it.) In the debugger,
  write ORB and DDRB and see the logged Port State. Check that `tcp:` and `pty:` with
  `exclusive`, and `pipe:` with `binary`, are rejected with a clear message.
- **Unit 3:** with `util/via_exclusive_peer.py`, shift a byte out in mode `110` and read it back
  in mode `010`, from the debugger's assembler or a small ROM; IFR2 sets each time. Repeat with
  `--delay-ms 20` (the read waits and still returns the byte) and `--delay-ms 500` (a timeout
  error is logged, and the emulator carries on).
- **After Unit 3 (optional):** the Chickadee EEPROM peer (`tools/spi_eeprom.py` in
  ceharris/chickadee-6502), updated to the exclusive protocol and launched over `pipe:`, reads
  and writes Forth blocks correctly in well under a second each.

## 8. Risks

- **The wait hides a stop request.** Bounded by the timeout; acceptable for a peer that answers
  in microseconds.
- **Ring overflow on long port bursts.** One shift is outstanding at a time, so shifts can't
  flood the 256-byte ring. A tight loop of port writes can, as it can for `binary` today.
  Free-running mode at small N and an unthrottled clock sends quickly. Drops are counted, need
  no reply, and so don't desync the session.
- **The no-echo rule** changes what a peer sees compared with `binary`. That's intended; the wiki
  page states it.
