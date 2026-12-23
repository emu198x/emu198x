import Emu198xCore
import Foundation

/// Reads zips through the same code the desktop hosts use.
enum Archive {
    /// What a member could be, by its extension.
    enum Kind: String {
        case firmware, tape, snapshot, disk
    }

    struct Member {
        let name: String
        let data: Data
    }

    /// Every member of the zip at `url` that could be a `kind` of file, in
    /// name order.
    static func members(of url: URL, kind: Kind) throws -> [Member] {
        var members: [Member] = []
        while true {
            var name = Emu198xBuffer(data: nil, len: 0)
            var data = Emu198xBuffer(data: nil, len: 0)
            try check(emu198x_archive_member(
                url.path(percentEncoded: false), kind.rawValue, members.count, &name, &data))
            let member = Member(name: String(decoding: take(name), as: UTF8.self), data: take(data))
            if member.name.isEmpty { return members }
            members.append(member)
        }
    }
}
