import Emu198xKit
import SwiftUI

struct ContentView: View {
    @Bindable var opener: GameOpener
    @Bindable var session: MachineSession
    @State private var isDropTarget = false

    init(opener: GameOpener) {
        self.opener = opener
        session = opener.session
    }

    var body: some View {
        VStack(spacing: 0) {
            if let loop = session.loop {
                ScreenView(loop: loop, pixelAspect: session.pixelAspect,
                           integerScale: session.integerScale, session: session,
                           windowScale: opener.windowScale)
                if let notice = opener.notice {
                    NoticeBar(text: notice) { opener.notice = nil }
                }
                if opener.showsControls, let guide = opener.guide {
                    ControlsBar(guide: guide, isLoading: session.isLoading) { opener.showsControls = false }
                }
                if session.showsStatistics {
                    StatisticsBar(session: session)
                }
            } else {
                ROMPrompt(
                    model: opener.model, problem: opener.romProblem,
                    waiting: opener.waiting.map { GameGuide(for: $0.contents).title },
                    choose: { opener.open(FilePanel.choose(several: true)) },
                    goBack: opener.canGoBack ? { opener.goBack() } : nil)
            }
        }
        .frame(minWidth: 352, minHeight: 296)
        .background(.black)
        .overlay {
            if isDropTarget {
                RoundedRectangle(cornerRadius: 8).strokeBorder(.tint, lineWidth: 4).padding(4)
            }
        }
        .dropDestination(for: URL.self) { urls, _ in
            let files = urls.filter(\.isFileURL)
            // After the drop returns, so an alert does not hold up Finder.
            Task { opener.open(files) }
            return !files.isEmpty
        } isTargeted: {
            isDropTarget = $0
        }
        // A double-click in Finder, or a drop on the Dock icon.
        .onOpenURL { opener.open([$0]) }
        .task { opener.startIfReady() }
        .alert(item: $session.alert) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
    }
}

/// The first screen, until the app has the ROM.
private struct ROMPrompt: View {
    let model: SpectrumModel
    let problem: SpectrumFile.Problem?
    let waiting: String?
    let choose: () -> Void
    /// Returns to the 48K, whose ROM is here.
    let goBack: (() -> Void)?

    var body: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApplication.shared.applicationIconImage)
                .resizable()
                .frame(width: 96, height: 96)
                .accessibilityHidden(true)
            Text("Drop your \(model.name) ROM here")
                .font(.title2)
            if let problem {
                VStack(spacing: 4) {
                    Text(problem.title).bold()
                    Text(problem.description)
                }
                .foregroundStyle(.yellow)
            } else {
                Text("The \(model.name) needs a copy of its original ROM, which isn't included. You only have to do this once, and the file can have any name.")
            }
            if let waiting {
                Text("\(waiting) will start when the ROM is here.")
            }
            Button("Choose a File…", action: choose)
            if let goBack {
                Button("Use the Spectrum 48K", action: goBack)
            }
        }
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: 420)
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .environment(\.colorScheme, .dark)
    }
}

/// Something the app did or needs done, under the picture.
private struct NoticeBar: View {
    let text: String
    let close: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(text)
            Spacer(minLength: 0)
            Button("Hide", systemImage: "xmark", action: close)
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .focusable(false)
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Color(white: 0.22))
        .environment(\.colorScheme, .dark)
    }
}

/// The game's keys, under the picture so they never cover it.
private struct ControlsBar: View {
    let guide: GameGuide
    let isLoading: Bool
    let close: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 14) {
            Text(guide.title).bold()
            if isLoading {
                Text("Loading from tape, which can take a few minutes. Leave the keyboard alone until it starts: Space stops the tape.")
            } else if guide.controls.isEmpty {
                Text("Look for its keys on the title screen. Shift is Caps Shift, and Control or Option is Symbol Shift.")
            }
            if !isLoading {
                ForEach(guide.controls) { control in
                    Text("\(Text(control.key).bold()): \(control.action)")
                }
            }
            Spacer(minLength: 0)
            Button("Hide Controls", systemImage: "xmark", action: close)
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .focusable(false)
                .help("Hide Controls")
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Color(white: 0.15))
        .environment(\.colorScheme, .dark)
    }
}

private struct StatisticsBar: View {
    let session: MachineSession

    var body: some View {
        Text(session.statistics)
            .font(.caption.monospacedDigit())
            .padding(4)
            .frame(maxWidth: .infinity)
            .background(.black)
            .foregroundStyle(.white)
    }
}
