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

    /// The Spectrum running, or the one whose ROMs the app is asking for.
    private(set) var model = UserDefaults.standard.string(forKey: modelKey)
        .flatMap(SpectrumModel.withID) ?? .standard
    /// Something the app did or needs done, under the picture.
    var notice: String?

    nonisolated private static let modelKey = "spectrumModel"

    /// A program, and where it came from: the folder its controls file
    /// would be in.
    struct Program: Equatable {
        let contents: SpectrumProgram
        let url: URL
    }

    /// Starts the chosen Spectrum if its ROMs are built in or already here.
    func startIfReady() {
        guard session.loop == nil, let roms = Self.roms(for: model) else { return }
        start(roms)
    }

    /// Restarts as `model` and remembers it, or asks for its ROMs.
    func choose(_ model: SpectrumModel) {
        UserDefaults.standard.set(model.id, forKey: Self.modelKey)
        waiting = nil
        change(to: model)
    }

    /// Whether the first screen can offer the 48K instead of asking.
    var canGoBack: Bool { model != .standard && Self.roms(for: .standard) != nil }

    func goBack() { choose(.standard) }

    private func change(to model: SpectrumModel) {
        self.model = model
        romProblem = nil
        notice = nil
        guide = nil
        showsControls = false
        session.setPaused(false)
        session.stop()
        startIfReady()
    }

    private func start(_ roms: [SpectrumROMs.ROM]) {
        romProblem = nil
        session.start(.spectrum48k, variant: model.id,
                      firmware: Dictionary(uniqueKeysWithValues: roms.map { ($0.id, $0.data) }))
    }

    private static func roms(for model: SpectrumModel) -> [SpectrumROMs.ROM]? {
        SpectrumROMs.builtIn(model) ?? SpectrumROMs.find(model)
    }

    /// Opens files dropped or chosen together, so ROMs and a game can
    /// arrive in either order.
    func open(_ urls: [URL]) {
        var program: Program?
        var files: [SpectrumROMs.File] = []
        for url in urls {
            do {
                switch try SpectrumFile.read(url) {
                case let .roms(found): files += found
                case let .program(contents): program = Self.locate(contents, from: url)
                }
            } catch {
                report(error)
            }
        }
        if !files.isEmpty { use(files) }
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
            session.insertTape(Self.locate(contents, from: url).url, contents: contents.data)
        } catch {
            report(error)
        }
    }

    private func play(_ program: Program) {
        let needed: SpectrumModel
        do {
            needed = try SpectrumModel.running(program.contents, on: model)
            // Changing model ends what is running, so be sure of the disk first.
            if needed != model, SpectrumProgram.diskExtensions.contains(program.contents.fileExtension),
               let roms = Self.roms(for: needed) {
                try needed.checkDisk(program.contents, roms: roms)
            }
        } catch {
            waiting = nil
            report(SpectrumFile.Problem(
                title: "“\(program.contents.name)” could not be opened", description: String(describing: error)))
            return
        }
        // Not remembered: the next launch uses the person's own choice.
        let changes = needed != model
        if changes { change(to: needed) }
        guard session.loop != nil else {
            waiting = program
            return
        }
        waiting = nil
        session.play(program.url, contents: program.contents.data) { [self] in
            guide = GameGuide(for: program.contents)
            showsControls = true
            notice = changes ? "This needs a different model, so it's running on the \(needed.name)." : nil
        }
        NSApp.activate()
    }

    /// Keeps the ROMs in `files` where every Emu198x app looks for them, for
    /// the model being asked about or any other that lacks them.
    private func use(_ files: [SpectrumROMs.File]) {
        let asking = session.loop == nil
        let others = SpectrumModel.menu.joined().filter { $0 != model }
        for candidate in (asking ? [model] : []) + others where Self.roms(for: candidate) == nil {
            guard let roms = try? SpectrumROMs.pick(candidate, from: files) else { continue }
            do {
                try SpectrumROMs.install(roms)
            } catch {
                session.alert = SessionAlert(
                    title: "The ROM works, but could not be saved",
                    message: "You will be asked for it again next time. \(error.localizedDescription)")
            }
            if asking, candidate == model {
                start(roms)
            } else {
                session.alert = SessionAlert(
                    title: "The \(candidate.name) is ready",
                    message: "Its ROM has been added. Choose it from Model in the Machine menu.")
            }
            return
        }
        if asking {
            report(.notTheROMs(of: model))
        } else {
            session.alert = SessionAlert(
                title: "No Spectrum here needs that ROM",
                message: "Either the app already has it, or it isn't an exact copy of an original Spectrum ROM.")
        }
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
