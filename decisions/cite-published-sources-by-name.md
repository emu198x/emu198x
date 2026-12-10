---
title: Cite published sources by name, never a path into the private library
date: 2026-12-10
status: binding
scope: documentation / provenance
supersedes: reference-library-citations-are-private.md
---

# Cite published sources by name, never a path into the private library

## Decision

A hardware fact in this repository cites its **published source by name**:
title, publisher or author, year, and page or section.

**No public file cites a path into the private reference library.** That covers
`reference/by-system/...`, `reference/by-topic/...`, `syntheses/...`, a bare
note filename such as `tia-reference.md:316`, and line numbers into any of
them. It applies to source comments, test headers, READMEs, plans and decision
records alike.

Where a fact rests on the project's own work, say so in words:

- **our measurement or observation:** "the project's own measurements
  (unpublished)";
- **a distilled note whose published source is not known:** "the project's
  reference notes (unpublished)".

Never cite another emulator's code as the source of a hardware fact. Naming one
as precedent, or as the thing a test compares against, is fine.

## Why

The decision of 24 August 2026 kept the paths and stopped them being links. It
reasoned that a path still records where a fact came from. That is true for me
and for nobody else: a reader cannot open the library, so the path traces
nothing for them and names no document they could go and find.

A published name does both jobs. It records provenance, and it lets a reader
seek out the same document. It also survives the library being reorganised,
which a path does not: by December many cited line numbers no longer matched
the notes they pointed into.

Naming the published source also stops a citation resting on our own notes.
The private library holds distilled notes and multi-source syntheses as well as
the documents themselves, and those notes are not reliable enough to be an
authority: replacing the paths turned up several that state facts without
saying where they came from, and others that had been wrong and since
corrected. A path could point at such a note and look like a source. A named
document cannot hide that; the fact either appears in it or does not.

So "the project's reference notes (unpublished)" is not a citation. It marks a
fact whose published source has not been found, and it should be replaced when
one is.

The first outside contribution arrived on 10 December 2026. A contributor
cannot cite a library they cannot see, so the old convention could only ever be
followed by me.

## What this does not change

- **The library stays private**, for the reason the earlier decision gives.
- **Facts remain freely reusable.**
- **Restricted-provenance sources** keep their stricter rule: title and date
  only, and nothing that routes a reader to a copy. See
  `decisions/citing-restricted-provenance-sources.md` in the umbrella
  repository. Naming by title is what that rule already asks for.
- **A path that code reads** is not a citation. A tool's default input path or
  a hash-pinned evidence record stays as it is.

## Consequences

- The existing paths in this repository were replaced on 10 December 2026.
  Years and titles came from the library's source records, not from each
  document, and no fact was re-checked against the source now named for it.
- The chip repositories, `emu198x/docs`, the extraction template and the
  contributor guide carry the same rule.
- Several private notes turned out to state facts without saying where they
  came from. Those citations read "the project's reference notes
  (unpublished)" until the source is found.
