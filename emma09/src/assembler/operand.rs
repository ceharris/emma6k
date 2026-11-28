//! Operand syntax and encoding: Motorola syntax, with the rules of ca69
//! (github.com/ceharris/ca69, `src/ca69/insn.c`), whose golden encoding
//! tables this assembler is tested against.
//!
//! - **Immediate** `#expr`: 8 bits (-128 to 255) or 16 bits (-32768 to
//!   65535), by instruction.
//! - **Direct or extended** `expr`: direct when the address is in the
//!   assumed direct page (`SETDP`, page 0 by default) and the instruction
//!   has direct addressing, otherwise extended. `<` (or `dp:`) forces
//!   direct and `>` (or `ext:`) forces extended. Forced direct takes the
//!   address's low byte, checked against the page only after a `SETDP`.
//! - **Indexed** `[offset],R`, `A,R`, `B,R`, `D,R`, `,R+`, `,R++`, `,-R`,
//!   `,--R`, `offset,PC` (the offset as written), `target,PCR` (the offset
//!   from the end of the instruction), and each of these in brackets for
//!   indirect, except `,R+` and `,-R`; and `[address]`, extended indirect.
//!   An unforced constant offset takes the smallest form that holds it: no
//!   offset for 0, then 5, 8 or 16 bits (there's no 5-bit indirect form).
//!   `<<` (or `b5:`), `<` (`b8:`) and `>` (`b16:`) force 5, 8 and 16 bits.
//! - **Relative**: the branch target. Short and long branches are separate
//!   instructions (`BRA`, `LBRA`), so a short branch out of range is an
//!   error.
//! - **Register pair** (TFR, EXG): `r0,r1` from A, B, D, CC, DP, X, Y, U,
//!   S and PC. Registers of different sizes are allowed, as in ca69: the
//!   CPU defines what such a transfer does.
//! - **Register list** (PSHS, PULS, PSHU, PULU): registers from CC, A, B,
//!   D, DP, X, Y, U or S (the other stack's pointer) and PC, in any order,
//!   or `#expr`, the postbyte itself.
//!
//! An operand whose value isn't known yet (a forward reference) takes the
//! largest form; the driver's later passes shrink it once it resolves.

use std::collections::HashMap;

use emma6k_core::asm::eval::evaluate;
use emma6k_core::asm::expr::{Expr, Operand};
use emma6k_core::asm::token::TokenType;
use emma6k_core::asm::{Encoded, Error, Parser};
use emma6k_core::location::Location;

use super::instructions::{ImmediateSize, Instruction, Opcode};

/// The direct page the assembler assumes: page 0 until a `SETDP`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectPage {
    pub page: u8,
    /// True after a `SETDP`: forced direct addresses must then be in the
    /// page.
    pub set: bool,
}

impl DirectPage {
    fn contains(self, value: i64) -> bool {
        (-32768..=0xFFFF).contains(&value) && ((value as u32 >> 8) & 0xFF) as u8 == self.page
    }
}

/// What was written to force an operand's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Force {
    None,
    /// `<`: direct, or an 8-bit offset.
    Lt,
    /// `>`: extended, or a 16-bit offset.
    Gt,
    /// `<<`: a 5-bit offset.
    Shl,
    /// `dp:`
    Dp,
    /// `ext:`
    Ext,
    /// `b5:`
    B5,
    /// `b8:`
    B8,
    /// `b16:`
    B16,
}

impl Force {
    fn spelling(self) -> &'static str {
        match self {
            Force::None => "",
            Force::Lt => "<",
            Force::Gt => ">",
            Force::Shl => "<<",
            Force::Dp => "dp:",
            Force::Ext => "ext:",
            Force::B5 => "b5:",
            Force::B8 => "b8:",
            Force::B16 => "b16:",
        }
    }
}

/// The register after an indexed operand's comma.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexRegister {
    /// X, Y, U or S, numbered as in the postbyte's register field.
    Rr(u8),
    /// `PC`: the offset is as written.
    Pc,
    /// `PCR`: the operand is the target address.
    Pcr,
}

