//! Tests of the 6809 assembler: ca69's golden encoding tables, the
//! disassembler's every-opcode table assembled back to its bytes, and the
//! directives, forward references and diagnostics.

use super::*;
use crate::disassembler::Disassembler;
use emma6k_core::bus::SymbolTable;

const GOLDEN: &[(&str, &str)] = &[
    (
        "6809-inherent.gold",
        include_str!("golden/6809-inherent.gold"),
    ),
    ("6809-memory.gold", include_str!("golden/6809-memory.gold")),
    (
        "6809-indexed.gold",
        include_str!("golden/6809-indexed.gold"),
    ),
    (
        "6809-branches.gold",
        include_str!("golden/6809-branches.gold"),
    ),
    (
        "6809-registers.gold",
        include_str!("golden/6809-registers.gold"),
    ),
];

const EVERY_FORM: &str = include_str!("../disassembler/every_form.txt");

fn assemble_ok(source: &str) -> AssembledProgram {
    assemble(source).unwrap_or_else(|errors| panic!("expected success, got {errors:?}"))
}

fn assemble_err(source: &str) -> Vec<Error> {
    assemble(source).expect_err("expected assembly to fail")
}

/// The bytes of `source`'s only segment.
fn bytes(source: &str) -> Vec<u8> {
    let program = assemble_ok(source);
    assert_eq!(program.segments.len(), 1, "{source}");
    program.segments[0].bytes.clone()
}

/// `line` assembled on its own at `$1000`.
fn one(line: &str) -> Vec<u8> {
    bytes(&format!(" .org $1000\n {line}\n"))
}

/// The first error `line` produces at `$1000`.
fn one_err(line: &str) -> String {
    assemble_err(&format!(" .org $1000\n {line}\n"))[0]
        .message()
        .to_string()
}

fn parse_hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

/// Runs one ca69 golden file: every line must assemble to its recorded
/// bytes, or fail where it says `error`.
fn run_golden(file: &str, text: &str) -> (usize, Vec<String>) {
    let mut org = "$1000".to_string();
    let mut setdp: Option<String> = None;
    let mut equs: Vec<(String, String)> = Vec::new();
    let mut failures = Vec::new();
    let mut checked = 0;
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(directive) = line.strip_prefix('@') {
            let words: Vec<&str> = directive.split_whitespace().collect();
            match words.as_slice() {
                ["cpu", "6809"] => {}
                ["org", addr] => org = addr.to_string(),
                ["setdp", "none"] => setdp = None,
                ["setdp", page] => setdp = Some(page.to_string()),
                ["equ", name, value] => equs.push((name.to_string(), value.to_string())),
                _ => panic!("{file}:{}: unknown directive {line}", number + 1),
            }
            continue;
        }
        let (insn, expectation) = line
            .split_once(" => ")
            .or_else(|| line.split_once(" =! "))
            .unwrap_or_else(|| panic!("{file}:{}: no expectation", number + 1));
        let insn = insn.trim();
        let expectation = expectation.split('#').next().unwrap().trim();
        let mut source = String::new();
        for (name, value) in &equs {
            source.push_str(&format!("{name} = {value}\n"));
        }
        if let Some(page) = &setdp {
            source.push_str(&format!(" SETDP {page}\n"));
        }
        source.push_str(&format!(" .org {org}\n {insn}\n"));
        let got = assemble(&source);
        checked += 1;
        let ok = match (expectation, &got) {
            ("error", Err(_)) => true,
            ("error", Ok(_)) => false,
            (want, Ok(program)) => program.segments[0].bytes == parse_hex(want),
            (_, Err(_)) => false,
        };
        if !ok {
            let detail = match got {
                Ok(program) => format!("{:02x?}", program.segments[0].bytes),
                Err(errors) => format!("{errors:?}"),
            };
            failures.push(format!(
                "{file}:{}: {insn}: want {expectation}, got {detail}",
                number + 1
            ));
        }
    }
    (checked, failures)
}

