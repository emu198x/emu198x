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
    /// A +3 disk, and the two kinds of TR-DOS disk.
    public static let diskExtensions = ["dsk", "trd", "scl"]
    static let extensions = tapeExtensions + snapshotExtensions + diskExtensions + [stateExtension]
}

/// A file someone opened or dropped: ROMs, or a program.
public enum SpectrumFile: Sendable, Equatable {
    /// What could be ROMs, for ``SpectrumROMs`` to recognise.
    case roms([SpectrumROMs.File])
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
        let program = SpectrumProgram(name: name, data: data)
        if SpectrumProgram.extensions.contains(program.fileExtension) { return .program(program) }
        // ROM dumps go by many names, but come in whole 8K blocks.
        if ["rom", "bin"].contains(program.fileExtension) || (1...8).contains(where: { data.count == $0 * 8_192 }) {
            return .roms([SpectrumROMs.File(name: name, data: data)])
        }
        throw Problem(
            title: "“\(name)” is not a Spectrum file",
            description: "Open a tape (.tap or .tzx), a snapshot (.sna or .z80), a disk (.dsk, .trd or .scl), a saved state, or a zip holding one.")
    }

    private static func readZip(_ url: URL) throws(Problem) -> SpectrumFile {
        let name = url.lastPathComponent
        let roms: [Archive.Member]
        let programs: [Archive.Member]
        do {
            programs = try [.tape, .snapshot, .disk].flatMap { try Archive.members(of: url, kind: $0) }
                .filter { SpectrumProgram.extensions.contains(($0.name as NSString).pathExtension.lowercased()) }
            roms = try Archive.members(of: url, kind: .firmware)
        } catch {
            throw Problem(title: "“\(name)” could not be read", description: String(describing: error))
        }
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
        if !roms.isEmpty {
            return .roms(roms.map { SpectrumROMs.File(name: $0.name, data: $0.data) })
        }
        throw Problem(
            title: "Nothing in “\(name)” runs on a Spectrum",
            description: "It has no tape, snapshot, disk or ROM in it.")
    }
}

extension SpectrumFile.Problem {
    /// The files are not the ROMs `model` needs.
    public static func notTheROMs(of model: SpectrumModel) -> Self {
        Self(
            title: "That isn't the \(model.name) ROM",
            description: model.romCount == 1
                ? "The file can have any name, but it has to be an exact copy of the original."
                : "The \(model.name) has \(model.romCount) ROMs. Drop them all together, or a zip of them. The files can have any names, but they have to be exact copies of the originals.")
    }
}
