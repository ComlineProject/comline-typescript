// Runs `generated/framed/`: a package whose format and connection envelope are
// a third party's, and write bytes no official one does. Generated code that
// left either to a default would send frames without their marks
// (comline-typescript#252).

import assert from "node:assert/strict";
import { test } from "node:test";

import { duplex, type Transport } from "../src/index.js";
import { FramedEnvelope, TaggedCodec } from "./generated/acme-wire.js";
import { accept, connect } from "./generated/framed/connection.js";
import { LinkSender } from "./generated/framed/framed.js";

/** `transport`, keeping a copy of every frame it sends. */
function recording(transport: Transport): { transport: Transport; sent: Uint8Array[] } {
  const sent: Uint8Array[] = [];
  const recorded: Transport = {
    send: (frame) => {
      sent.push(frame.slice());
      return transport.send(frame);
    },
    recv: () => transport.recv(),
  };
  return { transport: recorded, sent };
}

test("a declared envelope and format are what the connection sends", async () => {
  const [a, b] = duplex();
  const [dialled, answered] = [recording(a), recording(b)];
  const [, client] = await Promise.all([
    accept(answered.transport, { link: { now: async () => 42 } }),
    connect(dialled.transport),
  ]);

  assert.equal(await new LinkSender(client).now(), 42);

  // The first frame each way is the handshake's, which no envelope wraps.
  const [requests, replies] = [dialled.sent.slice(1), answered.sent.slice(1)];
  assert.equal(requests.length, 1);
  assert.equal(replies.length, 1);
  for (const frame of [...requests, ...replies]) assert.equal(frame[0], FramedEnvelope.MARK);
  assert.ok(replies[0]!.includes(TaggedCodec.MARK), "the result is encoded with the package's format");
});
