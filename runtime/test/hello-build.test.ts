// `buildHello` against the specification's `comline.handshake@2` Hello cases: a Hello
// put together from a header and protocol entries is the `hello` case's bytes
// with every protocol among them, and `hello-subset`'s with one (spec 0.12).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { buildHello, type ProtocolEntry } from "../src/index.js";
import { unhex } from "./ops.js";

const CORPUS = new URL("../../test/conformance/vectors/", import.meta.url);

interface Message {
  protocols: {
    number: number;
    identity: string;
    line: { major: number; minor: number; patch: number };
    shape_hash: string;
    functions: { number: number; identity: string }[];
    additions?: { place: string; functions: number[]; added: { number: number; identity: string }[] }[];
  }[];
}

const varint = (n: number): number[] => (n > 0x7f ? [(n & 0x7f) | 0x80, ...varint(n >>> 7)] : [n]);
const list = <T>(items: T[], one: (item: T) => number[]): number[] => [...varint(items.length), ...items.flatMap(one)];
const identified = (n: { number: number; identity: string }): number[] => [...varint(n.number), ...unhex(n.identity)];

/** The case's Hello, as the header and the entries `buildHello` takes, written from its facts. */
function parts(id: string): { header: Uint8Array; entries: ProtocolEntry[]; bytes: Uint8Array } {
  const { cases } = JSON.parse(readFileSync(new URL("handshake-2.json", CORPUS), "utf8")) as {
    cases: { id: string; bytes: string; input: { message: Message } }[];
  };
  const found = cases.find((c) => c.id === `handshake-2/${id}`);
  assert.ok(found, id);
  const entries = found.input.message.protocols.map((p) => ({
    number: p.number,
    bytes: Uint8Array.from([
      ...identified(p),
      ...varint(p.line.major),
      ...varint(p.line.minor),
      ...varint(p.line.patch),
      ...unhex(p.shape_hash),
      ...list(p.functions, identified),
      ...list(p.additions ?? [], (a) => [...unhex(a.place), ...list(a.functions, varint), ...list(a.added, identified)]),
    ]),
  }));
  const bytes = unhex(found.bytes);
  // The header is what precedes the protocol list: its count, then the entries.
  const listed = entries.reduce((n, e) => n + e.bytes.length, varint(entries.length).length);
  return { header: bytes.slice(0, bytes.length - listed), entries, bytes };
}

const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");

for (const id of ["hello", "hello-additions"]) {
  test(`every protocol of ${id}, however it is split between provided and called, is the whole Hello`, () => {
    const { header, entries, bytes } = parts(id);
    const [zero, one] = entries as [ProtocolEntry, ProtocolEntry];
    for (const [provided, called] of [
      [[zero, one], []],
      [[], [zero, one]],
      [[zero], [one]],
      [[one], [zero]],
      [[one, zero], [one, zero]],
      [[zero, zero], [one]],
    ] as const) {
      assert.equal(hex(buildHello(header, provided, called)), hex(bytes));
    }
  });
}

test("a subset is the Hello that lists those protocols", () => {
  const { header, entries } = parts("hello");
  const subset = parts("hello-subset");
  assert.deepEqual([...subset.header], [...header]);
  const one = entries[1]!;
  assert.deepEqual([...subset.entries[0]!.bytes], [...one.bytes]);
  for (const [provided, called] of [[[one], []], [[], [one]], [[one], [one]]] as const) {
    assert.equal(hex(buildHello(header, provided, called)), hex(subset.bytes));
  }
});

test("the first entry given for a number is the one listed", () => {
  const { header, entries } = parts("hello");
  const [zero] = entries as [ProtocolEntry];
  const other = { number: zero.number, bytes: Uint8Array.from([0xff]) };
  assert.equal(hex(buildHello(header, [zero], [other])), hex(buildHello(header, [zero], [])));
  assert.equal(hex(buildHello(header, [other], [zero])), hex(buildHello(header, [other], [])));
});

test("a Hello that lists nothing has a zero count", () => {
  const { header } = parts("hello");
  assert.deepEqual([...buildHello(header, [], [])], [...header, 0]);
});
