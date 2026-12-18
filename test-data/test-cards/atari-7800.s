; The test card for the Atari 7800.
;
; MARIA draws the card from display lists in this cartridge, one zone a line.
; Each line's objects take one of eight palettes, and the card needs more
; colours than eight palettes hold, so the program counts lines and changes
; palettes as the screen is drawn. build.py cuts the card into stretches, each
; with four palettes: the even stretches use palettes 0 to 3 and the odd ones 4
; to 7, so while one stretch is on the screen the next one's palettes can be
; written, three registers a line.

BACKGRND = $20
WSYNC    = $24
MSTAT    = $28              ; bit 7 is set in the vertical blank
DPPH     = $2C
DPPL     = $30
CTRL     = $3C
SPARE    = $80              ; RAM, for a line's unused writes

MARIA    = $5000            ; these three as build.py places them
LINES    = $4800
COUNT    = 8 + 224          ; blank lines above the card, and the card

* = $4000
reset:  sei
        cld
        ldx #$FF
        txs
        lda #$60            ; no DMA while the pointers are set
        sta CTRL
        lda #>MARIA
        sta DPPH
        lda #<MARIA
        sta DPPL
        lda #$00
        sta BACKGRND
        lda #$40            ; DMA on, 160A
        sta CTRL

frame:  bit MSTAT           ; wait for the vertical blank
        bpl frame
        ; The first two stretches' palettes, all eight.
        ldy #23
first:  ldx registers,y
        lda colours,y
        sta $00,x
        dey
        bpl first
picture:
        bit MSTAT           ; and for the picture to start
        bmi picture
        ldy #0
line:   sta WSYNC
        ldx LINES,y
        lda LINES+$100,y
        sta $00,x
        ldx LINES+$200,y
        lda LINES+$300,y
        sta $00,x
        ldx LINES+$400,y
        lda LINES+$500,y
        sta $00,x
        iny
        cpy #COUNT
        bne line
        jmp frame

nothing:
        rti

registers:
        !byte $21, $22, $23, $25, $26, $27, $29, $2A, $2B, $2D, $2E, $2F
        !byte $31, $32, $33, $35, $36, $37, $39, $3A, $3B, $3D, $3E, $3F
colours:
        !binary "first.bin"

* = LINES
        !binary "lines.bin"

* = MARIA
        !binary "maria.bin"

* = $FFFA
        !word nothing, reset, nothing
