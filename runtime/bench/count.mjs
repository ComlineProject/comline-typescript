// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Runs one workload W times to warm up, then K times inside the native
// region (region/region.c), then exits. Run it under callgrind with
// `--collect-atstart=no --toggle-collect=comline_bench_region` and only the
// measured loop is counted; `count.py` does that and divides by K.
//
//     node --allow-natives-syntax --predictable --no-opt bench/count.mjs <workload> <K> [W]
//
// Workloads: noop, {ts,wasm}-request-<bytes>, wasm-request-<bytes>-into,
// {ts,wasm}-name-hash, {ts,wasm}-handshake, binding-handshake,
// ts-duplex-send-<bytes>[-nocopy], {ts,wasm}-roundtrip-<bytes>,
// {ts,wasm}-jsonrpc-roundtrip-<bytes>, and the shared benchmarks by id
// (bench/shared.mjs).
// `ts-duplex-send-<bytes>` is one frame through `duplex()`: `send`, then the
// peer's `recv`, its promises run to completion each iteration (a forced
// microtask checkpoint). `-nocopy` is the same with `send` queueing the
// caller's array itself, as `duplex()` would without its copy: the difference
// is what the `Transport` contract's copy costs.
// `{ts,wasm}-roundtrip-<bytes>` is one call and its reply, end to end through
// two `Connection`s over `duplex()` (`comline.call@2`, the params and the result
// both <bytes> long, no codec work): `ts-` with the envelope and state in
// TypeScript (the core never loaded), `wasm-` on the core.
// `wasm-request-<bytes>-into` is `wasm-request-<bytes>` encoding into one
// reused array (`encodeRequestInto`, comline-runtime PR #64) instead of a
// new one per frame; its TS counterpart is `ts-request-<bytes>`. The TS ones use the built runtime
// (`npm run build`); the wasm ones load the wasm32 build of
// `comline-runtime-ffi` and its JS glue from COMLINE_WASM and COMLINE_GLUE
// (default: `bench/.core/`). `binding-handshake` is the handshake as
// `Handshake1` runs it: the runtime's binding (`src/core/core.ts`) over
// the vendored `core/`.
//
// COMLINE_REGION is the path of the built `region.node`; without it the loop
// runs uncounted (handy for checking that a workload runs at all).

import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";

const [name, kArg, wArg = "1000"] = process.argv.slice(2);
const K = Number(kArg);
const W = Number(wArg);
if (!name || !Number.isInteger(K) || K < 0 || !Number.isInteger(W) || W < 0) {
  console.error("usage: count.mjs <workload> <K> [W]; workloads: noop, {ts,wasm}-request-<bytes>, wasm-request-<bytes>-into, {ts,wasm}-name-hash, {ts,wasm}-handshake, binding-handshake, ts-duplex-send-<bytes>[-nocopy]");
  process.exit(2);
}

const body = (n) => Uint8Array.from({ length: n }, (_, i) => (i * 31 + 7) & 0xff);
let sink = 0; // every workload folds its result in, so none is dead code

// Runs every queued promise reaction now, so an async workload finishes
// inside the iteration (and the region) that started it.
let runMicrotasks;
try {
  runMicrotasks = new Function("%PerformMicrotaskCheckpoint()");
} catch {
  console.error("count.mjs: run with --allow-natives-syntax");
  process.exit(2);
}

async function ts() {
  const rt = await import("../dist/src/index.js");
  const hs = await import("../dist/src/handshake.js");
  const envelope = new rt.Call2Envelope();
  const facts = { irHash: 0x0123456789abcdefn, wireFormat: "comline.packed@1", envelope: "comline.call@2" };
  const ours = new hs.HandshakeFrame(facts);
  return {
    request: (n) => {
      const params = body(n);
      const call = { id: 0x0203 };
      let id = 0n;
      return () => {
        const frame = envelope.encodeRequest(5, call, id++, params);
        const decoded = envelope.decode(frame);
        sink ^= decoded.request.params.length ^ frame.length;
      };
    },
    duplexSend: (n, copy) => {
      const frame = body(n);
      const [a, b] = rt.duplex();
      if (!copy) {
        // `send` without the copy (`outbox` is private to TypeScript only).
        a.send = (f) => {
          a.outbox.push(f);
          return Promise.resolve();
        };
      }
      let done = 0;
      const got = (f) => {
        sink ^= f.length;
        done++;
      };
      return () => {
        const before = done;
        void a.send(frame);
        b.recv().then(got);
        runMicrotasks();
        if (done !== before + 1) throw new Error("the frame didn't arrive in the iteration");
      };
    },
    "ts-name-hash": () => {
      sink ^= Number(hs.nameHash("comline.call@2") & 0xffn);
    },
    "ts-handshake": () => {
      const bytes = new hs.HandshakeFrame(facts).encode();
      const peer = hs.HandshakeFrame.decode(bytes);
      ours.check(peer);
      sink ^= bytes.length;
    },
  };
}

