// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import type { Call, CallOptions, Codec, Outcome, Envelope } from "./contract.js";
import { RuntimeError } from "./contract.js";
import { Handshake1, type Handshake } from "./handshake.js";
import type { Transport } from "./transport.js";
import { Call1Envelope } from "./envelope/call1.js";

/**
 * The consumer side. Frames a call, sends it, waits for the matching response,
 * and hands the generated stub the raw {@link Outcome} to decode. Generic over
 * the {@link Envelope}; defaults to {@link Call1Envelope}.
 */
export class Client {
  private nextId = 0n;

  private constructor(
    private readonly transport: Transport,
    readonly codec: Codec,
    readonly envelope: Envelope,
  ) {}

  /**
   * Bind to a transport **without a handshake**. Use when the peer can't take
   * part (a legacy server); a mismatch then surfaces later as a decode or
   * envelope error. {@link Client.connect} is the checked path.
   */
  static unverified(
    transport: Transport,
    codec: Codec,
    envelope: Envelope = new Call1Envelope(),
  ): Client {
    return new Client(transport, codec, envelope);
  }

  /**
   * Bind and run `handshake`'s consumer side (`comline.handshake@1` unless given):
   * refuse (`RuntimeError("handshake")`) if it does.
   */
  static async connect(
    transport: Transport,
    codec: Codec,
    irHash: bigint,
    envelope: Envelope = new Call1Envelope(),
    handshake: Handshake = new Handshake1(),
  ): Promise<Client> {
    await handshake.initiate(transport, {
      irHash,
      wireFormat: codec.name,
      envelope: envelope.name,
    });
    return new Client(transport, codec, envelope);
  }

  /** Make `call` with `params`, block for the response, return its {@link Outcome}. */
  async call(call: Call, params: unknown, options?: CallOptions): Promise<Outcome> {
    const requestId = this.nextId++;
    await this.transport.send(
      this.envelope.encodeRequest(call, requestId, this.codec.encode(params, options?.layout)),
    );
    const frame = await this.transport.recv();
    const res = this.envelope.decodeResponse(frame);
    if (!res) throw this.envelope.isPeerRefusal?.(frame) ? RuntimeError.peerRefused() : RuntimeError.envelope();
    if (res.requestId !== requestId) throw RuntimeError.envelope();
    return res.outcome;
  }

  /** Fire-and-forget: send the call, expect no response (a one-way function). */
  async notify(call: Call, params: unknown, options?: CallOptions): Promise<void> {
    const requestId = this.nextId++;
    await this.transport.send(
      this.envelope.encodeRequest(call, requestId, this.codec.encode(params, options?.layout)),
    );
  }
}
