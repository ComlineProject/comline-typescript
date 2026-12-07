// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/**
 * The corpus's ops run through this runtime: what it encodes a case's input
 * to, and what it decodes bytes to, in the case's own form. The vector
 * runner (`conformance.test.ts`) checks them against the vectors, and the
 * frame properties (`prop/frames.test.ts`) against `comline-reference`.
 */

import {
  Call1Envelope,
  Call2Envelope,
  Call3Envelope,
  ENVELOPE_CALL2,
  ENVELOPE_CALL3,
  FORMAT_JSON,
  FORMAT_PACKED,
  ENVELOPE_CALL1,
  ENVELOPE_JSONRPC,
  HandshakeFrame,
  JsonCodec,
  JsonRpcConnectionEnvelope,
  JsonRpcEnvelope,
  RuntimeError,
  PackedCodec,
  call,
  decodeOutcome,
  encodeOutcomeErr,
  encodeOutcomeFault,
  encodeOutcomeOk,
  nameHash,
  type DecodedRequest,
  type Outcome,
  type Envelope,
} from "../src/index.js";
import { jsonEqual, parseJson } from "../src/json.js";
import { fromJs, layoutOf, layoutOfType, toJs, type CaseType as Type, type Json } from "./values.js";

export interface Case {
  id: string;
  op:
    | "name_hash"
    | "handshake"
    | "handshake_check"
    | "outcome"
    | "request"
    | "response"
    | "peer_refusal"
    | "encode"
    | "decode"
    | "stream_prefix"
    | "stream_split";
  input?: { [key: string]: Json };
  bytes: string;
  expect?: "reject" | "accept";
  compare?: "json";
}

export class NotImplemented extends Error {}

export const hex = (bytes: Uint8Array): string =>
  Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");

export const unhex = (s: string): Uint8Array =>
  Uint8Array.from(s.match(/../g) ?? [], (b) => parseInt(b, 16));

/** Bytes for a message: text when they're printable UTF-8, else hex. */
export function show(bytes: Uint8Array): string {
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    if (/^[\x20-\x7e]*$/.test(text)) return JSON.stringify(text);
  } catch {
    // not UTF-8
  }
  return hex(bytes);
}

const text = new TextDecoder();

/**
 * Whether `got` matches the `wanted` hex as the case compares: byte for
 * byte, or as JSON values.
 */
export function matches(c: Case, got: Uint8Array, wanted: string): boolean {
  if (hex(got) === wanted) return true;
  if (c.compare !== "json") return false;
  try {
    return jsonEqual(parseJson(text.decode(got)), parseJson(text.decode(unhex(wanted))));
  } catch {
    return false;
  }
}

/** Order-insensitive equality of decoded and stated inputs. */
export function canon(value: unknown): string {
  return JSON.stringify(value, (_key, v: unknown) =>
    v && typeof v === "object" && !Array.isArray(v)
      ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : 1)))
      : v,
  );
}

/**
 * `value` encoded as `format`. With a `type` (an `encode` case whose bounds
 * matter), the layout is the type's, as generated code declares it, so its
 * bounds are checked; without one it's the value's own shape.
 */
export function encodeValue(format: string, value: Json, type?: Type): Uint8Array {
  const layout = type === undefined ? layoutOf(value) : layoutOfType(type);
  if (format === FORMAT_PACKED) return new PackedCodec().encode(toJs(value), layout);
  if (format !== FORMAT_JSON) throw new NotImplemented(`format \`${format}\``);
  return new JsonCodec().encode(toJs(value), layout);
}

const FORMAT_MSGPACK = "msgpack@1";

const concat = (parts: readonly Uint8Array[]): Uint8Array =>
  Uint8Array.from(parts.flatMap((part) => Array.from(part)));

/** The few MessagePack values a request case's params hold. */
function msgpackOf(value: Json): Uint8Array {
  const kind = Object.keys(value as object)[0];
  const inner = (value as { [key: string]: Json })[kind as string];
  if (kind === "array" && Array.isArray(inner) && inner.length < 16) {
    return concat([Uint8Array.of(0x90 | inner.length), ...inner.map(msgpackOf)]);
  }
  if (kind === "u32" && typeof inner === "number" && inner < 128) return Uint8Array.of(inner);
  if (kind === "string" && typeof inner === "string" && inner.length < 32) {
    return concat([Uint8Array.of(0xa0 | inner.length), new TextEncoder().encode(inner)]);
  }
  throw new NotImplemented(`format \`msgpack@1\` for ${JSON.stringify(value)}`);
}

/**
 * A request's params. A envelope carries them as bytes, so all a case needs of
 * them is those bytes, in a format this runtime doesn't ship too (MessagePack),
 * or in a shape a {@link Layout} can't state (a `comline.packed@1` array of mixed types).
 */
