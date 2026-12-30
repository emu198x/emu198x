// Addresses and bytes from the pinned Asm198x output. See README.md.
const sectionBase = 0x8000;
const entry = 0x82b7;
const shipX = 0x8b6a;
const hull = 0x8b6b;
const objects = 0x8ba9;
const skip = 0x8312;
const contact = 0x82f0;
const sourceFile = 'meteor-storm.asm';
const sourceLines = new Map([
  [379, [695, 1]], // ld a,c
  [381, [696, 2]], // cp 154
  [382, [698, 3]], // jp c,advance_meteors_skip
  [383, [701, 2]], // cp 172
  [410, [752, 1]], // xor a
  [411, [753, 3]], // ld (hull),a
  [427, [786, 3]], // ld a,(ix+2)
]);
const addressOf = line => sectionBase + sourceLines.get(line)[0];

const lineRecord = (file, line, offset, length) =>
  ({ t: 'line', file, line, section: 0, offset, length });
function sidecar(lines) {
  const sources = [...new Set(lines.map(line => line.file))];
  return [
    { t: 'header', format: 'debug198x', format_version: '0.1', tool: 'asm198x',
      tool_version: '0.0.99', cpu: 'z80', dialect: 'pasmonext', sources },
    { t: 'section', id: 0, name: 'main', base: sectionBase },
    ...lines,
  ].map(record => JSON.stringify(record)).join('\n');
}
const collisionSidecar = sidecar([...sourceLines].map(
  ([line, [offset, length]]) => lineRecord(sourceFile, line, offset, length),
));
const offsetInSnapshot = address => 27 + address - 0x4000;
const imageFrom = snapshot => snapshot.slice(offsetInSnapshot(sectionBase), offsetInSnapshot(skip + 3));

export function collisionSnapshot(meteorY) {
  const headerSize = 27;
  const stack = 0xfffc;
  const snapshot = new Uint8Array(headerSize + 0xc000);
  const header = new DataView(snapshot.buffer, 0, headerSize);
  const ram = snapshot.subarray(headerSize);
  const put = (address, ...bytes) => ram.set(bytes, address - 0x4000);
  header.setUint16(13, meteorY, true); // BC: game's C already holds the updated Y.
  header.setUint16(17, objects, true); // IX: the current meteor record.
  header.setUint16(23, stack, true);
  header.setUint8(25, 1); // Interrupt mode 1, with interrupts disabled.
  put(stack, entry & 0xff, entry >> 8); // A 48K SNA stores PC on the stack.
  put(entry, 0x79, 0xfe, 0x9a, 0xda, 0x12, 0x83, 0xfe, 0xac, 0xd2, 0x12, 0x83,
    0x3a, 0x6a, 0x8b, 0x4f, 0xdd, 0x7e, 0x00, 0x91, 0x30, 0x02, 0xed, 0x44,
    0xfe, 0x10, 0xd2, 0x12, 0x83, 0xdd, 0x7e, 0x02, 0xfe, 0x02, 0x20, 0x16);
  put(contact, 0xaf, 0x32, 0x6b, 0x8b);
  put(skip, 0xdd, 0x7e, 0x02);
  put(shipX, 100, 1); // Ship X and intact hull.
  put(objects, 112, meteorY, 1); // Meteor X, Y and kind (1 is a meteor).
  return snapshot;
}

function equal(actual, expected, description) {
  if (actual !== expected) {
    throw new Error(`${description}: expected ${expected}, got ${actual}`);
  }
}