/// An indexed operand's form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexMode {
    /// `offset,R` or `,R`.
    Offset,
    /// `A,R`, `B,R` or `D,R`, with the postbyte's mode bits.
    Accumulator(u8),
    Increment1,
    Increment2,
    Decrement1,
    Decrement2,
}

/// A direct, extended or indexed operand, as written.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryOperand<'a> {
    pub location: Location,
    pub indirect: bool,
    pub force: Force,
    pub force_location: Location,
    pub expr: Option<Expr<'a>>,
    /// The register and form, for an indexed operand.
    pub index: Option<(IndexRegister, IndexMode)>,
}

/// An instruction's operand, as written.
#[derive(Clone, Debug, PartialEq)]
pub enum OperandSyntax<'a> {
    Inherent,
    Immediate(Expr<'a>),
    Memory(MemoryOperand<'a>),
    Branch(Expr<'a>),
    RegisterPair(u8, u8),
    RegisterList(u8),
    RegisterListImmediate(Expr<'a>),
}

fn error_at(location: Location, message: &str) -> Error {
    Error::from(location.line, location.column, message)
}

/// The location of the parser's current token, or of `fallback` at the
/// end of input.
fn here(parser: &Parser, fallback: Location) -> Location {
    parser.peek().map(|t| t.location).unwrap_or(fallback)
}

fn at_end_of_line(parser: &Parser) -> bool {
    matches!(
        parser.peek().map(|t| t.token_type()),
        None | Some(TokenType::Newline)
    )
}

fn is(parser: &Parser, token_type: TokenType) -> bool {
    parser.peek().is_some_and(|t| t.token_type() == token_type)
}

/// The current token's name if it's a symbol.
fn symbol_at(parser: &Parser, offset: usize) -> Option<String> {
    match parser.peek_at(offset)?.token_type() {
        TokenType::Symbol(name) => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

fn expected(parser: &Parser, fallback: Location, what: &str) -> Error {
    error_at(here(parser, fallback), &format!("expected {what}"))
}

/// Parses `instruction`'s operand (the mnemonic, at `location`, is already
/// consumed).
pub fn parse_operand<'a>(
    parser: &mut Parser<'a>,
    instruction: &Instruction,
    location: Location,
) -> Result<OperandSyntax<'a>, Error> {
    let name = instruction.name();
    if instruction.relative8.is_some() || instruction.relative16.is_some() {
        return parse_branch(parser, &name, location);
    }
    if instruction.register_pair.is_some() {
        return parse_register_pair(parser, &name, location);
    }
    if instruction.register_list.is_some() {
        return parse_register_list(parser, instruction, location);
    }
    let memory = instruction.immediate.is_some()
        || instruction.direct.is_some()
        || instruction.extended.is_some()
        || instruction.indexed.is_some();
    if !memory {
        if !at_end_of_line(parser) {
            return Err(error_at(
                here(parser, location),
                &format!("'{name}' takes no operand"),
            ));
        }
        return Ok(OperandSyntax::Inherent);
    }
    if at_end_of_line(parser) {
        return Err(error_at(
            here(parser, location),
            &format!("'{name}' needs an operand"),
        ));
    }
    if is(parser, TokenType::Hash) {
        let hash = parser.advance().unwrap();
        if instruction.immediate.is_none() {
            return Err(error_at(
                hash.location,
                &format!("'{name}' doesn't allow immediate addressing"),
            ));
        }
        return Ok(OperandSyntax::Immediate(parser.parse_expr()?));
    }
    parse_memory_operand(parser, location).map(OperandSyntax::Memory)
}

/// Reads a size-forcing operator or prefix, if there is one.
fn parse_force(parser: &mut Parser) -> (Force, Location) {
    let Some(token) = parser.peek() else {
        return (Force::None, Location::from(0, 0));
    };
    let location = token.location;
    let force = match token.token_type() {
        TokenType::Lesser => Force::Lt,
        TokenType::Greater => Force::Gt,
        TokenType::LesserLesser => Force::Shl,
        TokenType::Symbol(name)
            if parser
                .peek_at(1)
                .is_some_and(|t| t.token_type() == TokenType::Colon) =>
        {
            let force = match name.to_ascii_lowercase().as_str() {
                "dp" => Force::Dp,
                "ext" => Force::Ext,
                "b5" => Force::B5,
                "b8" => Force::B8,
                "b16" => Force::B16,
                _ => return (Force::None, location),
            };
            parser.advance();
            parser.advance();
            return (force, location);
        }
        _ => return (Force::None, location),
    };
    parser.advance();
    (force, location)
}

/// Parses a non-immediate memory operand:
///
/// ```text
/// [force] address                  direct or extended
/// [force] [offset] , register      indexed
/// [ [force] address ]              extended indirect
/// [ [force] [offset] , register ]  indexed indirect
/// ```
fn parse_memory_operand<'a>(
    parser: &mut Parser<'a>,
    location: Location,
) -> Result<MemoryOperand<'a>, Error> {
    let location = here(parser, location);
    let indirect = is(parser, TokenType::LeftBracket);
    if indirect {
        parser.advance();
    }
    let (force, force_location) = parse_force(parser);
    let expr_location = here(parser, location);
    let accumulator = accumulator_offset(parser);
    let mut expr = None;
    if accumulator.is_some() {
        parser.advance();
    } else if !is(parser, TokenType::Comma) {
        expr = Some(parser.parse_expr()?);
    }
    let mut index = None;
    if is(parser, TokenType::Comma) {
        parser.advance();
        index = Some(parse_index_register(
            parser,
            location,
            expr_location,
            expr.is_some(),
            accumulator,
        )?);
    }
    if indirect {
        if !is(parser, TokenType::RightBracket) {
            return Err(expected(parser, location, "']'"));
        }
        parser.advance();
    }
    Ok(MemoryOperand {
        location,
        indirect,
        force,
        force_location,
        expr,
        index,
    })
}

/// An accumulator name followed by a comma: its postbyte mode bits.
fn accumulator_offset(parser: &Parser) -> Option<u8> {
    if !parser
        .peek_at(1)
        .is_some_and(|t| t.token_type() == TokenType::Comma)
    {
        return None;
    }
    match symbol_at(parser, 0)?.as_str() {
        "a" => Some(0x06),
        "b" => Some(0x05),
        "d" => Some(0x0B),
        _ => None,
    }
}

/// The part after an indexed operand's comma: `[- | --] R [+ | ++]`.
fn parse_index_register(
    parser: &mut Parser,
    location: Location,
    expr_location: Location,
    has_offset: bool,
    accumulator: Option<u8>,
) -> Result<(IndexRegister, IndexMode), Error> {
    let mut pre = 0;
    while pre < 2 && is(parser, TokenType::Minus) {
        pre += 1;
        parser.advance();
    }
    let register_location = here(parser, location);
    let register = match symbol_at(parser, 0).as_deref() {
        Some("x") => IndexRegister::Rr(0),
        Some("y") => IndexRegister::Rr(1),
        Some("u") => IndexRegister::Rr(2),
        Some("s") => IndexRegister::Rr(3),
        Some("pc") => IndexRegister::Pc,
        Some("pcr") => IndexRegister::Pcr,
        _ => {
            return Err(expected(
                parser,
                location,
                "index register (X, Y, U, S, PC or PCR)",
            ));
        }
    };
    parser.advance();
    let mut post = 0;
    while pre == 0 && post < 2 && is(parser, TokenType::Plus) {
        post += 1;
        parser.advance();
    }

    let pc = matches!(register, IndexRegister::Pc | IndexRegister::Pcr);
    let mode = if pre > 0 || post > 0 {
        if pc {
            return Err(error_at(
                register_location,
                "PC can't be auto-incremented or auto-decremented",
            ));
        }
        if has_offset || accumulator.is_some() {
            return Err(error_at(
                expr_location,
                "auto-increment and auto-decrement can't have an offset",
            ));
        }
        match (pre, post) {
            (1, _) => IndexMode::Decrement1,
            (2, _) => IndexMode::Decrement2,
            (_, 1) => IndexMode::Increment1,
            _ => IndexMode::Increment2,
        }
    } else if let Some(bits) = accumulator {
        if pc {
            return Err(error_at(
                register_location,
                "an accumulator offset needs X, Y, U or S",
            ));
        }
        IndexMode::Accumulator(bits)
    } else {
        if pc && !has_offset {
            return Err(error_at(
                register_location,
                "PC-relative addressing needs an offset",
            ));
        }
        IndexMode::Offset
    };
    Ok((register, mode))
}

fn parse_branch<'a>(
    parser: &mut Parser<'a>,
    name: &str,
    location: Location,
) -> Result<OperandSyntax<'a>, Error> {
    if at_end_of_line(parser) {
        return Err(error_at(
            here(parser, location),
            &format!("'{name}' needs a target address"),
        ));
    }
    let (force, force_location) = parse_force(parser);
    if force != Force::None {
        return Err(error_at(
            force_location,
            &format!(
                "'{}' can't be used on a branch target; short and long branches are separate instructions ('BRA' and 'LBRA')",
                force.spelling()
            ),
        ));
    }
    Ok(OperandSyntax::Branch(parser.parse_expr()?))
}

