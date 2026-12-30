//! TypeScript code generator. Per schema: `export interface` per struct /
//! `error` (+ a `<Name>Error` throwable, and a same-named `Shape` const when
//! it holds a 64- or 128-bit integer, a `bigint`), a `const` object and union
//! type (string values) per enum, and per `protocol` the full RPC shape against `@comline/runtime` — an
//! `IR_HASH`, params interfaces, a provider interface, a `<Proto>Dispatcher`, a
//! `<Proto>Client`, and a `serve<Proto>` helper.
//!
//! `code` mode emits bare `<namespace>.ts` files; `lib` mode wraps them in an
//! npm package (`package.json` + `tsconfig.json` + `src/index.ts` barrel).
//! See `design/generation.md`.

mod generator;
mod ident;
mod imports;

use comline_codegen::docs::{DocsTable, Topic};
use comline_codegen::features::{Feature, Support, SupportTable};
use comline_codegen::versions::Versions;
use comline_codegen::Generator;

pub use generator::generate_typescript;

/// The oldest TypeScript this generator generates for, its floor - what a
/// congregation names as `typescript#5.0`. Any later version reaches it too.
pub const LANG_VERSION: &str = "5.0";

/// Which TypeScript versions this generator handles. No output changes above
/// the floor yet. The runtime's tests type-check generated code with
/// TypeScript 5.9; TypeScript doesn't promise later releases accept it.
pub const VERSIONS: Versions = Versions {
    floor: LANG_VERSION,
    changes: &[],
    verified_up_to: "5.9",
    forward_compatible: false,
};

/// What this generator implements, feature by feature. Each claim is proven
/// by `comline-conformance`, not taken on trust: see `comline_codegen::features`.
pub const SUPPORT: SupportTable = &[
    (Feature::Structs, Support::supported()),
    (Feature::Enums, Support::supported()),
    (Feature::OptionalFields, Support::supported()),
    (Feature::Arrays, Support::supported()),
    (
        Feature::FixedArrays,
        Support::partial("rendered as `T[]`: the length isn't part of the type")
            .tracked("comline-typescript#184"),
    ),
    (
        Feature::LargeFixedArraysNested,
        Support::partial("rendered as `T[]`: the length isn't part of the type")
            .tracked("comline-typescript#184"),
    ),
    (Feature::Unions, Support::supported()),
    (Feature::TypeAliases, Support::supported()),
    (Feature::Constants, Support::supported()),
    (Feature::Protocols, Support::supported()),
    (Feature::Errors, Support::supported()),
    (Feature::Throws, Support::supported()),
    (
        Feature::Validators,
        Support::ignored("the types are generated; the checks aren't run yet").tracked("core#96"),
    ),
    (
        Feature::ValidateOnDecode,
        Support::ignored("no checks are generated to run on decode yet").tracked("core#96"),
    ),
    (Feature::Imports, Support::supported()),
    (Feature::NestedNamespaces, Support::supported()),
    (Feature::LibMode, Support::supported()),
    (Feature::ExternalStd, Support::supported()),
    (
        Feature::LinkedDependencies,
        Support::unsupported("a dependency is inlined: no npm package of its own to depend on yet")
            .tracked("generation#175"),
    ),
    (Feature::EnvelopeJsonRpc, Support::supported()),
    (Feature::HandshakeNone, Support::supported()),
    (Feature::EnvelopeCall3, Support::supported()),
    (Feature::Handshake2, Support::supported()),
    (Feature::Connections, Support::supported()),
    // Conformance's word for "the same output without it" - here because
    // the output is async already.
    (
        Feature::Async,
        Support::ignored("handlers and senders always return Promises: the output is async either way"),
    ),
    (Feature::FormatPacked, Support::supported()),
    (Feature::FormatJson, Support::supported()),
    (
        Feature::FormatMsgPack,
        Support::unsupported("`@comline/runtime` has no MessagePack codec yet")
            .tracked("comline-typescript#182"),
    ),
    // Checked on every encode and decode through each type's `Layout`, as
    // the runtime's spec 0.3 conformance vectors prove; a named bounded
    // string is a branded `string` with a checked factory.
    (Feature::Bounds, Support::supported()),
    // A string of exactly one code point, checked.
    (Feature::Chars, Support::supported()),
    // A module per set. A sender's check is the runtime's, against what the
    // connection it's on agreed, so one check does for every set.
    (Feature::ConnectionSets, Support::supported()),
];

/// The documentation pages this generator points users at, by topic.
pub const DOCS: DocsTable = &[(
    Topic::Connections,
    "https://comlineproject.github.io/docs/languages/typescript/connections/#when-theyre-generated",
)];

/// What this generator bumps when its output for the same request changes
/// shape, so packages it generated before can't be taken as matching
/// (generation#180). A release that leaves the output alone keeps it.
pub const API_REVISION: u32 = 2;

/// The parts of its generation fingerprint beyond the request's options:
/// the `@comline/runtime` range a package it generates depends on, and the
/// `@comline/std` one when it references std there (`external_std`).
/// `@comline/std` itself is generated without `external_std`.
fn parts(req: &comline_codegen::GenerateRequest) -> std::collections::BTreeMap<String, String> {
    let mut parts = std::collections::BTreeMap::from([(
        generator::RUNTIME_PACKAGE.to_string(),
        generator::RUNTIME_VERSION.to_string(),
    )]);
    if req.external_std {
        parts.insert(generator::STD_PACKAGE.to_string(), generator::STD_VERSION.to_string());
    }
    parts
}

/// The TypeScript generator, as it registers under `typescript`.
pub const GENERATOR: Generator = Generator {
    language: "typescript",
    ext: "ts",
    version: env!("CARGO_PKG_VERSION"),
    generate: generate_typescript,
    support: SUPPORT,
    versions: VERSIONS,
    docs: DOCS,
    api_revision: API_REVISION,
    parts,
};

/// [`GENERATOR`] under the name a target declared it by, `typescript` or
/// `ts`: what its fingerprint names, as the registry's answer does.
pub(crate) fn generator_for(language: &str) -> Generator {
    match language {
        "ts" => Generator { language: "ts", ..GENERATOR },
        _ => GENERATOR,
    }
}

/// Contribute the TypeScript generator to a CLI's [`Registry`](comline_codegen::Registry),
/// as `typescript` and `ts`.
pub fn register(registry: &mut comline_codegen::Registry) {
    registry.register(GENERATOR);
    registry.register(generator_for("ts"));
}
