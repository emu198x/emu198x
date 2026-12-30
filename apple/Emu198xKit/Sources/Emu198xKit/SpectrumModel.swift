import Emu198xCore
import Foundation

/// A Spectrum the core can run.
public struct SpectrumModel: Sendable, Hashable, Identifiable {
    /// The core's id for it, such as `spectrum_plus3`.
    public let id: String
    /// Its name in the Model menu.
    public let name: String
    public let hasDiskDrive: Bool
    /// How many ROM images it boots from, not counting optional ones.
    let romCount: Int

    /// The 48K Issue 3, which the app starts with.
    public static let standard = SpectrumModel.withID("spectrum_issue3_48k")!

    /// Every model the core has, in its order.
    public static let all: [SpectrumModel] = {
        struct Entry: Decodable {
            struct Slot: Decodable { let id: String }
            struct Source: Decodable { let optional: Bool }
            let family: String
            let id: String
            let name: String
            let slots: [Slot]
            let sources: [Source]
        }
        let entries = (try? JSONDecoder().decode([Entry].self, from: Machine.catalogue())) ?? []
        return entries.filter { $0.family == "sinclair-zx-spectrum" }.map { entry in
            SpectrumModel(
                id: entry.id,
                name: names[entry.id] ?? board(entry.name),
                hasDiskDrive: entry.slots.contains { $0.id == "disk-a" },
                romCount: entry.sources.count { !$0.optional })
        }
    }()

    public static func withID(_ id: String) -> SpectrumModel? {
        all.first { $0.id == id }
    }

    /// The menu's groups: Sinclair's and Amstrad's own, then the others.
    public static let menu: [[SpectrumModel]] = [
        ["spectrum_issue3_16k", "spectrum_issue3_48k", "spectrum_128k", "spectrum_plus2",
         "spectrum_plus2a", "spectrum_plus2b", "spectrum_plus3"],
        ["timex_tc2048", "timex_tc2068", "timex_ts2068", "pentagon_128", "scorpion_zs256"],
    ].map { $0.compactMap(withID) }

    /// The circuit boards of the 16K and 48K, which share one ROM.
    public static let boards16K = boards("16k")
    public static let boards48K = boards("48k")

    private static func boards(_ memory: String) -> [SpectrumModel] {
        all.filter { $0.id.contains("issue") && $0.id.contains(memory) }
            .map { SpectrumModel(id: $0.id, name: boardName[$0.id] ?? $0.name,
                                 hasDiskDrive: false, romCount: $0.romCount) }
    }

    private static let names = [
        "spectrum_issue3_16k": "Spectrum 16K", "spectrum_issue3_48k": "Spectrum 48K",
        "spectrum_128k": "Spectrum 128K", "spectrum_plus2": "Spectrum +2",
        "spectrum_plus2a": "Spectrum +2A", "spectrum_plus2b": "Spectrum +2B",
        "spectrum_plus3": "Spectrum +3", "timex_ts2068": "Timex TS2068",
    ]
    private static let boardName = ["spectrum_issue3_16k": "Issue 3", "spectrum_issue3_48k": "Issue 3"]

    /// "ZX Spectrum Issue 5 / 6C001E-6 (48K, PAL)" as "Issue 5 / 6C001E-6".
    private static func board(_ name: String) -> String {
        name.replacing(/^ZX Spectrum | \([^)]*\)$/, with: "")
    }

    public static func == (left: Self, right: Self) -> Bool { left.id == right.id }
    public func hash(into hasher: inout Hasher) { hasher.combine(id) }

    /// The model to run `program` on: `current` where it can, or the one the
    /// program needs. Tapes do not say what they need, so they run on
    /// `current`.
    public static func running(_ program: SpectrumProgram, on current: SpectrumModel) throws -> SpectrumModel {
        switch program.fileExtension {
        case "dsk":
            return current.id == plus3 ? current : withID(plus3) ?? current
        case "trd", "scl":
            // The Scorpion's own ROMs include TR-DOS. The Pentagon's is extra.
            return hasTRDOS(current) ? current : withID("scorpion_zs256") ?? current
        case let format where SpectrumProgram.snapshotExtensions.contains(format):
            var id = Emu198xBuffer(data: nil, len: 0)
            try program.data.withUnsafeBytes { bytes in
                try check(emu198x_snapshot_variant(
                    bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, format, &id))
            }
            let needed = withID(String(decoding: take(id), as: UTF8.self)) ?? current
            // Any 48K board runs a 48K snapshot, and any 16K board a 16K one.
            let family = [boards16K, boards48K].first { $0.contains(needed) } ?? [needed]
            return family.contains(current) ? current : needed
        default:
            return current
        }
    }

    /// Throws if this model, with `roms`, would refuse the disk `program`.
    /// Tried on a machine of its own, so the one running can be kept.
    public func checkDisk(_ program: SpectrumProgram, roms: [SpectrumROMs.ROM]) throws {
        let machine = try Machine(family: "sinclair-zx-spectrum", variant: id)
        for rom in roms { try machine.supplyFirmware(id: rom.id, data: rom.data) }
        // Before boot, a disk is only held for later.
        try machine.boot()
        try machine.load(slot: "disk-a", data: program.data)
    }

    private static let plus3 = "spectrum_plus3"

    private static func hasTRDOS(_ model: SpectrumModel) -> Bool {
        switch model.id {
        case "scorpion_zs256": true
        case "pentagon_128": SpectrumROMs.find(model)?.contains { $0.id == "pentagon-trdos-rom" } == true
        default: false
        }
    }
}

