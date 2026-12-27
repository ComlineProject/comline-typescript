// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

/**
 * Wire conformance: the runtime against the byte-exact vectors of
 * `ComlineProject/specification`, vendored in `test/conformance/` at the
 * commit in `SPEC_REV`.
 *
 * Every claim in `conformance-support.json` must hold against the vectors:
 * a supported feature passes all its cases, an unsupported one reports each
 * as not implemented. The result, with the cases proving each claim, is
 * `conformance-report.json`; `CONFORMANCE_BLESS=1 npm test` rewrites it.
 * `CONFORMANCE_CLAIMS=<path> CONFORMANCE_TARGET=<target>` also has it write
 * what the cases came to on this machine, as that target's claims report,
 * failures included: CI runs it on each target, for the Observatory.
 *
 * A supported claim is at the level `passes`, or at `fuzzed` when it names the
 * property tests that exercise it (`fuzzed_by`, `proptest/<the test's name>`
 * in `typescript.fuzz.json`). That they ran clean is the Observatory's to check.
 * The vectors' format is described in the specification's README.
 */

import assert from "node:assert/strict";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { test } from "node:test";

import { NotImplemented, canon, decode, encode, matches, show, unhex, type Case } from "./ops.js";

// Tests run from `dist/test/`; the vendored corpus and the claims stay in
// the source tree.
const RUNTIME = new URL("../../", import.meta.url);
const CORPUS = new URL("test/conformance/", RUNTIME);
const SUPPORT = new URL("conformance-support.json", RUNTIME);
const REPORT = new URL("conformance-report.json", RUNTIME);

interface Claim {
  state: "supported" | "partial" | "unsupported";
  note?: string;
  tracking?: string;
  fuzzed_by?: string[];
  failing?: string[];
}

/** What running one case gave. */
type Outcome = { pass: true } | { fail: string } | { notImplemented: string };

const readJson = <T>(url: URL): T => JSON.parse(readFileSync(url, "utf8")) as T;

function run(c: Case): Outcome {
  try {
    // A `size` case (spec 0.11) states witnesses, not one byte string, and the
    // runtime reports no sizes yet (comline-typescript#162).
    if ((c.op as string) === "size") throw new NotImplemented("op `size`");
    const bytes = unhex(c.bytes);
    // An `encode` rejection (spec 0.3) asks only to encode, which must fail.
    if (c.expect === "reject" && c.op === "encode") {
      try {
        const got = encode(c);
        return { fail: `encoded a value it must refuse, to ${show(got)}` };
      } catch (e) {
        if (e instanceof NotImplemented) throw e;
        return { pass: true };
      }
    }
    if (c.expect === "reject") {
      const got = decode(c, bytes);
      return got === undefined
        ? { pass: true }
        : { fail: `accepted bytes it must reject, as ${canon(got)}` };
    }
    // `"expect": "accept"` (spec 0.7) asks only to decode: a frame this runtime
    // must read and has no reason to write.
    if (c.op !== "decode" && c.op !== "handshake_check" && c.op !== "peer_refusal" && c.expect !== "accept") {
      const encoded = encode(c);
      if (!matches(c, encoded, c.bytes)) {
        return { fail: `encodes to ${show(encoded)}, expected ${show(bytes)}` };
      }
      if (c.op === "name_hash" || c.op === "encode") return { pass: true };
    }
    const got = decode(c, bytes);
    if (got === undefined) return { fail: "refused bytes it must decode" };
    return canon(got) === canon(c.input)
      ? { pass: true }
      : { fail: `decodes to ${canon(got)}, expected ${canon(c.input)}` };
  } catch (e) {
    if (e instanceof NotImplemented) return { notImplemented: e.message };
    return { fail: `threw ${e instanceof Error ? e.message : String(e)}` };
  }
}

/** A claim, with the cases that prove it. */
type Proven = Claim & { level?: "passes" | "fuzzed"; proven_by: string[]; failing: string[] };

/**
 * The target the property tests run on (`.github/workflows/nightly.yml`), as
 * the claims report names it. A clean run there says nothing of the others.
 */
const FUZZED_TARGET = "x86_64-linux";

/** How far a supported claim's evidence got, on the specification's ladder. */
const levelOf = (claim: Claim) => (claim.fuzzed_by ? "fuzzed" : "passes");

/**
 * `claim` as this run found it on `target`: with every case that didn't pass
 * (`notPassed`) as failing, whatever was expected of it.
 */
function asMeasured(claim: Proven, notPassed: string[], target: string | undefined): Proven {
  const { level: _, fuzzed_by, ...rest } = claim;
  const here: Proven = fuzzed_by && target === FUZZED_TARGET ? { ...rest, fuzzed_by } : rest;
  if (claim.state === "unsupported") return here;
  return notPassed.length === 0
    ? { ...here, state: "supported", level: levelOf(here), failing: [] }
    : { ...here, state: "partial", failing: notPassed };
}

