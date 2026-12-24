import Emu198xKit
import SwiftUI

/// The Help window: how to start a game, and what the keys do.
struct HelpView: View {
    static let windowID = "help"

    var body: some View {
        Form {
            Section("Play a game") {
                Text("Drop a tape, a snapshot, a disk or a zip of one on the window or the Dock icon, or choose **File > Open**.")
                Text("A tape restarts the Spectrum, then loads by itself. That takes a few minutes, as it did in the 1980s. Don't press Space while it loads, because Space stops the tape.")
            }
            Section("Choose a Spectrum") {
                Text("**Machine > Model** restarts as any Spectrum from the 16K to the +3, or one of the machines based on it. The app remembers your choice.")
                Text("A tape runs on the model you chose, so for a 128K game choose the Spectrum 128K first. A snapshot or disk picks a model that can run it.")
                Text("The Timex, Pentagon and Scorpion models need their own ROMs, which aren't included. The app asks when you choose one.")
            }
            Section("The ROMs") {
                if SpectrumROMs.builtIn(.standard) != nil {
                    Text("The original ROMs of the Sinclair and Amstrad models are included. Amstrad have kindly given their permission for the redistribution of their copyrighted material but retain that copyright.")
                } else {
                    Text("Each Spectrum needs a copy of its original ROM, which isn't included. The app asks for it once and keeps a copy in the **.emu198x** folder in your home folder.")
                }
            }
            Section("Keyboard") {
                LabeledContent("Shift", value: "Caps Shift")
                LabeledContent("Control or Option", value: "Symbol Shift")
                LabeledContent("Return", value: "Enter")
                LabeledContent("Delete", value: "Delete (Caps Shift and 0)")
                LabeledContent("Arrow keys", value: "Cursor keys (Caps Shift and 5 to 8)")
                Text("Letters, numbers and Space are where you expect. For a game whose keys we know, **View > Show Controls** lists them.")
            }
            Section("Game controller") {
                LabeledContent("D-pad or left stick", value: "Kempston joystick")
                LabeledContent("A", value: "Fire")
                LabeledContent("B", value: "Space")
                Text("If a game asks which joystick you have, choose Kempston.")
            }
            Section("Load a tape yourself") {
                Text("1. Choose **File > Insert Tape**.")
                Text("2. Press J, which types LOAD. Then hold Control and press P twice, for the two quote marks.")
                Text("3. Press Return, then choose **Machine > Play Tape**.")
            }
            Section("Picture size") {
                Text("Pick a size from **Window Scale** in the View menu, or drag the edge of the window. **View > Integer Scale** keeps every pixel the same size, with a black border around the picture. Turn it off to fill the window.")
            }
            Section("Save your place") {
                Text("**File > Save State** keeps the whole machine as it is now. **File > Load State** goes back to it.")
            }
        }
        .formStyle(.grouped)
        .textSelection(.enabled)
        .frame(width: 520)
        .frame(minHeight: 360, idealHeight: 640)
    }
}

/// The licence notices of the libraries the app is built from.
struct AcknowledgementsView: View {
    static let windowID = "acknowledgements"

    /// `scripts/build-mac-app.sh` writes the file, so a build made in Xcode has none.
    static let text = Bundle.main.url(forResource: "Acknowledgements", withExtension: "txt")
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) }

    var body: some View {
        TextEditor(text: .constant(Self.text ?? ""))
            .font(.system(.caption, design: .monospaced))
            .frame(minWidth: 600, minHeight: 360)
    }
}

/// The Help menu.
struct HelpCommands: Commands {
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(replacing: .help) {
            Button("Emu198x Spectrum Help") { openWindow(id: HelpView.windowID) }
                .keyboardShortcut("?")
            Divider()
            Link("Emu198x Website", destination: URL(string: "https://emu198x.github.io/")!)
            Link("Report a Problem…", destination: URL(string: "https://github.com/emu198x/emu198x/issues")!)
            Divider()
            Button("Acknowledgements") { openWindow(id: AcknowledgementsView.windowID) }
                .disabled(AcknowledgementsView.text == nil)
        }
    }
}
