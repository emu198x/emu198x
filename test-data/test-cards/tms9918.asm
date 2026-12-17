; The test card for two machines with the TMS9918: the SG-1000 and the Sord M5.
;
; The chip has 15 fixed colours and allows two in any eight pixels across. The
; card uses its bitmap mode, where every tile has its own pattern and colours.

        org ORIGIN
        include "header.inc"

start:  di
        ld sp,RAM_END
        ld hl,registers
        ld b,registers_end-registers
        ld c,VDP_CONTROL
        otir
        ld hl,patterns
        ld de,$4000
        ld bc,6144
        call copy
        ld hl,colours
        ld de,$6000
        ld bc,6144
        call copy
        ld de,$7800             ; names 0 to 255, three times
        call address
        ld c,3
names:  xor a
name:   out (VDP_DATA),a
        push af
        pop af
        inc a
        jr nz,name
        dec c
        jr nz,names
        ld hl,no_sprites
        ld de,$7B00
        ld bc,1
        call copy
        in a,(VDP_CONTROL)      ; clear the frame flag before the display is on
        ld a,$C0
        out (VDP_CONTROL),a
        ld a,$81
        out (VDP_CONTROL),a
stop:   jr stop

; HL to video memory at DE, BC bytes.
copy:   call address
byte:   ld a,(hl)
        out (VDP_DATA),a
        inc hl
        dec bc
        ld a,b
        or c
        jr nz,byte
        ret
address:
        ld a,e
        out (VDP_CONTROL),a
        ld a,d
        out (VDP_CONTROL),a
        ret

registers:
        db $02,$80              ; bitmap mode
        db $80,$81              ; display off while it is loaded
        db $0E,$82              ; names at $3800
        db $FF,$83              ; colours at $2000
        db $03,$84              ; patterns at $0000
        db $76,$85              ; sprite table at $3B00
        db $03,$86
        db $01,$87              ; a black border
registers_end:
no_sprites:
        db $D0

patterns: incbin "patterns.bin"
colours:  incbin "colours.bin"
