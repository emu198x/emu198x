import CryptoKit
import Foundation

/// How to play a program: its keys where we know them.
public struct GameGuide: Sendable, Equatable {
    public struct Control: Sendable, Equatable, Identifiable {
        public let key: String
        public let action: String
        public var id: String { key }
    }

    public let title: String
    /// Empty for a program we have no list for.
    public let controls: [Control]

    public init(for program: SpectrumProgram) {
        let digest = Insecure.SHA1.hash(data: program.data).map { String(format: "%02x", $0) }.joined()
        if let known = Self.known[digest] {
            self = known
        } else {
            title = program.title
            controls = []
        }
    }

    private init(title: String, controls: [Control]) {
        self.title = title
        self.controls = controls
    }

    /// Our own games, by the SHA-1 of the published tape.
    private static let known: [String: GameGuide] = [
        // Meteor Storm, the finished game (units 35 and 36 of its course).
        "6c415c0e04cd59b8b9eaa78113adea398ce50174": GameGuide(title: "Meteor Storm", controls: [
            Control(key: "Space", action: "launch, and hold to boost"),
            Control(key: "O", action: "left"),
            Control(key: "P", action: "right"),
        ]),
    ]
}