/// A TFR/EXG register's postbyte code.
fn pair_register(parser: &mut Parser, location: Location) -> Result<u8, Error> {
    if let Some(token) = parser.peek()
        && token.token_type() == TokenType::Number(0)
    {
        return Err(error_at(
            token.location,
            "the zero register ('0') is a 6309 register",
        ));
    }
    let code = match symbol_at(parser, 0).as_deref() {
        Some("d") => 0x0,
        Some("x") => 0x1,
        Some("y") => 0x2,
        Some("u") => 0x3,
        Some("s") => 0x4,
        Some("pc") => 0x5,
        Some("a") => 0x8,
        Some("b") => 0x9,
        Some("cc") => 0xA,
        Some("dp") => 0xB,
        _ => {
            return Err(expected(
                parser,
                location,
                "register (A, B, D, CC, DP, X, Y, U, S or PC)",
            ));
        }
    };
    parser.advance();
    Ok(code)
}

fn parse_register_pair<'a>(
    parser: &mut Parser<'a>,
    name: &str,
    location: Location,
) -> Result<OperandSyntax<'a>, Error> {
    if at_end_of_line(parser) {
        return Err(error_at(
            here(parser, location),
            &format!("'{name}' needs two registers"),
        ));
    }
    let r0 = pair_register(parser, location)?;
    if !is(parser, TokenType::Comma) {
        return Err(expected(parser, location, "','"));
    }
    parser.advance();
    let r1 = pair_register(parser, location)?;
    Ok(OperandSyntax::RegisterPair(r0, r1))
}

