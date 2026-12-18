; The test card for the Atari 5200.
;
; ANTIC draws the card in mode E, 160 pixels a line, each the background or
; one of three colours. Four players behind the playfield draw the middle of
; the colour chart. Nothing else gives enough colours at once, so the program
; counts lines and changes colours between them; build.py writes that part,
; kernel.a, from the card.
;
; Interrupts stay off. The BIOS's vertical blank would copy its own colours
; into GTIA, and nothing here needs an interrupt.

HPOSP0  = $C000             ; GTIA is at $C000 on this machine
SIZEP0  = $C008
COLPF0  = $C016
COLBK   = $C01A
PRIOR   = $C01B
GRACTL  = $C01D
DMACTL  = $D400
DLISTL  = $D402
DLISTH  = $D403
PMBASE  = $D407
WSYNC   = $D40A
VCOUNT  = $D40B             ; the scan line, halved
NMIEN   = $D40E
IRQEN   = $E80E             ; POKEY

PLAYERS = $6000             ; these three as build.py places them
SCREEN  = $7000
TOP     = 16                ; the scan line the card starts on

* = $4000
start:  sei
        cld
        ldx #$FF
        txs
        lda #0
        sta NMIEN
        sta IRQEN
        sta DMACTL          ; nothing fetched while it is set up
        sta COLBK
        lda #$0E
        sta COLPF0          ; white
        ldx #3
place:  lda across,x        ; the players over the middle four columns,
        sta HPOSP0,x
        lda #1              ; each at double width: 16 pixels
        sta SIZEP0,x
        dex
        bpl place
        lda #4              ; the playfield in front of the players
        sta PRIOR
        lda #>PLAYERS
        sta PMBASE
        lda #2
        sta GRACTL
        lda #<display
        sta DLISTL
        lda #>display
        sta DLISTH
        lda #$3A            ; display list, players a line each, normal width
        sta DMACTL

frame:
!source "first.a"
        lda #TOP / 2 - 1    ; wait for the line above the card
wait:   cmp VCOUNT
        bne wait
        lda #TOP / 2        ; and for the card's first line, whose end
line:   cmp VCOUNT          ; the kernel's first WSYNC waits for
        bne line
!source "kernel.a"
        jmp frame

across: !byte 48 + 48, 48 + 64, 48 + 80, 48 + 96

* = PLAYERS + $400
!binary "players.bin"

* = SCREEN
!binary "screen.bin"

* = $9400                   ; a display list may not cross 1 KB
display:
        !byte $70           ; eight blank lines
!source "lines.a"           ; each line mode E, from its own address
        !byte $41           ; and again next frame
        !word display

* = $BFFD
        !byte $FF           ; the BIOS skips its title screen
        !word start         ; and starts the cartridge here
