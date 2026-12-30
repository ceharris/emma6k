# Introduction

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

Each CPU family comes with a program to try. `emma65` starts TaliForth 2 and
`emma09` starts CamelForth when you run them without a configuration; see
[Running the Emulator](running-the-emulator.md). To learn what the emulator
does for each CPU, see [The Emulator Core](the-emulator-core.md).

Together the tools form a foundation for building retro-computing tools,
educational simulators, and hardware-in-the-loop test rigs.
