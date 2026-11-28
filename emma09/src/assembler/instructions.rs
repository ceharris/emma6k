//! The assembler's instruction table, built from the CPU's opcode tables
//! (`cpu::opcodes`), so the two can't disagree: each mnemonic's opcode in
//! each addressing mode it has.

use std::collections::HashMap;

use crate::cpu::opcodes::{AddressingMode, Mnemonic, PAGE1, PAGE2, PAGE3, Page};

/// An opcode with its page prefix: `$A6` (LDA indexed), `$10 $8E` (LDY
/// immediate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opcode {
    pub page: Page,
    pub opcode: u8,
}

impl Opcode {
    /// The opcode's bytes, prefix first.
    pub fn bytes(self) -> Vec<u8> {
        match self.page {
            Page::Page1 => vec![self.opcode],
            Page::Page2 => vec![0x10, self.opcode],
            Page::Page3 => vec![0x11, self.opcode],
        }
    }

    /// The number of opcode bytes, prefix included.
    pub fn len(self) -> u8 {
        self.page.prefix_len() as u8 + 1
    }
}

/// One mnemonic's opcodes, by addressing mode.
#[derive(Clone, Debug, Default)]
pub struct Instruction {
    pub mnemonic: Option<Mnemonic>,
    pub inherent: Option<Opcode>,
    pub immediate: Option<(Opcode, ImmediateSize)>,
    pub direct: Option<Opcode>,
    pub extended: Option<Opcode>,
    pub indexed: Option<Opcode>,
    pub relative8: Option<Opcode>,
    pub relative16: Option<Opcode>,
    pub register_pair: Option<Opcode>,
    pub register_list: Option<Opcode>,
}

impl Instruction {
    /// The mnemonic's upper-case name, for messages.
    pub fn name(&self) -> String {
        self.mnemonic.map(|m| m.to_string()).unwrap_or_default()
    }

    /// True for PSHU and PULU, whose own stack is U.
    pub fn uses_user_stack(&self) -> bool {
        matches!(self.mnemonic, Some(Mnemonic::Pshu | Mnemonic::Pulu))
    }
}

/// The size of an instruction's immediate operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImmediateSize {
    Byte,
    Word,
}

/// Mnemonics that name another instruction (`LSL` is `ASL`, `BHS` is
/// `BCC`), lowercase.
const ALIASES: &[(&str, &str)] = &[
    ("lsl", "asl"),
    ("lsla", "asla"),
    ("lslb", "aslb"),
    ("bhs", "bcc"),
    ("blo", "bcs"),
    ("lbhs", "lbcc"),
    ("lblo", "lbcs"),
];

/// Every mnemonic, keyed by its lowercase name.
pub struct InstructionTable {
    instructions: HashMap<String, Instruction>,
}

impl InstructionTable {
    pub fn new() -> Self {
        let mut instructions: HashMap<String, Instruction> = HashMap::new();
        for (page, table) in [
            (Page::Page1, &PAGE1),
            (Page::Page2, &PAGE2),
            (Page::Page3, &PAGE3),
        ] {
            for (opcode, info) in table.iter().enumerate() {
                if matches!(info.mnemonic, Mnemonic::Invalid | Mnemonic::Interrupt) {
                    continue;
                }
                let name = info.mnemonic.to_string().to_ascii_lowercase();
                let entry = instructions.entry(name).or_default();
                entry.mnemonic = Some(info.mnemonic);
                let op = Some(Opcode {
                    page,
                    opcode: opcode as u8,
                });
                let slot = match info.mode {
                    AddressingMode::Inherent => &mut entry.inherent,
                    AddressingMode::Immediate8 | AddressingMode::Immediate16 => {
                        let size = if info.mode == AddressingMode::Immediate8 {
                            ImmediateSize::Byte
                        } else {
                            ImmediateSize::Word
                        };
                        entry.immediate = op.map(|op| (op, size));
                        continue;
                    }
                    AddressingMode::Direct => &mut entry.direct,
                    AddressingMode::Extended => &mut entry.extended,
                    AddressingMode::Indexed => &mut entry.indexed,
                    AddressingMode::Relative8 => &mut entry.relative8,
                    AddressingMode::Relative16 => &mut entry.relative16,
                    AddressingMode::RegisterPair => &mut entry.register_pair,
                    AddressingMode::RegisterList => &mut entry.register_list,
                };
                *slot = op;
            }
        }
        for (alias, name) in ALIASES {
            let entry = instructions[*name].clone();
            instructions.insert(alias.to_string(), entry);
        }
        Self { instructions }
    }

    /// The instruction `name` (any case) names, if any.
    pub fn get(&self, name: &str) -> Option<&Instruction> {
        self.instructions.get(&name.to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_each_documented_mode() {
        let table = InstructionTable::new();
        let lda = table.get("LDA").unwrap();
        assert_eq!(lda.immediate.unwrap().0.opcode, 0x86);
        assert_eq!(lda.immediate.unwrap().1, ImmediateSize::Byte);
        assert_eq!(lda.direct.unwrap().opcode, 0x96);
        assert_eq!(lda.indexed.unwrap().opcode, 0xA6);
        assert_eq!(lda.extended.unwrap().opcode, 0xB6);
        let ldy = table.get("ldy").unwrap();
        assert_eq!(ldy.immediate.unwrap().0.bytes(), vec![0x10, 0x8E]);
        assert_eq!(ldy.immediate.unwrap().1, ImmediateSize::Word);
        assert_eq!(
            table.get("lbeq").unwrap().relative16.unwrap().bytes(),
            vec![0x10, 0x27]
        );
        assert_eq!(
            table.get("lbra").unwrap().relative16.unwrap().bytes(),
            vec![0x16]
        );
        assert_eq!(
            table.get("cmpu").unwrap().extended.unwrap().bytes(),
            vec![0x11, 0xB3]
        );
        assert!(table.get("nop").unwrap().inherent.is_some());
        assert!(table.get("leax").unwrap().direct.is_none());
    }

    #[test]
    fn aliases_name_the_same_opcodes() {
        let table = InstructionTable::new();
        assert_eq!(table.get("lsl").unwrap().direct.unwrap().opcode, 0x08);
        assert_eq!(table.get("lslb").unwrap().inherent.unwrap().opcode, 0x58);
        assert_eq!(table.get("bhs").unwrap().relative8.unwrap().opcode, 0x24);
        assert_eq!(
            table.get("lblo").unwrap().relative16.unwrap().bytes(),
            vec![0x10, 0x25]
        );
    }

    #[test]
    fn invalid_opcodes_and_interrupts_have_no_mnemonic() {
        let table = InstructionTable::new();
        assert!(table.get("<ill>").is_none());
        assert!(table.get("<int>").is_none());
        assert!(table.get("hcf").is_none());
    }
}