fn parse_register_list<'a>(
    parser: &mut Parser<'a>,
    instruction: &Instruction,
    location: Location,
) -> Result<OperandSyntax<'a>, Error> {
    let name = instruction.name();
    if at_end_of_line(parser) {
        return Err(error_at(
            here(parser, location),
            &format!("'{name}' needs a register list"),
        ));
    }
    if is(parser, TokenType::Hash) {
        parser.advance();
        return Ok(OperandSyntax::RegisterListImmediate(parser.parse_expr()?));
    }
    let own_stack = if instruction.uses_user_stack() {
        "u"
    } else {
        "s"
    };
    let mut mask = 0u8;
    loop {
        let register = symbol_at(parser, 0);
        let bit = match register.as_deref() {
            Some("cc") => 0x01,
            Some("a") => 0x02,
            Some("b") => 0x04,
            Some("d") => 0x06,
            Some("dp") => 0x08,
            Some("x") => 0x10,
            Some("y") => 0x20,
            Some("u") | Some("s") => 0x40,
            Some("pc") => 0x80,
            _ => {
                return Err(expected(
                    parser,
                    location,
                    "register (CC, A, B, D, DP, X, Y, U, S or PC)",
                ));
            }
        };
        if register.as_deref() == Some(own_stack) {
            return Err(error_at(
                here(parser, location),
                &format!(
                    "'{name}' can't push or pull {}, its own stack pointer",
                    own_stack.to_ascii_uppercase()
                ),
            ));
        }
        mask |= bit;
        parser.advance();
        if !is(parser, TokenType::Comma) {
            break;
        }
        parser.advance();
    }
    Ok(OperandSyntax::RegisterList(mask))
}

