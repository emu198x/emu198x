; The test card for the Master System and Game Gear.
;
; Both show 32 colours at once, from two palettes of 16. The chart needs more,
; so each of its rows takes the palette the row above it is not using, and the
; program fills that palette while the beam is still drawing the other one.

VDP_DATA    equ $BE
VDP_CONTROL equ $BF
V_COUNTER   equ $7E

        org 0
        di
        im 1
        ld sp,$DFF0
        jr start

        ds $38-$
        ei                      ; no interrupt is enabled; return if one comes
        ret
        ds $66-$
        retn                    ; the Pause button

start:  ld hl,registers
        ld b,registers_end-registers
        ld c,VDP_CONTROL
        otir

        ld hl,tiles             ; patterns from $0000
        ld de,$4000
        ld bc,TILE_BYTES
        call copy
        ld hl,map               ; the name table at $3800
        ld de,$7800
        ld bc,32*28*2
        call copy
        ld hl,no_sprites        ; a first sprite at line $D0 ends the list
        ld de,$7F00
        ld bc,1
        call copy
        ld hl,colours
        ld de,$C000
        ld bc,COLOUR_BYTES
        call copy

        ld a,$C0                ; the picture is ready: turn the display on
        out (VDP_CONTROL),a
        ld a,$81
        out (VDP_CONTROL),a

; Each entry of the schedule: the line to wait for, the colour to start at,
; how many bytes to send, and the bytes. $FF goes back to the first.
frame:  ld hl,schedule
next:   ld a,(hl)
        cp $FF
        jr z,frame
        ld d,a
        inc hl
wait:   in a,(V_COUNTER)
        cp d
        jr nz,wait
        ld a,(hl)
        inc hl
        out (VDP_CONTROL),a
        ld a,$C0
        out (VDP_CONTROL),a
        ld b,(hl)
        inc hl
send:   ld a,(hl)
        out (VDP_DATA),a
        inc hl
        djnz send
        jr next

; HL to video memory at DE, BC bytes.
copy:   ld a,e
        out (VDP_CONTROL),a
        ld a,d
        out (VDP_CONTROL),a
byte:   ld a,(hl)
        out (VDP_DATA),a
        inc hl
        dec bc
        ld a,b
        or c
        jr nz,byte
        ret

registers:
        db $04,$80              ; mode 4
        db $80,$81              ; display off while it is loaded
        db $FF,$82              ; name table at $3800
        db $FF,$83
        db $FF,$84
        db $FF,$85              ; sprite table at $3F00
        db $FB,$86
        db $00,$87              ; a black border
        db $00,$88
        db $00,$89
        db $FF,$8A
registers_end:
no_sprites:
        db $D0

colours:  incbin "colours.bin"
schedule: incbin "schedule.bin"
map:      incbin "map.bin"
tiles:    incbin "tiles.bin"
