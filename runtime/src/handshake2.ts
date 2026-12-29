// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/**
 * `comline.handshake@2`: the handshake that checks compatibility by what each version's
 * history records (the package id, each protocol's wire number, line and
 * shape hash, each function's wire number, what each of those numbers stands
 * for, what the functions' calls gained since, the wire entries' parameter hashes),
 * matching `comline_runtime::handshake2`. It runs on the Comline core: the
 * messages and every decision are the core's, so both runtimes agree byte
 * for byte.
 *
 * Generated code embeds this package's Hello as parts (the header and one
 * entry per protocol, its facts encoded), builds this end's Hello from the
 * protocols it provides and calls ({@link buildHello}) and the
 * parameters its package states, runs a {@link Handshake2} when a
 * connection opens, and keeps what it agreed ({@link Negotiated}) in the
 * connection's extensions, where each sender checks a call against it before
 * it's written ({@link checkCall}).
 */

import { EventFlag, EventKind, Handshake as AbiHandshake, Status, type Connection as AbiConnection } from "#core/comline.mjs";

import { RuntimeError, type Peer, type RefusalReason } from "./contract.js";
import { loadedCore } from "./core/core.js";
import { HANDSHAKE_2, type Facts, type Handshake } from "./handshake.js";
import type { Transport } from "./transport.js";

/** `comline.handshake@2`'s parameters, as `config.idp` / `@handshake` state them. */
export interface Handshake2Params {
  /** `protocol` (the default) or `package`: what a protocol's refusal refuses. */
  scope?: "protocol" | "package";
  /** `degrade` (the default) or `refuse`: when the consumer has functions the provider lacks. */
  newerConsumer?: "degrade" | "refuse";
  /** `refuse` (the default) or `warn`: when the same version has another shape. */
  sameVersionDiffers?: "refuse" | "warn";
  /** `offer` (the default) or `symmetric`. A wire parameter: both ends must share it. */
  exchange?: "offer" | "symmetric";
}

const REASONS: readonly RefusalReason[] = [
  "malformed",
  "handshake_version",
  "exchange_mismatch",
  "package_mismatch",
  "wire_mismatch",
  "line_mismatch",
  "same_version_differs",
  "newer_consumer",
  "unknown_protocol",
];

function reasonName(code: number): RefusalReason {
  return REASONS[code - 1] ?? "malformed";
}

/** What one of this end's protocols came to. */
export type ProtocolState =
  | { readonly accepted: true; readonly peerLacks: readonly number[] }
  | { readonly accepted: false; readonly reason: RefusalReason };

/**
 * What a connection agreed: the peer's version; per protocol of this end's,
 * whether it's usable and which of its functions the peer lacks; and the
 * protocols that connected though their shape differs at the same version
 * (`same_version_differs = warn`).
 */
export class Negotiated {
  constructor(
    readonly peerVersion: { readonly major: number; readonly minor: number; readonly patch: number; readonly pre: string },
    readonly protocols: ReadonlyMap<number, ProtocolState>,
    readonly warnings: readonly number[],
  ) {}

  /**
   * Whether the handshake accepted `protocol` on this connection: this end's
   * Hello listed it and neither end refused it. A protocol this end's result
   * doesn't hold (a Hello for a subset leaves protocols out) isn't accepted,
   * nor is one it holds as refused. Those are the protocols whose calls fail
   * locally ({@link checkCall}) and that a connection won't
   * {@link checkProvide}.
   */
  accepts(protocol: number): boolean {
    return this.protocols.get(protocol)?.accepted === true;
  }

  /**
   * Throws `RuntimeError("unavailable")` unless this end may provide
   * `protocol`: the handshake accepted it ({@link accepts}). The error names
   * the protocol by its wire number (`#1`) and why, as {@link checkCall}'s
   * does: `unknown_protocol` for one this end's Hello didn't list, the
   * refusal's reason for one it holds as refused. A connection's `provide`
   * runs this on what its handshake agreed.
   *
   * It doesn't know direction: a Hello entry says nothing about who implements
   * the protocol, so that a side provides only what it provides is for the
   * generated code, which knows `@provider`.
   */
  checkProvide(protocol: number): void {
    const state = this.protocols.get(protocol);
    if (state === undefined) throw RuntimeError.unavailable({ protocol: `#${protocol}`, refused: "unknown_protocol" });
    if (!state.accepted) throw RuntimeError.unavailable({ protocol: `#${protocol}`, refused: state.reason });
  }

