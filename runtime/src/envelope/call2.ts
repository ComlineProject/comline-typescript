// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Call, ConnectionEnvelope, Outcome, Frame } from "../contract.js";
import { ENVELOPE_CALL2 } from "../handshake.js";
import {
  decodeOutcome,
  encodeOutcomeErr,
  encodeOutcomeFault,
  encodeOutcomeOk,
} from "../outcome.js";

const KIND_REQUEST = 0;
const KIND_REPLY = 1;
const MAX_PROTOCOL = 0xffff;

/**
 * The `comline.call` envelope, version 2: `comline.call@1` plus a kind byte and
 * the protocol number, so both ends can start calls and several protocols
 * share a connection. Matches `comline_runtime::contract::Call2Envelope`:
 * request `[0][protocol varint][call_id:u16 LE][request_id:u64 LE][params]`,
 * reply `[1][protocol varint][request_id:u64 LE][outcome]`.
 *
 * The protocol number is an unsigned LEB128 varint, one byte below 128, and
 * only its shortest form is accepted.
 */
export class Call2Envelope implements ConnectionEnvelope {
  readonly name = ENVELOPE_CALL2;

  encodeRequest(protocol: number, call: Call, requestId: bigint, params: Uint8Array): Uint8Array {
    const head = [KIND_REQUEST, ...varint(protocol)];
    const out = new Uint8Array(head.length + 10 + params.length);
    out.set(head);
    const view = new DataView(out.buffer);
    view.setUint16(head.length, call.id, true);
    view.setBigUint64(head.length + 2, requestId, true);
    out.set(params, head.length + 10);
    return out;
  }

  encodeReply(protocol: number, requestId: bigint, reply: Outcome): Uint8Array {
    const outcome =
      "ok" in reply
        ? encodeOutcomeOk(reply.ok)
        : "err" in reply
          ? encodeOutcomeErr(reply.err.id, reply.err.body)
          : encodeOutcomeFault();
    const head = [KIND_REPLY, ...varint(protocol)];
    const out = new Uint8Array(head.length + 8 + outcome.length);
    out.set(head);
    new DataView(out.buffer).setBigUint64(head.length, requestId, true);
    out.set(outcome, head.length + 8);
    return out;
  }

  decode(frame: Uint8Array): Frame | undefined {
    const kind = frame[0];
    const taken = takeVarint(frame, 1);
    if (taken === undefined) return undefined;
    const [protocol, at] = taken;
    const view = new DataView(frame.buffer, frame.byteOffset, frame.length);
    if (kind === KIND_REQUEST) {
      if (frame.length < at + 10) return undefined;
      return {
        kind: "request",
        protocol,
        oneWay: false,
        request: {
          call: { id: view.getUint16(at, true) },
          requestId: view.getBigUint64(at + 2, true),
          params: frame.subarray(at + 10),
        },
      };
    }
    if (kind === KIND_REPLY) {
      if (frame.length < at + 8) return undefined;
      const outcome = decodeOutcome(frame.subarray(at + 8));
      if (!outcome) return undefined;
      return { kind: "reply", protocol, requestId: view.getBigUint64(at, true), outcome };
    }
    return undefined;
  }
}

function varint(value: number): number[] {
  if (!Number.isInteger(value) || value < 0 || value > MAX_PROTOCOL) {
    throw new RangeError(`protocol number ${value} isn't a u16`);
  }
  const out: number[] = [];
  while (value >= 0x80) {
    out.push((value & 0x7f) | 0x80);
    value >>>= 7;
  }
  out.push(value);
  return out;
}

/** The varint at `at` in its shortest form, and the offset after it. */
function takeVarint(bytes: Uint8Array, at: number): [number, number] | undefined {
  let value = 0;
  for (let i = 0; i < 3 && at + i < bytes.length; i++) {
    const byte = bytes[at + i]!;
    value |= (byte & 0x7f) << (7 * i);
    if ((byte & 0x80) === 0) {
      if (i > 0 && byte === 0) return undefined; // overlong
      return value > MAX_PROTOCOL ? undefined : [value, at + i + 1];
    }
  }
  return undefined;
}
