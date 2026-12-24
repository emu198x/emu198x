; The program behind wsdetect.bin, which the test `wsdetect_finds_each_wakestate`
; runs as a ROM. From `_detect_ws` on this is WSDETECT 1.0 by Troed of SYNC
; (2015), https://github.com/troed/WSDETECT, dedicated to the public domain
; under CC0 1.0. The start-up before it is ours, as is the write to $600.
;
; Rebuild with: vasmm68k_mot -quiet -no-opt -Fbin -o wsdetect.bin wsdetect.s

	org $FC0000
	dc.l $8000,start
start	move.w #$2700,sr
	lea vbl(pc),a0
	move.l a0,$70.w
	move.b #$05,$ffff8001.w
	move.b #$01,$ffff8201.w
	move.b #$00,$ffff8203.w
	move.b #2,$ffff820a.w
	move.b #0,$ffff8260.w
	move.w #$2300,sr
	stop #$2300
	stop #$2300
	bsr _detect_ws
.end	bra.s .end
vbl	rte
_detect_ws
	move.w #$2700,sr 
	movem.l d0-d7/a0-a1,-(sp)

	lea $ffff820a,a0
	lea $ffff8260,a1

	* run tests in low res & 50 hz
	move.b #0,(a1)
	move.b #2,(a0)

	* skip line
.l0	move.b $ffff8209.w,d0
	cmp.b $ffff8209.w,d0
	bne.s .l0

	* skip border, then lock
	moveq #0,d0
.sync	move.b $ffff8209.w,d0
	cmp.b $ffff8209.w,d0
	beq.s .sync
	move.b $ffff8209.w,d0
	not.w d0
	lsr.w d0,d0

	moveq #0,d0
	moveq #0,d2
	moveq #0,d3
	moveq #0,d4
	moveq #0,d5

*	dcb.w 64,$4e71
	moveq #20-1,d7	* 1+20*3+1 nop
.d1	dbf d7,.d1
	or.l d0,d0

	move.b $ffff8207.w,d2	* 3 nop
	move.b $ffff8209.w,d3	* 3 nop

* cycle 508

	move.w a0,(a1)
* HI/LO back at cycle 4 will open a short left border on STE
	move.b d0,(a1)

*	dcb.w 7,$4e71
	moveq #1-1,d7	* 1+1*3+1 nop
.d2	dbf d7,.d2
	or.l d0,d0

	move.b d0,(a0)
	exg d0,d0
* cycle 54 - back to 50Hz will cause +2 in WS1/WS3 but not WS2/WS4
	move.w a0,(a0)

* cycle 64
*	dcb.w 26,$4e71
	moveq #8-1,d7	* 1+8*3+1 nop
.d3	dbf d7,.d3

* HI/LO at cycle 168 will cause screen stop in WS2
	move.w a0,(a1)
	move.b d0,(a1)

*	dcb.w 47,$4e71
	moveq #15-1,d7	* 1+15*3+1 nop
.d4	dbf d7,.d4
	exg d0,d0

* cycle 378 - right border RES WS2/WS3/WS4 position
	move.w a0,(a1)
	move.b d0,(a1)

*	dcb.w 23,$4e71
	moveq #7-1,d7	* 1+7*3+1 nop
.d5	dbf d7,.d5

* cycle 488 - safe to read video address

	move.b $ffff8207.w,d4	* 3 nop
	move.b $ffff8209.w,d5	* 3 nop

* cycle 0 - clear shifter using Level 16 stabilizer

	moveq #30-1,d7	* 1+30*3+1 nop
.d6	dbf d7,.d6
	or.l d0,d0

	move.b d0,(a0)
	move.w a0,(a0)

	moveq #3-1,d7	* 1+3*3+1 nop
.d7	dbf d7,.d7
	or.l d0,d0

	move.w a0,(a1)
	nop
	move.b d0,(a1)

	lsl.w #8,d2
	or.b d3,d2
	lsl.w #8,d4
	or.b d5,d4
	sub.w d2,d4
	move.w d4,$600.w
	movem.l (sp)+,a0-a1/d0-d7
	rts