  /**
   * Throws `RuntimeError("unavailable")`, naming `path` and `name`, unless
   * this end may call `fn` of `protocol`: the peer lacks the function as this
   * end has it, or the protocol was refused.
   */
  checkCall(protocol: number, fn: number, path: string, name: string): void {
    const state = this.protocols.get(protocol);
    if (state === undefined) {
      throw RuntimeError.unavailable({ protocol: path, function: name, refused: "unknown_protocol" });
    }
    if (!state.accepted) throw RuntimeError.unavailable({ protocol: path, function: name, refused: state.reason });
    if (state.peerLacks.includes(fn)) throw RuntimeError.unavailable({ protocol: path, function: name });
  }
}

/**
 * Check a call against what the connection `peer` is on agreed, before it's
 * written: what generated senders run. A connection that didn't run
 * `comline.handshake@2` through generated code has nothing to check against, and every
 * call goes.
 */
export function checkCall(peer: Peer, protocol: number, fn: number, path: string, name: string): void {
  peer.extensions.get(Negotiated)?.checkCall(protocol, fn, path, name);
}

/**
 * One protocol's entry of a Hello, encoded as the Hello carries it: its wire
 * number, the release it last broke at, its shape hash and its function
 * numbers, ascending. Each number comes with 4 bytes that say what it stands
 * for: where the two ends' differ, it's two different protocols or functions
 * to the handshake. After the functions come the enum variants and errors
 * their calls gained since they were released, identified the same way: where
 * two ends gave one number to different ones, each lacks the functions whose
 * calls carry it. The entry carries no direction: an end lists a protocol it
 * provides and one it calls the same way, and which is which is for the
 * generated code, which knows `@provider`. A generator emits one per protocol.
 */
export interface ProtocolEntry {
  /** The protocol's wire number: what orders a Hello's entries. */
  readonly number: number;
  /** The entry's bytes, in the Hello's protocol list. */
  readonly bytes: Uint8Array;
}

/**
 * Put together the `comline.handshake@2` Hello of one end that provides `provided` and
 * calls `called`, mirroring `Hello::build` in the Rust runtime: `header` (the
 * Hello up to its protocol list: magic, version, exchange, the package's id
 * and version, the wire entries) and exactly those protocols' entries, ascending
 * by wire number.
 *
 * - **Union.** The two sets are listed together, as the wire has one list. A
 *   protocol in both, or an entry given twice, is listed once (the first entry
 *   given for a number).
 * - **Called.** A generator passes every protocol of the other side unless the
 *   application narrowed what it calls: the peer refuses the ones it doesn't
 *   have (`unknown_protocol`), and calls to them fail locally.
 * - **Everything.** With every protocol of the package's connection among the
 *   two, the result is the Hello a generator used to embed whole, byte for
 *   byte.
 */
export function buildHello(
  header: Uint8Array,
  provided: readonly ProtocolEntry[],
  called: readonly ProtocolEntry[],
): Uint8Array {
  const listed = new Map<number, ProtocolEntry>();
  for (const entry of [...provided, ...called]) {
    if (!listed.has(entry.number)) listed.set(entry.number, entry);
  }
  const entries = [...listed.values()].sort((a, b) => a.number - b.number);
  const count: number[] = [];
  for (let n = entries.length; ; n >>>= 7) {
    count.push(n > 0x7f ? (n & 0x7f) | 0x80 : n);
    if (n <= 0x7f) break;
  }
  const out = new Uint8Array(header.length + count.length + entries.reduce((n, e) => n + e.bytes.length, 0));
  out.set(header);
  out.set(count, header.length);
  let at = header.length + count.length;
  for (const entry of entries) {
    out.set(entry.bytes, at);
    at += entry.bytes.length;
  }
  return out;
}

/**
 * The entries of `table` that `services` holds a value for: `table` maps each
 * field of a generated `Services` to its protocol's entry, and a field left
 * out (or `undefined`) is a protocol this end doesn't provide. What generated
 * `accept` / `connect` give {@link buildHello} as `provided`.
 */
export function providedEntries<Field extends string>(
  table: Readonly<Record<Field, ProtocolEntry>>,
  services: Readonly<Partial<Record<Field, unknown>>>,
): ProtocolEntry[] {
  return (Object.keys(table) as Field[]).flatMap((field) => (services[field] === undefined ? [] : [table[field]]));
}

/**
 * Whether generated code should provide `protocol` on the connection `peer`
 * is on: the handshake accepted it, or there's no `comline.handshake@2` result to check
 * against (`comline.handshake@1`, `none`, a connection opened by hand), where everything
 * is provided as before. What generated `provideServices` asks, so a protocol
 * the peer refused is skipped, not an error; `Connection.provide` itself still
 * throws for it, for code that wires a connection by hand.
 */
