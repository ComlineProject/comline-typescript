//! What the generator's tests and benchmarks share: the generator as the
//! conformance harness sees it.

use comline_conformance::harness::Generator;

pub const GENERATOR: Generator = Generator {
    language: "typescript",
    generate: comline_codegen_typescript::generate_typescript,
    register: comline_codegen_typescript::register,
    support: comline_codegen_typescript::SUPPORT,
    versions: comline_codegen_typescript::VERSIONS,
    // None: CI type-checks every golden (`runtime/tsconfig.goldens.json`), on
    // the floor and on the TypeScript in the lockfile, and fails on any that
    // doesn't pass.
    uncompiled: Some(&[]),
};
