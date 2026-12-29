// Addresses and bytes from the pinned Asm198x output. See README.md.
const sectionBase = 0x8000;
const entry = 0x82b7;
const shipX = 0x8b6a;
const hull = 0x8b6b;
const objects = 0x8ba9;
const skip = 0x8312;
const contact = 0x82f0;
const sourceLines = new Map([
  [381, 696], // cp 154
  [382, 698], // jp c,advance_meteors_skip
  [383, 701], // cp 172
  [410, 752], // xor a
  [411, 753], // ld (hull),a
]);
const addressOf = line => sectionBase + sourceLines.get(line);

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
      machine.loadSnapshot(collisionSnapshot(y), 'sna');
      const pc = () => JSON.parse(machine.query('cpu.instruction_pc'));
      const debug = () => JSON.parse(machine.debugState());
      const read = address => machine.readMemory(address, 1)[0];
      const compare = addressOf(381);
      equal(machine.debugRunTo(compare), true, 'Reached the comparison on line 381');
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
      machine.debugStep();
      const branch = pc();
      equal(branch, miss ? skip : addressOf(383), 'Conditional jump destination');
      equal(read(hull), 1, 'Hull immediately after the branch');
      if (!miss) {
        equal(machine.debugRunTo(addressOf(410)), true, 'Reached meteor_contact');
        equal(pc(), contact, 'Contact PC');
        machine.debugStep();
        equal(pc(), addressOf(411), 'PC on the hull store on line 411');
        machine.debugStep();
        equal(read(hull), 0, 'Hull after the hit');
      }
      observations.push({ y, compare, branch, carry: c, zero: z, hull: read(hull) });
    } finally {
      machine.free();
    }
  }
  return observations;
}
