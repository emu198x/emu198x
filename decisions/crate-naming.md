# Decision: Crate Naming Convention

## Convention

| Category | Pattern | Example |
|----------|---------|---------|
| Chips | `{manufacturer}-{chipname}[-variant]` | `mos-6502`, `commodore-agnus-ocs` |
| Buses and board protocols | `{manufacturer}-[{system}-]{name}` | `atari-sio`, `commodore-amiga-autoconfig` |
| Bus interfaces (traits only) | `bus-{manufacturer}-{system}` | `bus-sinclair-zx-spectrum` |
| Machine libraries | `machine-{manufacturer}-{system}` | `machine-commodore-amiga` |
| Runtime libraries | `runtime-{manufacturer}-{system}` | `runtime-sinclair-zx-spectrum` |
| Runner packages | `emu-{manufacturer}-{system}` | `emu-sinclair-zx-spectrum` |
| Formats | `format-{manufacturer}-{system}-{format}` | `format-sinclair-zx-spectrum-tap` |
| Peripherals | `peripheral-[{maker}-][{manufacturer}-{system}-]{peripheral}` | `peripheral-commodore-amiga-floppy`, `peripheral-kempston-sinclair-zx-spectrum-joystick`, `peripheral-ultimate-uci-net` |
| Multi-vendor standards | No manufacturer prefix | MSX crates |
| System-family common code | `{system}-common` | `common-sinclair-zx-spectrum` |
| Cross-project shell | `emu198x-{role}` | `emu198x-shell` |

## Amendment 2026-11-02: family crates publish under the same rule

**A system family's library crates publish with `emu198x-` in front of
their name, and their category word kept**, as § Amendment 2026-08-26 below
already requires of every published crate. Steve confirmed this on
2026-11-02, when families started moving to their own repositories
([`workspace-shape.md`](workspace-shape.md), § Amendment 2026-11-02):

| On disk | On crates.io |
|---|---|
| `common-coleco-colecovision` | `emu198x-common-coleco-colecovision` |
| `machine-coleco-colecovision-ntsc` | `emu198x-machine-coleco-colecovision-ntsc` |
| `runtime-coleco-colecovision` | `emu198x-runtime-coleco-colecovision` |

This settles the question § "What is published, and why only these" left
open: a permanent name for a `common-` crate. It's the same category-first
shape the peripherals took (`emu198x-peripheral-commodore-amiga-floppy`).
The other shape, system first (`emu198x-coleco-colecovision-runtime`), was
considered and not taken: it would make family crates the one category that
doesn't lead with its category. All 189 family crates fit crates.io's
64-character limit this way; the longest is 49.

A family's emulator binary isn't published to crates.io; it stays in this
repository's suite release for now (`workspace-shape.md`, same amendment).

## Amendment 2026-08-26: published crates carry the `emu198x-` prefix

**The table above governs crates that stay in this workspace. A crate that is
published takes `emu198x-` in front of whatever that table gives it.**

`mos-sid-6581` on disk becomes `emu198x-mos-sid-6581` on crates.io. The prefix
is added and nothing is dropped, so the category word survives:
`format-commodore-c64-d64` would publish as
`emu198x-format-commodore-c64-d64`, not `emu198x-commodore-c64-d64` —
this repo sorts crates by category, and dropping the word would collide a
format crate with a machine crate for the same system.

This implements the 198x family's decision *Published crates carry their org as a prefix* (private)
at the moment it starts to bind. A registry entry has no folder to sit in, so
the name is the only place provenance can live; on disk the path already says
it. That is why the rule applies at publication and not before, and why the
other ~214 crates here keep their unprefixed names.

### What is published, and why only these

> **Scope superseded 2026-10-25.** This section records why the first six
> were chosen. Since the 2026-10-25 amendments to
> [`workspace-shape.md`](workspace-shape.md), every CPU, chip, bus, board
> protocol and peripheral publishes, once it no longer depends on family glue
> or a format layout; `scripts/extract-repos.toml` lists them. The naming
> rules for the categories that brought in are in
> § Amendment 2026-10-26 below.

