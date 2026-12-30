import Foundation
import os
import Testing
@testable import Emu198xKit

/// Opening a program to run it: the machine either runs it, or is left as
/// it was.
@Suite(.serialized, .enabled(if: stagedSpectrumROM() != nil, "needs the 48K ROM (EMU198X_SPECTRUM_48K_ROM)"))
struct OpenAndRunTests {
    @Test func aRebuiltTapeRunsOnAWarmMachine() async throws {
        let loop = try fastLoop()
        defer { loop.stop() }
        try await run(printTape(digit: 7), on: loop).get()
        try await waitForScreen(of: loop, toShow: "7")

        try await run(printTape(digit: 3), on: loop).get()
        try await waitForScreen(of: loop, toShow: "3")
        try await finish(loop)
    }

    @Test(arguments: [
        ("cut short", Data(printTape(digit: 3).dropLast(4))),
        ("empty", Data()),
        ("a TZX with no blocks", Data("ZXTape!".utf8) + [0x1A, 1, 20]),
    ])
    func aRefusedTapeLeavesTheMachineAndItsTapeAlone(fault: String, tape: Data) async throws {
        let loop = try fastLoop()
        defer { loop.stop() }
        try await run(printTape(digit: 7), on: loop).get()
        try await waitForScreen(of: loop, toShow: "7")
        loop.send(.pause(true))
        let before = try await state(of: loop)
        let frames = loop.framesRun
        let playing = try await query("tape.playing", of: loop)

        let result = await run(tape, on: loop)

        #expect(throws: EmulatorError.self, "\(fault)") { try result.get() }
        #expect(try await state(of: loop) == before, "\(fault): the same guest, time and tape")
        #expect(try await query("tape.playing", of: loop) == playing)
        #expect(try await query("tape.loaded", of: loop) == "true")
        #expect(loop.framesRun == frames, "still paused")
        try await finish(loop)
    }

