//! The 6809 assembler: Motorola syntax, the syntax the 6809 disassembler
//! writes, so a listing from the Disassembly panel assembles back to the
//! same bytes.
//!
//! The scanner, expressions, statement grammar and multi-pass driver are
//! shared with the 6502 in `emma6k_core::asm`; this module is the 6809's
//! [`Target`] for them. Operands follow ca69's rules (see [`operand`] for
//! the forms), and the tests check the encodings against ca69's golden
//! tables, which were made with lwasm.
//!
//! Directives: the shared `.org`, `.byte`, `.word`, `.res` and `=`/`.equ`,
//! their Motorola forms `ORG`, `FCB`, `FCC` (a quoted string), `FDB`,
//! `RMB` and `NAME EQU expr`, and `SETDP page` (or `.setdp`). `*` is the
//! address of the current line. Labels end with a colon.
//!
//! [`Target`]: emma6k_core::asm::Target

mod instructions;
mod operand;
mod target;

#[cfg(test)]
mod tests;

pub use emma6k_core::asm::{AssembledProgram, Error, Segment};
pub use target::Mc6809;

/// Assembles `source`, returning the resulting segments and symbol table, or
/// every error found (not just the first) if assembly fails.
pub fn assemble(source: &str) -> Result<AssembledProgram, Vec<Error>> {
    emma6k_core::asm::assemble(&Mc6809::new(), source)
}
