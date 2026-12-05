# VIA Exclusive Protocol

The `exclusive` protocol connects a [VIA](io-devices.md#6522-versatile-interface-adapter-via6522)
(config type `via/6522`) to exactly one peripheral, which the emulator launches as a child
process. Use it for a peripheral that talks to the VIA's shift register, such as an SPI device:
under `exclusive`, a whole byte moves in one message exchange instead of one message per clock
edge, so a peer that takes a little while to answer can't slow the shift down or make it go
wrong.

It's built on the binary encoding of the [VIA Peer Protocol](appendix-via-protocol.md): every
binary message there means the same here. This page covers what `exclusive` adds and changes.

## Connection

`exclusive` requires a `pipe:` transport. The emulator starts the command and connects to it
through the command's standard input and output; its standard error goes to the emulator's own.
Every other transport is rejected when the profile loads, and so is `pipe:` with the `ascii` or
`binary` protocol.

```toml
[[devices]]
type = "via/6522"
address = 0x6000
protocol = "exclusive"
transport = { pipe = { command = ["python3", "/path/to/my_peer.py"] } }
```

The repository's `util/via_exclusive_peer.py` is a small example peer. It logs every message it
receives, answers each shift, and with `--delay-ms N` holds its replies back, which is handy for
seeing how the VIA handles a slow or silent peer.

## Session

The VIA sends nothing to the peer until the peer sends **Hello**. Hello starts a session, and the
VIA answers it with a state dump: Port State A, Ctrl State A, Port State B, Ctrl State B. A
second Hello starts a fresh session and brings another dump, so a peer can send Hello again
whenever it needs to resynchronize.

**Goodbye** ends the session, and so does the peer's process exiting or closing its output.
Outside a session the VIA sends nothing, but it still applies whatever port and control messages
the peer sends.

A reset of the emulated machine sends a fresh state dump if a session is active.

## No echo

Under `ascii` and `binary`, every change goes to every connected peripheral, including the one
that made it. With a single peer that's only noise, so under `exclusive` the VIA doesn't send the
peer back state the peer itself set: a Port State, Set Port, Ctrl State or similar message from
the peer is applied without an answering Port State or Ctrl State.

The VIA still sends:

- changes a program makes, such as writing a port configured for output;
- changes the VIA makes in response to the peer, such as releasing a CB2 handshake when the peer
  drives a CB1 edge.

## Messages

The session and shift messages use the two binary message types the VIA Peer Protocol leaves
free:

| Message                  | Direction  | Format                | Reply                   |
|--------------------------|------------|-----------------------|-------------------------|
| Hello                    | peer → VIA | `11110001`            | the VIA's state dump    |
| Goodbye                  | peer → VIA | `11110000`            | none                    |
| Shift Out                | VIA → peer | `11100000` `bbbbbbbb` | exactly one Shift Reply |
| Shift In                 | VIA → peer | `11100001`            | exactly one Shift Reply |
| Shift Out (free-running) | VIA → peer | `11100010` `bbbbbbbb` | none                    |
| Shift Reply (driven)     | peer → VIA | `11101000` `bbbbbbbb` | —                       |
| Shift Reply (not driven) | peer → VIA | `11101001`            | —                       |

- **Shift Out** carries the byte the VIA shifts out.
- **Shift In** asks the peer for a byte to shift in.
- **Shift Reply (driven)** carries the byte the peer put on the data line (CB2).
- **Shift Reply (not driven)** says the peer left the data line alone.
- **Shift Out (free-running)** carries one rotation of free-running mode.

All the other messages are the VIA Peer Protocol's binary messages. The VIA ignores bytes it
doesn't recognize, and the VIA → peer messages if a peer sends them.

## The reply rule

The peer answers every Shift Out and every Shift In with exactly one Shift Reply, in order, and
never sends a Shift Reply otherwise. Port and control messages may come before the reply; the
VIA applies everything in the order it arrives. Free-running Shift Outs take no reply.

A shift-out has nothing to read, so its usual reply is "not driven". The VIA logs an error for
the device when the rule is broken:

- a driven reply to a Shift Out is a bus conflict: the VIA logs it and treats the reply as not
  driven;
- a Shift Reply with no shift waiting for one is logged and dropped.

## Shifting a byte

This section covers the shift register modes clocked by PHI2 or Timer 2: shift in (`010`,
`001`), shift out (`110`, `101`), and free-running shift out (`100`). As on the real chip, a
program starts a shift by reading or writing the shift register.

When a shift starts, the VIA clears the shift register's interrupt flag (IFR bit 2) and, in a
session, sends Shift Out with the shift register's value or Shift In. The shift then completes,
and IFR bit 2 sets, once both of these have happened:

- the time the hardware shift takes has passed: **16 cycles** in the PHI2 modes, and
  **16 × (N + 2) cycles** in the Timer 2 modes, where N is the value in Timer 2's low latch;
- the peer's reply has arrived.

A program that polls IFR bit 2, or waits for its interrupt, sees the flag no sooner than on real
hardware. One difference from the real chip: a Timer 2 shift under `exclusive` doesn't use Timer
2's counter. Only the low latch matters, and it sets the shift's length.

When the shift completes:

- **Shift in, driven:** the shift register holds the peer's byte, and CB2 holds its lowest bit,
  the last one shifted in.
- **Shift in, not driven:** every bit reads the level CB2 holds, so the shift register reads
  `$FF` if CB2 is high and `$00` if it's low.
- **Shift out:** the shift register keeps its value, and CB2 holds its lowest bit, the last one
  shifted out.

Outside a session there's no one to answer, so a shift completes as not driven once its time has
passed. The same applies if the pipe's buffer to the peer is full and the Shift message can't be
sent.

### Free-running mode

In mode `100` the VIA sends Shift Out (free-running) with the shift register's value at the start
of each rotation, every 16 × (N + 2) cycles, for as long as the mode stays `100`. It never waits
for a reply and never sets IFR bit 2, as on the real chip. Writing the shift register starts a
new rotation with the new byte.

### Reading or writing the shift register early

A shift register access always finishes the shift in progress first, then starts the next one.
If the access comes before the shift's time has passed, the shift completes at once. This
happens even if the program has switched the shift register off in the meantime, so a program
that turns it off before collecting the last byte still gets that byte.

If the peer's reply hasn't arrived yet, the access **waits for it**, with emulated time stopped.
Firmware that waits a fixed number of cycles and then reads the shift register, instead of
polling IFR bit 2, therefore reads the byte the peer sent, provided the reply comes within the
limit below. A peer that answers promptly keeps the wait to microseconds of real time. The
emulator can't be paused or stopped during the wait.

### A peer that doesn't answer

The VIA waits at most **100 ms** of real time for a reply. This limit applies to a shift
register access that's waiting, and to a program polling IFR bit 2 after the shift's time has
passed. When it runs out, the VIA:

- logs an error for the device: `protocol error: no shift reply within 100 ms`;
- completes the shift as not driven;
- discards the late reply when it arrives, so it can't be taken as the answer to a later shift.

The emulator then carries on. A Hello, a Goodbye or the peer's process exiting also ends the
wait at once, completing the shift as not driven. A reset drops a shift in progress, and its
reply is discarded when it comes.

## External-clock modes

In the external-clock modes, `011` and `111`, the peer clocks the shift register. For now these
modes work as they do under the other protocols, one edge at a time:

- the peer drives CB1 with Set Ctrl and Reset Ctrl messages;
- for shift-in, the peer drives CB2 the same way;
- for shift-out, the VIA reports each bit with a CB2 Set Ctrl or Reset Ctrl message.

Because of the no-echo rule, the peer doesn't get its own CB1 edges back.
