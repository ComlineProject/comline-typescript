# Published reports

This branch is written by CI only; don't push to it by hand. It holds the
latest verification reports of `main`, which the
[Comline Observatory](https://comlineproject.github.io/observatory/) charts
from this branch's history:

- `typescript.bench.json`: instruction counts of the shared benchmarks
  (ComlineProject/specification's `benches/`), from
  `.github/workflows/bench.yml` on every push to `main` that touches what they
  count, in two tiers per benchmark: `instructions` (`node --no-opt`) and
  `instructions-opt` (the optimizing tier on, after a warm-up). The
  Observatory's comparison with Rust shows both. How they run:
  `runtime/bench/README.md` on `main`.
- `typescript.size.json`: bytes and gzip bytes of the runtime package as
  shipped (the `npm pack` tarball) and of its built entry file, from
  `.github/workflows/reports.yml` on every push to `main`.
- `typescript.coverage.json`: line, function and branch coverage of the
  runtime's own tests (Node's built-in coverage), per top-level directory of
  `runtime/src/`, from the same workflow.
- `typescript-codegen.size.json`: bytes and gzip bytes of the generator as a
  release ships it (`comline-gen-typescript.wasm`, without its symbols), from
  the same workflow, as the next three.
- `typescript-codegen.coverage.json`: line and function coverage of the
  generator's own tests.
- `typescript-codegen.compile.json`: how long a clean native release build of
  the generator takes, its dependencies included.
- `typescript-codegen.bench.json`: the instructions the generator, built
  natively, takes to generate each fixture of the conformance corpus.
- `typescript.fuzz.json`: the nightly property tests against the Rust
  reference, from `.github/workflows/nightly.yml`.
- `typescript.claims.json` and `typescript-codegen.claims.json`: the runtime's
  conformance claims against the specification's wire features, a subject per
  target it ran on under Node (`x86_64-linux`, `aarch64-linux`,
  `aarch64-macos`, `x86_64-windows`; versions without a target are
  `runtime/conformance-report.json` on `main`), and the generator's against
  its `codegen.json` (`features.json` on `main`), each with the commit it
  measured, from `.github/workflows/claims.yml` and `reports.yml` on every
  push to `main`. Each target publishes when it finishes: a subject measured
  at another commit than the report's names it in `commit`.
  Format: langsframew's claims report. Their versions before 2026-12-21 were
  backfilled once from those files' history on `main`, converted from the
  runtime and generator shapes langsframew no longer reads.

Each report names the `main` commit it measured. Every publish is one commit
here, so `git log -- typescript.bench.json` is the series. The publishing
action is langsframew's `publish-report`.