// ---- Encoding ----

/// What the operand's value must fit, and how it's stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Size {
    /// No bytes: the value must be 0 (a zero indexed offset).
    None,
    /// 8 bits: -128 to 255.
    Byte,
    /// 16 bits: -32768 to 65535.
    Word,
    /// The low byte of an address in the direct page.
    Direct,
    /// A signed 8-bit offset: -128 to 127.
    SignedByte,
    /// A signed 5-bit offset, -16 to 15, in the postbyte's low bits.
    Offset5,
    /// A target address, stored as an 8-bit offset from the end of the
    /// instruction.
    Relative8,
    /// A target address, stored as a 16-bit offset from the end of the
    /// instruction.
    Relative16,
}

impl Size {
    /// Operand bytes after the opcode and postbyte.
    fn len(self) -> u8 {
        match self {
            Size::None | Size::Offset5 => 0,
            Size::Byte | Size::Direct | Size::SignedByte | Size::Relative8 => 1,
            Size::Word | Size::Relative16 => 2,
        }
    }
}

/// One encoding of an instruction: its opcode, optional postbyte, and how
/// its operand is stored.
#[derive(Clone, Copy, Debug)]
struct Form {
    opcode: Opcode,
    postbyte: Option<u8>,
    size: Size,
}

impl Form {
    fn new(opcode: Opcode, postbyte: Option<u8>, size: Size) -> Self {
        Self {
            opcode,
            postbyte,
            size,
        }
    }

    fn len(&self) -> u8 {
        self.opcode.len() + self.postbyte.is_some() as u8 + self.size.len()
    }
}

/// What encoding needs besides the operand.
pub struct Context<'s> {
    pub address: u16,
    pub symbols: &'s HashMap<String, Operand>,
    pub dp: DirectPage,
}

/// The value of `expr`, signed (so `-1` is -1), or `None` while it's
/// unresolved.
fn value(expr: &Expr, ctx: &Context) -> Result<Option<i64>, Error> {
    Ok(evaluate(expr, ctx.symbols)?.map(|v| v as i32 as i64))
}

fn expr_location(expr: &Expr) -> Location {
    expr.token().location
}

/// The signed 16-bit offset from `base` to `target`, wrapping around 64K.
fn wrapped_offset(target: i64, base: u32) -> i64 {
    let d = (target as u32).wrapping_sub(base) & 0xFFFF;
    if d > 0x7FFF {
        d as i64 - 0x10000
    } else {
        d as i64
    }
}

fn check_address(value: i64, location: Location) -> Result<(), Error> {
    if (-32768..=0xFFFF).contains(&value) {
        Ok(())
    } else {
        Err(error_at(
            location,
            &format!("value {value} isn't a 16-bit address (-32768 to 65535)"),
        ))
    }
}

/// Whether `form`, at `address`, can hold the value `v`.
fn fits(form: &Form, v: i64, ctx: &Context) -> bool {
    match form.size {
        Size::None => v == 0,
        Size::Offset5 => (-16..=15).contains(&v),
        Size::SignedByte => (-128..=127).contains(&v),
        Size::Direct => ctx.dp.contains(v),
        Size::Relative8 => {
            if !(-32768..=0xFFFF).contains(&v) {
                return false;
            }
            let end = ctx.address as u32 + form.len() as u32;
            (-128..=127).contains(&wrapped_offset(v, end))
        }
        _ => true,
    }
}

