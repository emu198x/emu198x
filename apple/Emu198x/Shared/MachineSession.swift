import Emu198xKit
import Foundation
import Observation

/// Something the window should tell the person using it.
struct SessionAlert: Identifiable {
    let id = UUID()
    let title: String
    let message: String
}

/// The machine one window shows: a running ``EmulatorLoop`` and what the
/// menus, screen and controls need to drive it.
///
/// Every action reaches the machine as a ``HostCommand``, applied by the
/// loop between frames, whether it came from a menu, a shortcut, the
/// keyboard or a controller.
@MainActor @Observable
final class MachineSession {
    nonisolated static let tapeSlot = "tape-1"
    /// The first drive of a Spectrum that has one.
    nonisolated static let diskSlot = "disk-a"

    private(set) var loop: EmulatorLoop?
    /// The machine running, or last run.
    private(set) var model: MachineModel?
    private(set) var isPaused = false
    private(set) var tapePlaying = false
    /// Whether a tape that ``play(_:contents:game:controls:)`` started is
    /// still loading. Pressing Space then would stop the load.
    private(set) var isLoading = false
    /// Width of one picture pixel relative to its height, from the runtime.
    private(set) var pixelAspect: Float = 1
    var alert: SessionAlert?
    var showsStatistics = false
    /// Whether the picture keeps to whole-number scales when one fits, the
    /// rendering default every host shares. Remembered between launches.
    var integerScale = UserDefaults.standard.object(forKey: integerScaleKey) as? Bool ?? true {
        didSet { UserDefaults.standard.set(integerScale, forKey: Self.integerScaleKey) }
    }
    nonisolated private static let integerScaleKey = "integerScale"
    private(set) var statistics = ""
    /// The game started with ``play(_:contents:game:controls:)``, by the name its
    /// controls are remembered under.
    private(set) var game: String?
    private(set) var controls = GameControls()
    /// Whether the player has changed this game's own controls.
    private(set) var hasChangedControls = false
    /// The game's own controls, which the player's changes sit on.
    @ObservationIgnored private var gameControls = GameControls()

    /// What the running machine was built from, for restart.
    @ObservationIgnored private var build: Build?
    @ObservationIgnored private var keyboard: KeyChords?
    @ObservationIgnored private let audio = AudioOutput()
    @ObservationIgnored private var controller: ControllerInput?
    @ObservationIgnored private var controllerMap = ControllerMap(targets: GameControls().targets)
    /// The game's select key is still to be pressed: set when a game
    /// starts, and cleared by the first controller press once its tape has
    /// stopped.
    @ObservationIgnored private var selectPending = false
    /// The select keys are being pressed, and the controller waits.
    @ObservationIgnored private var selecting = false
    @ObservationIgnored private var monitor: Timer?
    @ObservationIgnored private var lastSample = (time: Date(), frames: 0)

    /// A model, its ROMs by firmware id, and the media in its slots.
    private struct Build {
        let model: MachineModel
        /// The core's variant of the model.
        let variant: String
        let firmware: [String: Data]
        let media: [Data]
    }

