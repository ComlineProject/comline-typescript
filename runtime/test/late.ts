import type { Transport } from "../src/index.js";

/**
 * `inner`, whose sends and first receive settle late, as a socket's do. By then
 * the peer has answered and gone on, so the frame after the handshake is
 * already waiting when the handshake ends.
 */
export function late(inner: Transport): Transport {
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 10));
  let first = true;
  return {
    async send(frame) {
      await inner.send(frame);
      await settle();
    },
    recv() {
      // A waiting frame is handed over at once, with no `await` of this
      // wrapper's between it and the reader.
      if (!first) return inner.recv();
      first = false;
      return inner.recv().then(async (frame) => {
        await settle();
        return frame;
      });
    },
  };
}