test("TypeScript runtime support is proven by the wire vectors", () => {
  const { features } = readJson<{ features: { id: string }[] }>(new URL("features.json", CORPUS));
  const support = readJson<{ runtime: string; support: Record<string, Claim> }>(SUPPORT);
  const vectorFiles = new Set(readdirSync(new URL("vectors/", CORPUS)));
  const problems: string[] = [];

  for (const id of Object.keys(support.support)) {
    if (!features.some((f) => f.id === id)) problems.push(`support claims unknown feature \`${id}\``);
  }

  const proven: Record<string, Proven> = {};
  const measured: Record<string, Proven> = {};
  for (const { id } of [...features].sort((a, b) => (a.id < b.id ? -1 : 1))) {
    const claim = support.support[id];
    if (!claim) {
      problems.push(`\`${id}\` has no claim in conformance-support.json`);
      continue;
    }
    if (!vectorFiles.has(`${id}.json`)) {
      problems.push(`\`${id}\` has no vectors`);
      continue;
    }
    const { cases } = readJson<{ cases: Case[] }>(new URL(`vectors/${id}.json`, CORPUS));
    if (cases.length === 0) problems.push(`\`${id}\` has no cases`);

    const provenBy: string[] = [];
    const notPassed: string[] = [];
    for (const c of cases) {
      const outcome = run(c);
      if (!("pass" in outcome)) notPassed.push(c.id);
      const known = claim.failing?.includes(c.id) ?? false;
      if (claim.state === "partial") {
        if ("pass" in outcome && known) {
          problems.push(
            `${c.id}: listed as failing in \`${id}\`'s partial claim, but passes - drop it from \`failing\``,
          );
        } else if ("pass" in outcome) provenBy.push(c.id);
        else if (!known) problems.push(`${c.id}: ${"fail" in outcome ? outcome.fail : outcome.notImplemented}`);
      } else if (claim.state === "supported") {
        if ("pass" in outcome) provenBy.push(c.id);
        else if ("fail" in outcome) problems.push(`${c.id}: ${outcome.fail}`);
        else
          problems.push(
            `${c.id}: \`${id}\` is claimed supported, but ${outcome.notImplemented} isn't implemented`,
          );
      } else if (!("notImplemented" in outcome)) {
        problems.push(
          `${c.id}: \`${id}\` is claimed unsupported, but the runtime implements it - claim it`,
        );
      }
    }
    for (const failing of claim.failing ?? []) {
      if (claim.state !== "partial") {
        problems.push(`\`${id}\` lists failing cases but isn't partial`);
        break;
      }
      if (!cases.some((c) => c.id === failing)) {
        problems.push(`\`${id}\` lists \`${failing}\` as failing, but has no such case`);
      }
    }
    // Every case of a supported feature passed, or there's a problem above.
    const level = claim.state === "supported" ? { level: levelOf(claim) } as const : {};
    const found: Proven = { ...claim, ...level, proven_by: provenBy, failing: claim.failing ?? [] };
    proven[id] = found;
    measured[id] = asMeasured(found, notPassed, process.env.CONFORMANCE_TARGET);
  }

  // Before the assertion below, so a target where a case fails is reported as such.
  const claims = process.env.CONFORMANCE_CLAIMS;
  if (claims) {
    const target = process.env.CONFORMANCE_TARGET;
    assert.ok(target, "CONFORMANCE_TARGET names the target");
    const subject = { name: support.runtime, axes: { target }, claims: measured };
    mkdirSync(dirname(claims), { recursive: true });
    writeFileSync(claims, `${JSON.stringify({ format: 1, subjects: [subject] }, null, 2)}\n`);
  }

  assert.deepEqual(problems, []);

  // A langsframew claims report, as specification 0.19 defines it: one
  // subject, this runtime.
  const report = { format: 1, subjects: [{ name: support.runtime, claims: proven }] };
  const wanted = `${JSON.stringify(report, null, 2)}\n`;
  if (process.env.CONFORMANCE_BLESS) {
    writeFileSync(REPORT, wanted);
  } else {
    let current = "";
    try {
      current = readFileSync(REPORT, "utf8");
    } catch {
      // a missing report is out of date
    }
    assert.equal(
      current,
      wanted,
      "conformance-report.json is out of date. Run: CONFORMANCE_BLESS=1 npm test",
    );
  }
});

// The Observatory would take a claim naming anything else back to `passes`.
test("every property test a claim names exists", () => {
  const props = new URL("test/prop/", RUNTIME);
  // A test's name as it's written, a template's `${…}` standing for anything.
  const names = readdirSync(props)
    .filter((file) => file.endsWith(".test.ts"))
    .flatMap((file) => [...readFileSync(new URL(file, props), "utf8").matchAll(/\btest\((["`])(.+?)\1, async/g)])
    .map(([, , name]) => {
      const fixed = name!.split(/\$\{.+?\}/).map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
      return new RegExp(`^proptest/${fixed.join(".+")}$`);
    });
  assert.ok(names.length > 0, "no property tests found");

  const { support } = readJson<{ support: Record<string, Claim> }>(SUPPORT);
  for (const [id, claim] of Object.entries(support)) {
    for (const key of claim.fuzzed_by ?? []) {
      assert.ok(names.some((name) => name.test(key)), `\`${id}\` names \`${key}\`, which is no property test`);
    }
  }
});