/// Encodes `form` with the operand value `v`, checking that it fits.
fn store(form: &Form, v: i64, location: Location, ctx: &Context) -> Result<Vec<u8>, Error> {
    let mut bytes = form.opcode.bytes();
    let mut postbyte = form.postbyte;
    let end = ctx.address as u32 + form.len() as u32;
    let operand: Vec<u8> = match form.size {
        Size::None => vec![],
        Size::Offset5 => {
            if !(-16..=15).contains(&v) {
                return Err(error_at(
                    location,
                    &format!("offset {v} doesn't fit in 5 bits (-16 to 15)"),
                ));
            }
            postbyte = postbyte.map(|p| p | (v as u8 & 0x1F));
            vec![]
        }
        Size::SignedByte => {
            if !(-128..=127).contains(&v) {
                return Err(error_at(
                    location,
                    &format!("offset {v} doesn't fit in 8 bits (-128 to 127)"),
                ));
            }
            vec![v as u8]
        }
        Size::Byte => {
            if !(-128..=255).contains(&v) {
                return Err(error_at(
                    location,
                    &format!("value {v} doesn't fit in 8 bits (-128 to 255)"),
                ));
            }
            vec![v as u8]
        }
        Size::Word => {
            check_address(v, location)?;
            (v as u16).to_be_bytes().to_vec()
        }
        Size::Direct => {
            check_address(v, location)?;
            if ctx.dp.set && !ctx.dp.contains(v) {
                let page = ctx.dp.page;
                return Err(error_at(
                    location,
                    &format!(
                        "address ${:04X} is not in the direct page (${page:02X}00-${page:02X}FF)",
                        v as u16
                    ),
                ));
            }
            vec![v as u8]
        }
        Size::Relative8 => {
            check_address(v, location)?;
            let d = wrapped_offset(v, end);
            if !(-128..=127).contains(&d) {
                return Err(error_at(
                    location,
                    &format!(
                        "target is {d} bytes away, which doesn't fit in an 8-bit offset (-128 to 127)"
                    ),
                ));
            }
            vec![d as u8]
        }
        Size::Relative16 => {
            check_address(v, location)?;
            (wrapped_offset(v, end) as u16).to_be_bytes().to_vec()
        }
    };
    bytes.extend(postbyte);
    bytes.extend(operand);
    Ok(bytes)
}

/// Encodes one form whose operand is `expr` (or none).
fn encode_form(form: Form, expr: Option<&Expr>, ctx: &Context) -> Result<Encoded, Error> {
    let byte_len = form.len();
    let Some(expr) = expr else {
        return Ok(Encoded {
            byte_len,
            bytes: Some(store(&form, 0, Location::from(0, 0), ctx)?),
        });
    };
    match value(expr, ctx)? {
        Some(v) => Ok(Encoded {
            byte_len,
            bytes: Some(store(&form, v, expr_location(expr), ctx)?),
        }),
        None => Ok(Encoded {
            byte_len,
            bytes: None,
        }),
    }
}

/// Encodes the first of `forms` (smallest to largest) that holds `expr`'s
/// value, or the largest while the value is unresolved.
fn encode_sizable(forms: &[Form], expr: &Expr, ctx: &Context) -> Result<Encoded, Error> {
    let largest = *forms.last().unwrap();
    match value(expr, ctx)? {
        Some(v) => {
            let form = forms
                .iter()
                .find(|f| fits(f, v, ctx))
                .copied()
                .unwrap_or(largest);
            Ok(Encoded {
                byte_len: form.len(),
                bytes: Some(store(&form, v, expr_location(expr), ctx)?),
            })
        }
        None => Ok(Encoded {
            byte_len: largest.len(),
            bytes: None,
        }),
    }
}

/// Encodes `instruction` with `operand` at `ctx.address`.
pub fn encode(
    instruction: &Instruction,
    operand: &OperandSyntax,
    ctx: &Context,
) -> Result<Encoded, Error> {
    let name = instruction.name();
    match operand {
        OperandSyntax::Inherent => encode_form(
            Form::new(instruction.inherent.unwrap(), None, Size::None),
            None,
            ctx,
        ),
        OperandSyntax::Immediate(expr) => {
            let (opcode, size) = instruction.immediate.unwrap();
            let size = match size {
                ImmediateSize::Byte => Size::Byte,
                ImmediateSize::Word => Size::Word,
            };
            encode_form(Form::new(opcode, None, size), Some(expr), ctx)
        }
        OperandSyntax::Branch(expr) => {
            let form = match (instruction.relative8, instruction.relative16) {
                (Some(opcode), _) => Form::new(opcode, None, Size::Relative8),
                (None, Some(opcode)) => Form::new(opcode, None, Size::Relative16),
                (None, None) => unreachable!("parsed as a branch"),
            };
            encode_form(form, Some(expr), ctx)
        }
        OperandSyntax::RegisterPair(r0, r1) => Ok(Encoded {
            byte_len: 2,
            bytes: Some(vec![
                instruction.register_pair.unwrap().opcode,
                r0 << 4 | r1,
            ]),
        }),
        OperandSyntax::RegisterList(mask) => Ok(Encoded {
            byte_len: 2,
            bytes: Some(vec![instruction.register_list.unwrap().opcode, *mask]),
        }),
        OperandSyntax::RegisterListImmediate(expr) => encode_form(
            Form::new(instruction.register_list.unwrap(), None, Size::Byte),
            Some(expr),
            ctx,
        ),
        OperandSyntax::Memory(operand) => {
            if operand.index.is_some() {
                encode_indexed(instruction, &name, operand, ctx)
            } else if operand.indirect {
                encode_extended_indirect(instruction, &name, operand, ctx)
            } else {
                encode_direct_or_extended(instruction, &name, operand, ctx)
            }
        }
    }
}

