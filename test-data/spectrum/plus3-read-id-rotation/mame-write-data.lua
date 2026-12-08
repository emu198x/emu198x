-- SPDX-License-Identifier: GPL-2.0-or-later
-- Observe the +3's first Write Data request and verify the sector by reading it.
local machine = manager.machine
local cpu = assert(machine.devices[":maincpu"])
local io = assert(cpu.spaces["io"])
local memory = assert(cpu.spaces["program"])
local delay = assert(tonumber(os.getenv("WRITE_DATA_DELAY_MS")))
local mode = os.getenv("WRITE_DATA_MODE") or "write"
assert(mode == "write" or mode == "missing" or mode == "protected")
local sector = mode == "missing" and 10 or 7

local function wait_for(ready, alternative)
    local limit = emu.time() + 0.5
    repeat
        local status = io:read_u8(0x2ffd) & 0xf0
        if status == ready or status == alternative then return status end
        emu.wait(0.000001)
    until emu.time() >= limit
    error(string.format("timed out waiting for MSR %02x", ready))
end

local function send(bytes)
    for index, byte in ipairs(bytes) do
        wait_for(index == 1 and 0x80 or 0x90)
        io:write_u8(0x3ffd, byte)
    end
end

local function result()
    local bytes = {}
    for index = 1, 7 do
        wait_for(0xd0)
        bytes[index] = io:read_u8(0x3ffd)
    end
    wait_for(0x80)
    return bytes
end

local function payload(index)
    return (index * 13 + 0x51) & 0xff
end

local function verify_sector(id, written)
    send({0x46, 0, 0, 0, id, 2, id, 0x2a, 0xff})
    for index = 0, 511 do
        assert(wait_for(0xf0, 0xd0) == 0xf0, "read result before payload")
        assert(io:read_u8(0x3ffd) == (written and payload(index) or id), "wrong readback byte")
    end
    local bytes = result()
    assert(bytes[1] == 0x40 and bytes[2] == 0x80 and bytes[3] == 0
        and bytes[4] == 0 and bytes[5] == 0 and bytes[6] == id and bytes[7] == 2)
end

local function replay()
    emu.wait(0.1)
    memory:write_u8(0x8000, 0xf3) -- DI
    memory:write_u8(0x8001, 0x76) -- HALT
    cpu.state["PC"].value = 0x8000
    emu.wait(0.01)
    io:write_u8(0x1ffd, 0x08)
    emu.wait(delay / 1000)
    send({0x03, 0xdf, 0x03}) -- HLT=2 ms, non-DMA.
    send({0x45, 0, 0, 0, sector, 2, sector, 0x2a, 0xff})
    local start = emu.time()
    local status = wait_for(0xb0, 0xd0)
    local first = emu.time()
    local second, third = first, first
    if mode == "write" then
        assert(status == 0xb0, "write result before payload")
        for index = 0, 511 do
            assert(wait_for(0xb0, 0xd0) == 0xb0, "write result before final byte")
            if index == 1 then second = emu.time() end
            if index == 2 then third = emu.time() end
            io:write_u8(0x3ffd, payload(index))
        end
    else
        assert(status == 0xd0, "rejected command requested payload")
    end
    local bytes = result()
    local expected = ({write = 0x80, missing = 0x01, protected = 0x02})[mode]
    assert(bytes[1] == 0x40 and bytes[2] == expected and bytes[3] == 0,
        string.format("unexpected write status %02x %02x %02x", bytes[1], bytes[2], bytes[3]))
    assert(bytes[4] == 0 and bytes[5] == 0 and bytes[6] == sector and bytes[7] == 2,
        string.format("unexpected write result CHRN %02x %02x %02x %02x", bytes[4], bytes[5], bytes[6], bytes[7]))
    verify_sector(7, mode == "write")
    verify_sector(6, false)
    assert(cpu.state["PC"].value == 0x8002, "CPU must remain parked")
    for index, byte in ipairs(bytes) do bytes[index] = string.format("%02x", byte) end
    print(string.format("WRITE_DATA mode=%s delay_ms=%d wait_us=%.3f first_spacing_us=%.3f next_spacing_us=%.3f result=%s readback=1024",
        mode, delay, (first - start) * 1000000,
        (second - first) * 1000000, (third - second) * 1000000, table.concat(bytes, " ")))
    machine:exit()
end

assert(coroutine.resume(coroutine.create(replay)))
