import Foundation
import Testing
@testable import Emu198xKit

/// Choosing a Spectrum, its ROMs, and the one a program needs.
struct SpectrumModelTests {
    /// The player's ROMs, or the ones built in.
    private static func roms(_ id: String) -> [SpectrumROMs.ROM]? {
        SpectrumModel.withID(id).flatMap { SpectrumROMs.builtIn($0) ?? SpectrumROMs.find($0) }
    }

    private static let menuIDs = SpectrumModel.menu.joined().map(\.id)

    @Test func theMenuReachesEveryModelTheCoreHas() {
        let shown = Set(SpectrumModel.menu.joined() + SpectrumModel.boards16K + SpectrumModel.boards48K)
        #expect(shown == Set(SpectrumModel.all))
        #expect(SpectrumModel.menu.map(\.count) == [7, 5])
        #expect(SpectrumModel.boards48K.map(\.name).prefix(3) == ["Issue 1", "Issue 2", "Issue 3"])
        #expect(SpectrumModel.boards16K.count == 9 && SpectrumModel.boards48K.count == 9)
    }

    @Test func onlyAmstradsROMsAreEverBuiltIn() {
        for model in SpectrumModel.menu[1] {
            #expect(SpectrumROMs.builtIn(model) == nil, "\(model.name)")
        }
    }

    @Test func aDiskPicksAModelWithItsDrive() throws {
        func program(_ format: String) -> SpectrumProgram { SpectrumProgram(name: "game." + format, data: Data()) }
        let pentagon = try #require(SpectrumModel.withID("pentagon_128"))
        let scorpion = try #require(SpectrumModel.withID("scorpion_zs256"))
        #expect(try SpectrumModel.running(program("dsk"), on: .standard).id == "spectrum_plus3")
        #expect(try SpectrumModel.running(program("trd"), on: .standard) == pentagon)
        #expect(try SpectrumModel.running(program("scl"), on: scorpion) == scorpion)
        #expect(try SpectrumModel.running(program("tap"), on: scorpion) == scorpion)
    }

    /// A 48K `.sna` is 27 bytes of registers and the RAM; a 128K one adds
    /// four bytes and the other banks.
    @Test func aSnapshotPicksTheModelItWasMadeOn() throws {
        var ram = Data(count: 27 + 49_152)
        ram[24] = 0x80 // The stack, in RAM at $8000.
        let short = SpectrumProgram(name: "a.sna", data: ram)
        let long = SpectrumProgram(name: "b.sna", data: ram + Data(count: 4 + 5 * 16_384))
        let board = try #require(SpectrumModel.withID("spectrum_48k_issue2"))
        #expect(try SpectrumModel.running(short, on: board) == board, "any 48K board will do")
        let big = try #require(SpectrumModel.withID("spectrum_128k"))
        #expect(try SpectrumModel.running(short, on: big) == .standard)
        #expect(try SpectrumModel.running(long, on: .standard) == big)
        let broken = SpectrumProgram(name: "c.sna", data: Data([1]))
        #expect(throws: EmulatorError.self) { try SpectrumModel.running(broken, on: big) }
    }

    @Test(arguments: menuIDs.filter { roms($0) != nil })
    func romsAreRecognisedUnderAnyNameAndKept(id: String) throws {
        let model = try #require(SpectrumModel.withID(id))
        let roms = try #require(Self.roms(id)).filter(\.isKnown)
        let files = Array(roms.enumerated().map { SpectrumROMs.File(name: "dump \($0).bin", data: $1.data) }.reversed())
        let picked = try #require(try SpectrumROMs.pick(model, from: files))
        #expect(picked == roms)
        #expect(try SpectrumROMs.pick(model, from: [.init(name: "blank.rom", data: Data(count: 16_384))]) == nil)

        let folder = FileManager.default.temporaryDirectory.appending(path: "emu198x-\(UUID())")
        defer { try? FileManager.default.removeItem(at: folder) }
        #expect(SpectrumROMs.find(model, in: folder) == nil)
        try SpectrumROMs.install(picked, in: folder)
        try SpectrumROMs.install(picked, in: folder)
        #expect(SpectrumROMs.find(model, in: folder) == picked)
    }

    /// Each model reaches its own first screen from the ROMs found for it.
    @Test(arguments: menuIDs.filter { roms($0) != nil })
    func everyModelStarts(id: String) throws {
        let machine = try Machine(family: "sinclair-zx-spectrum", variant: id)
        for rom in try #require(Self.roms(id)) { try machine.supplyFirmware(id: rom.id, data: rom.data) }
        try machine.boot()
        for _ in 0..<300 { try machine.step() }
        let text = String(decoding: try machine.query("screen.text.lines"), as: UTF8.self)
        let expected = switch id {
        case "spectrum_128k", "spectrum_plus2": "Tape Loader"
        case "spectrum_plus2a", "spectrum_plus2b", "spectrum_plus3": "Loader"
        case "pentagon_128", "scorpion_zs256": "128"
        case "timex_tc2068", "timex_ts2068": "Timex"
        default: "Sinclair Research"
        }
        #expect(text.contains(expected), "\(text)")
    }
}