fn offset_force_not_allowed(operand: &MemoryOperand) -> Error {
    error_at(
        operand.force_location,
        &format!(
            "'{}' sets the size of an indexed offset; it can't be used here",
            operand.force.spelling()
        ),
    )
}

fn encode_direct_or_extended(
    instruction: &Instruction,
    name: &str,
    operand: &MemoryOperand,
    ctx: &Context,
) -> Result<Encoded, Error> {
    let expr = operand.expr.as_ref().expect("a direct or extended address");
    let (direct, extended) = (instruction.direct, instruction.extended);
    if direct.is_none() && extended.is_none() {
        let needs = if instruction.immediate.is_some() {
            "an immediate ('#')"
        } else {
            "an indexed"
        };
        return Err(error_at(
            operand.location,
            &format!("'{name}' needs {needs} operand"),
        ));
    }
    let (opcode, size, mode) = match operand.force {
        Force::Lt | Force::Dp => (direct, Size::Direct, "direct"),
        Force::Gt | Force::Ext => (extended, Size::Word, "extended"),
        Force::None => match (direct, extended) {
            (Some(d), Some(e)) => {
                return encode_sizable(
                    &[
                        Form::new(d, None, Size::Direct),
                        Form::new(e, None, Size::Word),
                    ],
                    expr,
                    ctx,
                );
            }
            (Some(d), None) => (Some(d), Size::Direct, "direct"),
            (_, e) => (e, Size::Word, "extended"),
        },
        _ => return Err(offset_force_not_allowed(operand)),
    };
    let opcode = opcode.ok_or_else(|| {
        error_at(
            operand.location,
            &format!("'{name}' doesn't allow {mode} addressing"),
        )
    })?;
    encode_form(Form::new(opcode, None, size), Some(expr), ctx)
}

fn indexed_opcode(
    instruction: &Instruction,
    name: &str,
    location: Location,
) -> Result<Opcode, Error> {
    instruction.indexed.ok_or_else(|| {
        error_at(
            location,
            &format!("'{name}' doesn't allow indexed addressing"),
        )
    })
}

