import CryptoKit
import Emu198xCore
import Foundation

/// A program to run: its bytes, and the file name that says what it is.
public struct SpectrumProgram: Sendable, Equatable {
    public let name: String
    public let data: Data

    public init(name: String, data: Data) {
        self.name = name
        self.data = data
    }

    public var fileExtension: String { (name as NSString).pathExtension.lowercased() }
    /// The name without its extension, for showing to people.
    public var title: String { (name as NSString).deletingPathExtension }
    public var isTape: Bool { Self.tapeExtensions.contains(fileExtension) }

    public static let tapeExtensions = ["tap", "tzx"]
    public static let snapshotExtensions = ["sna", "z80"]
    /// A state saved by an Emu198x host.
    public static let stateExtension = "state"
    static let extensions = tapeExtensions + snapshotExtensions + [stateExtension]
}

/// A file someone opened or dropped, recognised by its contents where it is
/// a ROM and by its extension where it is a program.
public enum SpectrumFile: Sendable, Equatable {
    /// The 48K ROM, whatever the file was called.
    case rom(Data)
    case program(SpectrumProgram)

    /// Why a file could not be used, in words for the person who chose it.
    public struct Problem: Error, Equatable, CustomStringConvertible {
        public let title: String
        public let description: String

        public init(title: String, description: String) {
            self.title = title
            self.description = description
        }
    }

    /// Reads the file at `url`, looking inside it if it is a zip.
    public static func read(_ url: URL) throws(Problem) -> SpectrumFile {
        let name = url.lastPathComponent
        if url.pathExtension.lowercased() == "zip" { return try readZip(url) }
        let data: Data
        do {
            data = try Data(contentsOf: url)
        } catch {
            throw Problem(title: "“\(name)” could not be read", description: error.localizedDescription)
        }
        if SpectrumROM.isOriginal(data) { return .rom(data) }
        let program = SpectrumProgram(name: name, data: data)
        if SpectrumProgram.extensions.contains(program.fileExtension) { return .program(program) }
        if ["rom", "bin"].contains(program.fileExtension) || data.count == SpectrumROM.size {
            throw .notTheROM(name)
        }
        throw Problem(
            title: "“\(name)” is not a Spectrum file",
            description: "Open a tape (.tap or .tzx), a snapshot (.sna or .z80), a saved state, or a zip holding one.")
    }

    private static func readZip(_ url: URL) throws(Problem) -> SpectrumFile {
        let name = url.lastPathComponent
        let roms: [Archive.Member]
        let programs: [Archive.Member]
        do {
            roms = try Archive.members(of: url, kind: .firmware)
            programs = try (Archive.members(of: url, kind: .tape) + Archive.members(of: url, kind: .snapshot))
                .filter { SpectrumProgram.extensions.contains(($0.name as NSString).pathExtension.lowercased()) }
        } catch {
            throw Problem(title: "“\(name)” could not be read", description: String(describing: error))
        }
        if let rom = roms.first(where: { SpectrumROM.isOriginal($0.data) }) { return .rom(rom.data) }
        if let program = programs.first, programs.count == 1 {
            return .program(SpectrumProgram(
                name: (program.name as NSString).lastPathComponent, data: program.data))
        }
        if programs.count > 1 {
            throw Problem(
                title: "“\(name)” holds more than one program",
                description: "Unzip it, then open the one you want:\n"
                    + programs.prefix(8).map(\.name).joined(separator: "\n")
                    + (programs.count > 8 ? "\n…" : ""))
        }
        if !roms.isEmpty { throw .notTheROM(name) }
        throw Problem(
            title: "Nothing in “\(name)” runs on a Spectrum",
            description: "It has no tape (.tap or .tzx), snapshot (.sna or .z80) or Spectrum 48K ROM in it.")
    }
}

extension SpectrumFile.Problem {
    static func notTheROM(_ name: String) -> Self {
        Self(
            title: "“\(name)” is not the Spectrum 48K ROM",
            description: "Emu198x needs an exact copy of the original 16 KB ROM. The file can have any name, but this one's contents are different.")
    }
}

/// The original 48K ROM, and the folder the Emu198x hosts share it from.
public struct SpectrumROM: Sendable {
    static let size = 16_384
    /// SHA-1 as `test-rom-policy.md` records it.
    static let sha1 = "5ea7c2b824672e914525d1d5c419d71b84a426a2"

    /// Whether `data` is the unmodified published ROM.
    public static func isOriginal(_ data: Data) -> Bool {
        data.count == size
            && Insecure.SHA1.hash(data: data).map { String(format: "%02x", $0) }.joined() == sha1
    }

    /// The ROM built into the app, in a build that carries it: the Mac
    /// download does, a build from source does not unless it is given one.
    public static let bundled: Data? = {
        var buffer = Emu198xBuffer(data: nil, len: 0)
        guard emu198x_bundled_spectrum_rom(&buffer) == EMU198X_OK else { return nil }
        let rom = take(buffer)
        return isOriginal(rom) ? rom : nil
    }()

    let folder: URL

    /// `folder` is `~/.emu198x/roms/sinclair-zx-spectrum-48k`, the one the
    /// desktop hosts use, unless a test says otherwise.
    public init(folder: URL) {
        self.folder = folder
    }

    /// The ROM in the folder, whatever its file is called.
    public func find() -> Data? {
        let files = (try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.fileSizeKey])) ?? []
        return files
            .filter { (try? $0.resourceValues(forKeys: [.fileSizeKey]).fileSize) == Self.size }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
            .lazy.compactMap { try? Data(contentsOf: $0) }
            .first(where: Self.isOriginal)
    }

    /// Copies `rom` into the folder so the next launch finds it. Never
    /// replaces a file: a different `48.rom` already there is left alone,
    /// and this one goes beside it.
    public func install(_ rom: Data) throws {
        guard find() == nil else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        do {
            try rom.write(to: folder.appending(path: "48.rom"), options: .withoutOverwriting)
        } catch CocoaError.fileWriteFileExists {
            try rom.write(to: folder.appending(path: "48-original.rom"), options: .withoutOverwriting)
        }
    }
}
