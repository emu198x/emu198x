# Pentagon 128 tape autoload

1. Reproduce the headless autoload failure with the Pentagon ROM pair and the Code198x raster stripes tape. Read the running ROM's boot screen and trace the working menu path.
2. Update `crates/runtime-sinclair-zx-spectrum/src/autoload.rs` to recognise the Pentagon menu and select its 48 BASIC entry before using the existing tape loader.
3. Verify the tape program's completion marker on Pentagon and the existing autoload paths on stock 48K, 128K and +2A.
