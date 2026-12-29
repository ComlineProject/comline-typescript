// A stand-in for a third-party package implementing an envelope, a codec and a
// handshake, which `acme.ts`, `hello/` and `framed/` (generated with them mapped
// onto it) import from, as `acme-wire`: `tsconfig.generated.json` points that
// name here. `LinesEnvelope` and `CborCodec` re-export runtime classes under its
// own names; `FramedEnvelope` and `TaggedCodec` write bytes no official entry
// does, so a test can tell they ran.
import {
  Call2Envelope,
  JsonCodec,
  RuntimeError,
  type Call,
  type Codec,
  type ConnectionEnvelope,
  type Facts,
  type Frame,
  type Handshake,
  type Outcome,
  type Transport,
} from "@comline/runtime";

export { JsonRpcEnvelope as LinesEnvelope, JsonCodec as CborCodec } from "@comline/runtime";

const HELLO = new TextEncoder().encode("hello");

/**
 * `com.acme.hello@1`: each end sends `hello` and wants it back. Counts the
 * times it ran, on either side, in {@link HelloHandshake.ran}.
 */
export class HelloHandshake implements Handshake {
  static ran = 0;
  readonly name = "com.acme.hello@1";

  initiate(transport: Transport, _local: Facts): Promise<void> {
    return this.exchange(transport);
  }

  respond(transport: Transport, _local: Facts): Promise<void> {
    return this.exchange(transport);
  }

  private async exchange(transport: Transport): Promise<void> {
    HelloHandshake.ran += 1;
    await transport.send(HELLO);
    const peer = await transport.recv();
    if (peer.length !== HELLO.length || !peer.every((b, i) => b === HELLO[i])) {
      throw RuntimeError.handshake();
    }
  }
}

/** `bytes` after a `mark` byte. */
function marked(mark: number, bytes: Uint8Array): Uint8Array {
  const out = new Uint8Array(bytes.length + 1);
  out[0] = mark;
  out.set(bytes, 1);
  return out;
}

/** `com.acme.framed@1`: `comline.call@2`'s frames, each after a `0xac` byte. */
export class FramedEnvelope implements ConnectionEnvelope {
  static readonly MARK = 0xac;
  readonly name = "com.acme.framed@1";
  private readonly inner = new Call2Envelope();

  encodeRequest(protocol: number, call: Call, requestId: bigint, params: Uint8Array): Uint8Array {
    return marked(FramedEnvelope.MARK, this.inner.encodeRequest(protocol, call, requestId, params));
  }

  encodeReply(protocol: number, requestId: bigint, reply: Outcome): Uint8Array {
    return marked(FramedEnvelope.MARK, this.inner.encodeReply(protocol, requestId, reply));
  }

  decode(frame: Uint8Array): Frame | undefined {
    return frame[0] === FramedEnvelope.MARK ? this.inner.decode(frame.subarray(1)) : undefined;
  }
}

/** `com.acme.tagged@1`: JSON after a `0xad` byte. */
export class TaggedCodec implements Codec {
  static readonly MARK = 0xad;
  readonly name = "com.acme.tagged@1";
  private readonly inner = new JsonCodec();

  encode(...args: Parameters<Codec["encode"]>): Uint8Array {
    return marked(TaggedCodec.MARK, this.inner.encode(...args));
  }

  decode<T>(bytes: Uint8Array, shape?: Parameters<Codec["decode"]>[1]): T {
    if (bytes[0] !== TaggedCodec.MARK) throw new Error("not com.acme.tagged@1");
    return this.inner.decode<T>(bytes.subarray(1), shape);
  }
}
