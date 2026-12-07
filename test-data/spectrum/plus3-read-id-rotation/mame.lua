-- SPDX-License-Identifier: GPL-2.0-or-later
-- Observe one Read ID through the +3 FDC ports after a known motor-on interval.
local machine = manager.machine
local cpu = assert(machine.devices[":maincpu"])
local io_space = assert(cpu.spaces["io"])
local memory = assert(cpu.spaces["program"])
local delay = assert(tonumber(os.getenv("READ_ID_DELAY_MS"))) / 1000
local fm = os.getenv("READ_ID_FM") == "1"
local expect_missing = fm or os.getenv("READ_ID_EMPTY") == "1"

local function ready(base)
    for _ = 1, 20000 do
        local msr = io_space:read_u8(0x2ffd)
        if msr & 0xd0 == base then
            return msr
        end
        emu.wait(0.000025)
    end
    error("Read ID transaction timed out")
end

local function replay()
    emu.wait(0.1)
    memory:write_u8(0x8000, 0xf3) -- DI
    memory:write_u8(0x8001, 0x76) -- HALT
    cpu.state["PC"].value = 0x8000
    emu.wait(0.01)
    io_space:write_u8(0x1ffd, 0x08)
    local motor = emu.time()
    emu.wait(delay)
    ready(0x80)
    io_space:write_u8(0x3ffd, fm and 0x0a or 0x4a)
    ready(0x90)
    local start = emu.time()
    io_space:write_u8(0x3ffd, 0)
    local immediate = io_space:read_u8(0x2ffd)
    ready(0xd0)
    local result = {}
    local latency = emu.time() - start
    for i = 1, 7 do
        ready(0xd0)
        result[i] = io_space:read_u8(0x3ffd)
    end
    assert(ready(0x80) == 0x80)
    assert(cpu.state["PC"].value == 0x8002, "the CPU must remain parked")
    if expect_missing then
        assert(result[1] == 0x40 and result[2] == 0x05 and result[3] == 0,
            "the search must finish with Missing Address Mark and No Data")
    else
        assert(result[1] == 0 and result[2] == 0 and result[3] == 0,
            "Read ID must succeed")
        assert(result[4] == 0 and result[5] == 0 and result[6] >= 1 and result[6] <= 9 and result[7] == 2,
            "Read ID must return a recorded ID from the authored track")
    end
    for i, byte in ipairs(result) do
        result[i] = string.format("%02x", byte)
    end
    print(string.format("READ_ID delay_ms=%.3f first_msr=%02x ready_ms=%.3f bytes=%s PC=%04x",
        (start-motor)*1000, immediate, latency*1000, table.concat(result, " "), cpu.state["PC"].value))
    machine:exit()
end
local task = coroutine.create(replay)
assert(coroutine.resume(task))