export function checkCollision(Spectrum) {
  const observations = [];
  for (const { y, miss } of [{ y: 153, miss: true }, { y: 154, miss: false }]) {
    const machine = Spectrum.createHeadless(new Uint8Array(0x4000));
    try {
      const snapshot = collisionSnapshot(y);
      machine.loadSnapshot(snapshot, 'sna');
      machine.loadDebugInfo(collisionSidecar, sectionBase, imageFrom(snapshot));
      const pc = () => JSON.parse(machine.query('cpu.instruction_pc'));
      const debug = () => JSON.parse(machine.debugState());
      const read = address => machine.readMemory(address, 1)[0];
      const compare = addressOf(381);
      equal(machine.debugRunToLine(sourceFile, 381), true, 'Reached the comparison on line 381');
      const breakpoint = JSON.parse(machine.debugSource());
      equal(breakpoint.status, 'mapped', 'Source status at the breakpoint');
      equal(breakpoint.source.file, sourceFile, 'Breakpoint source file');
      equal(breakpoint.source.line, 381, 'Breakpoint source line');
      equal(machine.debugRunToLine(sourceFile, 381), true, 'Already at the breakpoint');
      equal(pc(), 0x82b8, 'Breakpoint instruction PC');
      const before = debug();
      equal(before.cpu.pc, '$82B8', 'Breakpoint register PC');
      equal(parseInt(before.cpu.a.slice(1), 16), y, 'Y in the accumulator');
      equal(before.instruction.bytes.join(','), '254,154', 'CP 154 bytes');
      equal(read(shipX), 100, 'Ship X');
      equal(read(objects), 112, 'Meteor X');
      equal(read(objects + 1), y, 'Meteor Y');

      machine.debugStep();
      equal(pc(), addressOf(382), 'PC on the conditional jump on line 382');
      const { c, z } = debug().cpu.flags;
      equal(c, miss, 'Carry after CP 154');
      equal(z, !miss, 'Zero after CP 154');
      const stepped = JSON.parse(machine.debugStepSource());
      equal(stepped.status, 'stepped', 'Source step completed');
      equal(stepped.source.line, miss ? 427 : 383, 'Next source line after the branch');
      const branch = pc();
      equal(stepped.pc, branch, 'Source stop matches CPU PC');
      equal(branch, miss ? skip : addressOf(383), 'Conditional jump destination');
      equal(read(hull), 1, 'Hull immediately after the branch');
      if (!miss) {
        equal(machine.debugRunToLine(sourceFile, 410), true, 'Reached meteor_contact');
        equal(pc(), contact, 'Contact PC');
        machine.debugStep();
        equal(pc(), addressOf(411), 'PC on the hull store on line 411');
        equal(JSON.parse(machine.debugSource()).source.line, 411, 'Source follows instruction stepping');
        machine.debugStep();
        equal(read(hull), 0, 'Hull after the hit');
      }
      observations.push({ y, compare, branch, carry: c, zero: z, hull: read(hull) });
    } finally {
      machine.free();
    }
  }
  checkSourceStops(Spectrum);
  return observations;
}

function checkSourceStops(Spectrum) {
  const machine = Spectrum.createHeadless(new Uint8Array(0x4000));
  try {
    const snapshot = collisionSnapshot(153);
    const load = (metadata = collisionSidecar, image = imageFrom(snapshot)) => {
      machine.loadSnapshot(snapshot, 'sna');
      machine.loadDebugInfo(metadata, sectionBase, image);
    };
    const expectBreakpointError = (file, line, expected) => {
      let message;
      try { machine.debugRunToLine(file, line); } catch (error) { message = error.message; }
      equal(message, expected, 'Breakpoint error');
    };

    const stale = imageFrom(snapshot);
    stale[addressOf(381) - sectionBase + 1] = 155;
    load(collisionSidecar, stale);
    expectBreakpointError(sourceFile, 381, 'stale-build');

    load(sidecar([lineRecord('one/main.asm', 1, 695, 1), lineRecord('two/main.asm', 1, 696, 2)]));
    expectBreakpointError('main.asm', 1, 'Source file "main.asm" is ambiguous. Use the recorded path.');
    equal(machine.debugRunToLine('two/main.asm', 1), true, 'A full source path selects the right file');

    // Replace the entry with two NOPs on one line and a JP into unmapped ROM.
    // This checks that source stepping passes the second NOP before pausing.
    snapshot.set([0, 0, 0xc3, 0, 0], offsetInSnapshot(entry));
    load(sidecar([lineRecord(sourceFile, 1, 695, 2), lineRecord(sourceFile, 2, 697, 3)]));
    const next = JSON.parse(machine.debugStepSource());
    equal(next.pc, entry + 2, 'Stepped past both instructions on one line');
    equal(next.source.line, 2, 'Stopped on a different source line');
    const rom = JSON.parse(machine.debugStepSource());
    equal(rom.status, 'unmapped-rom', 'Stopped before running unmapped ROM');
    equal(rom.pc, 0, 'ROM entry PC');

    snapshot.set([0x18, 0xfe], offsetInSnapshot(entry)); // JR back to the same instruction.
    load(sidecar([lineRecord(sourceFile, 1, 695, 2)]));
    const retired = () => JSON.parse(machine.query('cpu.instructions_retired'));
    const beforeLoop = retired();
    const limit = JSON.parse(machine.debugStepSource());
    equal(limit.status, 'instruction-limit', 'A source loop reaches the step limit');
    equal(limit.pc, entry, 'Loop never left the original line');
    equal(retired() - beforeLoop, 256, 'Exact instruction budget');
    machine.loadSnapshot(snapshot, 'sna');
    equal(JSON.parse(machine.debugSource()).status, 'no-debug-info', 'Snapshot load clears old mappings');
  } finally {
    machine.free();
  }
}

