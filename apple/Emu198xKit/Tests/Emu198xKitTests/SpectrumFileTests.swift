import Foundation
import Testing
@testable import Emu198xKit

/// Recognising what was opened, and keeping the ROM.
struct SpectrumFileTests {
    private let folder: URL

    init() throws {
        folder = FileManager.default.temporaryDirectory.appending(path: "emu198x-\(UUID())")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    private func file(_ name: String, _ data: Data) throws -> URL {
        let url = folder.appending(path: name)
        try data.write(to: url)
        return url
    }

    private func zip(_ files: [(String, Data)]) throws -> URL {
        let contents = folder.appending(path: "contents-\(UUID())")
        for (name, data) in files {
            let url = contents.appending(path: name)
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
        }
        let archive = folder.appending(path: "\(UUID()).zip")
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/zip")
        process.currentDirectoryURL = contents
        process.arguments = ["-qr", archive.path(percentEncoded: false), "."]
        try process.run()
        process.waitUntilExit()
        return archive
    }

    @Test(arguments: ["Game.TAP", "game.tzx", "game.sna", "game.z80", "game.state"])
    func programsAreKnownByExtension(name: String) throws {
        let program = SpectrumProgram(name: name, data: Data([1, 2]))
        #expect(try SpectrumFile.read(file(name, program.data)) == .program(program))
    }

    @Test func aZippedTapeIsFoundInsideFolders() throws {
        let url = try zip([("disc/Game One.tap", Data([1])), ("readme.txt", Data([2]))])
        #expect(try SpectrumFile.read(url) == .program(SpectrumProgram(name: "Game One.tap", data: Data([1]))))
    }

    @Test func aZipOfSeveralProgramsNamesThem() throws {
        let url = try zip([("a.tap", Data([1])), ("b.z80", Data([2]))])
        let problem = #expect(throws: SpectrumFile.Problem.self) { try SpectrumFile.read(url) }
        #expect(problem?.title.contains("more than one") == true)
        #expect(problem?.description.contains("a.tap\nb.z80") == true)
    }

    @Test func wrongFilesSayWhatIsWrong() throws {
        let cases = [
            ("other.rom", Data(count: 16_384), "not the Spectrum 48K ROM"),
            ("renamed", Data(count: 16_384), "not the Spectrum 48K ROM"),
            ("photo.jpg", Data([1]), "not a Spectrum file"),
            ("broken.zip", Data([1]), "could not be read"),
        ]
        for (name, data, title) in cases {
            let url = try file(name, data)
            let problem = #expect(throws: SpectrumFile.Problem.self) { try SpectrumFile.read(url) }
            #expect(problem?.title.contains(title) == true, "\(name)")
        }
        let missing = folder.appending(path: "missing.tap")
        #expect(throws: SpectrumFile.Problem.self) { try SpectrumFile.read(missing) }
        let empty = try zip([("other.rom", Data([1]))])
        #expect(throws: SpectrumFile.Problem.notTheROM(empty.lastPathComponent)) { try SpectrumFile.read(empty) }
    }

    @Test(.enabled(if: stagedSpectrumROM() != nil, "no 48K ROM staged"))
    func theROMIsKnownByContentsAndRemembered() throws {
        let rom = try #require(stagedSpectrumROM())
        #expect(try SpectrumFile.read(file("anything.tap", rom)) == .rom(rom))
        #expect(try SpectrumFile.read(zip([("spec/a.rom", Data([1])), ("spec/b.rom", rom)])) == .rom(rom))

        let store = SpectrumROM(folder: folder.appending(path: "roms"))
        #expect(store.find() == nil)
        try store.install(rom)
        #expect(store.find() == rom)
        try store.install(rom)
        #expect(try FileManager.default.contentsOfDirectory(atPath: store.folder.path()) == ["48.rom"])
    }

    @Test(.enabled(if: stagedSpectrumROM() != nil, "no 48K ROM staged"))
    func installingLeavesADifferentROMAlone() throws {
        let rom = try #require(stagedSpectrumROM())
        let theirs = try file("48.rom", Data(count: 16_384))
        let store = SpectrumROM(folder: folder)
        #expect(store.find() == nil)
        try store.install(rom)
        #expect(try Data(contentsOf: theirs) == Data(count: 16_384))
        #expect(store.find() == rom)
    }

    @Test func anUnknownGameHasNoControlsListed() {
        let guide = GameGuide(for: SpectrumProgram(name: "Some Game.tap", data: Data([1])))
        #expect(guide.title == "Some Game")
        #expect(guide.controls.isEmpty)
    }
}