function requestParams(format: string, value: Json): Uint8Array {
  if (format === FORMAT_MSGPACK) return msgpackOf(value);
  const items = (value as { array?: Json[] }).array;
  if (format === FORMAT_PACKED && items && items.length > 0 && items.length < 128) {
    return concat([Uint8Array.of(items.length), ...items.map((item) => encodeValue(format, item))]);
  }
  return encodeValue(format, value);
}

/** A envelope whose frames carry a protocol number. */
function connectionEnvelope(name: string): Call2Envelope | Call3Envelope {
  return name === ENVELOPE_CALL3 ? new Call3Envelope() : new Call2Envelope();
}

function envelopeOf(name: string): Envelope {
  switch (name) {
    case ENVELOPE_CALL1:
      return new Call1Envelope();
    case ENVELOPE_JSONRPC:
      return new JsonRpcEnvelope();
    default:
      throw new NotImplemented(`envelope \`${name}\``);
  }
}

type Reply =
  | { kind: "ok"; payload: string }
  | { kind: "err"; id: number; body: string }
  | { kind: "fault" };

function encodeReply(reply: Reply): Uint8Array {
  switch (reply.kind) {
    case "ok":
      return encodeOutcomeOk(unhex(reply.payload));
    case "err":
      return encodeOutcomeErr(reply.id, unhex(reply.body));
    case "fault":
      return encodeOutcomeFault();
  }
}

function replyOf(outcome: Outcome): Reply {
  if ("ok" in outcome) return { kind: "ok", payload: hex(outcome.ok) };
  if ("err" in outcome) return { kind: "err", id: outcome.err.id, body: hex(outcome.err.body) };
  return { kind: "fault" };
}

export function encode(c: Case): Uint8Array {
  const i = c.input ?? {};
  switch (c.op) {
    case "name_hash": {
      const out = new Uint8Array(8);
      new DataView(out.buffer).setBigUint64(0, nameHash(i.name as string), true);
      return out;
    }
    case "handshake":
      return new HandshakeFrame({
        irHash: BigInt(i.ir_hash as string),
        wireFormat: i.wire_format as string,
        envelope: i.envelope as string,
        capabilities: i.capabilities as number,
      }).encode();
    case "handshake_check":
      throw new Error("`handshake_check` cases are decode only");
    case "outcome":
      return encodeReply(i as unknown as Reply);
    case "request":
      if (i.envelope === ENVELOPE_CALL2 || i.envelope === ENVELOPE_CALL3) {
        return connectionEnvelope(i.envelope).encodeRequest(
          i.protocol as number,
          call(i.call_id as number, i.method as string),
          BigInt(i.request_id as string),
          requestParams(i.format as string, i.params as Json),
        );
      }
      if (i.one_way === true && i.envelope === ENVELOPE_JSONRPC) {
        // Only a connection sends one-way calls, as notifications.
        return new JsonRpcConnectionEnvelope().encodeRequest(
          0,
          call(i.call_id as number, i.method as string),
          BigInt(i.request_id as string),
          requestParams(i.format as string, i.params as Json),
          true,
        );
      }
      return envelopeOf(i.envelope as string).encodeRequest(
        call(i.call_id as number, i.method as string),
        BigInt(i.request_id as string),
        requestParams(i.format as string, i.params as Json),
      );
    case "response": {
      const id = BigInt(i.request_id as string);
      const reply = i as unknown as Reply;
      if (i.envelope === ENVELOPE_CALL2 || i.envelope === ENVELOPE_CALL3) {
        return connectionEnvelope(i.envelope).encodeReply(
          i.protocol as number,
          id,
          decodeOutcome(encodeReply(reply))!,
        );
      }
      const f = envelopeOf(i.envelope as string);
      switch (reply.kind) {
        case "ok":
          return f.encodeResponseOk(id, unhex(reply.payload));
        case "err":
          return f.encodeResponseErr(id, reply.id, unhex(reply.body));
        case "fault":
          return f.encodeResponseFault(id);
      }
    }
    // falls through: every reply kind returns
    case "encode":
      return encodeValue(i.format as string, i.value as Json, i.type as Type | undefined);
    case "decode":
      throw new Error("`decode` cases are decode only");
    case "stream_prefix":
    case "stream_split":
      throw new NotImplemented("stream envelope");
    default:
      // An op this harness doesn't know isn't one it can encode.
      throw new NotImplemented(`op \`${c.op}\``);
  }
}