export function accepts(peer: Peer, protocol: number): boolean {
  return peer.extensions.get(Negotiated)?.accepts(protocol) ?? true;
}

const CAP = 1 << 16;

/**
 * `comline.handshake@2` as a {@link Handshake}, run on the Comline core. After it
 * succeeds, {@link negotiated} holds what the connection agreed; a refusal
 * throws `RuntimeError("refused")` with its reason and the refusing side,
 * on both ends.
 */
export class Handshake2 implements Handshake {
  readonly name = HANDSHAKE_2;
  #negotiated: Negotiated | undefined;

  /** `hello` is this end's encoded Hello message: {@link buildHello}'s, from what generated code embeds. */
  constructor(
    readonly hello: Uint8Array,
    readonly params: Handshake2Params = {},
  ) {}

  /** What the connection agreed, once the handshake succeeded. */
  get negotiated(): Negotiated | undefined {
    return this.#negotiated;
  }

  /** {@link negotiated}, as a connection asks a handshake for it ({@link Handshake.agreed}). */
  agreed(): Negotiated | undefined {
    return this.#negotiated;
  }

  initiate(transport: Transport, local: Facts): Promise<void> {
    return this.run(transport, local, 0);
  }

  respond(transport: Transport, local: Facts): Promise<void> {
    return this.run(transport, local, 1);
  }

  private async run(transport: Transport, local: Facts, side: number): Promise<void> {
    const core = await loadedCore();
    const p = this.params;
    const conn = core.connectionNew({
      envelope: local.envelope,
      wireFormat: local.wireFormat,
      handshake: AbiHandshake.HANDSHAKE2,
      handshake2: {
        hello: this.hello,
        side,
        scope: p.scope === "package" ? 1 : 0,
        newerConsumer: p.newerConsumer === "refuse" ? 1 : 0,
        sameVersionDiffers: p.sameVersionDiffers === "warn" ? 1 : 0,
        exchange: p.exchange === "symmetric" ? 1 : 0,
      },
    });
    try {
      let done = false;
      let refused = false;
      // This end speaks first once, then whenever what it was fed says so.
      let send = true;
      for (;;) {
        if (send) {
          // Whatever this end has to say next: its hello, answer or verdict,
          // or its refusal.
          const out = conn.start(CAP);
          core.check(out.status, "handshake");
          if (out.written && out.bytes) {
            // A refusal is sent best-effort: the peer may already have gone.
            await transport.send(out.bytes.slice()).catch((e: unknown) => {
              if (!refused) throw e;
            });
          }
        }
        if (done || refused) break;
        const fed = conn.feed(await transport.recv());
        send = (fed.event.flags & EventFlag.SEND) !== 0;
        if (fed.status === Status.ERR_REFUSED) {
          refused = true;
          continue;
        }
        core.check(fed.status, "handshake");
        if (fed.event.kind === EventKind.HANDSHAKE_OK) done = true;
      }
      if (refused) {
        const { refusal } = conn.refusal();
        throw RuntimeError.refused({
          reason: reasonName(refusal?.reason ?? 1),
          side: refusal?.side === 1 ? "responder" : "initiator",
          ...(refusal?.protocol === undefined ? {} : { protocol: refusal.protocol }),
        });
      }
      this.#negotiated = negotiated(conn, (s) => core.check(s, "handshake"));
    } finally {
      conn.free();
    }
  }
}

/** Read what the core's connection agreed, into a {@link Negotiated}. */
function negotiated(conn: AbiConnection, check: (status: number) => void): Negotiated {
  const sized = <T extends { status: number; written: number }>(get: (cap: number) => T): T => {
    let got = get(64);
    if (got.status === Status.BUFFER_TOO_SMALL) got = get(got.written);
    check(got.status);
    return got;
  };
  const protocols = new Map<number, ProtocolState>();
  for (const { number, reason } of sized((cap) => conn.protocols(cap)).protocols ?? []) {
    protocols.set(
      number,
      reason === 0
        ? { accepted: true, peerLacks: sized((cap) => conn.peerLacks(number, cap)).numbers ?? [] }
        : { accepted: false, reason: reasonName(reason) },
    );
  }
  const warnings = sized((cap) => conn.warnings(cap)).numbers ?? [];
  const peer = sized((cap) => conn.peerVersion(cap));
  const version = peer.version ?? { major: 0, minor: 0, patch: 0 };
  return new Negotiated({ ...version, pre: peer.pre ?? "" }, protocols, warnings);
}