    /// The file goes missing or cannot be read while it is being rebuilt.
    /// The app reads it before asking the machine for anything.
    @Test func anUnreadableReplacementAtTheSamePathIsReported() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: "emu198x-\(UUID()).tap")
        defer { try? FileManager.default.removeItem(at: url) }
        try printTape(digit: 7).write(to: url)
        #expect(try SpectrumFile.read(url) == .program(
            SpectrumProgram(name: url.lastPathComponent, data: printTape(digit: 7))))
        try printTape(digit: 3).write(to: url)
        #expect(try SpectrumFile.read(url) == .program(
            SpectrumProgram(name: url.lastPathComponent, data: printTape(digit: 3))))

        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: url.path)
        let problem = #expect(throws: SpectrumFile.Problem.self) { try SpectrumFile.read(url) }
        #expect(problem?.title.contains("could not be read") == true)
    }

    @Test(arguments: ["sna", "z80"])
    func aRefusedSnapshotLeavesTheMachineAlone(format: String) async throws {
        let loop = try fastLoop()
        defer { loop.stop() }
        loop.send(.pause(true))
        let before = try await state(of: loop)
        let result = await perform(
            [.load(slot: format, data: Data([1, 2, 3])), .button("fire", port: 0, pressed: false)], on: loop)
        #expect(throws: EmulatorError.self) { try result.get() }
        #expect(try await state(of: loop) == before)
        try await finish(loop)
    }

    @Test func aStateCutShortLeavesTheMachineAlone() async throws {
        let loop = try fastLoop()
        defer { loop.stop() }
        let saved = try await state(of: loop)
        try await run(printTape(digit: 7), on: loop).get()
        try await waitForScreen(of: loop, toShow: "7")
        loop.send(.pause(true))
        let before = try await state(of: loop)
        let result = await perform([.restoreState(Data(saved.dropLast(100)))], on: loop)
        #expect(throws: EmulatorError.self) { try result.get() }
        #expect(try await state(of: loop) == before)
        try await finish(loop)
    }

    @Test(.enabled(if: plus3ROMs != nil, "needs the +3 ROMs"))
    func aRefusedDiskLeavesTheMachineAlone() async throws {
        let roms = try #require(Self.plus3ROMs)
        let model = try #require(SpectrumModel.withID("spectrum_plus3"))
        let disk = SpectrumProgram(name: "bad.dsk", data: Data([1, 2, 3]))
        #expect(throws: EmulatorError.self) { try model.checkDisk(disk, roms: roms) }

        let loop = try fastPlus3()
        defer { loop.stop() }
        try await start(selfStartingDisk(stoppingAt: 0xFE20), on: loop).get()
        try await waitForLoop(at: 0xFE20, on: loop)
        loop.send(.pause(true))
        let before = try await state(of: loop)
        let result = await start(disk.data, on: loop)
        #expect(throws: EmulatorError.self) { try result.get() }
        #expect(try await state(of: loop) == before)
        try await finish(loop)
    }

    /// The first disk's program ignores the keyboard, so only a restart
    /// gets the second one going.
    @Test(.enabled(if: plus3ROMs != nil, "needs the +3 ROMs"))
    func aSecondDiskStartsWhileTheFirstRuns() async throws {
        let loop = try fastPlus3()
        defer { loop.stop() }
        try await start(selfStartingDisk(stoppingAt: 0xFE20), on: loop).get()
        try await waitForLoop(at: 0xFE20, on: loop)
        try await start(selfStartingDisk(stoppingAt: 0xFE30), on: loop).get()
        try await waitForLoop(at: 0xFE30, on: loop)
        try await finish(loop)
    }

    private static let plus3ROMs = SpectrumModel.withID("spectrum_plus3").flatMap { SpectrumROMs.find($0) }

    // MARK: Driving the loop

    /// Opens a tape and runs it, as the app does.
    private func run(_ tape: Data, on loop: EmulatorLoop) async -> Result<Void, any Error> {
        await perform([.load(slot: "tape-1", data: tape), .autoloadTape], on: loop)
    }

    /// Opens a disk and starts it, as the app does.
    private func start(_ disk: Data, on loop: EmulatorLoop) async -> Result<Void, any Error> {
        await perform([.powerOn, .load(slot: "disk-a", data: disk), .chooseLoader], on: loop)
    }

    private func perform(_ commands: [HostCommand], on loop: EmulatorLoop) async -> Result<Void, any Error> {
        await withCheckedContinuation { continuation in
            loop.send(.all(commands) {
                continuation.resume(returning: $0)
            })
        }
    }

    private func fastLoop() throws -> EmulatorLoop {
        let rom = try #require(stagedSpectrumROM())
        return fastLoop { try spectrum(rom: rom) }
    }

    private func fastPlus3() throws -> EmulatorLoop {
        let roms = try #require(Self.plus3ROMs)
        return fastLoop {
            let machine = try Machine(family: "sinclair-zx-spectrum", variant: "spectrum_plus3")
            for rom in roms { try machine.supplyFirmware(id: rom.id, data: rom.data) }
            try machine.boot()
            return machine
        }
    }

    /// A machine whose clock gains 80 ms, four frames, on every pass, so a
    /// tape or disk loads in a moment.
    private func fastLoop(_ makeMachine: @escaping @Sendable () throws -> Machine) -> EmulatorLoop {
        let time = OSAllocatedUnfairLock(initialState: ContinuousClock().now)
        return EmulatorLoop(sampleRate: 48_000, now: {
            time.withLock {
                $0 = $0.advanced(by: .milliseconds(80))
                return $0
            }
        }, makeMachine: makeMachine)
    }

    private func query(_ path: String, of loop: EmulatorLoop) async throws -> String {
        let answer = try await withCheckedThrowingContinuation { continuation in
            loop.send(.query(path) { continuation.resume(with: $0) })
        }
        return String(decoding: answer, as: UTF8.self)
    }

    private func state(of loop: EmulatorLoop) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            loop.send(.saveState { continuation.resume(with: $0) })
        }
    }

    /// Waits for a program to print `text` at the top left and finish.
    private func waitForScreen(of loop: EmulatorLoop, toShow text: String) async throws {
        var rows = ""
        for _ in 0..<1_000 {
            rows = try await query("screen.text.lines", of: loop)
            if rows.contains("\"\(text)") && rows.contains("0 OK, 10:1") { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        Issue.record("\(text) never appeared: \(rows)")
    }

    /// Waits for the two-byte loop at `address`. A frame can end part-way
    /// through an instruction, with the counter on its second byte.
    private func waitForLoop(at address: Int, on loop: EmulatorLoop) async throws {
        var counter = ""
        for _ in 0..<500 {
            counter = try await query("cpu.pc", of: loop)
            if let value = Int(counter), (address...address + 1).contains(value) { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        Issue.record("never reached \(address): \(counter)")
    }
}
