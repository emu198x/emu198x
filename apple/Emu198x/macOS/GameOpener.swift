import AppKit
import Emu198xKit
import Observation

/// Turns files into a running game. A drop, a menu, Finder and the Dock
/// all come here, so each file means the same thing however it arrives.
@MainActor @Observable
final class GameOpener {
    let session = MachineSession()
    let windowScale = WindowScale()
    /// Why the last file was not the ROM, while the app still needs one.
    private(set) var romProblem: SpectrumFile.Problem?
    /// The program to start once the ROM arrives.
    private(set) var waiting: Program?
    /// The game on show in the controls bar, and whether the bar is up.
    private(set) var guide: GameGuide?
    var showsControls = false

    @ObservationIgnored private let store = SpectrumROM(
        folder: FileManager.default.homeDirectoryForCurrentUser
            .appending(path: ".emu198x/roms/sinclair-zx-spectrum-48k"))

    /// A program, and where it came from: the folder its controls file
    /// would be in.
    struct Program: Equatable {
        let contents: SpectrumProgram
        let url: URL
    }

    /// Starts the Spectrum if its ROM is built in or already here.
    func startIfReady() {
        guard session.loop == nil, let rom = SpectrumROM.bundled ?? store.find() else { return }
        session.start(rom: rom)
    }

    /// Opens files dropped or chosen together, so a ROM and a game can
    /// arrive in either order.
    func open(_ urls: [URL]) {
        var program: Program?
        for url in urls {
            do {
                switch try SpectrumFile.read(url) {
                case let .rom(rom): use(rom)
                case let .program(contents): program = Self.locate(contents, from: url)
                }
            } catch {
                report(error)
            }
        }
        startIfReady()
        if let next = program ?? waiting { play(next) }
    }

    /// Puts a tape in the deck and leaves the rest to the person: type
    /// `LOAD ""`, then choose Play Tape.
    func insertTape(_ url: URL) {
        do {
            guard case let .program(contents) = try SpectrumFile.read(url),
                  contents.isTape
            else {
                report(SpectrumFile.Problem(
                    title: "“\(url.lastPathComponent)” is not a tape",
                    description: "Choose a .tap or .tzx tape, or a zip holding one."))
                return
            }
            session.open(Self.locate(contents, from: url).url, contents: contents.data)
        } catch {
            report(error)
        }
    }

    private func play(_ program: Program) {
        guard session.loop != nil else {
            waiting = program
            return
        }
        waiting = nil
        session.setPaused(false)
        session.play(program.url, contents: program.contents.data)
        guide = GameGuide(for: program.contents)
        showsControls = true
        NSApp.activate()
    }

    /// Runs `rom` and keeps a copy where every Emu198x app looks for it.
    private func use(_ rom: Data) {
        guard SpectrumROM.bundled == nil else {
            session.alert = SessionAlert(
                title: "The Spectrum already has its ROM",
                message: "This app includes the 48K ROM, so there is nothing to add. Open a game to play it.")
            return
        }
        romProblem = nil
        do {
            try store.install(rom)
        } catch {
            session.alert = SessionAlert(
                title: "The ROM works, but could not be saved",
                message: "You will be asked for it again next time. \(error.localizedDescription)")
        }
        if session.loop == nil { session.start(rom: rom) }
    }

    /// Said on the first screen while there is no machine, and in an alert
    /// over a running one.
    private func report(_ problem: SpectrumFile.Problem) {
        if session.loop == nil {
            romProblem = problem
        } else {
            session.alert = SessionAlert(title: problem.title, message: problem.description)
        }
    }

    /// Where `contents` would be if it was not inside a zip.
    private static func locate(_ contents: SpectrumProgram, from url: URL) -> Program {
        Program(contents: contents, url: url.deletingLastPathComponent().appending(path: contents.name))
    }
}
