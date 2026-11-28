//! The 6809's [`Target`] for the shared assembler in `emma6k_core::asm`:
//! mnemonics and operands (see [`super::operand`]), `SETDP`, and the
//! Motorola spellings of the shared directives.

use std::collections::HashMap;

use emma6k_core::asm::eval::evaluate;
use emma6k_core::asm::expr::{Expr, Operand};
use emma6k_core::asm::statement::symbol_name;
use emma6k_core::asm::{ByteOrder, Encoded, Error, Parser, Target};
use emma6k_core::location::Location;

use super::instructions::{Instruction, InstructionTable};
use super::operand::{Context, DirectPage, OperandSyntax, encode, parse_operand};

/// A parsed 6809 instruction: its table entry and operand.
pub type ParsedInstruction<'a> = (Instruction, OperandSyntax<'a>);

/// The 6809's own directives.
#[derive(Clone, Debug, PartialEq)]
pub enum CpuDirective<'a> {
    /// `SETDP page` (or `.setdp`): the direct page the assembler assumes
    /// from here on, for choosing direct addressing and checking forced
    /// direct addresses. Assembly doesn't change DP itself.
    SetDp(Expr<'a>),
}

/// The bare (undotted) directive names and the directives they mean.
const DIRECTIVE_ALIASES: &[(&str, &str)] = &[
    ("org", "org"),
    ("fcb", "byte"),
    ("fcc", "byte"),
    ("fdb", "word"),
    ("rmb", "res"),
    ("equ", "equ"),
    ("setdp", "setdp"),
];

/// The 6809 assembler target.
pub struct Mc6809 {
    table: InstructionTable,
}

impl Mc6809 {
    pub fn new() -> Self {
        Self {
            table: InstructionTable::new(),
        }
    }
}

impl Default for Mc6809 {
    fn default() -> Self {
        Self::new()
    }
}

impl Target for Mc6809 {
    type Instruction<'a> = ParsedInstruction<'a>;
    type Directive<'a> = CpuDirective<'a>;
    type State = DirectPage;

    const WORD_ORDER: ByteOrder = ByteOrder::Big;

    fn parse_instruction<'a>(
        &self,
        parser: &mut Parser<'a>,
    ) -> Result<ParsedInstruction<'a>, Error> {
        let token = parser.advance().unwrap();
        let location = token.location;
        let name = symbol_name(&token);
        let instruction = self.table.get(&name).ok_or_else(|| {
            Error::from(
                location.line,
                location.column,
                &format!("unknown mnemonic '{name}'"),
            )
        })?;
        let operand = parse_operand(parser, instruction, location)?;
        Ok((instruction.clone(), operand))
    }

    fn parse_directive<'a>(
        &self,
        name: &str,
        _location: Location,
        parser: &mut Parser<'a>,
    ) -> Option<Result<CpuDirective<'a>, Error>> {
        (name == "setdp").then(|| parser.parse_expr().map(CpuDirective::SetDp))
    }

    fn directive_alias(&self, name: &str) -> Option<&'static str> {
        let name = name.to_ascii_lowercase();
        DIRECTIVE_ALIASES
            .iter()
            .find(|(alias, _)| *alias == name)
            .map(|(_, directive)| *directive)
    }

    fn initial_state(&self) -> DirectPage {
        DirectPage::default()
    }

    fn apply_directive(
        &self,
        directive: &CpuDirective<'_>,
        state: &mut DirectPage,
        symbols: &HashMap<String, Operand>,
        location: Location,
    ) -> Result<(), Error> {
        let CpuDirective::SetDp(expr) = directive;
        match evaluate(expr, symbols)? {
            Some(page) if page <= 0xFF => {
                *state = DirectPage {
                    page: page as u8,
                    set: true,
                };
                Ok(())
            }
            Some(page) => Err(Error::from(
                location.line,
                location.column,
                &format!("direct page {page} isn't a page number (0 to 255)"),
            )),
            None => Err(Error::from(
                location.line,
                location.column,
                "'SETDP' must not depend on a forward reference",
            )),
        }
    }

    fn encode(
        &self,
        (instruction, operand): &ParsedInstruction<'_>,
        address: u16,
        symbols: &HashMap<String, Operand>,
        state: &DirectPage,
        _location: Location,
    ) -> Result<Encoded, Error> {
        encode(
            instruction,
            operand,
            &Context {
                address,
                symbols,
                dp: *state,
            },
        )
    }
}
