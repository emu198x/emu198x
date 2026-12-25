import AppKit
import Emu198xKit
import SwiftUI
import UniformTypeIdentifiers

@main
struct Emu198xSpectrumApp: App {
    @State private var opener = GameOpener()

    var body: some Scene {
        Window("Emu198x | Spectrum", id: "spectrum") {
            ContentView(opener: opener)
        }
        // The first window shows a Spectrum's picture at 2×, under a title
        // bar of 32 points.
        .defaultSize(width: 743, height: 624)
        .commands {
            SpectrumCommands(opener: opener, session: opener.session)
            HelpCommands()
        }

        Window("Emu198x Spectrum Help", id: HelpView.windowID) {
            HelpView()
        }
        .defaultSize(width: 520, height: 640)
        .windowResizability(.contentSize)
        // The Help menu opens it, so the Window menu needs no second item.
        .commandsRemoved()

        Window("Acknowledgements", id: AcknowledgementsView.windowID) {
            AcknowledgementsView()
        }
        .defaultSize(width: 640, height: 640)
        .commandsRemoved()
    }
}

/// The menus. Each item calls the same session method its shortcut does.
struct SpectrumCommands: Commands {
    @Bindable var opener: GameOpener
    let session: MachineSession
    /// The shared catalogue's words for a window scale.
    private static let scaleLabel =
        (try? CommandCatalogue.load().first { $0.id == "view.scale" }?.label) ?? "Window Scale {}×"

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("Open…") { opener.open(FilePanel.choose(several: true)) }
                .keyboardShortcut("o")
            Button("Insert Tape…") {
                for url in FilePanel.choose(SpectrumProgram.tapeExtensions + ["zip"]) { opener.insertTape(url) }
            }
            .disabled(session.loop == nil)
        }
        CommandGroup(replacing: .saveItem) {
            Button("Save State…") {
                let panel = NSSavePanel()
                panel.nameFieldStringValue = "Spectrum.state"
                if panel.runModal() == .OK, let url = panel.url { session.saveState(to: url) }
            }
            .keyboardShortcut("s")
            .disabled(session.loop == nil)
            Button("Load State…") {
                for url in FilePanel.choose([SpectrumProgram.stateExtension]) { session.loadState(from: url) }
            }
            .keyboardShortcut("o", modifiers: [.command, .shift])
            .disabled(session.loop == nil)
        }
        CommandMenu("Machine") {
            Menu("Model") {
                ForEach(SpectrumModel.menu, id: \.self) { group in
                    ForEach(group) { modelItem($0) }
                    Divider()
                }
                Menu("16K Boards") { ForEach(SpectrumModel.boards16K) { modelItem($0) } }
                Menu("48K Boards") { ForEach(SpectrumModel.boards48K) { modelItem($0) } }
            }
            Divider()
            Button(session.isPaused ? "Resume" : "Pause") { session.togglePause() }
                .keyboardShortcut("p")
                .disabled(session.loop == nil)
            Button("Restart") { session.restart() }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(session.loop == nil)
            Divider()
            Button(session.tapePlaying ? "Stop Tape" : "Play Tape") {
                session.setTapePlaying(!session.tapePlaying)
            }
            .keyboardShortcut("t")
            .disabled(session.loop == nil)
        }
        CommandGroup(after: .toolbar) {
            Toggle("Show Controls", isOn: $opener.showsControls)
                .disabled(opener.guide == nil)
            Toggle("Show Statistics", isOn: Binding(
                get: { session.showsStatistics }, set: { session.showsStatistics = $0 }))
                .keyboardShortcut("i")
            Toggle("Integer Scale", isOn: Binding(
                get: { session.integerScale }, set: { session.integerScale = $0 }))
            Divider()
            ForEach(PictureFit.windowScales, id: \.self) { scale in
                Toggle(Self.scaleLabel.replacing("{}", with: "\(scale)"), isOn: Binding(
                    get: { opener.windowScale.current == scale },
                    set: { _ in opener.windowScale.set(scale) }))
                    .disabled(session.loop == nil || !opener.windowScale.available.contains(scale))
            }
            Divider()
        }
    }

    private func modelItem(_ model: SpectrumModel) -> some View {
        Toggle(model.name, isOn: Binding(
            get: { opener.model == model }, set: { _ in opener.choose(model) }))
    }
}

/// The open panel, for one file, or for a model's ROMs together.
@MainActor
enum FilePanel {
    /// The chosen file, or nothing if the person cancelled. With no
    /// extensions any file can be chosen, as a ROM can have any name.
    static func choose(_ extensions: [String] = [], several: Bool = false) -> [URL] {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = several
        panel.allowedContentTypes = extensions.compactMap { UTType(filenameExtension: $0) }
        return panel.runModal() == .OK ? panel.urls : []
    }
}
