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