function inputSnapshot() {
  const inputEntry = 0x8400;
  const objectY = objects + 1;
  const snapshot = collisionSnapshot(153);
  const view = new DataView(snapshot.buffer);
  view.setUint16(offsetInSnapshot(0xfffc), inputEntry, true);
  // This fixture code waits for Space to go down and back up. Enter held at
  // release moves the meteor down a pixel before entering the game's code.
  snapshot.set([
    0x01, 0xfe, 0x7f,       // LD BC,$7FFE (Space's keyboard row)
    0xed, 0x78, 0x1f,       // IN A,(C); RRA
    0x38, 0xfb,             // JR C,$8403 (wait for press)
    0xed, 0x78, 0x1f,       // IN A,(C); RRA
    0x30, 0xfb,             // JR NC,$8408 (wait for release)
    0x06, 0xbf,             // LD B,$BF (Enter's keyboard row)
    0xed, 0x78, 0x1f,       // IN A,(C); RRA
    0x0e, 153,              // LD C,153
    0x38, 0x01, 0x0c,       // JR C,$8417; INC C
    0x79, 0x32, objectY & 0xff, objectY >> 8, // LD A,C; LD (objects+1),A
    0xc3, entry & 0xff, entry >> 8,          // JP to the game's collision instructions
  ], offsetInSnapshot(inputEntry));
  return snapshot;
}