Six leaf crates, renamed and published 2026-08-26:

| Crate | Why |
|---|---|
| `emu198x-mos-6502` | `.sid` playback needs a 6502 — the tune *is* a program |
| `emu198x-mos-sid-6581` | the chip that program drives |
| `emu198x-zilog-z80` | the same shape for `.ay` |
| `emu198x-gi-ay-3-8910` | the chip that program drives |
| `emu198x-ricoh-apu-2a03` | NSF, the same shape again |
| `emu198x-commodore-paula-8364` | Amiga audio |

All six are true leaves — one dependency each, `serde`, and none of it
internal — so publishing them drags nothing else onto the registry. That was
the selection criterion, not importance:
[emu198x#1214](https://github.com/emu198x/emu198x/issues/1214) needs Play198x
to consume a chip and a CPU, and these are the pairs that reach it without
committing a permanent name for any `common-`, `format-` or `peripheral-`
crate.

Publishing the remaining 56 chip crates would drag in 9 of those, one of
which was `format-commodore-amiga-adf` — and the family already publishes
`format198x-commodore-amiga-adf`. Two ADF crates from one family, on a
registry that never releases a name, was a decision nobody had taken, and it
was the gate on widening this scope.

**That gate is closed.** Emu198x's crate was deleted on 2026-08-27 and its
five consumers moved to the published one. The name is never claimed, so the
question of two ADF crates does not arise. Widening the publishing scope is
now a question about the other 8 crates it would drag in, and about the
`emu198x-format-*` names they would claim — not about ADF.

### Independently versioned

These six drop `version.workspace = true` and carry their own versions,
starting at the `0.6.0` they already had. A published crate's version tells
consumers when *it* changed; tying it to the suite would bump all six on
every Emu198x release whether or not a line moved. This follows
`format198x-commodore-amiga-adf`, whose manifest makes the same argument.

It also means the package-release machinery removed from
`maintain-release.yml` — release-plz, which reasons in packages against this
repo's one-suite-one-version tag — is not reintroduced by this change.
Publishing these six is a `cargo publish` per crate, not a release model.

Since 2026-08-28, `.github/workflows/publish-crates.yml` performs those
publishes through crates.io Trusted Publishing. It discovers the publishable
workspace members positively from Cargo metadata, dependency-orders them,
packages all six on a dry run, and on an approved real run skips versions the
registry already has before invoking `cargo publish`. The workflow has OIDC
permission and receives a short-lived token; no crates.io credential is stored
in GitHub or required on a developer machine. This remains deliberately
separate from the suite tag and changelog workflow above.

### Drift triggers

- **"Rename the rest to match"** — no. The prefix binds at publication.
  Renaming an unpublished crate buys nothing and breaks in-repo paths.
- **"Add a `[lib] name` alias so `use mos_6502::` keeps working"** — no.
  Format198x renamed all the way through and its consumers import
  `format198x_commodore_amiga_adf`; an alias would hide the real name from
  exactly the reader the rename is for.
- **"Publish a chip crate that has internal dependencies"** — not without
  deciding what happens to those dependencies' names first. The ADF half of
  that question is settled; the rest is not. *(Settled 2026-10-25: a
  dependency is either published itself, under this record's names, or
  untangled out of the crate first — see
  [`workspace-shape.md`](workspace-shape.md).)*

## Amendment 2026-10-26: buses, board protocols, bus interfaces and multi-system peripherals

The 2026-10-25 amendments to [`workspace-shape.md`](workspace-shape.md) gave
buses, board protocols and peripherals repositories of their own, so that
anyone can assemble the pieces into an emulator of their own. The table above
had no row for the first two, and its peripheral row assumed every device
belongs to one system. These rules close those gaps. All of them sit under
the 2026-08-26 amendment: a published crate takes `emu198x-` in front, and
nothing is dropped.

**Buses and board protocols are named like chips: `{manufacturer}-[{system}-]{name}`.**
A crate that *implements* a bus or a board-level protocol — Atari's SIO
command framing and the drives on it, the Amiga's Zorro II autoconfig
handshake — models hardware behaviour the way a chip crate does, so it takes
the chip pattern. The manufacturer is whoever defined the protocol. Add the
system when the manufacturer alone would not say which machine's protocol it
is: Atari defined SIO for one line of machines, so `atari-sio`; Commodore
defined many buses, so `commodore-amiga-autoconfig`. A bus several
manufacturers defined together takes no manufacturer, as the multi-vendor
row already says for MSX.

**Bus interfaces are named for the connection: `bus-{manufacturer}-{system}`.**
Some crates model nothing. They hold only the traits and types that chips
and peripherals are wired through — the Spectrum's `Ula`, `MemoryBus` and
`Peripheral` traits are the first case — so that a ULA or an interface can
be published without its family's glue. Such a crate takes the `bus-`
category word, so it can never be mistaken for a device model, and it names
the system whose wiring it describes. It holds no implementation beyond
trait defaults: shared implementation (the Spectrum's ULA timing engine,
say) lives with a chip or in a chip-named crate of its own.

**A peripheral names its maker, then its system in full.**
The system is written exactly as every other category writes it, with its
own manufacturer: `sinclair-zx-spectrum`, as in
`machine-sinclair-zx-spectrum` and `format-sinclair-zx-spectrum-tap`. That
is the string a stranger searches for. The device's maker goes in front
when it is not the system's manufacturer, and is not repeated when it is:

| Device | Crate |
|---|---|
| Commodore's floppy drive for the Amiga | `peripheral-commodore-amiga-floppy` |
| Sinclair's Interface 1 | `peripheral-sinclair-zx-spectrum-interface1` |
| Kempston's joystick interface | `peripheral-kempston-sinclair-zx-spectrum-joystick` |
| Romantic Robot's Multiface | `peripheral-romantic-robot-sinclair-zx-spectrum-multiface` |
| DivMMC, several makers | `peripheral-sinclair-zx-spectrum-divmmc` |

A device several makers built to one design takes no maker word, as the
multi-vendor row says for MSX.

**When the name will not fit, the maker goes.** crates.io limits a crate
name to 64 characters, `emu198x-` included. When maker, system and device
together pass that, the maker word is dropped and the system and device
stay, because they are what a stranger searches for. The maker is credited
in the crate's README and description instead. Technology Research's Beta
128 interface is the case that set this: in full it would be
`emu198x-peripheral-technology-research-sinclair-zx-spectrum-beta-disk`,
69 characters, so it is `peripheral-sinclair-zx-spectrum-beta-disk`.
Romantic Robot's Multiface is exactly 64 and keeps its maker. The limit is
the registry's, so it is checked in CI (`scripts/test_extract_repo.py`)
rather than left to the first publish.

**A peripheral names its system only if it has one.** When one
implementation serves several systems without branching on which is asking
— the test the 2026-08-14 amendment uses for shared format parsing — the
system part is dropped: `peripheral-ultimate-uci-net` serves every machine
the Ultimate cartridges plug into. A peripheral that does branch on its
host is two crates, as TAP is two formats.

### Drift triggers

- **"Put the shared ULA engine in the bus crate, it's only used by ULAs
  anyway"** — no. A `bus-` crate holds the wiring, not a device. The moment
  it carries behaviour, a reader can no longer tell from the name what they
  are depending on.
- **"Drop the system part, this peripheral might work elsewhere one day"** —
  no. The system part goes only when one implementation already serves
  several systems.
- **"The name is over 64, so abbreviate the maker (`tr-`) or shorten the
  system"** — no. Drop the maker word whole; an abbreviation is a name only
  insiders can read, and a shortened system breaks the family's one search
  string.
- **"Shorten the system to `zx-spectrum`, the maker is already in the
  name"** — no. The maker in a peripheral's name is the device's; the
  system keeps its own manufacturer, as it does in every other category.
- **"Name the bus crate after the connector (`edge-connector`, `expansion`)"**
  — no. Connectors differ between models of one system; the system name is
  what a stranger searches for.

## Format naming: always namespace by system

Every format crate includes the full system name, even when the format is currently unique to one system. Reasons:

- **TAP** exists for both Spectrum and C64 — completely different formats, same extension
- **DSK/EDSK** is shared between Spectrum +3 and Amstrad CPC — separate crates, each implements its system's quirks
- **TZX/CDT** are the same underlying format — but we still namespace (`format-sinclair-zx-spectrum-tzx`, `format-amstrad-cpc-cdt`) because each crate may need system-specific interpretation

The current `format-tap` and `format-tzx` need renaming to `format-sinclair-zx-spectrum-tap` and `format-sinclair-zx-spectrum-tzx` before Phase 2 (C64).

### Amendment 2026-08-14: parsing may be shared beneath the namespaced crates

**The namespaced crates stay. What moves is what sits under them.**

When a format genuinely is one format across systems, the *byte-level block
parsing* may live in an unnamespaced crate that the per-system crates depend
on. The per-system crate remains the public entry point and owns the
interpretation.

This came up building the Amstrad CPC's tape support. CDT is TZX — not a
lookalike with the same extension, the same format — and the Spectrum's
parser is 987 lines of block decoding with nothing Spectrum-specific in it.
Duplicating that into `format-amstrad-cpc-cdt` would put two copies of the
same block table in the tree and let them drift, which is what
[RULES.md](../RULES.md) rule 30 exists to prevent.

The original reasoning — "each crate may need system-specific interpretation"
— was right, and the CPC proves it rather than contradicting it. CDT pulse
lengths are expressed in the Spectrum's 3.5 MHz T-states, so the CPC scales
them by 40/35 to its own 4 MHz clock (Caprice32's `CYCLE_SCALE`). That scale
is exactly the "system-specific interpretation" the decision anticipated. It
is also about ten lines, sitting on top of a parser that is identical for both.

So the split is:

| Layer | Crate | Holds |
|---|---|---|
| Block parsing | `format-tzx` | The format's block table. No system knowledge. |
| Interpretation | `format-sinclair-zx-spectrum-tzx`, `format-amstrad-cpc-cdt` | Clock scaling, system quirks, the public API each machine uses. |

*(2026-12-10: `format-sinclair-zx-spectrum-tzx` is now the `tzx` module behind the `tzx` feature of `common-sinclair-zx-spectrum`, per [workspace-shape.md](workspace-shape.md) § Amendment 2026-12-01.)*

**This does not reinstate the pre-Phase-2 naming.** `format-tap` and
`format-tzx` were renamed because *TAP* means two unrelated formats on
Spectrum and C64, and an unnamespaced `format-tap` was a genuine ambiguity.
A shared crate is admissible only where the format really is one format; the
test is whether a single parser can serve both systems without conditionals
on which system is asking. TAP fails that test and must stay two crates. TZX
passes it.

**Drift trigger.** If a shared parsing crate starts growing
`if system == …` branches, the sharing was wrong. Split it and take the
duplication.

## Runtime libraries

Sit *above* the per-machine crates and *below* the runner bin. Hold the system-family `Machine` enum that wraps every variant, the snapshot loader, the audio mixer, the file router, and any other code that's shared across all variants of one system family but is not consumed by individual machine implementations.

Why this is its own category, separate from `{system}-common`: there's a layering constraint. `{system}-common` (e.g. `common-sinclair-zx-spectrum`) holds the chip-level primitives (`MemoryBus`, `Ula` trait, `BeeperAudio`, `FrameTiming`) and is *depended on* by every `machine-*` crate. A `Machine` enum that wraps every machine variant has to depend on every `machine-*` crate, which means it can't live in `common-sinclair-zx-spectrum` without creating a dependency cycle. The runtime layer is the natural home for this code.

Examples of what belongs here:

- The `Machine` enum and its `Model` enum (the user-facing variant identifier)
- Snapshot loaders (`.z80`, `.sna`) that route to the right machine variant
- File loaders (`.tap`, `.tzx`, `.trd`, `.dsk`, `.zip`) that route by extension
- Audio mixing math that combines beeper + AY into one stream (without any frontend audio output dependency)
- Anything that wraps multiple machine variants behind a uniform interface

Examples of what does *not* belong here:

- Anything SDL/GTK/SwiftUI specific — frontends are bins, not runtime libraries
- The `System` trait itself — that's cross-system (`emu198x-shell`)
- Per-machine details — those stay in their own `machine-*` crate

The runtime layer is per-system-family. Each family gets its own runtime crate: `runtime-sinclair-zx-spectrum`, `runtime-commodore-c64`, `runtime-nintendo-nes`, `runtime-commodore-amiga`. Each implements the cross-system `System` trait from `emu198x-shell`.

## Cross-project shell crates

The `emu198x-{role}` pattern is a new category for infrastructure that sits *above* any single system family. It exists because the [product roadmap](product-roadmap.md) commits to shared shell infrastructure (`System` trait, capture pipeline, MCP server, save state framework, launcher) that every system links against. That code isn't "common to Spectrum" — it's common to the whole project — so the `{system}-common` pattern doesn't fit.

Examples of what belongs here:

- `emu198x-shell` — the `System` trait, headless runner, capture pipeline, save state framework, speed control and audio time-stretching
- `emu198x-mcp` — MCP server exposing the `System` trait as agent-callable tools. Separate crate so agents can import the MCP surface without pulling in the capture-pipeline DSP dependencies.
- `emu198x-launcher` — unified system picker (future, for the post-October unified launcher)

Code that is specific to one system family still goes in `{system}-common` (e.g. `common-sinclair-zx-spectrum` for Spectrum-family Machine enum, snapshot loader, audio mixer).

## Why

Consistent naming makes the crate list self-documenting. The manufacturer prefix disambiguates chips with similar names (Motorola 6809 vs Hitachi 6309) and groups related crates in sorted listings.

## Drift triggers

Naming is where conventions decay first. If I'm about to propose or create any of these, stop and re-read the convention table above.

**Bad names to reject:**

- Short / unprefixed names: `emu-spectrum`, `emu-c64`, `chip-z80`, `chip-6502`, `core`, `utils`
- Un-namespaced formats as a *system's entry point*: `format-tap`, `format-dsk`,
  `format-sna` — the crate a machine depends on must include the full system
  name even if the format is currently unique to one system. The 2026-08-14
  amendment permits an unnamespaced crate **beneath** those, holding block
  parsing only, and only where one parser serves every system without
  branching on which is asking. `format-tzx` is such a crate. A machine
  reaching past its own format crate to depend on the shared one directly is
  the drift to catch.
- Ambiguous chip names missing the manufacturer prefix
- Generic dumping grounds: `shared`, `helpers`, `misc`, `util`
- `common` without a system prefix (should be `common-sinclair-zx-spectrum`, etc.)
- Cross-project infrastructure named `common-*` (should be `emu198x-*`)

**Phrases that signal drift:**

- "Let's just call it the short name, it's clearer"
- "We don't need the system prefix since it's only used by Spectrum right now"
- "`common` is fine, we'll rename it later when we add another system"
- "A `utils` crate would be convenient"
- "No manufacturer prefix, everyone knows what 6502 means"
- "Let me put this in `emu198x-shell` since it's kind of shared" (no — `emu198x-*` is for cross-project infrastructure, not Spectrum-specific code)

**Why this matters:** `format-tap` and `format-tzx` were both once unnamespaced and were renamed before Phase 2 (C64). TAP exists on both Spectrum and C64 as completely different formats, so that rename was correcting a real ambiguity and still stands. If I'm suggesting a short name "for convenience," I'm proposing to repeat a known mistake that already has a cleanup task on the roadmap.

The 2026-08-14 amendment is not a licence to undo it. It permits exactly one
thing: a shared *parsing* crate under the namespaced ones, where a single
parser serves every system without conditionals. "For convenience" is not
that test, and TAP still fails it.
