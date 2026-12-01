        org $8000
start:
        ld a,$c7
        ld ($9000),a
        ret
        end start