#[test]
fn ca69_golden_tables_assemble_to_their_bytes() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for (file, text) in GOLDEN {
        let (n, f) = run_golden(file, text);
        checked += n;
        failures.extend(f);
    }
    assert!(checked >= 783, "only {checked} golden lines checked");
    assert!(
        failures.is_empty(),
        "{} of {checked} golden lines failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// PCR postbytes ignore their register bits (`$60`), which the assembler
/// writes as 0, as `lwasm_check.py` allows.
fn pcr_register_bits_only(listing: &str, got: &[u8], want: &[u8]) -> bool {
    if !listing.contains(",PCR") || got.len() != want.len() {
        return false;
    }
    let diffs: Vec<_> = got.iter().zip(want).filter(|(g, w)| g != w).collect();
    diffs.len() == 1 && (diffs[0].0 ^ diffs[0].1) & !0x60 == 0
}

#[test]
fn every_disassembled_form_assembles_back_to_its_bytes() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for line in EVERY_FORM.lines() {
        let (hex, listing) = line.split_once('|').unwrap();
        let listing = listing.trim();
        if listing.starts_with("<ILL>") {
            continue;
        }
        let want = parse_hex(hex);
        checked += 1;
        match assemble(&format!(" .org $1000\n {listing}\n")) {
            Ok(program) => {
                let got = &program.segments[0].bytes;
                if *got != want && !pcr_register_bits_only(listing, got, &want) {
                    failures.push(format!("{listing}: want {want:02X?}, got {got:02X?}"));
                }
            }
            Err(errors) => failures.push(format!("{listing}: {errors:?}")),
        }
    }
    assert!(checked > 350, "only {checked} listings checked");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_program_round_trips_through_the_disassembler() {
    let source = "\
        .org $E000
start:  LDS #$8000
        LDX #message
loop:   LDA ,X+
        BEQ done
        STA >$FFD1
        BRA loop
done:   SWI
message: FCC \"HI\"
        FCB 0
";
    let program = assemble_ok(source);
    let segment = &program.segments[0];
    let disassembler = Disassembler::new();
    let symbols = SymbolTable::new();
    let mut address = segment.origin;
    let mut listing = Vec::new();
    let code_len = (program.symbols.address_for("message").unwrap() - segment.origin) as usize;
    let mut offset = 0;
    while offset < code_len {
        let len = crate::disassembler::instruction_len(&segment.bytes[offset..]).unwrap();
        let line = disassembler.build_line(
            address,
            segment.bytes[offset..offset + len].to_vec(),
            &symbols,
        );
        listing.push(format!("{} {}", line.mnemonic, line.operand_text));
        offset += len;
        address = address.wrapping_add(len as u16);
    }
    assert_eq!(
        listing,
        vec![
            "LDS #$8000",
            "LDX #$E011",
            "LDA ,X+",
            "BEQ $E010",
            "STA $FFD1",
            "BRA $E007",
            "SWI ",
        ]
    );
    assert_eq!(&segment.bytes[code_len..], b"HI\0");
}

#[test]
fn motorola_and_dotted_directives_are_both_accepted() {
    let motorola = bytes(
        "        ORG $2000\n\
         five    EQU 5\n\
                 FCB 1,five,255\n\
                 FDB $1234,label\n\
                 FCC \"AB\"\n\
                 RMB 2\n\
         label:  NOP\n",
    );
    let dotted = bytes(
        "        .org $2000\n\
         five    .equ 5\n\
                 .byte 1,five,255\n\
                 .word $1234,label\n\
                 .byte \"AB\"\n\
                 .res 2\n\
         label:  NOP\n",
    );
    assert_eq!(
        motorola,
        vec![1, 5, 0xFF, 0x12, 0x34, 0x20, 0x0B, b'A', b'B', 0, 0, 0x12]
    );
    assert_eq!(motorola, dotted);
}

#[test]
fn directives_and_mnemonics_are_case_insensitive() {
    assert_eq!(
        bytes(" org $10\n fcb 1\n Lda #2\n lDa 3,X\n"),
        vec![1, 0x86, 2, 0xA6, 0x03]
    );
}

#[test]
fn setdp_selects_direct_addressing_for_its_page() {
    assert_eq!(
        bytes(" SETDP $20\n .org 0\n LDA $2012\n LDA $12\n .setdp 0\n LDA $12\n"),
        vec![0x96, 0x12, 0xB6, 0x00, 0x12, 0x96, 0x12]
    );
}

#[test]
fn setdp_checks_forced_direct_addresses() {
    // Without SETDP a forced direct address is just its low byte.
    assert_eq!(one("LDA <$1234"), vec![0x96, 0x34]);
    let errors = assemble_err(" SETDP $20\n .org 0\n LDA <$1234\n");
    assert!(errors[0].message().contains("not in the direct page"));
}

#[test]
fn setdp_needs_a_known_page_number() {
    let errors = assemble_err(" SETDP page\n .org 0\npage = 1\n");
    assert!(errors[0].message().contains("forward reference"));
    let errors = assemble_err(" SETDP $100\n");
    assert!(errors[0].message().contains("isn't a page number"));
}

#[test]
fn forward_references_shrink_to_direct_and_short_offsets() {
    // Unresolved on the first pass, each takes its largest form, then
    // shrinks once `near` resolves.
    let program = assemble_ok(" .org $1000\n LDA near\n LDA near,X\nafter: NOP\nnear = $10\n");
    assert_eq!(
        program.segments[0].bytes,
        vec![0x96, 0x10, 0xA6, 0x88, 0x10, 0x12]
    );
    assert_eq!(program.symbols.address_for("after"), Some(0x1005));
}

#[test]
fn pcr_offsets_shrink_with_the_code_between() {
    let program = assemble_ok(" .org $1000\n LEAX message,PCR\n RTS\nmessage: FCB 0\n");
    assert_eq!(
        program.segments[0].bytes,
        vec![0x30, 0x8C, 0x01, 0x39, 0x00]
    );
    let far = assemble_ok(" .org $1000\n LEAX message,PCR\n RMB 200\nmessage: FCB 0\n");
    assert_eq!(&far.segments[0].bytes[..4], &[0x30, 0x8D, 0x00, 0xC8]);
}

#[test]
fn indexed_offsets_take_the_smallest_form() {
    assert_eq!(one("LDA 0,X"), vec![0xA6, 0x84]);
    assert_eq!(one("LDA -16,Y"), vec![0xA6, 0x30]);
    assert_eq!(one("LDA 15,U"), vec![0xA6, 0x4F]);
    assert_eq!(one("LDA 16,S"), vec![0xA6, 0xE8, 0x10]);
    assert_eq!(one("LDA -129,X"), vec![0xA6, 0x89, 0xFF, 0x7F]);
    assert_eq!(one("LDA [5,X]"), vec![0xA6, 0x98, 0x05]);
    assert_eq!(one("LDA [0,X]"), vec![0xA6, 0x94]);
    assert_eq!(one("LDA 5,PC"), vec![0xA6, 0x8C, 0x05]);
}

#[test]
fn size_prefixes_force_forms() {
    assert_eq!(one("LDA dp:$12"), vec![0x96, 0x12]);
    assert_eq!(one("LDA ext:$12"), vec![0xB6, 0x00, 0x12]);
    assert_eq!(one("LDA b5:1,X"), vec![0xA6, 0x01]);
    assert_eq!(one("LDA b8:1,X"), vec![0xA6, 0x88, 0x01]);
    assert_eq!(one("LDA b16:1,X"), vec![0xA6, 0x89, 0x00, 0x01]);
    assert!(one_err("LDA dp:1,X").contains("can't be used with an indexed operand"));
    assert!(one_err("LDA b8:$12").contains("sets the size of an indexed offset"));
}

#[test]
fn immediate_operands_accept_negative_values() {
    assert_eq!(one("LDA #-1"), vec![0x86, 0xFF]);
    assert_eq!(one("LDX #-1"), vec![0x8E, 0xFF, 0xFF]);
    assert_eq!(one("LDA #<$1234"), vec![0x86, 0x34]);
    assert_eq!(one("LDA #>$1234"), vec![0x86, 0x12]);
}

#[test]
fn register_lists_and_pairs() {
    assert_eq!(one("PSHS PC,U,Y,X,DP,B,A,CC"), vec![0x34, 0xFF]);
    assert_eq!(one("PULU D,S"), vec![0x37, 0x46]);
    assert_eq!(one("PSHS #$16"), vec![0x34, 0x16]);
    assert_eq!(one("PSHS X,X"), vec![0x34, 0x10]);
    assert_eq!(one("TFR A,DP"), vec![0x1F, 0x8B]);
    assert_eq!(one("EXG D,X"), vec![0x1E, 0x01]);
}

#[test]
fn diagnostics() {
    for (line, message) in [
        ("FROB", "unknown mnemonic 'FROB'"),
        ("BRA *+130", "doesn't fit in an 8-bit offset"),
        (
            "BRA <*",
            "short and long branches are separate instructions",
        ),
        ("BEQ", "needs a target address"),
        (
            "TFR A,Z",
            "expected register (A, B, D, CC, DP, X, Y, U, S or PC)",
        ),
        ("TFR A", "expected ','"),
        ("TFR 0,A", "6309 register"),
        ("PSHS S", "its own stack pointer"),
        ("PULU U", "its own stack pointer"),
        ("PSHS", "needs a register list"),
        ("LDA", "needs an operand"),
        ("NOP 1", "takes no operand"),
        ("STA #1", "doesn't allow immediate addressing"),
        ("LDA #256", "doesn't fit in 8 bits"),
        ("LDX #$10000", "isn't a 16-bit address"),
        ("LEAX $1234", "needs an indexed operand"),
        ("ANDCC $12", "needs an immediate ('#') operand"),
        ("LDA [,X+]", "must be by 2"),
        ("LDA ,PC", "needs an offset"),
        ("LDA ,PC+", "PC can't be auto-incremented"),
        ("LDA A,PCR", "needs X, Y, U or S"),
        ("LDA 1,X+", "can't have an offset"),
        ("LDA [<<1,X]", "no 5-bit indirect offset"),
        ("LDA <<1,PCR", "no 5-bit PC-relative offset"),
        ("LDA <<16,X", "doesn't fit in 5 bits"),
        ("LDA <128,X", "doesn't fit in 8 bits (-128 to 127)"),
        ("LDA [<$12]", "no direct-page indirect mode"),
        ("LDA 1,Q", "expected index register"),
        ("LDA [$12", "expected ']'"),
    ] {
        let got = one_err(line);
        assert!(got.contains(message), "{line}: {got:?}");
    }
}

#[test]
fn errors_carry_the_line() {
    let errors = assemble_err(" .org 0\n NOP\n BRA far\n RMB 200\nfar: NOP\n");
    assert_eq!(errors[0].line(), 3);
}

#[test]
fn symbols_include_labels_and_assignments() {
    let program = assemble_ok("value EQU $40\n ORG $3000\nentry: RTS\n");
    assert_eq!(program.symbols.address_for("entry"), Some(0x3000));
    assert_eq!(program.symbols.address_for("value"), Some(0x40));
}
