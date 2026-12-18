; The test card for the NES.
;
; The picture is still: everything is loaded with the screen off, then the
; program waits. Each 16-pixel square takes one of four palettes of three
; colours, which is all the colour the background has.

PPUCTRL   = $2000
PPUMASK   = $2001
PPUSTATUS = $2002
PPUSCROLL = $2005
PPUADDR   = $2006
PPUDATA   = $2007
SOURCE    = $00             ; a pointer, in zero page

        .segment "HEADER"
        .byte "NES", $1A
        .byte 2                 ; 32 KB of program
        .byte 1                 ; 8 KB of tiles
        .byte 0, 0              ; no mapper
        .byte 0, 0, 0, 0, 0, 0, 0, 0

        .segment "CODE"
reset:  sei
        cld
        ldx #$FF
        txs
        inx
        stx PPUCTRL             ; no interrupts, and the screen off
        stx PPUMASK
        ; The PPU ignores writes until it has drawn two frames.
:       bit PPUSTATUS
        bpl :-
:       bit PPUSTATUS
        bpl :-

        lda #$3F                ; the background palettes
        sta PPUADDR
        stx PPUADDR
:       lda colours,x
        sta PPUDATA
        inx
        cpx #16
        bne :-

        lda #$20                ; the screen and its palette choices
        sta PPUADDR
        lda #0
        sta PPUADDR
        lda #<map
        sta SOURCE
        lda #>map
        sta SOURCE+1
        ldx #4
        ldy #0
:       lda (SOURCE),y
        sta PPUDATA
        iny
        bne :-
        inc SOURCE+1
        dex
        bne :-

        lda #0                  ; draw from the top-left corner
        sta PPUSCROLL
        sta PPUSCROLL
:       bit PPUSTATUS           ; and start at the top of a frame
        bpl :-
        lda #%00001010          ; the background, all the way to the left
        sta PPUMASK
forever:
        jmp forever

nmi:
irq:    rti

colours:        .incbin "colours.bin"
map:            .incbin "map.bin"

        .segment "CHARS"
        .incbin "tiles.bin"

        .segment "VECTORS"
        .word nmi, reset, irq
