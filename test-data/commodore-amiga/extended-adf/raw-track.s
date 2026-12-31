; Reads what only a raw track can hold, and shows the result as a colour.
;
; The program is a boot block. Kickstart loads it from track 0, an ordinary
; AmigaDOS track, and enters it at offset 12. A test ROM with no Kickstart
; enters it at offset 16 instead, which skips the trackdisk.device read.
;
; Track 2 (cylinder 1, head 0) is raw: one sync word, $A245, that starts part
; way through a word, then WORDS words. The last of them is a check of the
; rest. That is more than an AmigaDOS track has room for.
;
;   green    the raw track read correctly, and the disk is write-protected
;   red      the raw track read wrongly
;   yellow   the drive never came ready, or the read never finished
;   blue     the disk is not write-protected
;   magenta  trackdisk.device misread the last AmigaDOS track
;
; vasmm68k_mot -Fbin -no-opt -m68000 -o raw-track.bin raw-track.s

CUSTOM   equ $dff000
CIAAPRA  equ $bfe001
CIAADDRA equ $bfe201
CIABPRB  equ $bfd100
CIABDDRB equ $bfd300
DMACON   equ $096
INTENA   equ $09a
INTREQ   equ $09c
INTREQR  equ $01e
ADKCON   equ $09e
DSKPT    equ $020
DSKLEN   equ $024
DSKSYNC  equ $07e
BPLCON0  equ $100
COLOR00  equ $180

BUFFER   equ $40000
WORDS    equ 6590
MAGIC    equ $52415721
LAST     equ 159*11*512         ; the first sector of track 159

start:
         dc.b "DOS",0
         dc.l 0                 ; checksum, filled in by the test
         dc.l 880
         bra.w booted           ; +12
         bra.w hardware         ; +16

booted:
         move.l a1,a2           ; the open trackdisk.device request
         move.w #2,28(a1)       ; CMD_READ
         move.l #512,36(a1)
         move.l #BUFFER,40(a1)
         move.l #LAST,44(a1)
         jsr -456(a6)           ; DoIO
         lea CUSTOM,a5
         tst.l d0
         bne.w magenta
         cmp.l #MAGIC,BUFFER
         bne.w magenta

hardware:
         lea CUSTOM,a5
         move.w #$7fff,INTENA(a5)
         move.w #$7fff,DMACON(a5)
         move.w #$7fff,INTREQ(a5)
         move.w #0,BPLCON0(a5)
         move.w #0,COLOR00(a5)
         lea CIAAPRA,a3
         lea CIABPRB,a4
         move.b #3,CIAADDRA
         and.b #$fe,(a3)        ; the ROM out of the way of chip RAM
         move.b #$ff,CIABDDRB
         move.b #$ff,(a4)
         move.w #$7fff,ADKCON(a5)
         move.w #$9500,ADKCON(a5) ; MFMPREC, WORDSYNC, FAST
         move.b #$7f,(a4)       ; motor on, latched when DF0 is selected
         move.b #$77,(a4)

         move.l #$80000,d7
ready:   btst #5,(a3)           ; /DSKRDY
         beq.s spinning
         subq.l #1,d7
         bne.s ready
         bra.w yellow
spinning:
         moveq #90,d6
outward: btst #4,(a3)           ; /DSKTRACK0
         beq.s home
         move.b #$76,(a4)       ; step out
         move.b #$77,(a4)
         bsr.w settle
         dbra d6,outward
         bra.w yellow
home:    move.b #$75,(a4)       ; direction in, head 0
         move.b #$74,(a4)
         move.b #$75,(a4)
         bsr.w settle

         btst #3,(a3)           ; /DSKPROT
         bne.w blue

         move.w #$a245,DSKSYNC(a5)
         move.l #BUFFER,DSKPT(a5)
         move.w #$8210,DMACON(a5)
         move.w #$4000,DSKLEN(a5)
         move.w #$0002,INTREQ(a5)
         move.w #$8000+WORDS,DSKLEN(a5)
         move.w #$8000+WORDS,DSKLEN(a5)
         move.l #$80000,d7
reading: btst #1,INTREQR+1(a5)  ; DSKBLK
         bne.s done
         subq.l #1,d7
         bne.s reading
         move.w #$4000,DSKLEN(a5)
         bra.s yellow
done:    move.w #$4000,DSKLEN(a5)
         bsr.s settle           ; the last words reach memory

         lea BUFFER,a0
         moveq #0,d0
         move.w #WORDS-2,d1
check:   rol.w #1,d0
         move.w (a0)+,d2
         eor.w d2,d0
         dbra d1,check
         cmp.w (a0),d0
         bne.s red
         move.w #$00f0,d0
         bra.s show
red:     move.w #$0f00,d0
         bra.s show
yellow:  move.w #$0ff0,d0
         bra.s show
blue:    move.w #$000f,d0
         bra.s show
magenta: move.w #$7fff,INTENA(a5)
         move.w #$7fff,DMACON(a5)
         move.w #$0f0f,d0
show:    move.w #0,BPLCON0(a5)
         move.w d0,COLOR00(a5)
         bra.s show

settle:  move.w #6000,d5
.wait:   dbra d5,.wait
         rts

         dcb.b 1024-(*-start),0
