// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The binding layer: the runtime's view of the Comline core. `Core` wraps the
// glue's `Comline` (one per realm, from `loadCore()`), turns every status into
// a result or a `RuntimeError`, and discards a poisoned instance so the next
// load makes a fresh one. Internal: nothing here is exported from the
// package.

import { Status, type Comline, type Config, type Connection as AbiConnection } from "#core/comline.mjs";

import { RuntimeError, type RuntimeErrorKind } from "../contract.js";
import { discardCore, loadCore } from "./load.js";
import type { Wire } from "./wire.js";

/** The `comline.handshake@1` frame's length (`HANDSHAKE_LEN`). */
const HANDSHAKE_LEN = 31;

/**
 * The `RuntimeError` for a status that isn't `OK`. An error status maps to
 * its own kind; anything else (an outcome the call doesn't expect, a misused
 * argument or state, a code this binding doesn't know) is an error of the
 * operation's `kind`, never success.
 */
export function statusError(status: number, kind: RuntimeErrorKind): RuntimeError {
  switch (status) {
    case Status.ERR_ENVELOPE:
    case Status.ERR_UNKNOWN_ENVELOPE:
      return RuntimeError.envelope();
    case Status.ERR_PEER_REFUSED:
      return RuntimeError.peerRefused();
    case Status.ERR_HANDSHAKE:
      return RuntimeError.handshake();
    case Status.ERR_FRAME_TOO_LARGE:
      return RuntimeError.frameTooLarge();
    case Status.ERR_BUSY:
      return RuntimeError.busy();
    case Status.ERR_POISONED:
      return RuntimeError.poisoned();
    default:
      return new RuntimeError(kind);
  }
}

export class Core {
  readonly #lib: Comline;
  /** The open connections on this instance, failed together if it traps. */
  readonly #wires = new Set<Wire>();

  /** Wraps `lib`; {@link loadedCore} / {@link currentCore} are the usual way in. */
  constructor(lib: Comline) {
    this.#lib = lib;
  }

  /**
   * Throws unless `status` is `OK`. A poisoned instance is discarded first,
   * and every connection on it is told (`Wire.onPoison`), so all of them fail.
   */
  #ok(status: number, kind: RuntimeErrorKind): void {
    if (status === Status.OK) return;
    if (status === Status.ERR_POISONED || this.#lib.poisoned) {
      discardCore(this.#lib);
      if (current?.lib === this.#lib) current = undefined;
      const wires = [...this.#wires];
      this.#wires.clear();
      for (const wire of wires) wire.onPoison();
    }
    throw statusError(status, kind);
  }

  /** {@link #ok}, for a {@link Wire}'s calls. */
  check(status: number, kind: RuntimeErrorKind): void {
    this.#ok(status, kind);
  }

  track(wire: Wire): void {
    this.#wires.add(wire);
  }

  untrack(wire: Wire): void {
    this.#wires.delete(wire);
  }

  /** `comline_connection_new`. */
  connectionNew(config: Config): AbiConnection {
    const { status, connection } = this.#lib.connectionNew(config);
    this.#ok(status, "envelope");
    return connection!;
  }

  /** `comline_method_name_unescape`: a `NAME_ESCAPED` method name as UTF-8. */
  methodNameUnescape(spelled: Uint8Array): Uint8Array {
    // Unescaping never lengthens a name.
    const { status, bytes } = this.#lib.methodNameUnescape(spelled, spelled.length);
    this.#ok(status, "envelope");
    return bytes!;
  }

  /** `comline_name_hash`: 64-bit FNV-1a over the name's UTF-8. */
  nameHash(name: string): bigint {
    const { status, hash } = this.#lib.nameHash(name);
    this.#ok(status, "handshake");
    return hash as bigint;
  }

  /** `comline_handshake_encode`: our 31-byte `comline.handshake@1` frame. */
  handshakeEncode(
    irHash: bigint,
    wireFormat: string,
    envelope: string,
    capabilities: number | undefined,
  ): Uint8Array {
    const { status, bytes } = this.#lib.handshakeEncode(
      irHash,
      wireFormat,
      envelope,
      (capabilities ?? 0) >>> 0,
      HANDSHAKE_LEN,
    );
    this.#ok(status, "handshake");
    return bytes as Uint8Array;
  }

  /**
   * `comline_handshake_check`: throws `RuntimeError("handshake")` unless
   * `peer` is a `comline.handshake@1` frame naming the same schema, format and envelope
   * as `ours` (capability bits may differ).
   */
  handshakeCheck(ours: Uint8Array, peer: Uint8Array): void {
    this.#ok(this.#lib.handshakeCheck(ours, peer).status, "handshake");
  }
}

let current: { lib: Comline; core: Core } | undefined;

/** The realm's `Core`, loading the core on the first call. */
export async function loadedCore(): Promise<Core> {
  const lib = await loadCore();
  if (current?.lib !== lib) current = { lib, core: new Core(lib) };
  return current.core;
}

/** The realm's `Core` if it's already loaded (and not poisoned), without
 * waiting. */
export function currentCore(): Core | undefined {
  return current?.core;
}
