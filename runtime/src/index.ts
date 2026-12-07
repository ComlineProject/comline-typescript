// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/**
 * `@comline/runtime` — the TypeScript runtime that Comline-generated RPC
 * bindings link against. The envelope-agnostic contract, three envelopes, an
 * in-memory transport, a `Client` / `Server`, and a `Connection` carrying
 * calls in both directions. The generator emitting a
 * `<Proto>Client` / dispatcher against this package, and a stream transport,
 * follow.
 */

export {
  RuntimeError,
  type RuntimeErrorKind,
  type Kind,
  resolveKind,
  type Call,
  call,
  type Outcome,
  type OutcomeKind,
  Reply,
  type CallError,
  type Codec,
  type Dispatch,
  type RequestCall,
  type DecodedRequest,
  type DecodedResponse,
  type Envelope,
  type Frame,
  type ConnectionEnvelope,
  type ConnectionId,
  type Peer,
  type CallOptions,
  Extensions,
  type Refusal,
  type RefusalReason,
  type Unavailable,
} from "./contract.js";

export {
  ENVELOPE_CALL1,
  ENVELOPE_CALL2,
  ENVELOPE_CALL3,
  ENVELOPE_JSONRPC,
  FORMAT_JSON,
  FORMAT_PACKED,
  HANDSHAKE_1,
  HANDSHAKE_2,
  HANDSHAKE_NONE,
  nameHash,
  HandshakeFrame,
  type Facts,
  type Handshake,
  Handshake1,
  NoHandshake,
} from "./handshake.js";

export { JsonCodec } from "./codec.js";
export {
  type Measure,
  countChars,
  checkChars,
  checkCharsExact,
  checkItems,
  checkChar,
  isChar,
} from "./bounds.js";
export { type Shape } from "./json.js";
export { PackedCodec, type Layout, jsonShape } from "./packed.js";

export {
  encodeOutcomeOk,
  encodeOutcomeErr,
  encodeOutcomeFault,
  decodeOutcome,
} from "./outcome.js";

export { Call1Envelope } from "./envelope/call1.js";
export { Call2Envelope } from "./envelope/call2.js";
export { Call3Envelope } from "./envelope/call3.js";
export {
  Handshake2,
  type Handshake2Params,
  Negotiated,
  type ProtocolState,
  type ProtocolEntry,
  buildHello,
  providedEntries,
  accepts,
  checkCall,
} from "./handshake2.js";
export { JsonRpcConnectionEnvelope, JsonRpcEnvelope } from "./envelope/jsonrpc.js";

export { type Transport, type InMemoryTransport, duplex } from "./transport.js";

export { Client } from "./client.js";
export { Server } from "./server.js";
export { Connection } from "./connection.js";
