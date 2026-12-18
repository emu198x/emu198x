; The test card for the Game Boy, in four greys, and in colour on a Game Boy
; Color or Advance.
;
; It needs no boot ROM, so it doesn't carry Nintendo's logo. Where one is
; installed, start it with --skip-boot-rom.
;
; In colour, each tile takes one of eight palettes of four. The chart's rows
; use two sets of palettes in turn: while one row is drawn, the program fills
; the other set for the row below, four bytes in each line's horizontal blank.

DEF rLCDC EQU $FF40
DEF rSTAT EQU $FF41
DEF rLY   EQU $FF44
DEF rBGP  EQU $FF47
DEF rVBK  EQU $FF4F
DEF rBCPS EQU $FF68
DEF rBCPD EQU $FF69
DEF hMODEL EQU $FF80              ; what the machine left in A: $11 if in colour

SECTION "Entry", ROM0[$0100]
        nop
        jp start

SECTION "Main", ROM0[$0150]
; The screen stays on while the program loads, and the palettes stay white,
; so nothing shows until the card is whole. Each machine stops drawing for a
; few lines between frames, and the copying happens then.
start:
        di
        ld sp, $FFFE
        ldh [hMODEL], a
        ld a, %10010001         ; the screen on, its tiles from $8000
        ldh [rLCDC], a
        xor a
        ldh [rBGP], a           ; white, whatever the tiles say
        ldh a, [hMODEL]
        cp $11
        jr z, colour

        ld hl, $8000
        ld de, greyTiles
        ld b, (greyTilesEnd - greyTiles) / 16
        call copy
        ld hl, $9800
        ld de, greyMap
        ld b, 32 * 18 / 16
        call copy
        ld a, %11100100         ; white, light, dark, black
        ldh [rBGP], a
.wait:
        halt
        jr .wait

colour:
        call between
        ld a, $80               ; every palette white
        ldh [rBCPS], a
        ld b, 64
.white:
        ld a, $FF
        ldh [rBCPD], a
        dec b
        jr nz, .white
        ld hl, $8000
        ld de, colourTiles
        ld b, (colourTilesEnd - colourTiles) / 16
        call copy
        ld hl, $9800
        ld de, colourMap
        ld b, 32 * 18 / 16
        call copy
        ld a, 1                 ; each tile's palette, in the second bank
        ldh [rVBK], a
        ld hl, $9800
        ld de, colourPalettes
        ld b, 32 * 18 / 16
        call copy
        xor a
        ldh [rVBK], a

frame:
        ldh a, [rLY]
        cp 144
        jr nz, frame
        ld a, $80               ; every palette, from the first
        ldh [rBCPS], a
        ld hl, colours
        ld b, 64
.palettes:
        ld a, [hl+]
        ldh [rBCPD], a
        dec b
        jr nz, .palettes
        ld hl, schedule
.next:                          ; a line, where to write, then four bytes
        ld a, [hl+]
        cp $FF
        jr z, frame
        ld d, a
.line:
        ldh a, [rLY]
        cp d
        jr nz, .line
.blank:
        ldh a, [rSTAT]
        and 3
        jr nz, .blank
        ld a, [hl+]
        ldh [rBCPS], a
        ld a, [hl+]
        ldh [rBCPD], a
        ld a, [hl+]
        ldh [rBCPD], a
        ld a, [hl+]
        ldh [rBCPD], a
        ld a, [hl+]
        ldh [rBCPD], a
        jr .next

; Copy b lots of 16 bytes from de to hl, one lot at a time between frames.
copy:
        call between
        ld c, 16
.byte:
        ld a, [de]
        ld [hl+], a
        inc de
        dec c
        jr nz, .byte
        dec b
        jr nz, copy
        ret

; Wait until the screen is between frames, with time left to write.
between:
        ldh a, [rLY]
        cp 144
        jr c, between
        cp 152
        jr nc, between
        ret

greyMap:        INCBIN "grey-map.bin"
greyTiles:      INCBIN "grey-tiles.bin"
greyTilesEnd:
colourMap:      INCBIN "colour-map.bin"
colourPalettes: INCBIN "colour-palettes.bin"
colours:        INCBIN "colours.bin"
schedule:       INCBIN "schedule.bin"
colourTiles:    INCBIN "colour-tiles.bin"
colourTilesEnd:
