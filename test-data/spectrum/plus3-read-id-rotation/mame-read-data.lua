-- SPDX-License-Identifier: GPL-2.0-or-later
-- Capture Read Data requests through the +3 controller ports.
local machine = manager.machine
local cpu = assert(machine.devices[":maincpu"])
local io_space = assert(cpu.spaces["io"])
local memory = assert(cpu.spaces["program"])
local delay_ms = assert(tonumber(os.getenv("READ_DATA_DELAY_MS")))
local sector = assert(tonumber(os.getenv("READ_DATA_SECTOR")))
local eot = tonumber(os.getenv("READ_DATA_EOT")) or sector
local missing_last = os.getenv("READ_DATA_MISSING_LAST") == "1"
local poll = eot == sector and 0.000004 or 0.000001
assert(eot >= sector and (not missing_last or eot > sector))

local function ready(expected)
    local deadline = emu.time() + 0.5
    repeat
        local msr = io_space:read_u8(0x2ffd) & 0xf0
        if msr == expected then
            return
        end
        assert(expected ~= 0xf0 or msr ~= 0xd0, "result arrived before payload")
        assert(expected ~= 0xd0 or msr ~= 0xf0, "extra payload after the expected bytes")
        emu.wait(poll)
    until emu.time() >= deadline
    error(string.format("Read Data timed out waiting for MSR %02x", expected))
end

local function send(bytes)
    for index, byte in ipairs(bytes) do
        ready(index == 1 and 0x80 or 0x90)
        io_space:write_u8(0x3ffd, byte)
    end
end

local function replay()
    emu.wait(0.1)
    memory:write_u8(0x8000, 0xf3) -- DI
    memory:write_u8(0x8001, 0x76) -- HALT
    cpu.state["PC"].value = 0x8000
    emu.wait(0.01)
    io_space:write_u8(0x1ffd, 0x08)
    emu.wait(delay_ms / 1000)
    send({0x03, 0xdf, 0x03}) -- HLT=2 ms, non-DMA.
    send({0x46, 0, 0, 0, sector, 2, eot, 0x2a, 0xff})
    local start = emu.time()
    local immediate = io_space:read_u8(0x2ffd)
    local payload_length = (eot - sector + (missing_last and 0 or 1)) * 512
    local first, second, last_first_sector, first_next_sector
    for i = 1, payload_length do
        ready(0xf0)
        if i == 1 then first = emu.time() end
        if i == 2 then second = emu.time() end
        if i == 512 then last_first_sector = emu.time() end
        if i == 513 then first_next_sector = emu.time() end
        assert(io_space:read_u8(0x3ffd) == sector + (i - 1) // 512, "wrong payload byte " .. i)
    end
    ready(0xd0)
    local result_time = emu.time()
    local result = {}
    for i = 1, 7 do
        ready(0xd0)
        result[i] = io_space:read_u8(0x3ffd)
    end
    ready(0x80)
    assert(cpu.state["PC"].value == 0x8002, "the CPU must remain parked")
    local expected_st1 = missing_last and 0x04 or 0x80
    assert(result[1] == 0x40 and result[2] == expected_st1 and result[3] == 0,
        string.format("unexpected Read Data status %02x %02x %02x", result[1], result[2], result[3]))
    assert(result[4] == 0 and result[5] == 0 and result[6] == eot and result[7] == 2,
        "unexpected result CHRN")
    for i, byte in ipairs(result) do
        result[i] = string.format("%02x", byte)
    end
    if eot == sector then
        print(string.format(
            "READ_DATA delay_ms=%d sector=%d first_msr=%02x first_us=%.3f spacing_us=%.3f bytes=%d result=%s",
            delay_ms, sector, immediate, (first-start)*1000000, (second-first)*1000000,
            payload_length, table.concat(result, " ")))
    else
        local event = first_next_sector and "second_payload" or "missing_result"
        print(string.format(
            "READ_DATA_CONTINUATION delay_ms=%d first_us=%.3f last_first_us=%.3f event=%s wait_us=%.3f bytes=%d result=%s",
            delay_ms, (first-start)*1000000, (last_first_sector-start)*1000000, event,
            ((first_next_sector or result_time)-last_first_sector)*1000000,
            payload_length, table.concat(result, " ")))
    end
    machine:exit()
end

local task = coroutine.create(replay)
assert(coroutine.resume(task))
