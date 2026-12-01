# CSW v1 tape replay

`marker.csw` carries the same original BASIC program as the [PZX replay](../pzx/README.md). It writes `$C7` to `$9000`. The ROM replay checks the write and repeats it after restoring a mid-tape snapshot. The test uses separately supplied stock 48K and 128K firmware.

Build `pzx2wav` from [pzxtools at b04a0bbc](https://github.com/kounch/pzxtools/tree/b04a0bbc32f5db1370dae4a1c09740c0719f950e). From this directory, run these commands to regenerate the 44.1 kHz CSW 1.01 recording. The converter thresholds the WAV at the midpoint and run-length encodes the two levels.

```sh
pzx2wav -s 44100 -o /tmp/marker.wav ../pzx/marker.pzx
python3 wav-to-csw.py /tmp/marker.wav marker.csw
```

SHA-256 is `23865533f76f1bc9598b2bd149e049db136383b0f3a1b9e9882be6625ea8be08`.