async function wasm() {
  const glue = await import(
    process.env.COMLINE_GLUE ? pathToFileURL(process.env.COMLINE_GLUE).href : "./.core/comline.mjs"
  );
  const wasmPath = process.env.COMLINE_WASM ?? new URL("./.core/comline_runtime_ffi.wasm", import.meta.url);
  const lib = await glue.instantiate(readFileSync(wasmPath));
  const open = () => {
    const { status, connection } = lib.connectionNew({
      envelope: "comline.call@2",
      handshake: glue.Handshake.NONE,
    });
    if (status !== glue.Status.OK) throw new Error(`connectionNew: ${status}`);
    return connection;
  };
  const ours = lib.handshakeEncode(0x0123456789abcdefn, "comline.packed@1", "comline.call@2", 0, 64).bytes;
  return {
    request: (n) => {
      const params = body(n);
      const client = open();
      const server = open();
      const cap = n + 64;
      // One-way, so no call waits and the state stays the same size; the
      // `comline.call@2` frame is the same bytes either way.
      return () => {
        const out = client.encodeRequest(5, 0x0203, "", 0, params, cap);
        const fed = server.feed(out.bytes);
        if (fed.status !== glue.Status.OK) throw new Error(`feed: ${fed.status}`);
        sink ^= fed.event.body.len ^ out.bytes.length;
      };
    },
    requestInto: (n) => {
      const params = body(n);
      const client = open();
      const server = open();
      const dest = new Uint8Array(n + 64);
      return () => {
        const out = client.encodeRequestInto(dest, 5, 0x0203, "", 0, params);
        if (out.status !== glue.Status.OK) throw new Error(`encode: ${out.status}`);
        const fed = server.feed(dest.subarray(0, out.written));
        if (fed.status !== glue.Status.OK) throw new Error(`feed: ${fed.status}`);
        sink ^= fed.event.body.len ^ out.written;
      };
    },
    "wasm-name-hash": () => {
      sink ^= Number(lib.nameHash("comline.call@2").hash & 0xffn);
    },
    "wasm-handshake": () => {
      const bytes = lib.handshakeEncode(0x0123456789abcdefn, "comline.packed@1", "comline.call@2", 0, 64).bytes;
      const checked = lib.handshakeCheck(ours, bytes);
      if (checked.status !== glue.Status.OK) throw new Error(`check: ${checked.status}`);
      sink ^= bytes.length;
    },
  };
}

async function binding() {
  const { loadedCore } = await import("../dist/src/core/core.js");
  const core = await loadedCore();
  const ours = core.handshakeEncode(0x0123456789abcdefn, "comline.packed@1", "comline.call@2", 0);
  return {
    "binding-handshake": () => {
      const bytes = core.handshakeEncode(0x0123456789abcdefn, "comline.packed@1", "comline.call@2", undefined);
      core.handshakeCheck(ours, bytes);
      sink ^= bytes.length;
    },
  };
}