export function checkCollisionReplay(Spectrum) {
  const snapshot = inputSnapshot();
  const image = imageFrom(snapshot);
  const reports = [];
  for (const hit of [false, true]) {
    const machine = Spectrum.createHeadless(new Uint8Array(0x4000));
    try {
      machine.loadSnapshot(snapshot, 'sna');
      machine.step();
      if (hit) equal(machine.keyDown('Enter'), true, 'Enter press accepted');
      equal(machine.keyDown('Space'), true, 'Space press accepted');
      machine.step();
      const checkpoint = machine.save_state();

      const observe = () => ({
        cpu: JSON.parse(machine.debugState()).cpu,
        hull: machine.readMemory(hull, 1)[0],
        object: Array.from(machine.readMemory(objects, 3)),
        frame: machine.frameRgba(),
      });
      const finish = () => {
        // The saved state does not retain the host's completed frame.
        // Advance to a fresh frame while Space is still held.
        machine.step();
        machine.loadDebugInfo(collisionSidecar, sectionBase, image);
        equal(machine.keyUp('Space'), true, 'Space release accepted');
        equal(machine.debugRunToLine(sourceFile, 381), true, 'Reached collision after release');
        equal(JSON.parse(machine.debugSource()).pc, addressOf(381), 'Collision comparison PC');
        const decision = observe();
        if (hit) {
          equal(machine.debugRunToLine(sourceFile, 410), true, 'Reached contact');
          machine.debugStep();
          machine.debugStep();
        } else {
          equal(machine.debugRunToLine(sourceFile, 427), true, 'Reached the skip path');
        }
        return {decision, endpoint: observe()};
      };
      const original = finish();
      machine.restore_state(checkpoint);
      const replayed = finish();

      const y = hit ? 154 : 153;
      equal(original.decision.object[1], y, 'Timed inputs selected the expected meteor Y');
      equal(original.endpoint.hull, hit ? 0 : 1, 'Expected hull after the collision decision');
      compareObservation(replayed.decision, original.decision, 'Save-state replay decision');
      compareObservation(replayed.endpoint, original.endpoint, 'Save-state replay endpoint');

      machine.loadSnapshot(snapshot, 'sna');
      machine.startRewind('meteor-storm-fixture');
      equal(machine.rewindRange(), 'null', 'History starts without a renderable frame');
      machine.step();
      equal(machine.keyDown('Enter'), true, 'Recorded Enter press');
      equal(machine.keyDown('Space'), true, 'Recorded Space press');
      for (let frame = 1; frame < 50; frame++) {
        // The miss depends on replaying this release, not just the presses.
        if (!hit && frame === 20) equal(machine.keyUp('Enter'), true, 'Recorded Enter release');
        machine.step();
      }
      const frame50 = observe();
      const recorded = finish();
      const range = JSON.parse(machine.rewindRange());
      equal(range.build, 'meteor-storm-fixture', 'Range names the active build');
      equal(range.first, 1, 'Earliest renderable frame');
      equal(range.last, 51, 'Latest recorded frame');

      const begin = () => JSON.parse(machine.beginRewind(50));
      const advance = () => JSON.parse(machine.advanceRewind());
      equal(begin().frame, 0, 'Exact checkpoint target starts at the preceding checkpoint');
      equal(advance().frame, 5, 'First seek batch is bounded');
      equal(machine.tick(100), 0, 'Real-time frame loop waits while seeking');
      equal(machine.keyDown('KeyA'), false, 'Live inputs do not enter an active seek');
      equal(machine.cancelRewind(), true, 'Seek can be cancelled between batches');
      compareObservation(observe(), recorded.endpoint, 'Cancelled seek');
      equal(JSON.parse(machine.rewindRange()).last, 51, 'Cancellation retains later frames');

      let progress = begin();
      for (let batch = 0; batch < 10 && !progress.done; batch++) {
        const next = advance();
        equal(next.frame - progress.frame, 5, 'Each call replays five frames');
        progress = next;
      }
      equal(progress.done, true, 'Seek finishes within ten batches');
      equal(JSON.parse(machine.rewindRange()).last, 50, 'Completion discards later frames');
      let rejected = false;
      try { machine.beginRewind(51); } catch { rejected = true; }
      equal(rejected, true, 'Discarded future frames cannot be sought');
      compareObservation(observe(), frame50, 'Rendered checkpoint target');
      const sought = finish();
      compareObservation(sought.decision, recorded.decision, 'Rewind collision decision');
      compareObservation(sought.endpoint, recorded.endpoint, 'Rewind collision endpoint');
      machine.loadSnapshot(snapshot, 'sna');
      equal(machine.rewindRange(), 'null', 'Loading a snapshot invalidates the old history');
      reports.push({y, hull: sought.endpoint.hull, checkpointBytes: checkpoint.length});
    } finally {
      machine.free();
    }
  }
  return reports;
}

