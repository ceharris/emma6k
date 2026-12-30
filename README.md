# emma6k

[![CI](https://github.com/ceharris/emma6k/actions/workflows/ci.yml/badge.svg)](https://github.com/ceharris/emma6k/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

Emma6k is an emulator and debugger toolkit for classic 8-bit microprocessors.
It emulates two CPU families: the 65C02, in its CMOS and WDC variants, and the
Motorola 6809. Whichever you choose, you get a complete execution environment
for running and debugging programs, with flexible memory configuration, a rich
set of virtual I/O devices, and expression-based watchpoints.

The project ships six tools built on the same emulator core. All of them
support both CPU families:

- **`emma6k`** — a command-line emulator for running programs directly, with
  `emma65` (65C02) and `emma09` (6809) as shortcuts for one CPU family
- **`emma6k-debugger`** — a graphical debugger (registers, disassembly,
  memory, stack, watchpoints, an assembler, and a live execution trace, in a
  native desktop app) for interactively developing and troubleshooting
  programs
- **`emma6k-tracer`** — a utility that decodes a recorded binary execution
  trace into a human-readable, symbol-annotated disassembly listing
- **`emma6k-display`** — an SDL2 peripheral process that renders the
  character display device (`display`) in its own window when running the
  command-line emulator
- **`emma6k-led-matrix`** — an SDL2 peripheral process that renders the RGB
  LED matrix device (`display/matrix`) in its own window when running the
  command-line emulator
- **`emma6k-lcd-display`** — an SDL2 peripheral process that renders the
  character LCD device (`display/lcd`) in its own window when running the
  command-line emulator

The debugger doesn't need the three peripheral processes: it draws those
devices in panels of its own.

Together the tools form a foundation for building retro-computing tools,
educational simulators, and hardware-in-the-loop test rigs.

## Documentation

The full documentation — installation, the debugger, the emulator core,
I/O devices, running the emulator and its peripherals, and a guide for
contributors adding new device types — is published as a wiki at
https://ceharris.github.io/emma6k/. Its source lives in this
repository under `doc/`, built with [mdBook](https://rust-lang.github.io/mdBook/):

```bash
cargo install mdbook
mdbook build doc      # renders to doc/book/
mdbook serve doc      # or serve it locally with live reload
```
