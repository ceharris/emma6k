# Golden encoding tables

These five files are copied unchanged from ca69, the 6809 assembler at
github.com/ceharris/ca69 (`tests/golden/`, MIT license, the same author as
this project), at commit 13a4f5a. Their expectations were made with lwasm
(lwtools); see ca69's `tests/golden/README.md` for the format.

`tests.rs` assembles each line on its own with this crate's assembler and
compares the bytes: `INSN => BYTES` and `INSN =! BYTES` must produce
`BYTES`, and `INSN => error` must fail. `@org`, `@setdp` and `@equ` set
the line's address, assumed direct page (`SETDP`), and symbols. `@cpu
6809` is the only CPU these files use.

To pick up changes from ca69, copy its `6809-*.gold` files here again.
