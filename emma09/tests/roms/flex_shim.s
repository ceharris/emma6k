; The FLEX entry points W. Schwotzer's 6809 test suite (cputest.asm) calls,
; rebuilt on one output register for emma6k's test harness
; (tests/schwotzer_6809.rs). Written for emma6k; MIT, like the rest of it.
;
; The harness maps a write-only capture device at OUTPUT and stops when PC
; reaches WARMS, where the suite jumps when it's done.

        .setcpu "6809"

OUTPUT  =     $C000
EOT     =     $04

        .org  $CD00
COLDS:  bra   COLDS           ; $CD00, unused
WARMS:  bra   WARMS           ; $CD03: the suite's exit; the harness stops here
        .res  $CD18-*         ; pad to $CD18
PUTCHR: jmp   >PUTC           ; $CD18: print A
        .res  $CD1E-*
PSTRNG: jmp   >PSTR           ; $CD1E: CR/LF, then the EOT-terminated string at X
        .res  $CD24-*
PCRLF:  jmp   >CRLF           ; $CD24: print CR/LF
        .res  $CD39-*
OUTDEC: rts                   ; $CD39, unused by the suite

        .res  $CD80-*
PUTC:   sta   OUTPUT
        rts
CRLF:   pshs  a
        lda   #$0D
        sta   OUTPUT
        lda   #$0A
        sta   OUTPUT
        puls  a,pc
PSTR:   pshs  a
        bsr   CRLF
PSTR1:  lda   ,x+
        cmpa  #EOT
        beq   PSTR2
        sta   OUTPUT
        bra   PSTR1
PSTR2:  puls  a,pc