/** The input `bytes` decode to, or `undefined` when the runtime refuses them. */
export function decode(c: Case, bytes: Uint8Array): unknown {
  const i = c.input ?? {};
  switch (c.op) {
    case "handshake": {
      const h = HandshakeFrame.decode(bytes);
      if (!h) return undefined;
      const named = (hash: bigint, name: Json | undefined) =>
        typeof name === "string" && nameHash(name) === hash
          ? name
          : `0x${hash.toString(16).padStart(16, "0")}`;
      return {
        ir_hash: h.irHash.toString(),
        wire_format: named(h.wireFormat, i.wire_format),
        envelope: named(h.envelope, i.envelope),
        capabilities: h.capabilities,
      };
    }
    case "handshake_check": {
      // Our end is the input; `bytes` are the peer's frame. Accepted when the
      // fingerprint, format and envelope agree (capabilities may differ).
      const peer = HandshakeFrame.decode(bytes);
      if (!peer) return undefined;
      const ours = new HandshakeFrame({
        irHash: BigInt(i.ir_hash as string),
        wireFormat: i.wire_format as string,
        envelope: i.envelope as string,
        capabilities: i.capabilities as number,
      });
      try {
        ours.check(peer);
      } catch (e) {
        if (e instanceof RuntimeError) return undefined;
        throw e;
      }
      return i;
    }
    case "outcome": {
      const e = decodeOutcome(bytes);
      return e && replyOf(e);
    }
    case "request": {
      if (i.envelope === ENVELOPE_CALL2 || i.envelope === ENVELOPE_CALL3) {
        const frame = connectionEnvelope(i.envelope).decode(bytes);
        if (frame?.kind !== "request") return undefined;
        if (c.expect === "reject") return frame;
        const r = frame.request;
        const params = requestParams(i.format as string, i.params as Json);
        return {
          envelope: i.envelope,
          protocol: frame.protocol,
          call_id: "id" in r.call ? r.call.id : i.call_id,
          method: i.method,
          request_id: r.requestId.toString(),
          format: i.format,
          params: matches(c, r.params, hex(params)) ? i.params : { undecoded: hex(r.params) },
        };
      }
      // A notification is a connection's frame: read as one, it says whether
      // the frame wanted a reply.
      let r: DecodedRequest | undefined;
      let oneWay = false;
      if (i.one_way === true && i.envelope === ENVELOPE_JSONRPC) {
        const frame = new JsonRpcConnectionEnvelope().decode(bytes);
        if (frame?.kind === "request") {
          r = frame.request;
          oneWay = frame.oneWay;
        }
      } else {
        r = envelopeOf(i.envelope as string).decodeRequest(bytes);
      }
      if (!r || c.expect === "reject") return r;
      const params = requestParams(i.format as string, i.params as Json);
      return {
        envelope: i.envelope,
        call_id: "id" in r.call ? r.call.id : i.call_id,
        method: "name" in r.call ? r.call.name : i.method,
        request_id: r.requestId.toString(),
        ...(oneWay ? { one_way: true } : {}),
        format: i.format,
        // Params decode as bytes; they stand for the stated value only when
        // they're its exact encoding.
        params: matches(c, r.params, hex(params)) ? i.params : { undecoded: hex(r.params) },
      };
    }
    case "response": {
      let r: { requestId: bigint; outcome: Outcome } | undefined;
      let protocol: number | undefined;
      if (i.envelope === ENVELOPE_CALL2 || i.envelope === ENVELOPE_CALL3) {
        const frame = connectionEnvelope(i.envelope).decode(bytes);
        if (frame?.kind === "reply") {
          r = frame;
          protocol = frame.protocol;
        }
      } else {
        r = envelopeOf(i.envelope as string).decodeResponse(bytes);
      }
      if (!r) return undefined;
      const reply = replyOf(r.outcome);
      // A payload or body stands for the stated one when it matches it.
      if (reply.kind === "ok" && matches(c, unhex(reply.payload), i.payload as string)) {
        reply.payload = i.payload as string;
      }
      if (reply.kind === "err" && matches(c, unhex(reply.body), i.body as string)) {
        reply.body = i.body as string;
      }
      return {
        envelope: i.envelope,
        ...(protocol === undefined ? {} : { protocol }),
        request_id: r.requestId.toString(),
        ...reply,
      };
    }
    case "decode": {
      let parsed: unknown;
      if (i.format === FORMAT_PACKED) {
        try {
          parsed = new PackedCodec().decode(bytes, layoutOfType(i.type as Type));
        } catch {
          return undefined;
        }
        return { format: i.format, type: i.type, value: fromJs(i.type as Type, parsed) };
      }
      if (i.format !== FORMAT_JSON) throw new NotImplemented(`format \`${i.format as string}\``);
      try {
        parsed = new JsonCodec().decode(bytes, layoutOfType(i.type as Type));
      } catch {
        return undefined;
      }
      return { format: i.format, type: i.type, value: fromJs(i.type as Type, parsed) };
    }
    case "peer_refusal": {
      const envelope = envelopeOf(i.envelope as string);
      return envelope.isPeerRefusal?.(bytes) ? c.input : undefined;
    }
    case "stream_prefix":
    case "stream_split":
      throw new NotImplemented("stream envelope");
    default:
      // An op this harness doesn't know isn't a refusal: returning
      // `undefined` would pass every `reject` case of it unchecked.
      throw new NotImplemented(`op \`${(c as { op: string }).op}\``);
  }
}

