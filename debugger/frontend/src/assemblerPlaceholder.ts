/**
 * The example program the Assembler panel's empty editor shows, in the syntax of the
 * loaded CPU family's assembler. Before a session loads, the 6502's, matching the
 * backend's default.
 */
export function assemblerPlaceholder(family: string | undefined): string {
  if (family === "6809") {
    return [
      "; 6809 assembly: Motorola mnemonics and operands.",
      "; Directives: ORG FCB FDB FCC RMB EQU SETDP, or .org .byte .word .res",
      "        ORG $C000",
      "start:  LDX #message",
      "loop:   LDA ,X+",
      "        BNE loop",
      "        SWI",
      'message: FCC "HI"',
      "        FCB 0",
    ].join("\n");
  }
  return [
    "; 65C02 assembly.",
    "; Directives: .org .byte .word .res",
    "        .org $0200",
    "start:  LDX #0",
    "loop:   LDA message,X",
    "        BEQ done",
    "        INX",
    "        BRA loop",
    "done:   BRK",
    'message: .byte "HI", 0',
  ].join("\n");
}