async function roundtrip(n, onCore, json = false) {
  const rt = await import("../dist/src/index.js");
  if (onCore) await (await import("../dist/src/core/core.js")).loadedCore();
  const raw = { name: "raw", encode: (v) => v, decode: (b) => b };
  const [a, b] = rt.duplex();
  const envelope = () => (json ? new rt.JsonRpcConnectionEnvelope() : new rt.Call2Envelope());
  const client = rt.Connection.unverified(a, raw, envelope());
  const server = rt.Connection.unverified(b, raw, envelope());
  if ((client.wire !== undefined) !== onCore) throw new Error("the connection isn't where the workload says");
  // JSON-RPC carries params and result as JSON: a string `n` bytes long, quotes included.
  const jsonBody = () => new TextEncoder().encode(`"${"a".repeat(n - 2)}"`);
  const result = json ? jsonBody() : body(n);
  server.provide(5, {
    calls: () => ["echo"],
    dispatch: () => Promise.reject(new Error("unused")),
    dispatchWith: (_kind, _params, reply) => {
      reply.ok(result);
      return Promise.resolve();
    },
  });
  const params = json ? jsonBody() : body(n);
  const call = rt.call(0, "echo");
  let done = 0;
  const got = (outcome) => {
    sink ^= outcome.ok.length;
    done++;
  };
  return () => {
    const before = done;
    client.call(5, call, params).then(got);
    runMicrotasks();
    if (done !== before + 1) throw new Error("the round trip didn't finish in the iteration");
  };
}

const trip = /^(ts|wasm)-(jsonrpc-)?roundtrip-(\d+)$/.exec(name);
// A shared benchmark, by its id (`format/encode/nested/comline.packed@1`): bench/shared.mjs.
const shared = name.includes("/")
  ? await (await import("./shared.mjs")).workload(name, (x) => (sink ^= x), () => runMicrotasks())
  : undefined;
const workloads = shared
  ? { [name]: shared.work }
  : trip
  ? { [name]: await roundtrip(Number(trip[3]), trip[1] === "wasm", trip[2] !== undefined) }
  : name.startsWith("wasm-")
  ? await wasm()
  : name.startsWith("binding-")
    ? await binding()
    : name === "noop"
      ? { noop: () => {} }
      : await ts();
const sized = /^(?:ts|wasm)-request-(\d+)$/.exec(name);
const into = /^wasm-request-(\d+)-into$/.exec(name);
const duplexSend = /^ts-duplex-send-(\d+)(-nocopy)?$/.exec(name);
const work = sized
  ? workloads.request(Number(sized[1]))
  : into
    ? workloads.requestInto(Number(into[1]))
    : duplexSend
      ? workloads.duplexSend(Number(duplexSend[1]), !duplexSend[2])
      : workloads[name];
if (!work) {
  console.error(`unknown workload ${name}`);
  process.exit(2);
}

function measured(n) {
  for (let i = 0; i < n; i++) work();
}

// The loop itself is never optimised: otherwise V8 compiles it (by OSR or on
// a later entry) whenever its budget runs out, which can fall inside the
// region. It stays at a baseline tier, a constant few instructions per
// iteration for every workload (`noop` measures it).
try {
  new Function("f", "%NeverOptimizeFunction(f)")(measured);
} catch {
  console.error("count.mjs: run with --allow-natives-syntax, or the loop may be compiled in the region");
  process.exit(2);
}

function run() {
  // Two full collections first, so start-up's garbage and its lazy sweeping
  // (the second finishes the first's) don't land in the loop in varying
  // amounts. Before the warm-up, not after it: a full collection clears the
  // maps only the dead iterations' objects used, and V8 then throws away the
  // optimized code that embeds them ("weak objects" in --trace-deopt), so the
  // region would rerun the work unoptimized and recompile it (#139).
  setFlagsFromString("--expose-gc");
  const gc = runInNewContext("gc");
  gc();
  gc();

  // Warm up through the same loop, over several calls.
  const ROUNDS = 4;
  for (let r = 0; r < ROUNDS; r++) measured(Math.ceil(W / ROUNDS));

  // Start the measured loop on an empty young generation, so where the first
  // scavenge falls doesn't depend on how much the warm-up allocated. A
  // scavenge, which keeps the optimized code.
  gc({ type: "minor" });

  if (process.env.COMLINE_REGION) {
    createRequire(import.meta.url)(process.env.COMLINE_REGION).region(() => measured(K));
  } else {
    measured(K);
  }
  if (sink === 0x7fffffff) console.log("");
}

// An async workload drains its promises with a microtask checkpoint, which
// V8 skips inside another one: and this module's top level, after an
// `await`, runs in one. So those run from a task of their own.
if (trip || duplexSend || shared?.async) setImmediate(run);
else run();