/// `[address]`: postbyte `$9F` and a 16-bit address.
fn encode_extended_indirect(
    instruction: &Instruction,
    name: &str,
    operand: &MemoryOperand,
    ctx: &Context,
) -> Result<Encoded, Error> {
    let opcode = indexed_opcode(instruction, name, operand.location)?;
    match operand.force {
        Force::None | Force::Gt | Force::Ext => {}
        Force::Lt | Force::Dp => {
            return Err(error_at(
                operand.force_location,
                "there is no direct-page indirect mode; '[address]' is always extended",
            ));
        }
        _ => return Err(offset_force_not_allowed(operand)),
    }
    encode_form(
        Form::new(opcode, Some(0x9F), Size::Word),
        operand.expr.as_ref(),
        ctx,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OffsetSize {
    Unforced,
    Bits5,
    Bits8,
    Bits16,
}

fn forced_offset_size(operand: &MemoryOperand, mode: IndexMode) -> Result<OffsetSize, Error> {
    let at = operand.force_location;
    let spelling = operand.force.spelling();
    match operand.force {
        Force::None => return Ok(OffsetSize::Unforced),
        Force::Dp | Force::Ext => {
            return Err(error_at(
                at,
                &format!(
                    "'{spelling}' selects direct or extended addressing; it can't be used with an indexed operand"
                ),
            ));
        }
        _ => {}
    }
    if operand.expr.is_none() {
        return Err(error_at(
            at,
            &format!("'{spelling}' sets the size of an offset, but there is no offset"),
        ));
    }
    Ok(match operand.force {
        Force::Shl | Force::B5 => {
            let pc = matches!(
                operand.index,
                Some((IndexRegister::Pc | IndexRegister::Pcr, _))
            );
            if mode != IndexMode::Offset || pc {
                return Err(error_at(at, "there is no 5-bit PC-relative offset"));
            }
            if operand.indirect {
                return Err(error_at(at, "there is no 5-bit indirect offset"));
            }
            OffsetSize::Bits5
        }
        Force::Lt | Force::B8 => OffsetSize::Bits8,
        _ => OffsetSize::Bits16,
    })
}

fn encode_indexed(
    instruction: &Instruction,
    name: &str,
    operand: &MemoryOperand,
    ctx: &Context,
) -> Result<Encoded, Error> {
    let opcode = indexed_opcode(instruction, name, operand.location)?;
    let (register, mode) = operand.index.unwrap();
    let size = forced_offset_size(operand, mode)?;
    let ind = if operand.indirect { 0x10 } else { 0 };
    let one = |postbyte: u8| encode_form(Form::new(opcode, Some(postbyte), Size::None), None, ctx);

    let rr = match register {
        IndexRegister::Rr(rr) => rr << 5,
        IndexRegister::Pc | IndexRegister::Pcr => {
            let pcr = register == IndexRegister::Pcr;
            let (short, long) = if pcr {
                (Size::Relative8, Size::Relative16)
            } else {
                (Size::SignedByte, Size::Word)
            };
            let short = Form::new(opcode, Some(0x8C | ind), short);
            let long = Form::new(opcode, Some(0x8D | ind), long);
            let expr = operand.expr.as_ref().expect("PC-relative needs an offset");
            return match size {
                OffsetSize::Unforced => encode_sizable(&[short, long], expr, ctx),
                OffsetSize::Bits8 => encode_form(short, Some(expr), ctx),
                _ => encode_form(long, Some(expr), ctx),
            };
        }
    };

    match mode {
        IndexMode::Increment1 | IndexMode::Decrement1 => {
            if operand.indirect {
                return Err(error_at(
                    operand.location,
                    "indirect auto-increment and auto-decrement must be by 2 ('[,R++]' or '[,--R]')",
                ));
            }
            one(0x80
                | rr
                | if mode == IndexMode::Increment1 {
                    0x00
                } else {
                    0x02
                })
        }
        IndexMode::Increment2 => one(0x81 | rr | ind),
        IndexMode::Decrement2 => one(0x83 | rr | ind),
        IndexMode::Accumulator(bits) => one(0x80 | rr | ind | bits),
        IndexMode::Offset => {
            let Some(expr) = operand.expr.as_ref() else {
                return one(0x84 | rr | ind);
            };
            let none = Form::new(opcode, Some(0x84 | rr | ind), Size::None);
            let five = Form::new(opcode, Some(rr), Size::Offset5);
            let eight = Form::new(opcode, Some(0x88 | rr | ind), Size::SignedByte);
            let sixteen = Form::new(opcode, Some(0x89 | rr | ind), Size::Word);
            match size {
                // The smallest form that holds the offset. A zero offset
                // uses `,R`, the same size as a 5-bit offset and a cycle
                // faster. There's no 5-bit indirect offset.
                OffsetSize::Unforced if operand.indirect => {
                    encode_sizable(&[none, eight, sixteen], expr, ctx)
                }
                OffsetSize::Unforced => encode_sizable(&[none, five, eight, sixteen], expr, ctx),
                OffsetSize::Bits5 => encode_form(five, Some(expr), ctx),
                OffsetSize::Bits8 => encode_form(eight, Some(expr), ctx),
                OffsetSize::Bits16 => encode_form(sixteen, Some(expr), ctx),
            }
        }
    }
}
