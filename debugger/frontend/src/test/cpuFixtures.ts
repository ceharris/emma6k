/**
 * Test fixtures for the CPU description and register snapshots: the 6502's and the 6809's
 * descriptions as the backend sends them (`describe_6502` and `describe_6809` in
 * `debugger/src-tauri/src/cpu.rs`), and a helper that builds a 6502 register snapshot from
 * per-register overrides.
 */
import type { CpuDescription } from "../cpuDescription";
import type { RegisterSnapshot } from "../RegisterPanel";

export const DESCRIPTION_6502: CpuDescription = {
  family: "6502",
  variant: "65C02",
  registers: [
    { name: "A", width_bits: 8, role: "data" },
    { name: "X", width_bits: 8, role: "index" },
    { name: "Y", width_bits: 8, role: "index" },
    { name: "PC", width_bits: 16, role: "pc" },
    { name: "S", width_bits: 8, role: "stack" },
    { name: "P", width_bits: 8, role: "flags" },
  ],
  flags: [
    { label: "N", bit: 7, name: "Negative" },
    { label: "V", bit: 6, name: "Overflow" },
    { label: "-", bit: 5, name: "Unused" },
    { label: "B", bit: 4, name: "Break" },
    { label: "D", bit: 3, name: "Decimal" },
    { label: "I", bit: 2, name: "Interrupt disable" },
    { label: "Z", bit: 1, name: "Zero" },
    { label: "C", bit: 0, name: "Carry" },
  ],
  flags_register: "P",
  interrupt_lines: ["IRQ", "NMI"],
  stack: { pointer: "S", page_fixed: true },
  byte_order: "little",
  max_instruction_len: 3,
  assembler: true,
};

export const DESCRIPTION_6809: CpuDescription = {
  family: "6809",
  variant: "6809",
  registers: [
    { name: "A", width_bits: 8, role: "data" },
    { name: "B", width_bits: 8, role: "data" },
    { name: "D", width_bits: 16, role: "data" },
    { name: "DP", width_bits: 8, role: "data" },
    { name: "X", width_bits: 16, role: "index" },
    { name: "Y", width_bits: 16, role: "index" },
    { name: "U", width_bits: 16, role: "stack" },
    { name: "S", width_bits: 16, role: "stack" },
    { name: "PC", width_bits: 16, role: "pc" },
    { name: "CC", width_bits: 8, role: "flags" },
  ],
  flags: [
    { label: "E", bit: 7, name: "Entire state stacked" },
    { label: "F", bit: 6, name: "FIRQ mask" },
    { label: "H", bit: 5, name: "Half carry" },
    { label: "I", bit: 4, name: "IRQ mask" },
    { label: "N", bit: 3, name: "Negative" },
    { label: "Z", bit: 2, name: "Zero" },
    { label: "V", bit: 1, name: "Overflow" },
    { label: "C", bit: 0, name: "Carry" },
  ],
  flags_register: "CC",
  interrupt_lines: ["IRQ", "FIRQ", "NMI"],
  stack: { pointer: "S", page_fixed: false },
  byte_order: "big",
  max_instruction_len: 5,
  assembler: true,
};

/** 6502 register values, any of which a test can override. */
export interface Registers6502 {
  a: number;
  x: number;
  y: number;
  s: number;
  pc: number;
  p: number;
}

/** A 6502 register snapshot: these defaults, then `overrides`, applied by register. */
export function snapshot6502(
  overrides: Partial<Registers6502> & Partial<Omit<RegisterSnapshot, "values" | "pc">> = {},
): RegisterSnapshot {
  const { a, x, y, s, pc, p, ...rest } = {
    a: 0x42,
    x: 0x01,
    y: 0xff,
    s: 0xfd,
    pc: 0x8000,
    p: 0x20,
    ...overrides,
  };
  return {
    values: { A: a, X: x, Y: y, PC: pc, S: s, P: p },
    pc,
    changed_flags: 0,
    cpu_stopped: false,
    cpu_waiting: false,
    breakpoint_hit: false,
    ...rest,
  };
}

/** 6809 register values, any of which a test can override; D is A:B. */
export interface Registers6809 {
  a: number;
  b: number;
  dp: number;
  x: number;
  y: number;
  u: number;
  s: number;
  pc: number;
  cc: number;
}

/** A 6809 register snapshot: these defaults, then `overrides`, applied by register. */
export function snapshot6809(
  overrides: Partial<Registers6809> & Partial<Omit<RegisterSnapshot, "values" | "pc">> = {},
): RegisterSnapshot {
  const { a, b, dp, x, y, u, s, pc, cc, ...rest } = {
    a: 0x12,
    b: 0x34,
    dp: 0x00,
    x: 0xc000,
    y: 0x0102,
    u: 0x7e00,
    s: 0x7fe1,
    pc: 0xe000,
    cc: 0x54,
    ...overrides,
  };
  return {
    values: { A: a, B: b, D: (a << 8) | b, DP: dp, X: x, Y: y, U: u, S: s, PC: pc, CC: cc },
    pc,
    changed_flags: 0,
    cpu_stopped: false,
    cpu_waiting: false,
    breakpoint_hit: false,
    ...rest,
  };
}