export function checkEditedCollisionReplay(Spectrum) {
  const original = inputSnapshot();
  const edited = original.slice();
  edited[offsetInSnapshot(addressOf(381) + 1)] = 155; // CP 154 -> CP 155.
  const originalBuild = 'meteor-storm-1ac5d9a';
  const editedBuild = 'meteor-storm-1ac5d9a-cp155';
  const inputs = [];
  const source = Spectrum.createHeadless(new Uint8Array(0x4000));
  const target = Spectrum.createHeadless(new Uint8Array(0x4000));
  let checkpoint;
  try {
    const deliver = (machine, {key, pressed}) =>
      equal(pressed ? machine.keyDown(key) : machine.keyUp(key), true, `Accepted ${key} edge`);
    const play = (machine, snapshot, build, edges, beforeDecision = () => {}) => {
      machine.loadSnapshot(snapshot, 'sna');
      machine.startRewind(build);
      for (let frame = 0; frame < 3; frame++) {
        for (const edge of edges(frame)) deliver(machine, edge);
        machine.step();
      }
      for (const edge of edges(3)) deliver(machine, edge);
      machine.loadDebugInfo(collisionSidecar, sectionBase, imageFrom(snapshot));
      beforeDecision();
      equal(machine.debugRunToLine(sourceFile, 381), true, 'Reached collision comparison');
      const comparison = JSON.parse(machine.debugState());
      equal(JSON.parse(machine.debugSource()).pc, addressOf(381), 'Comparison instruction PC');
      equal(comparison.cpu.a, '$9A', 'Identical inputs put the meteor at Y 154');
      equal(machine.readMemory(objects + 1, 1)[0], 154, 'Meteor Y in RAM');
      equal(machine.readMemory(hull, 1)[0], 1, 'Hull intact before the branch');
      machine.debugStep();
      const {c: carry, z: zero} = JSON.parse(machine.debugState()).cpu.flags;
      const branch = JSON.parse(machine.debugStepSource()).source.line;
      if (branch === 383) {
        equal(machine.debugRunToLine(sourceFile, 410), true, 'Reached contact');
        machine.debugStep();
        machine.debugStep();
      }
      return {operand: comparison.instruction.bytes[1], carry, zero, branch,
        hull: machine.readMemory(hull, 1)[0]};
    };
    const record = frame => {
      const edges = frame === 1 ? [{key: 'Enter', pressed: true}, {key: 'Space', pressed: true}]
        : frame === 3 ? [{key: 'Space', pressed: false}] : [];
      for (const edge of edges) inputs.push({frame, ...edge});
      return edges;
    };
    const before = play(source, original, originalBuild, record, () => {
      checkpoint = source.saveReplayCheckpoint();
    });
    let error;
    try { target.restoreReplayCheckpoint(checkpoint); } catch (failure) { error = failure.message; }
    equal(error, 'no build is registered for replay', 'Unregistered replay is rejected');
    const after = play(target, edited, editedBuild, frame => inputs.filter(edge => edge.frame === frame), () => {
      const state = target.debugState();
      const range = target.rewindRange();
      error = undefined;
      try { target.restoreReplayCheckpoint(checkpoint); } catch (failure) { error = failure.message; }
      equal(error, 'replay checkpoint belongs to another build', 'Foreign checkpoint is rejected');
      equal(target.debugState(), state, 'Rejection keeps registers and debug mapping');
      equal(target.rewindRange(), range, 'Rejection retains history');
      equal(target.readMemory(addressOf(381) + 1, 1)[0], 155, 'Rejection keeps the edited bytes');
    });
    equal(JSON.stringify(before), JSON.stringify({operand: 154, carry: false, zero: true, branch: 383, hull: 0}),
      'Original build hits');
    equal(JSON.stringify(after), JSON.stringify({operand: 155, carry: true, zero: false, branch: 427, hull: 1}),
      'Edited build misses');
    const otherModel = Spectrum.createHeadlessModel('spectrum_128k', new Uint8Array(0x8000));
    try {
      otherModel.startRewind(originalBuild);
      error = undefined;
      try { otherModel.restoreReplayCheckpoint(checkpoint); } catch (failure) { error = failure.message; }
      equal(error, 'replay checkpoint belongs to another model', 'Foreign model is rejected');
    } finally {
      otherModel.free();
    }
    source.restoreReplayCheckpoint(checkpoint);
    equal(source.readMemory(hull, 1)[0], 1, 'Matching checkpoint restores the pre-collision hull');
    equal(source.rewindRange(), 'null', 'Matching restore clears the retained range');
    return {firstDivergence: {source: sourceFile, line: 381, pc: addressOf(381)}, before, after};
  } finally {
    checkpoint?.free();
    source.free();
    target.free();
  }
}

function compareObservation(actual, expected, stage) {
  const {frame: actualFrame, ...actualState} = actual;
  const {frame: expectedFrame, ...expectedState} = expected;
  equal(JSON.stringify(actualState), JSON.stringify(expectedState), `${stage} registers and RAM`);
  equal(expectedFrame.length > 0, true, `${stage} has a completed frame`);
  equal(actualFrame.length, expectedFrame.length, `${stage} frame size`);
  equal(actualFrame.every((byte, index) => byte === expectedFrame[index]), true, `${stage} pixels`);
}
