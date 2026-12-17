; The test card for the Neo Geo AES.
;
; The whole picture is sprites, because that is all this machine has: twenty
; strips, each 14 tiles tall. Every tile can have a palette of its own, so the
; chart's colours are all on screen at once and nothing has to change.

VRAM_ADDRESS    equ     $3C0000
VRAM_DATA       equ     $3C0002
VRAM_STEP       equ     $3C0004
WATCHDOG        equ     $300001
PALETTES        equ     $400000

        include "sizes.inc"

; From address 0, where the processor reads its vectors.
        dc.l    $0010F300,$C00402,$C00408,$C0040E,$C00414
        dcb.l   4,$C00426
        dc.l    $C0041A,$C00420
        dcb.l   4,$C00426
        dc.l    $C0042C
        dcb.l   8,$C00426
        dc.l    $C00432,frame,ignore,ignore
        dcb.l   36,$C00426

        dc.b    "NEO-GEO",0
        dc.w    $1980                   ; this card's number
        dc.l    $80000
        dc.l    $108000                 ; nothing to keep in backup memory
        dc.w    0
        dc.b    1                       ; the card opens by itself
        dc.b    0                       ; its sprites are not the system's
        dc.l    japan,america,europe
        dc.w    $4EF9                   ; jmp, always the long form
        dc.l    user
        dc.w    $4EF9
        dc.l    ignored
        dc.w    $4EF9
        dc.l    ignored
        dc.w    $4EF9
        dc.l    ignored
        dcb.b   $182-$13A,$FF
        dc.l    snk

ignored:
        rts

        even
snk:    incbin  "snk.bin"               ; see build.py

user:   move.b  d0,WATCHDOG
        lea     $10F300,sp
        move.w  #$2700,sr
        lea     VRAM_DATA,a0
        move.w  #1,VRAM_STEP

        move.w  #$7000,VRAM_ADDRESS     ; clear the text layer
        move.w  #$04FF,d0
.text:  move.w  #$0020,(a0)
        move.b  d0,WATCHDOG
        dbra    d0,.text
        move.w  #$8000,VRAM_ADDRESS     ; no sprites
        move.w  #$05FF,d0
.hide:  move.w  #0,(a0)
        move.b  d0,WATCHDOG
        dbra    d0,.hide

        lea     colours(pc),a1
        lea     PALETTES,a2
        move.w  #PALETTE_WORDS-1,d0
.colour:
        move.w  (a1)+,(a2)+
        move.b  d0,WATCHDOG
        dbra    d0,.colour
        move.w  #$8000,$401FFE          ; a black backdrop

        ; The strips' tiles: 64 words a sprite, two for each tile.
        lea     map(pc),a1
        moveq   #19,d1
        move.w  #$0040,d2
.strip: move.w  d2,VRAM_ADDRESS
        moveq   #27,d0
.tile:  move.w  (a1)+,(a0)
        dbra    d0,.tile
        add.w   #$0040,d2
        move.b  d0,WATCHDOG
        dbra    d1,.strip

        move.w  #$8001,VRAM_ADDRESS     ; full size
        moveq   #19,d0
.size:  move.w  #$0FFF,(a0)
        dbra    d0,.size
        move.w  #$8201,VRAM_ADDRESS     ; 14 tiles tall, from the top line
        moveq   #19,d0
.row:   move.w  #(496<<7)|14,(a0)
        dbra    d0,.row
        move.w  #$8401,VRAM_ADDRESS
        moveq   #19,d0
        moveq   #0,d1
.across:
        move.w  d1,(a0)
        add.w   #16<<7,d1
        dbra    d0,.across

stop:   move.b  d0,WATCHDOG
        bra.s   stop

frame:  move.w  #4,$3C000C              ; acknowledge the interrupt
        move.b  d0,WATCHDOG
        rte
ignore: move.w  #3,$3C000C
        rte

japan:
america:
europe: dc.b    "EMU198X CARD    "       ; a name for the settings, and none of them
        dc.w    $FFFF,$FFFF
        dc.b    $FF,$FF
        dcb.b   10,0

        even
colours:        incbin  "colours.bin"
map:            incbin  "map.bin"
