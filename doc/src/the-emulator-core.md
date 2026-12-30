# The Emulator Core

Emma6k pairs a faithful CPU model with a flexibly configurable memory bus and
a growing library of virtual I/O devices. The command-line emulator and the
debugger run programs on this core, and the tracer decodes the execution
traces it records. There are two CPU models, the 65C02 family and the Motorola
6809, and everything around them is shared. Memory and devices are mapped into
the 16-bit address space however a program needs them, devices talk to real or
emulated peripherals over pluggable transports, and execution can be inspected
and controlled through expression-based watchpoints and a recorded instruction
trace.

This chapter starts with the two CPU families and how closely each matches
real hardware, then describes the parts they share.

## Supported Processors

| | 65C02 family | Motorola 6809 |
|---|---|---|
| Variants | CMOS 65C02, WDC 65C02 | MC6809 |
| `cpu-variant` setting | `65C02`, `WDC65C02` | `6809` |
| Shortcut command | `emma65` | `emma09` |
| Data registers | A, X, Y (8-bit) | A, B (8-bit, together the 16-bit D); X, Y (16-bit) |
| Stack | S (8-bit), always in page 1 | S and U (16-bit), anywhere in memory |
| Short addressing | Zero page | Direct page, selected by DP |
| Byte order | Least significant byte first | Most significant byte first |
| Hardware interrupts | NMI, IRQ | NMI, FIRQ, IRQ |
| Software interrupts | `BRK` | `SWI`, `SWI2`, `SWI3` |
| Vectors | `$FFFA`–`$FFFF` | `$FFF2`–`$FFFF` |
| Reset vector | `$FFFC` | `$FFFE` |
| Wait for an interrupt | `WAI` (WDC only) | `CWAI`, `SYNC` |
| Default program | TaliForth 2 | CamelForth |

