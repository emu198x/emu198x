# BBC Micro CSW marker

`marker.csw` is a synthetic 48 kHz CSW 2.00 Z-RLE recording. The BBC MOS
loads a single CFS file named MARKER at `&1900`. The two halves of each
cycle have different lengths, while their sum gives the intended 1200 Hz
or 2400 Hz tone.

Run `python3 make-marker.py` from this directory to regenerate it. The
generator follows section 16.10 of the *BBC Micro Advanced User Guide*
for the cassette block and its CRCs.

SHA-256 `da9c7dbb1e917e1d9b12e7348438cf89b5ce5b362c2290e90fb1a98741b6e815`
