; The Emu198x test card for the Atari 2600, built by build.py.
;
; The TIA keeps no picture, so the program draws each line as the beam
; crosses it: the playfield (mirrored, four pixels a block) from tables, the
; colour bars and greys by changing the playfield's colour along the line,
; and the wordmark from both players, six copies of eight pixels side by side.
; Cycle counts in the comments are from the end of the WSYNC that starts the
; line.

VSYNC   = $00
VBLANK  = $01
WSYNC   = $02
NUSIZ0  = $04
NUSIZ1  = $05
COLUP0  = $06
COLUP1  = $07
COLUPF  = $08
COLUBK  = $09
CTRLPF  = $0A
PF0     = $0D
PF1     = $0E
PF2     = $0F
RESP0   = $10
RESP1   = $11
GRP0    = $1B
GRP1    = $1C
HMP0    = $20
HMP1    = $21
VDELP0  = $25
VDELP1  = $26
HMOVE   = $2A

WHITE   = $0E
VBLANK_LINES = 37
OVERSCAN_LINES = 30     ; with 3 of sync, 37 of blanking and the card's 192

pf0     = $FB00
pf1     = $FC00
pf2     = $FD00
sprite  = $FE00

!source "greys.a"

* = $F000
start:  sei
        cld
        ldx #$FF
        txs
        lda #0
clear:  sta $00,x
        dex
        bne clear
        lda #1                  ; mirror the playfield's right half
        sta CTRLPF
        lda #3                  ; three copies, sixteen pixels apart
        sta NUSIZ0
        sta NUSIZ1
        lda #WHITE
        sta COLUP0
        sta COLUP1
        sta COLUPF
        lda #56                 ; player 0 at pixel 56, player 1 at 64
        ldx #0
        jsr place
        lda #64
        ldx #1
        jsr place
        sta WSYNC
        sta HMOVE

frame:  lda #2
        sta VBLANK
        sta VSYNC
        sta WSYNC
        sta WSYNC
        sta WSYNC
        lda #0
        sta VSYNC
        ldx #VBLANK_LINES
blank:  sta WSYNC
        dex
        bne blank
        lda #0
        sta VBLANK
        ldy #0

        ; The border's top: lines 0 to 7.
top:    sta WSYNC
        lda pf0,y
        sta PF0
        lda pf1,y
        sta PF1
        lda pf2,y
        sta PF2
        lda sprite,y
        sta GRP0
        sta GRP1
        iny
        cpy #8
        bne top

        ; The colour bars: lines 8 to 79.
!source "chart.a"

        ; The band's white line, and a line to set the players up.
over:   sta WSYNC
        lda pf0,y
        sta PF0
        lda pf1,y
        sta PF1
        lda pf2,y
        sta PF2
        lda sprite,y
        sta GRP0
        sta GRP1
        iny
        cpy #82
        bne over
        lda #1
        sta VDELP0
        sta VDELP1

        ; The wordmark and name: lines 82 to 110.
!source "band.a"

        ldy #111
under:  sta WSYNC
        lda pf0,y
        sta PF0
        lda pf1,y
        sta PF1
        lda pf2,y
        sta PF2
        lda #0
        sta GRP0
        sta GRP1
        iny
        lda #0
        sta VDELP0
        sta VDELP1

        ; The greys: lines 112 to 135, the colour stepping along the line.
greys:  sta WSYNC
        lda pf0,y
        sta PF0
        lda pf1,y
        sta PF1
        lda pf2,y
        sta PF2           ; 21
        lda #GREY0        ; 23
        nop
        nop
        nop
        nop
        nop               ; 33
        sta COLUPF        ; 36
        lda #GREY1
        nop
        sta COLUPF        ; 43
        lda #GREY2
        nop
        sta COLUPF        ; 50
        lda #GREY3
        nop
        sta COLUPF        ; 57
        lda #WHITE
        nop
        sta COLUPF        ; 64
        iny
        cpy #136
        bne greys

        ; The lines and the border's foot: lines 136 to 191.
foot:   sta WSYNC
        lda pf0,y
        sta PF0
        lda pf1,y
        sta PF1
        lda pf2,y
        sta PF2
        lda sprite,y
        sta GRP0
        sta GRP1
        iny
        cpy #192
        bne foot

        sta WSYNC
        lda #2
        sta VBLANK
        lda #0
        sta PF0
        sta PF1
        sta PF2
        sta GRP0
        sta GRP1
        ldx #OVERSCAN_LINES - 1
overscan:
        sta WSYNC
        dex
        bne overscan
        jmp frame

; Put player X at pixel A: wait in steps of fifteen pixels, then move it the
; rest of the way on the next HMOVE.
place:  sta WSYNC
        sec
divide: sbc #15
        bcs divide
        eor #7
        asl
        asl
        asl
        asl
        sta HMP0,x
        sta RESP0,x
        rts

* = pf0
!binary "tables.bin"

* = $FFFC
        !word start, start