See [Choosing the CPU](running-the-emulator.md#choosing-the-cpu) for how to
select one.

On either CPU, an opcode the processor doesn't define is a no-op: the
emulator skips it and carries on.

## The 65C02 Family

### 65C02 Variants

- **CMOS 65C02** — the standard CMOS variant, including all instructions added
  over the original NMOS 6502: `BRA`, `STZ`, `TSB`, `TRB`, `PHX`, `PHY`,
  `PLX`, `PLY`, accumulator-mode `INC` and `DEC`, zero-page indirect
  addressing, and `JMP (abs,X)`.

- **WDC 65C02** — the Western Design Center variant, which adds 34 opcodes to
  the CMOS baseline: `STP` (stop the processor), `WAI` (wait for interrupt),
  `BBR0`–`BBR7` and
  `BBS0`–`BBS7` (branch on bit clear/set), and `RMB0`–`RMB7` and `SMB0`–`SMB7`
  (reset/set memory bit).

All 16 addressing modes are supported, including the zero-page relative mode
used by the WDC bit-branch instructions.

Emulating the original NMOS 6502 — its undocumented opcodes, its
read-modify-write double-write behavior, and the various other quirks that
NMOS-focused emulators go to great lengths to reproduce — is explicitly not a
goal of this project. Both variants above are CMOS designs, and an
opcode with no defined CMOS behavior is a no-op here, whatever the NMOS die
happened to do with it. Projects that do emulate the NMOS 6502's undocumented
behavior, if that's what you're looking for, include:

- [VICE](https://vice-emu.sourceforge.io/) — a suite of Commodore computer
  emulators with a cycle-exact 6510/8500 core, illegal opcodes included
- [Mesen](https://www.mesen.ca/) — a NES/Famicom emulator whose 2A03 CPU
  core reproduces the NMOS 6502's unofficial opcodes cycle-accurately
- [Visual6502](http://www.visual6502.org/) — a transistor-level simulation
  of the original NMOS 6502 die, the reference many other emulators validate
  their undocumented-opcode behavior against
- the [NESdev wiki's unofficial opcodes
  reference](https://www.nesdev.org/wiki/CPU_unofficial_opcodes) — a
  well-maintained catalog of the quirks themselves, useful background on
  what's being left out here

### 65C02 Correctness

Emma6k passes the
[Klaus Dormann 65C02 test suite](https://github.com/Klaus2m5/6502_65C02_functional_tests),
which exhaustively exercises every instruction, addressing mode, flag
computation, interrupt sequence, and decimal-mode operation defined by the
65C02 architecture. It also passes the
[Bruce Clark decimal mode test](http://www.6502.org/tutorials/decimal_mode.html),
which independently verifies all 256×256 ADC and SBC operand combinations in
BCD mode against predicted CMOS 65C02 results. Users can rely on Emma6k's
instruction-level behavior matching real hardware.

### 65C02 Interrupts

Emma6k implements the full 65C02 interrupt model:

- **RESET** — restores the CPU to its power-on state: every device on the
  bus is reset to its own power-on state, the stack pointer is set to
  `$FF`, the status register to `I` (interrupts disabled, every other flag
  clear), the cumulative cycle counter is zeroed, and any `STP`/`WAI`-halted
  state is cleared. The program counter is then loaded from the reset vector
  at `$FFFC`/`$FFFD`.
- **NMI** — edge-triggered and latched: the first falling edge sets a pending
  flag that is consumed exactly once, with highest priority over simultaneous
  IRQ.
- **IRQ** — level-triggered and multi-source: multiple devices can
  independently assert and release the IRQ line; the interrupt fires when any
  source is active and the I flag is clear. Each device's IRQ state is polled
  after every instruction.
- **BRK** — software interrupt; sets the B flag in the pushed status byte so
  interrupt handlers can distinguish a BRK from a hardware IRQ.

On interrupt entry the D flag is cleared, matching CMOS 65C02 hardware
behavior.

An optional [priority interrupt
controller](io-devices.md#priority-interrupt-controller-picfinch) can give IRQ
sources their own vectors. It works only with the 65C02.

## The Motorola 6809

### 6809 Instruction Set

Emma6k emulates the MC6809's full documented instruction set and its
addressing modes, including every indexed and indirect form. The Hitachi 6309,
an extended version of the 6809, isn't supported.

### 6809 Correctness

Emma6k passes W. Schwotzer's MC6809 CPU test suite, from the
[flexemu](https://github.com/aladur/flexemu) project. It checks every
addressing mode, and the arithmetic, logic, shift, load, store, `LEA`, `TFR`
and `EXG` instructions with their condition codes. That suite doesn't cover
interrupts, the software interrupt and wait instructions, or cycle counts;
Emma6k's own tests check those.

### 6809 Interrupts

Hardware interrupts are listed here from highest priority to lowest:

| Interrupt | Vector | Masked by | Registers stacked | Masks it sets |
|---|---|---|---|---|
| RESET | `$FFFE` | — | none | I, F |
| NMI | `$FFFC` | — | all | I, F |
| FIRQ | `$FFF6` | F | PC and CC only | I, F |
| IRQ | `$FFF8` | I | all | I |

- **RESET** — resets every device on the bus, zeroes the cumulative cycle
  counter, sets DP to 0, and sets the I and F masks, then loads the program
  counter from the reset vector. The other registers keep their values, so a
  program must load S before it uses the stack.
- **NMI** — edge-triggered and latched. As on real hardware, NMI is disarmed
  from reset until the program first loads S, so that it can't push registers
  through an uninitialized stack pointer. An NMI that arrives earlier stays
  pending until then.
- **FIRQ** — the fast interrupt. It stacks only PC and CC, so its handler must
  save any other register it uses. Devices drive IRQ unless you set
  `interrupt = "firq"`; see [I/O Devices](io-devices.md).
- **IRQ** — level-triggered and multi-source, as on the 65C02.

The E flag in the stacked CC records whether all the registers were stacked,
and `RTI` uses it to restore the right set.

The software interrupts all stack every register:

| Instruction | Vector | Masks it sets |
|---|---|---|
| `SWI` | `$FFFA` | I, F |
| `SWI2` | `$FFF4` | none |
| `SWI3` | `$FFF2` | none |

Two instructions wait for an interrupt:

- **`CWAI`** clears the CC bits you choose, stacks every register, and waits
  for an unmasked interrupt. The interrupt is then serviced without stacking
  again.
- **`SYNC`** waits for any interrupt, masked or not. An unmasked one is
  serviced as usual; a masked one just lets the program continue with the next
  instruction.

## Resetting and Triggering Interrupts

Emma6k resets the CPU automatically before running the first instruction of a
session. While a program runs, any device on the bus can raise an interrupt:
IRQ or NMI on either CPU, and FIRQ on the 6809. The devices bundled with
Emma6k happen to use only IRQ and FIRQ, but the core fully supports NMI from a
device, so a [custom device](for-contributors.md#adding-a-custom-device-module)
can raise one. The debugger's status bar can also trigger a reset or any of
the CPU's interrupts on demand; see [The Debugger](the-debugger.md).

## Clock Speed Simulation

Free-running execution throttles to a configurable target clock frequency by
comparing accumulated emulated cycles against elapsed wall time, sleeping as
needed to match the target rate. Throttling is batched over roughly 1,000
instructions at a time, keeping sleep-syscall overhead negligible while
maintaining sub-millisecond timing granularity. This comfortably covers the
clock speeds of historical 65C02 and 6809 systems, and modern hardware leaves
plenty of headroom. These are the highest speeds measured with no throttling:

| CPU | Device complement | Top speed |
|---|---|---|
| 65C02 | bundled default (32K RAM, 32K ROM, VIA, two ACIAs, LFSR, console) | ~41 MHz |
| 65C02 | minimal (32K RAM, 32K ROM, console only) | ~106 MHz |
| 6809 | bundled default (56K RAM, 8K ROM, console, exit device) | ~122 MHz |

(release build, on a mid-range 2023 laptop CPU — AMD Ryzen 5 7530U, with each
CPU's Forth waiting at its prompt.) Throttling stays accurate until the
requested speed gets close to the top speed, then falls off sharply, because
the host can't execute instructions any faster.

Every polled device adds per-instruction overhead — it's given a chance to
advance its own state after every single instruction — so trimming the 65C02's
default complement down to just RAM, ROM, and a console more than doubled its
top speed. That's also why the two default configurations aren't a fair
comparison of the CPUs: the 6809's has far fewer devices. Expect more polled
devices to pull the top speed down, and a bare-bones setup to push it up. The
program, the host CPU and the build profile matter too — a debug build is
roughly an order of magnitude slower than release — so treat these figures as
a rough guide to your own configuration, not a fixed number.

The target clock speed is set with the `clock-speed-hz` TOML/CLI setting (see
[Running the Emulator](running-the-emulator.md)). It counts CPU cycles per
second, so for a 6809 give the bus (E clock) frequency, not the frequency of
the crystal, which is four times higher. Some familiar reference points:

| Setting | Speed |
|---|---|
| `clock-speed-hz = 895000` | 0.895 MHz — TRS-80 Color Computer (6809) |
| `clock-speed-hz = 1000000` | 1 MHz — about the speed of an Apple II (6502) |
| `clock-speed-hz = 1843200` | 1.8432 MHz — common UART baud-rate crystal; the `emma65` default configuration |
| `clock-speed-hz = 2000000` | 2 MHz — BBC Micro (6502); the `emma09` default configuration |
| omitted | Maximum throughput; no throttling |

## Memory and Bus Configuration

The memory bus is organized around named address regions mapped into the
16-bit address space. Regions can be RAM, ROM (write-protected), or I/O device
windows, configured via TOML or CLI flags (see
[Running the Emulator](running-the-emulator.md)). The bus uses a
most-specific-wins overlap policy: a smaller region always shadows a larger
one at the same addresses, which makes it easy to place a device register
window inside a ROM region. Ambiguous overlaps (same-size regions at the same
addresses) and ROM size mismatches are caught when the configuration is
loaded, before the program ever runs, and reported as a startup error rather
than a silent misconfiguration.

Address resolution is a one-time cost paid when the configuration loads, so
reads and writes at runtime are effectively free regardless of how many
devices are configured — bus overhead stays out of the way of maximum
emulated CPU throughput. By default, accesses to addresses not covered by any
configured region are silently ignored (reads return `0xFF`, writes are
discarded), matching how unpopulated address space typically behaves on real
hardware. Set `unmapped-policy = "error"` (TOML) or `--unmapped-policy error`
(CLI) to instead treat these as bus errors — useful when tracking down a
program that's straying outside its intended memory map. Bus errors (this
setting, and ROM write violations) are reported back to whichever tool is
running the CPU (the command-line emulator or the debugger) so it can
decide how to respond — typically by halting and reporting the error.

## Memory-Mapped I/O Devices

The built-in `ram`, `rom`, `console`, and other device `type`s configurable
from TOML/CLI (see [Running the Emulator](running-the-emulator.md)) share one
configuration surface, so adding a new device type is a matter of plugging
into that same surface — see
[Adding a Custom Device Module](for-contributors.md#adding-a-custom-device-module)
under For Contributors for how to build one.

A device has a small set of capabilities beyond plain memory: it can advance
internal timers and counters in step with CPU time (a VIA's two timers and a
PTM's three are both built on this), assert or release an interrupt line,
signal an NMI, restore itself to a power-on state on reset, and — for devices that talk to
the outside world — begin closing down its connection when the emulator shuts
down. On the 6809, a device's `interrupt` setting chooses whether it drives
IRQ or FIRQ; see [I/O Devices](io-devices.md). The interrupt sections for the
[65C02](#65c02-interrupts) and the [6809](#6809-interrupts) describe how each
CPU responds.

## Execution Tracing

The CPU can record every register snapshot and bus read/write to a compact
[binary trace format](appendix-trace-format.md) as it executes — writing is
offloaded to a background thread so recording does not slow down execution.
Three tools work with these traces:

- The `emma6k` binary (and so `emma65` and `emma09`) writes a trace directly
  to a file with `--trace-file`, for either CPU
- The debugger's Trace window records and displays a scrolling, live view of
  recent execution without stopping the CPU
- The standalone `emma6k-tracer` binary decodes a previously recorded trace
  file into a disassembly listing, optionally annotated with symbols from a
  VICE label file and per-instruction bus operation detail