    /// Boots a fresh `model` from `firmware`, its ROMs by firmware id, with
    /// `media` in the model's ``MachineModel/mediaSlots`` in order: a
    /// cartridge, or disks in DF0 onwards. The media go in before boot and
    /// are part of the machine, so restarting keeps them. `variant` is the
    /// core's variant to run, the model's usual one when not given.
    func start(
        _ model: MachineModel, variant: String? = nil, firmware: [String: Data], media: [Data] = []
    ) {
        stop()
        let build = Build(
            model: model, variant: variant ?? model.variant, firmware: firmware, media: media)
        do {
            let probe = try Self.makeMachine(build)
            keyboard = try KeyChords(json: probe.keymap())
            pixelAspect = try probe.pixelAspectRatio()
        } catch {
            report("The \(model.system) could not start", error)
            return
        }
        self.build = build
        self.model = model
        let loop = EmulatorLoop(sampleRate: AudioOutput.sampleRate) {
            try Self.makeMachine(build)
        }
        self.loop = loop
        isPaused = false
        tapePlaying = false
        isLoading = false
        audio.play(loop.audio)
        if controller == nil {
            controller = ControllerInput { [weak self] control, pressed in
                guard let self else { return }
                if selecting || (pressed && pressSelectKeysIfDue()) { return }
                route(controllerMap.set(control, pressed: pressed))
            }
        }
        lastSample = (Date(), 0)
        monitor = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.checkLoop() }
        }
    }

    func restart() {
        guard let build else { return }
        start(build.model, variant: build.variant, firmware: build.firmware, media: build.media)
    }

    func stop() {
        monitor?.invalidate()
        monitor = nil
        audio.play(nil)
        loop?.stop()
        loop = nil
    }

    func togglePause() {
        setPaused(!isPaused)
    }

    func setPaused(_ paused: Bool) {
        guard paused != isPaused else { return }
        isPaused = paused
        loop?.send(.pause(paused))
    }

    /// Puts a tape in the deck. It waits for the Spectrum's own LOAD command
    /// and Play Tape, as on the real machine and in the other Emu198x hosts.
    /// `contents` are the file's bytes, which may have come from a zip.
    func insertTape(_ url: URL, contents: Data) {
        attempt([.load(slot: Self.tapeSlot, data: contents)], opening: url) { session in
            session.tapePlaying = false
        }
    }

    /// Has the machine do `commands` as one request. `done` runs once it
    /// has. If it refuses, it is left as it was and an alert names `url`.
    private func attempt(
        _ commands: [HostCommand], opening url: URL,
        done: @escaping @MainActor (MachineSession) -> Void
    ) {
        guard let loop else { return }
        loop.send(.all(commands) { [weak self] result in
            Task { @MainActor in
                // A machine started since then has nothing to do with this.
                guard let self, self.loop === loop else { return }
                switch result {
                case .success: done(self)
                case let .failure(error):
                    self.report("“\(url.lastPathComponent)” could not be opened", error)
                }
            }
        })
    }

    /// Reads a cartridge or disk to start a machine with.
    func media(at url: URL) -> Data? {
        read(url)
    }

    /// Starts a program with no typing: a tape is inserted and autoloaded
    /// (the runtime types `LOAD ""` and presses play), a snapshot is loaded,
    /// and a `.state` file saved by an Emu198x host is restored.
    ///
    /// `game` names the game for its remembered controls, the file name
    /// when not given; `controls` are the ones it starts with until the
    /// player changes them. A cartridge or disk is already in, from
    /// ``start(_:firmware:media:)``, and a console's controller is its own.
    /// `contents` are the file's bytes where the caller has them.
    ///
    /// A file that cannot be read, or that the machine refuses, changes
    /// nothing: what was running, or paused, stays as it was. `started` runs
    /// once the program is in, and a paused machine then resumes.
    func play(
        _ url: URL, contents: Data? = nil, game: String? = nil, controls: GameControls? = nil,
        started: @escaping @MainActor () -> Void = {}
    ) {
        let game = game ?? url.lastPathComponent
        if let pad = model?.pad {
            self.game = game
            hasChangedControls = false
            selectPending = false
            route(controllerMap.replace(with: pad))
            started()
            return
        }
        let format = url.pathExtension.lowercased()
        let startsTRDOS = ["trd", "scl"].contains(format)
        var gameControls = GameControlsStore.base(
            for: url, defaults: controls, fallback: model?.defaultControls ?? GameControls())
        // A stick this machine has not got, as a Spectrum default on a C64,
        // becomes the machine's own first one.
        if let sticks = model?.sticks, !sticks.isEmpty, !sticks.contains(gameControls.stick) {
            gameControls.stick = sticks[0]
        }
        let changes = GameControlsStore.overrides(for: game)
        let chosen = changes?.applied(to: gameControls) ?? gameControls
        let isTape = SpectrumProgram.tapeExtensions.contains(format)
        let wasPaused = isPaused
        let begin: @MainActor (MachineSession) -> Void = { [gameControls] session in
            session.game = game
            session.startsTRDOS = startsTRDOS
            session.gameControls = gameControls
            session.hasChangedControls = changes != nil
            session.apply(chosen)
            session.selectPending = !chosen.selectKeys.isEmpty
            session.isLoading = isTape
            if isTape { session.tapePlaying = true }
            if wasPaused { session.setPaused(false) }
            started()
        }
        if !(model?.mediaSlots.isEmpty ?? true), !isTape, format != SpectrumProgram.stateExtension {
            // In before boot, with the machine.
            begin(self)
            return
        }
        guard let data = contents ?? read(url) else { return }
        var commands: [HostCommand]
        switch format {
        case "tap", "tzx": commands = [.load(slot: Self.tapeSlot, data: data), .autoloadTape]
        case "dsk", "trd", "scl":
            commands = [.powerOn, .load(slot: Self.diskSlot, data: data), .chooseLoader]
        case "sna", "z80": commands = [.load(slot: format, data: data)]
        case SpectrumProgram.stateExtension: commands = [.restoreState(data)]
        default:
            alert = SessionAlert(
                title: "Unsupported file",
                message: "Open a .tap or .tzx tape, or a .sna or .z80 snapshot.")
            return
        }
        // With the load, so it's there for the program's first frame, and
        // after it, as a restored state carries its own Kempston setting.
        if needsKempston(chosen, startsTRDOS: startsTRDOS) { commands.append(Self.attachKempston) }
        attempt(commands, opening: url, done: begin)
    }

    /// Changes how the controller plays this game, and remembers how that
    /// differs from the game's own controls. A new select key is pressed on
    /// the next controller press.
    func setControls(_ controls: GameControls) {
        if controls.selectKeys != self.controls.selectKeys {
            selectPending = !controls.selectKeys.isEmpty
        }
        apply(controls)
        let changes = GameControlsOverrides(base: gameControls, chosen: controls)
        hasChangedControls = !changes.isEmpty
        if let game { GameControlsStore.save(changes, for: game) }
    }

    /// Forgets the player's changes, so the game's own controls apply.
    func resetControls() {
        setControls(gameControls)
    }

    private func apply(_ controls: GameControls) {
        self.controls = controls
        route(controllerMap.replace(with: model?.pad ?? controls.targets))
        attachKempstonIfChosen()
    }

    /// Whether the program playing is a disk that TR-DOS runs.
    private var startsTRDOS = false

    /// Plugs the Kempston interface in when the stick is one: until a
    /// Kempston event arrives the runtime leaves it unattached, and games
    /// that look for one when they start (Fantasy World Dizzy) would not
    /// find it.
    ///
    /// Not while TR-DOS starts: the Scorpion's ROM looks for its disk
    /// controller on the joystick's port, and waits for ever if one answers.
    /// Moving the stick still plugs it in.
    private func attachKempstonIfChosen() {
        guard needsKempston(controls, startsTRDOS: startsTRDOS) else { return }
        loop?.send(Self.attachKempston)
    }

    private func needsKempston(_ controls: GameControls, startsTRDOS: Bool) -> Bool {
        (model?.isSpectrum ?? false) && controls.stick == .kempston && !startsTRDOS
    }

    nonisolated private static let attachKempston = HostCommand.button("fire", port: 0, pressed: false)

    /// Presses the game's select keys before the player's first move, so a
    /// controller alone gets past a menu such as Dizzy's "K for Kempston".
    /// Held back while the tape plays, when the game is not yet listening.
    /// Returns whether it started, so the press that began it, and any
    /// until it ends, do not reach the game in the middle of its menus.
    private func pressSelectKeysIfDue() -> Bool {
        guard selectPending, !isLoading, !controls.selectKeys.isEmpty else { return false }
        selectPending = false
        selecting = true
        let keys = controls.selectKeys
        Task { @MainActor [weak self] in
            for key in keys {
                self?.key(code: key, pressed: true)
                try? await Task.sleep(for: .milliseconds(200))
                self?.key(code: key, pressed: false)
                // Time for the game to draw its next menu.
                try? await Task.sleep(for: .milliseconds(1_200))
            }
            self?.selecting = false
        }
        return true
    }

    /// Sends controller changes on: joystick inputs as buttons on their
    /// port, keys through the keymap like typed ones.
    private func route(_ changes: [(target: ControlTarget, pressed: Bool)]) {
        for change in changes {
            switch change.target {
            case let .joystick(name, port):
                loop?.send(.button(name, port: port, pressed: change.pressed))
            case let .key(code):
                key(code: code, pressed: change.pressed)
            case let .machineKey(name):
                loop?.send(.key(name, pressed: change.pressed))
            case let .mouseButton(name):
                loop?.send(.mouseButton(name, pressed: change.pressed))
            }
        }
    }

    func setTapePlaying(_ playing: Bool) {
        tapePlaying = playing
        loop?.send(.tape(slot: Self.tapeSlot, playing: playing))
    }

    /// Writes the machine state to `url`. The file is the runtime's own
    /// state format, not the browser player's `.emu198x` save.
    func saveState(to url: URL) {
        loop?.send(.saveState { [weak self] result in
            let outcome = Result { try url.withSecurityScope { try result.get().write(to: url) } }
            Task { @MainActor in
                if case let .failure(error) = outcome {
                    self?.report("The state could not be saved", error)
                }
            }
        })
    }

    func loadState(from url: URL) {
        guard let data = read(url) else { return }
        loop?.send(.restoreState(data))
    }

    func key(code: String, pressed: Bool) {
        guard var keyboard else { return }
        let changes = keyboard.set(code: code, pressed: pressed)
        self.keyboard = keyboard
        for change in changes {
            loop?.send(.key(change.key, pressed: change.pressed))
        }
    }

    /// Presses keys together and releases them, holding them long enough for
    /// the ROM, which scans the keyboard once a frame, to see them. For
    /// on-screen keys, where a shift and a letter arrive as one tap.
    func tap(codes: [String]) {
        for code in codes { key(code: code, pressed: true) }
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(100))
            for code in codes.reversed() { self?.key(code: code, pressed: false) }
        }
    }

    /// Releases every key and joystick direction, for when the window
    /// loses focus and would otherwise never see the key-up.
    func releaseAll() {
        guard var keyboard else { return }
        for change in keyboard.releaseAll() {
            loop?.send(.key(change.key, pressed: false))
        }
        self.keyboard = keyboard
        controller?.releaseAll()
    }

    /// Runs on the loop's thread as well as the main actor's.
    nonisolated private static func makeMachine(_ build: Build) throws -> Machine {
        let machine = try Machine(family: build.model.family, variant: build.variant)
        for (id, data) in build.firmware.sorted(by: { $0.key < $1.key }) {
            try machine.supplyFirmware(id: id, data: data)
        }
        // Before boot, so an Amiga counts a drive with a disk in it.
        for (slot, data) in zip(build.model.mediaSlots, build.media) {
            try machine.load(slot: slot, data: data)
        }
        try machine.boot()
        return machine
    }

    private func read(_ url: URL) -> Data? {
        do {
            return try url.withSecurityScope { try Data(contentsOf: url) }
        } catch {
            report("\(url.lastPathComponent) could not be read", error)
            return nil
        }
    }

    private func checkLoop() {
        guard let loop else { return }
        if isLoading {
            checkTape(on: loop)
        }
        if let failure = loop.takeCommandFailures().first {
            report("The \(system) refused that", failure)
        }
        if let failure = loop.failure {
            stop()
            report("The \(system) stopped", failure)
            return
        }
        let now = Date()
        let frames = loop.framesRun
        let seconds = now.timeIntervalSince(lastSample.time)
        if seconds >= 1 {
            let rate = Double(frames - lastSample.frames) / seconds
            let audio = loop.audio.statistics
            statistics = String(
                format: "%.2f frames/s · %d underruns · %d samples dropped",
                rate, audio.underruns, audio.dropped)
            lastSample = (now, frames)
        }
    }

    /// Asks whether the tape is still loading. The Spectrum's deck stops at
    /// the end of a load. A C64 loader stops the motor between blocks, for
    /// as long as 12 seconds after the KERNAL's FOUND, so the C64's tape
    /// is busy until it has played to its end.
    private func checkTape(on loop: EmulatorLoop) {
        guard model == .c64 else {
            loop.send(.query("tape.playing") { [weak self] result in
                let playing = (try? result.get()) == Data("true".utf8)
                Task { @MainActor in self?.tapeAnswered(playing: playing) }
            })
            return
        }
        loop.send(.query("tape.pulse_index") { [weak self] index in
            loop.send(.query("tape.pulse_count") { count in
                let number = { (data: Data?) in data.flatMap { Int(String(decoding: $0, as: UTF8.self)) } }
                guard let index = number(try? index.get()), let count = number(try? count.get()) else { return }
                let loading = index + 1 < count
                Task { @MainActor in self?.tapeAnswered(playing: loading) }
            })
        })
    }

    private func tapeAnswered(playing: Bool) {
        guard isLoading, !playing else { return }
        isLoading = false
        tapePlaying = false
    }

    private var system: String { model?.system ?? "machine" }

    private func report(_ title: String, _ error: any Error) {
        alert = SessionAlert(title: title, message: String(describing: error))
    }
}

extension URL {
    /// Runs `body` with access to a file the person chose, where the
    /// platform requires it.
    func withSecurityScope<T>(_ body: () throws -> T) rethrows -> T {
        let scoped = startAccessingSecurityScopedResource()
        defer { if scoped { stopAccessingSecurityScopedResource() } }
        return try body()
    }
}
