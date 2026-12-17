; The test card for the Mega Drive and Genesis.
;
; The screen draws from four palettes of 16. The chart's rows take three of them
; in turn, and the program fills each while the beam is drawing the one before.

VDP_DATA        equ     $C00000
VDP_CONTROL     equ     $C00004
V_COUNTER       equ     $C00008
VERSION         equ     $A10001

        include "sizes.inc"

; From address 0, where the processor reads its vectors.
        dc.l    $00FFFE00,start
        dcb.l   62,ignore

        dc.b    "SEGA MEGA DRIVE "
        dc.b    "EMU198X 2026.DEC"
        dc.b    "EMU198X TEST CARD                               "
        dc.b    "EMU198X TEST CARD                               "
        dc.b    "GM 00000000-00"
        dc.w    0
        dc.b    "J               "
        dc.l    0,$1FFFF,$FF0000,$FFFFFF
        dc.b    "            "
        dc.b    "            "
        dc.b    "                                        "
        dc.b    "JUE             "

ignore: rte

start:  move.w  #$2700,sr
        move.b  VERSION,d0
        move.b  d0,d1
        and.b   #$0F,d1                 ; later machines want the maker's name
        beq.s   .ready
        move.l  #$53454741,$A14000         ; "SEGA"
.ready: lea     VDP_CONTROL,a1
        lea     VDP_DATA,a0
        lea     registers(pc),a2
        moveq   #(registers_end-registers)/2-1,d1
.register:
        move.w  (a2)+,(a1)
        dbra    d1,.register

        lea     tiles,a2                ; patterns from $0000
        move.l  #$40000000,(a1)
        move.w  #TILE_WORDS-1,d1
        bsr.s   copy

        ; Bit 7 is set outside Japan, and bit 6 on a 50 Hz machine. North
        ; America is the one market that called it the Genesis.
        lea     mega_drive,a2
        and.b   #$C0,d0
        cmp.b   #$80,d0
        bne.s   .named
        lea     genesis,a2
.named: move.l  #$60000003,(a1)         ; the name table at $E000
        move.w  #64*28-1,d1
        bsr.s   copy

        move.l  #$78000003,(a1)         ; no sprites, and no scrolling
        moveq   #0,d1
        move.l  d1,(a0)
        move.l  d1,(a0)
        move.l  #$7C000003,(a1)
        move.l  d1,(a0)
        move.l  #$40000010,(a1)
        move.l  d1,(a0)

        lea     colours,a2
        move.l  #$C0000000,(a1)
        moveq   #63,d1
        bsr.s   copy
        move.w  #$8144,(a1)             ; display on

; Each entry: the line to wait for, the colour to start at, how many pairs, less
; one, and the colours. A negative line goes back to the first. A colour changed
; while a line is being drawn leaves a dot on it, so each pair waits for the gap
; between two lines.
frame:  lea     schedule,a2
.next:  move.w  (a2)+,d1
        bmi.s   frame
.wait:  cmp.b   V_COUNTER,d1
        bne.s   .wait
        move.l  (a2)+,(a1)
        move.w  (a2)+,d1
.drawing:
        btst    #2,VDP_CONTROL+1
        bne.s   .drawing
.gap:   btst    #2,VDP_CONTROL+1
        beq.s   .gap
        move.l  (a2)+,(a0)
        dbra    d1,.drawing
        bra.s   .next

copy:   move.w  (a2)+,(a0)
        dbra    d1,copy
        rts

registers:
        dc.w    $8004                   ; no line interrupt
        dc.w    $8104                   ; display off while it is loaded
        dc.w    $8238                   ; both planes at $E000
        dc.w    $8300
        dc.w    $8407
        dc.w    $857C                   ; sprite table at $F800
        dc.w    $8700                   ; a black border
        dc.w    $8AFF
        dc.w    $8B00
        dc.w    $8C81                   ; 320 pixels across
        dc.w    $8D3F                   ; scroll table at $FC00
        dc.w    $8F02
        dc.w    $9001                   ; planes 64 tiles wide
        dc.w    $9100
        dc.w    $9200
registers_end:

        even
colours:        incbin  "colours.bin"
schedule:       incbin  "schedule.bin"
mega_drive:     incbin  "mega-drive.bin"
genesis:        incbin  "genesis.bin"
tiles:          incbin  "tiles.bin"