/// The ROMs a model boots from: the ones built into the app, or the player's
/// own in the folder every Emu198x host shares.
public enum SpectrumROMs {
    public struct ROM: Sendable, Equatable {
        /// The core's firmware id.
        public let id: String
        /// Where it is kept under ``folder``.
        let name: String
        public let data: Data
        /// Whether it is a published dump, and not changed or unknown.
        public let isKnown: Bool
    }

    /// A file that could be a ROM.
    public struct File: Sendable, Equatable {
        public let name: String
        public let data: Data
    }

    public static let folder = URL.homeDirectory
        .appending(path: ".emu198x/roms")

    /// The ones this build carries, if it carries all `model` needs.
    public static func builtIn(_ model: SpectrumModel) -> [ROM]? {
        try? read(model, from: nil)
    }

    /// The ones in `folder`, by name or by being a published dump.
    public static func find(_ model: SpectrumModel, in folder: URL = folder) -> [ROM]? {
        try? read(model, from: folder)
    }

    /// `model`'s ROMs among `files`, whatever the files are called.
    public static func pick(_ model: SpectrumModel, from files: [File]) throws -> [ROM]? {
        let stage = FileManager.default.temporaryDirectory.appending(path: "emu198x-\(UUID())")
        defer { try? FileManager.default.removeItem(at: stage) }
        try FileManager.default.createDirectory(at: stage, withIntermediateDirectories: true)
        // The +2A, +3 and Scorpion's chips hold two or four ROMs each, but
        // people often have them split, so also try them joined in name order.
        let split = files.filter { $0.data.count == 16_384 }.sorted {
            $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }.map(\.data)
        let joined = [2, 4].flatMap { count in
            stride(from: 0, through: split.count - count, by: count).map { Data(split[$0..<$0 + count].joined()) }
        }
        for (index, data) in (files.map(\.data) + joined).enumerated() {
            // Numbered, as two folders of a zip can use one name.
            try data.write(to: stage.appending(path: "\(index).rom"))
        }
        return find(model, in: stage)
    }

    /// Keeps `roms` in `folder` for next time, without replacing a file.
    public static func install(_ roms: [ROM], in folder: URL = folder) throws {
        for rom in roms {
            let file = folder.appending(path: rom.name)
            try FileManager.default.createDirectory(
                at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            do {
                try rom.data.write(to: file, options: .withoutOverwriting)
            } catch CocoaError.fileWriteFileExists {
                continue
            }
        }
    }

    private static func read(_ model: SpectrumModel, from folder: URL?) throws -> [ROM] {
        var roms: [ROM] = []
        while true {
            var known = false
            var id = Emu198xBuffer(data: nil, len: 0)
            var name = Emu198xBuffer(data: nil, len: 0)
            var data = Emu198xBuffer(data: nil, len: 0)
            try check(emu198x_spectrum_firmware(
                model.id, folder?.path(percentEncoded: false), roms.count, &known, &id, &name, &data))
            let rom = ROM(id: String(decoding: take(id), as: UTF8.self),
                          name: String(decoding: take(name), as: UTF8.self),
                          data: take(data), isKnown: known)
            if rom.id.isEmpty { return roms }
            roms.append(rom)
        }
    }
}
