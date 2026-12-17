; The test card for the Super Nintendo and Super Famicom.
;
; Eight of the chart's colours are in the palette at once. All eight HDMA
; channels run, one a column, and change a colour each before every line.

.p816
.smart

INIDISP = $2100
BGMODE  = $2105
BG1SC   = $2107
BG12NBA = $210B
BG1HOFS = $210D
BG1VOFS = $210E
VMAIN   = $2115
VMADD   = $2116
CGADD   = $2121
TM      = $212C
MDMAEN  = $420B
HDMAEN  = $420C

        .include "sizes.inc"

        .segment "CODE"
start:  sei
        clc
        xce
        rep #$38
        ldx #$1FFF
        txs
        lda #0
        tcd
        sep #$20
        .a8
        .i16
        lda #$80                ; screen off while it is loaded
        sta INIDISP
        stz $4200
        stz HDMAEN

        ldx #$2101              ; clear the picture registers, twice for those
clear:  stz $00,x               ; that take two writes
        stz $00,x
        inx
        cpx #$2134
        bne clear

        lda #$80
        sta VMAIN
        ldx #$0000              ; tiles from word $0000
        stx VMADD
        ldx #$1801
        stx $4300
        ldx #.loword(tiles)
        stx $4302
        stz $4304
        ldx #TILE_BYTES
        stx $4305
        lda #1
        sta MDMAEN

        ldx #$6000              ; the map at word $6000
        stx VMADD
        ldx #.loword(map)
        stx $4302
        ldx #2048
        stx $4305
        sta MDMAEN

        stz CGADD
        ldx #$2202
        stx $4300
        ldx #.loword(colours)
        stx $4302
        ldx #COLOUR_BYTES
        stx $4305
        sta MDMAEN

        ; Channel N: mode 3 to CGADD, so each entry is the colour's number,
        ; twice, then the colour.
        ldx #0
        ldy #.loword(gradients)
channel:
        lda #$03
        sta $4300,x
        lda #$21
        sta $4301,x
        rep #$20
        .a16
        tya
        sta $4302,x
        clc
        adc #GRADIENT_BYTES
        tay
        txa
        clc
        adc #$10
        tax
        sep #$20
        .a8
        stz $42F4,x             ; $4304 of the channel just done
        cpx #$80
        bne channel

        lda #$01
        sta BGMODE
        lda #$60
        sta BG1SC
        stz BG12NBA
        lda #$FF                ; the first line is drawn from line 1
        sta BG1VOFS
        stz BG1VOFS
        lda #$01
        sta TM

blank:  bit $4212               ; start at the top of a frame
        bpl blank
        lda #$FF
        sta HDMAEN
        lda #$0F
        sta INIDISP
stop:   bra stop

nothing:
        rti

map:            .incbin "map.bin"
colours:        .incbin "colours.bin"
gradients:      .incbin "gradients.bin"
tiles:          .incbin "tiles.bin"

        .segment "HEADER"
        .byte "EMU198X TEST CARD    "
        .byte $20, $00, $05, $00, $01, $00, $00
        .word $FFFF, $0000      ; build.py fills in the checksum
        .word 0, 0, nothing, nothing, nothing, nothing, 0, nothing
        .word 0, 0, nothing, 0, nothing, nothing, start, nothing
