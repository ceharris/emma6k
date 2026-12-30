# For Contributors

Emma6k is written in Rust (2024 edition), as a Cargo workspace. Three library
crates make up the emulator:

| Crate | Directory | Contents |
|---|---|---|
| `emma6k-core` | `core/` | Everything that doesn't depend on the CPU: the bus, devices, transports, configuration, execution control, trace format, watchpoints, and the shared part of the assembler |
| `emma65` | the repository root | The 65C02 |
| `emma09` | `emma09/` | The Motorola 6809 |

The programs are front ends built on those libraries:

| Crate | Directory | Contents |
|---|---|---|
| `emma6k` | `cli/` | The command-line emulator (`emma6k`, with its `emma65` and `emma09` wrappers) and `emma6k-tracer` |
| `emma6k-debugger` | `debugger/src-tauri/` | The debugger |
| `emma6k-display`, `emma6k-led-matrix`, `emma6k-lcd-display` | `display/`, `led-matrix/`, `lcd-display/` | The SDL2 peripherals |

A ninth crate, `emma6k-build-info`, is a build-time helper that supplies
version information to the programs. Crates that aren't specific to one CPU
use the `emma6k-` prefix. The three library crates and `emma6k` share a
version number and are released together.

The sections below describe how those pieces fit together internally, for a
contributor adding a new device or working on the emulator core itself; see
[The Emulator Core](the-emulator-core.md) for a feature-level tour of the same
territory. For full type- and function-level detail, see the generated API
documentation for [`emma6k_core`](https://ceharris.github.io/emma6k/api/emma6k_core/),
[`emma65`](https://ceharris.github.io/emma6k/api/emma65/) and
[`emma09`](https://ceharris.github.io/emma6k/api/emma09/).

`emma65` re-exports the whole core as `emma65::emulator`, so code using
`emma65` reaches both through one path. Paths in this chapter that start with
`emulator::` use that re-export. From `emma09`, or in code that should work
with either CPU, name `emma6k_core` directly instead: `emulator::bus` is
`emma6k_core::bus`, and so on.

## CPU

The core never refers to a particular CPU, and the compiler enforces that,
since `emma6k-core` doesn't depend on either CPU crate. A CPU implements the
core's `Processor` trait and embeds a `MachineState`, which holds everything
the CPU doesn't own itself: the bus, interrupt controller, watch evaluator,
breakpoints, clock speed, and cycle count. Everything in `exec` is generic
over `Processor`, and its run loop is compiled separately for each CPU, so
`step()` remains a direct call with no dynamic dispatch on the hot path.

`step()` runs a fixed sequence on every CPU: check breakpoints and
watchpoints, then service a pending reset or the highest-priority unmasked
interrupt if there is one, and otherwise fetch, decode, and execute one
instruction. Afterward it passes the exact cycle count to
`MachineState::finish_cycle()`, which ticks every device by that many cycles
and then polls their interrupt states to refresh the interrupt controller.
While the CPU is waiting or stopped, `MachineState::tick_idle()` does the same
one cycle at a time. This is the mechanism that keeps every device's timers
and interrupt lines synchronized with CPU time without per-cycle callbacks —
see [Device Interfacing](#device-interfacing) below for the device side of
that same contract.

`exec::run()`/`run_from()` drive this loop on a background thread (throttled
to a target `ClockSpeed` by batching cycle-vs-wall-time comparisons over
~1,000 instructions), exposing a `RunHandle`/`RunStopper` for control and a
`CpuLiveSnapshot` read without pausing the CPU; `step_into()`,
`step_over_subroutine()`, `step_over_breakpoint()`, and `step_return()` build
the debugger's single-step commands on top of the same `step()` primitive.

Each CPU crate supplies its own registers, instruction decoder, trace record,
assembler and disassembler, `Config`, and starter templates.

### The 65C02

The 65C02 lives in `emma65`'s `mos6502` module. `mos6502::cpu::Cpu` (also
reachable as `emulator::cpu::Cpu`) is built with `Cpu::builder(variant)`,
which takes a `CpuVariant` (`Cmos65C02` or `Wdc65C02`), a `ClockSpeed`, and a
`Bus`. `cpu::opcodes::decode_table()` builds a fixed `[DecodedOp; 256]` lookup
table once, keyed by opcode byte — decoding an instruction is an array index,
not a match statement, keeping `step()` cheap enough to run unthrottled at
full host speed. Every effective-address computation and ALU operation lives
behind that same table entry's `AddressingMode` and `Mnemonic`, so adding an
instruction is a matter of extending the table and `execute()`'s corresponding
match arm — variant gating (which opcodes exist on CMOS vs. WDC 65C02) is a
property of the table itself, checked once at decode time rather than
scattered through execution.

### The 6809

The 6809 is the `emma09` crate, built only on `emma6k-core`'s public API.
`emma09::cpu::Cpu` is built with `Cpu::builder()`. Its decoder works the same
way, with three 256-entry tables built at compile time: one for unprefixed
opcodes, and one each for the opcodes that follow a `$10` or `$11` prefix
byte. Each entry gives the mnemonic, addressing mode and base cycle count.
Indexed addressing adds the postbyte's extra cycles, computed in
`cpu::indexed`. `emma09::device_registry()` supplies the built-in devices
without `pic/finch`, which depends on the 65C02's IRQ vector.

`emma09` is the example to follow when adding another CPU family.

## Bus

`emulator::bus::BusConfig` is a builder: `.ram()`, `.rom()`, and `.device()`
each add a named `AddressRange`, and `.build()` resolves all 65,536 possible
addresses to their most-specific owner exactly once — consulting
`IoDevice::claims()` on any overlapping device candidate to settle
conditional chip-select — into a flat lookup table. Every subsequent
`Bus::read()`/`write()` the CPU performs is then a single array index into
that table, with no region walk or `claims()` re-check at runtime, so bus
access cost stays effectively constant regardless of how many devices are
configured. This is also the seam that keeps `IoDevice` implementations
decoupled from addressing: a device is only ever handed the absolute bus
address it was invoked with, never told which region it lives in, so the
same device type can be remapped to a different address purely through
configuration. `bus::symbol::load_vice_labels` loads a VICE-format label file
into a `SymbolTable`, shared by the disassembler, the tracer, and the
debugger's address-to-name resolution.

## Device Interfacing

Every device — built-in or custom — implements `IoDevice`
(`emulator::device`), stored in the bus as a boxed trait object behind a
`DeviceId`. Three methods are required: `read`/`write` (always passed the
*absolute* bus address, never a device-relative offset) and `peek`, which
must be side-effect-free since it backs the debugger's Memory panel,
watchpoints, and the disassembler rather than a real CPU access. Everything
else — `tick(cycles)`, `irq_active()`, `take_nmi()`, `reset()`, `patch()`,
`shutdown()`, `claims()` — defaults to a no-op and is opted into only as a
device actually needs it; `tick()` and the two interrupt hooks are the ones
built-in devices rely on most, since they're what the CPU's `step()` calls
into after every instruction (see [CPU](#cpu) above). A device signals NMI by
setting its own internal pending flag on the triggering event and reporting
it once, from `take_nmi()`; it never calls anything on itself to raise an
interrupt directly. Device *construction* is a separate concern from the
`IoDevice` trait: a `DeviceModule` implementation is the piece that turns a
TOML `[[devices]]` entry or `--device` CLI flag into an `IoDevice` instance
and a call to `BusConfig::device()` — see
[Adding a Custom Device Module](#adding-a-custom-device-module) below, which
walks through implementing both halves for a new device type.

## Peripheral Transport

Devices that exchange byte streams with something outside the emulator —
the console, the VIA, the PTM, both ACIAs — hold a `Transport`
(`emulator::transport`), a small byte-stream trait with implementations for
TCP sockets, Unix sockets, PTYs, spawned child processes over a pipe
(`PipeTransport`), and an in-process variant (`InternalPipeTransport`) used
internally to wire a console straight to the host's own stdin/stdout or
terminal window. Every transport's actual I/O runs on its own thread or
async task; a lock-free ring buffer (`ChannelRelay`/`TransportRelay`)
decouples that from the device's synchronous `tick()` call, so a device
drains whatever bytes have arrived — none, one, or a burst — without ever
blocking, and the transport side never blocks waiting for the CPU thread
either. `TransportReporter` surfaces connect/disconnect/error events as
`DeviceEvent`s over a channel obtained from `device_event_channel()`, which
is how the debugger UI shows transport status without polling it. A device
that needs a transport is configured the same way as `EchoDevice` in
[A Device That Uses a Transport](#a-device-that-uses-a-transport) below:
deserialize a `TransportSpec` from the device's attributes and call
`to_transport_with_reporter()` to obtain a connected `Transport` and its
paired relay during `DeviceModule::instantiate()`.

## Configuration

The `emma6k` binary (the `emma6k` package in `cli/`) loads configuration from
all sources (TOML, environment, CLI) and maps the `cpu-variant` setting to a
CPU family. It then builds that family's `EmulatorSession` through the
family's own `Config` (`emma65::emulator::Config` for the 6502,
`emma09::Config` for the 6809) and runs the free loop, in a function that is
generic over `Processor` and so compiled once per CPU. The `emma65` and
`emma09` binaries in the same package are small wrappers that run `emma6k`
with the family fixed. The `emulator::config` module is the integration point
for contributors adding new device types. The `emma6k-tracer` binary
(`cli/src/bin/emma6k-tracer/`) reads a trace file's header to learn its CPU
family, then decodes it with that family's reader and row assembler. The
`emma6k-debugger` crate (`debugger/src-tauri/`) is a thin front end over the
same libraries.

## Other Public Modules

Each CPU crate has an `assembler` and a `disassembler` module, and the
watchpoint pipeline is shared. `emma65::assembler`, `emma65::disassembler` and
`emma65::watch` are re-exports of `mos6502::assembler`,
`mos6502::disassembler` and `emma6k_core::watch`:

- **`assembler`** — assembles source into one or more `.org`-delimited output
  segments plus a symbol table, via `assemble(source)`. Output segments are
  ready to load into emulator memory (e.g. via `Bus::patch`) or round-trip
  through the disassembler for verification. Everything but the instruction
  set is shared, in `emma6k-core`'s `asm` module: the scanner, the statement
  grammar with the `.org`/`.byte`/`.word`/`.res` directives, symbols
  (`FOO = expr`, `FOO .equ expr`, or a label on an instruction), expressions
  (arithmetic, logical, bitwise, and shift operators over symbols and
  literals, the unary `<`/`>` LSB/MSB extractors, and `*` for the current
  line's address), and the multi-pass driver that resolves forward
  references. Each CPU plugs in as an `asm::Target`, which parses its
  mnemonics and operands and encodes each instruction:
  - The 65C02's target (`src/mos6502/assembler/`) adds `.setcpu`,
    picks the zero-page addressing mode once an operand's value is known, and
    stores `.word` low byte first.
  - The 6809's target (`emma09/src/assembler/`) takes Motorola syntax (what
    the 6809 disassembler writes) and the operand rules of the ca69 assembler.
    It adds the Motorola directive spellings (`ORG`, `FCB`, `FCC`, `FDB`,
    `RMB`, `NAME EQU expr`) and `SETDP` for the assumed direct page, and
    stores `.word`/`FDB` high byte first. Its tests assemble ca69's golden
    encoding tables (`emma09/src/assembler/golden/`) and the disassembler's
    every-opcode table back to their bytes.
- **`disassembler`** — decodes bus memory into human-readable instruction
  listings via side-effect-free `peek` reads, sharing the same opcode decode
  table as the CPU (see [CPU](#cpu) above); its `trace`
  submodule reconstructs a disassembly listing from a previously recorded
  binary execution trace, used by `emma6k-tracer` and the
  debugger's Trace window. Both CPUs' disassemblers are organized this way.
- **`watch`** — a self-contained watchpoint expression pipeline: `Scanner` →
  `Vec<Token>` → `Parser` → `Expr` AST → `Compiler` → `Vec<OpCode>` →
  `Evaluator` → `Operand`. The scanner and parser use zero-copy techniques —
  token text slices borrow directly from the source string — so the pipeline
  produces no heap allocations until bytecode emission. `WatchCompiler` and
  `WatchEvaluator` are the primary entry points; `WatchEvaluator` owns
  variable name-to-index mappings and persistent variable storage so that
  watchpoint variables survive across steps.

## Key Dependencies

| Crate               | Purpose                                                             |
|---------------------|-----------------------------------------------------------------------|
| `bitflags`          | Status and condition-code register flag sets                        |
| `thiserror`         | Structured, typed error enums                                       |
| `rand`              | Random fill for uninitialized RAM                                   |
| `tokio`             | Async runtime backing TCP, Unix socket, and PTY transport tasks     |
| `crossbeam-channel` | Sync/async bridge between device `tick()` calls and transport tasks |
| `libc` / `nix`      | PTY and pipe setup on Unix                                          |
| `serde`             | Serialization framework for configuration structs                   |
| `clap`              | CLI argument parsing                                                |
| `figment`           | Multi-source configuration merging (TOML, env vars, CLI)            |
| `tempfile`          | Temporary directory for the default configuration at startup        |

The front ends add a few more. `emma6k-debugger` adds Tauri 2,
`tauri-plugin-dialog`/`tauri-plugin-log`, and (on Linux) `gtk` on the Rust
side, plus a React/TypeScript/Vite frontend in `debugger/frontend` — see
[The Debugger](the-debugger.md). `emma6k-display`, `emma6k-led-matrix` and
`emma6k-lcd-display` each add the `sdl2` crate (which requires SDL2 development
headers to build — see
[Running the Display Peripheral](running-the-display-peripheral.md),
[Running the LED Matrix Peripheral](running-the-led-matrix-peripheral.md) and
[Running the LCD Display Peripheral](running-the-lcd-display-peripheral.md))
and reuse the core's compositing code directly rather than duplicating it.

## Adding a Custom Device Module

A custom device is two pieces: an `IoDevice` implementation (the device
itself) and a `DeviceModule` implementation (the glue that lets it be
configured from TOML/CLI). Device modules are registered with
`DeviceRegistry` before `Config::build()` is called; once registered, a
module's `name()` can appear as the `type` field in a TOML `[[devices]]`
entry or in a CLI `--device` shorthand.

A device doesn't depend on the CPU, so the same one works on both. The
examples use the `emma65` crate's paths; for the 6809, only step 4 differs.

**Step 1** — Implement `IoDevice`. `read`/`write`/`peek` are always passed
the *absolute* bus address, not an offset into the device's own registers —
store the device's own base address (typically via a `with_address()`
builder, matching every built-in device) and compute `address - self.address`
yourself if you have more than one register. `peek()` must be side-effect-free
— it backs the debugger's Memory panel, watchpoints, and the disassembler, so
it must never change device state or interrupt lines the way a real access
might. Beyond those three required methods, override whichever optional ones
your device actually needs — `tick()` for cycle-accurate timing,
`irq_active()`/`take_nmi()` for interrupts, `reset()`/`shutdown()` for
lifecycle, `claims()` for conditional chip-select — all described in
[Memory-Mapped I/O Devices](the-emulator-core.md#memory-mapped-io-devices). Note that both
interrupt hooks are polled by the CPU, not called by the device itself:
`irq_active()` is a live query of your own IRQ state, and `take_nmi()` is
called once per step to report and clear a pending edge that your own code
raised internally (e.g. via a `signal_nmi()`-style helper of your own that
sets a pending flag on the triggering write) — not something a device calls
on itself. Everything else defaults to a no-op.

```rust
use emma65::emulator::IoDevice;

struct BlinkerDevice {
    address: u16,
    on: bool,
}

impl BlinkerDevice {
    fn new() -> Self {
        Self { address: 0, on: false }
    }

    fn with_address(mut self, address: u16) -> Self {
        self.address = address;
        self
    }
}

impl IoDevice for BlinkerDevice {
    fn read(&mut self, _address: u16) -> u8 {
        self.on as u8
    }

    fn write(&mut self, _address: u16, value: u8) {
        self.on = value != 0;
    }

    fn peek(&self, _address: u16) -> u8 {
        self.on as u8
    }

    fn name(&self) -> &str {
        "myvendor/blinker"
    }
}
```

**Step 2** — Implement `DeviceModule`. The trait requires `name()` and an
async
`instantiate()` that receives a `BusConfig` builder, the mapped address, a
`HashMap<String, figment::value::Value>` of configuration attributes, an
`InstantiationContext` (holds the configured clock speed, an error-event
sender, and — for the console only — a pre-built transport slot), and a
shared `DeviceIdAllocator` for obtaining a `DeviceId` that won't collide with
any other configured device. The implementing struct must also be
`Clone + Send + Sync + 'static`.

```rust
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use emma65::emulator::{AddressRange, BusConfig};
use emma65::emulator::bus::DeviceIdAllocator;
use emma65::emulator::config::{DeviceModule, DeviceModuleError, InstantiationContext};

#[derive(Clone)]
struct BlinkerModule;

impl DeviceModule for BlinkerModule {
    fn name(&self) -> &'static str { "myvendor/blinker" }

    async fn instantiate(
        &self,
        bus_config: BusConfig,
        address: u16,
        _attributes: &HashMap<String, figment::value::Value>,
        _context: &InstantiationContext,
        id_allocator: Arc<Mutex<DeviceIdAllocator>>,
    ) -> Result<BusConfig, DeviceModuleError> {
        let device_id = id_allocator.lock().unwrap().next(false);
        bus_config
            .device(
                AddressRange::new(address, address),
                device_id,
                Box::new(BlinkerDevice::new().with_address(address)),
            )
            .map_err(DeviceModuleError::BusConfig)
    }
}
```

**Step 3** — Deserialize attributes from the `HashMap`. Follow the pattern
used by
`RamModule` in `core/src/config/ram.rs` (or `RomModule` in
`core/src/config/rom.rs`): define a serde
`Deserialize` struct, then extract it with `figment::Figment`:

```rust
use figment::providers::Serialized;
use figment::value::{Dict, Value};

#[derive(serde::Deserialize)]
struct BlinkerAttributes {
    color: String
}

let attrs = Dict::from_iter(attributes.clone());
let config: BlinkerAttributes = figment::Figment::new()
.merge(Serialized::defaults(attrs))
.extract()
.map_err( | e| DeviceModuleError::Config(e.to_string())) ?;
```

**Step 4** — Register the module and build:

```rust
let mut registry = emma65::emulator::DeviceRegistry::with_builtins();
registry.register(BlinkerModule);
let session = config.build( & registry).await?;
```

Here `config` is an `emma65::emulator::Config`. For the 6809, use an
`emma09::Config`, and start from the 6809's own registry:

```rust
let mut registry = emma09::device_registry();
```

Once registered, the module is available by name in TOML and CLI
configuration:

```toml
[[devices]]
type = "myvendor/blinker"
address = 0xD000
color = "red"
```

### A Device That Uses a Transport

`BlinkerDevice` never talks to anything outside the emulator, so its module
never touches [Transport Options](io-devices.md#transport-options). A device that does —
follow the pattern used by every built-in transport-attached device (see
`core/src/config/mc6850.rs` for the simplest real example): deserialize
an optional `transport` attribute, convert it to a `TransportSpec`, and hand
it to `TransportSpec::to_transport_with_reporter()` to get back a connected
`Transport` and its paired `TransportRelay`. `EchoDevice` below sends
whatever's written to it out over its transport, and buffers whatever the
transport delivers for the next read — draining the relay from `tick()`,
never from `read()`, so an idle transport never blocks CPU execution (see
[Transport Options](io-devices.md#transport-options) for why that's safe to rely on):

```rust
use std::collections::VecDeque;
use emma65::emulator::{IoDevice, Transport, TransportRelay};

struct EchoDevice {
    address: u16,
    transport: Option<Box<dyn Transport>>,
    relay: Option<TransportRelay>,
    rx_buffer: VecDeque<u8>,
}

impl EchoDevice {
    fn new() -> Self {
        Self { address: 0, transport: None, relay: None, rx_buffer: VecDeque::new() }
    }

    fn with_address(mut self, address: u16) -> Self {
        self.address = address;
        self
    }

    fn attach_transport(&mut self, transport: Box<dyn Transport>, relay: TransportRelay) {
        self.transport = Some(transport);
        self.relay = Some(relay);
    }
}

impl IoDevice for EchoDevice {
    fn read(&mut self, _address: u16) -> u8 {
        self.rx_buffer.pop_front().unwrap_or(0)
    }

    fn write(&mut self, _address: u16, value: u8) {
        if let Some(transport) = self.transport.as_mut() {
            transport.send(value);
        }
    }

    fn peek(&self, _address: u16) -> u8 {
        self.rx_buffer.front().copied().unwrap_or(0)
    }

    fn tick(&mut self, _cycles: u32) {
        if let Some(relay) = self.relay.as_mut() {
            let rx_buffer = &mut self.rx_buffer;
            relay.drain_bytes_into(|b| rx_buffer.push_back(b));
        }
    }

    fn name(&self) -> &str {
        "myvendor/echo"
    }
}
```

```rust
use emma65::emulator::config::{TransportSpec, TransportSpecFormat};

#[derive(Clone)]
struct EchoModule;

#[derive(serde::Deserialize)]
struct EchoAttributes {
    transport: Option<TransportSpecFormat>,
}

impl DeviceModule for EchoModule {
    fn name(&self) -> &'static str { "myvendor/echo" }

    async fn instantiate(
        &self,
        bus_config: BusConfig,
        address: u16,
        attributes: &HashMap<String, figment::value::Value>,
        context: &InstantiationContext,
        id_allocator: Arc<Mutex<DeviceIdAllocator>>,
    ) -> Result<BusConfig, DeviceModuleError> {
        let attrs = figment::value::Dict::from_iter(attributes.clone());
        let config: EchoAttributes = figment::Figment::new()
            .merge(figment::providers::Serialized::defaults(attrs))
            .extract()
            .map_err(|e| DeviceModuleError::Config(e.to_string()))?;

        let transport_spec = config.transport
            .map(TransportSpec::try_from)
            .transpose()
            .map_err(DeviceModuleError::Config)?;

        let device_id = id_allocator.lock().unwrap().next(false);
        let mut device = EchoDevice::new().with_address(address);
        if let Some(transport_spec) = transport_spec {
            let (transport, relay) = transport_spec
                .to_transport_with_reporter(context.pipe_exit_reporter(device_id))
                .await
                .map_err(DeviceModuleError::Transport)?;
            device.attach_transport(transport, relay);
        }

        bus_config
            .device(AddressRange::new(address, address), device_id, Box::new(device))
            .map_err(DeviceModuleError::BusConfig)
    }
}
```

```toml
[[devices]]
type = "myvendor/echo"
address = 0xD100
transport = { pty = { path = "~/.emma/dev/ttyEcho" } }
```
