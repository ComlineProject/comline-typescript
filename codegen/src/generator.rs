//! TypeScript generation: frozen IR -> `.ts` source.
//!
//! Per schema file:
//! - `struct`   -> `export interface`, and beside it, when the struct holds a
//!   64- or 128-bit integer (a `bigint`), an `export const` of the same name:
//!   its `Shape`, which tells `@comline/runtime`'s decoder where the
//!   `bigint`s are
//! - `error`    -> `export interface` (the wire payload) + `export class
//!   <Name>Error` (the throwable, carrying `.data` and a static `.ordinal`)
//! - `enum`     -> an `export const` object of string values (JSON interop)
//!   and a same-named union type of them: `Color.Red` reads as it would on an
//!   `enum`, and the output stays erasable syntax (see below)
//! - `protocol` -> the full RPC shape against `@comline/runtime`: an `IR_HASH`
//!   const, a `<Proto><Fn>Params` interface per function, a `<Proto>` provider
//!   interface of `Promise`-returning methods, a `<PROTO>_CALLS` table, a
//!   `<Proto>Dispatcher` (`implements Dispatch`), a `<Proto>Client`, and a
//!   `serve<Proto>` helper. Envelope follows `@envelope` / the package default.
//!
//! A type another schema declares is imported from that schema by relative
//! specifier (`import type { Greeting } from "./types.js"`), so the output
//! compiles in both modes.
//!
//! The output is erasable syntax only, with no `enum` and no constructor
//! parameter properties, so it runs under TypeScript 5.8's
//! `erasableSyntaxOnly` and Node's type stripping; it targets ES2020 (for
//! `bigint`) and type-checks under the strictest flags. One output then fits
//! every consumer's `tsconfig`, from the floor ([`crate::LANG_VERSION`]) up. Which name comes from where is
//! [`comline_codegen::symbols`]'s answer, not this crate's. With `external_std`,
//! `std`'s own schemas are not emitted at all and their types come from
//! [`STD_PACKAGE`] instead.
//!
//! A package whose protocols are on a connection has a module for it,
//! `connection.ts`; one with connection sets (`@connection`) has one per set,
//! `<set>_connection.ts`. Those are rendered the same way, from the request
//! [`comline_codegen::sets`] makes for the set.
//!
//! `code` mode emits bare `<namespace>.ts`; `lib` mode adds a `package.json`
//! (declaring `@comline/runtime` and `@comline/std` as needed), a
//! `tsconfig.json`, and an `index.ts` barrel per namespace level
//! ([`NamespaceTree`], laid out by [`TsLayout`]). See design/generation.md.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use comline_core::schema::ir::frozen::types::{Literal, PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::schema_ir_hash;
use comline_core::schema::idl::annotations::MethodNames;
use comline_core::wire::WireKind;
use comline_core::schema::ir::frozen::unit::{FrozenUnit, Guarantee};
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::unverified;

use eyre::Result;

use comline_codegen::connections;
use comline_codegen::sets;
use comline_codegen::collisions::{self, Derived};
use comline_codegen::modules::{NamespaceTree, TreeLayout};
use comline_codegen::naming::{camel, pascal, screaming_snake};
use comline_codegen::stdlib::{self, is_std_namespace};
use comline_codegen::symbols::{error_names, Origin, SymbolTable, UseTracker};
use comline_codegen::wire::type_of;
use comline_codegen::validation::{Validation, Value};

use crate::ident::{ident, is_reserved, method_ident};
use crate::imports;
use comline_codegen::opening::{Entry, Opening};
use comline_codegen::protocol::WireMapping;
use comline_codegen::{GenerateRequest, GeneratedFile, Mode, PackageMeta};

/// The request's wire entries: the class each one maps to in
/// TypeScript, by canonical name.
type Wire = BTreeMap<String, WireMapping>;

/// The npm package generated RPC code imports from. Not published yet — a
/// generated `lib` package declares this range and expects it resolvable
/// (`npm link`, a local registry, or a future publish). See
/// `ComlineProject/comline-typescript/runtime`.
pub(crate) const RUNTIME_PACKAGE: &str = "@comline/runtime";
pub(crate) const RUNTIME_VERSION: &str = "^0.1.0";

/// `std`'s own pre-generated bindings, referenced instead of inlined when
/// `external_std` is on — the npm counterpart of `comline_std`.
///
/// A semver range rather than the git pin `comline_std` uses: npm can't
/// install from a repository subdirectory, and `@comline/std` lives in
/// `comline-typescript/std-extra/`. So, like [`RUNTIME_PACKAGE`], this
/// resolves once published and through `npm link` until then.
pub(crate) const STD_PACKAGE: &str = "@comline/std";
pub(crate) const STD_VERSION: &str = "^0.1.0";

pub fn generate_typescript(req: &GenerateRequest) -> Result<Vec<GeneratedFile>> {
    // What this generator can't render at all is refused up front, every use
    // named, before a single file is produced.
    comline_codegen::features::refuse_unsupported("typescript", req, crate::SUPPORT)?;

    // Every wire entry the package uses (its format, each protocol's envelope
    // and handshake) has to be mapped to a class: an unmapped one is refused
    // here, before a file is produced, never rendered as something else.
    // MessagePack has no TypeScript mapping, but the support table has
    // already refused it.
    comline_codegen::wire::check(req)?;
    // And resolves to what it opens with, which rendering then relies on.
    // One in a connection set opens with what its set does, below.
    for (namespace, units) in &req.schemas {
        for unit in units {
            if let FrozenUnit::Protocol(unit_items::Protocol { name, parameters, .. }) = unit {
                if !in_a_set(req, namespace, name) {
                    Opening::of_protocol(req, parameters)?;
                }
            }
        }
    }
    // A protocol addressed by wire numbers, or running `comline.handshake@2`, has the
    // facts it needs; nothing is ever numbered by position instead.
    comline_codegen::facts::check(req)?;
    for connection in sets::of(req).unwrap_or_default() {
        Opening::of_connection(&connection.request, &connection.connection)?;
    }
    let codec = type_of(&req.wire, &req.wire_format);
    // JSON-RPC protocols sharing a connection whose bare method names one
    // side couldn't tell apart; a dependency's protocols aren't on it.
    connections::check_in(req)?;
    let external_std = req.external_std;

    // With `external_std`, std's schemas aren't this package's to emit - it
    // references `@comline/std` for them instead.
    //
    // Only *emission* is narrowed; `&req.schemas` stays the list every
    // reference is resolved against. `stdlib::split` carries that
    // distinction, and the "declare the dependency only if std was actually
    // there" subtlety with it.
    let std = stdlib::split(&req.schemas, external_std);
    let emitted = std.emitted.as_ref();

    // Every schema file names the range its output is for: the declared
    // version up, as far as it has been verified.
    let header = format!(
        "// Generated by Comline\n// For TypeScript {} or later; verified up to {}.\n",
        req.target.version,
        crate::VERSIONS.verified_up_to
    );

    // Before emitting anything: a name this generator is about to invent may
    // already mean something in the schema. The `{name}Error` suffix is the
    // easy one to hit - `error Foo` becomes `class FooError`, which collides
    // with a declared `struct FooError`. Checked for every schema first, so a
    // collision in the last one does not arrive after the earlier files are
    // already written.
    for (namespace, units) in emitted {
        collisions::check(namespace, units, derived_names(namespace, units, req))?;
    }
    let connections = package_connections(req, emitted);
    // The package's one connection, for a package without connection sets.
    let connection = connections.iter().find(|c| c.set.is_none());
    // The constants every file of the package would otherwise define for
    // itself, in a module of their own when more than one would.
    let wire = shared_constants(req, emitted, connection.is_some());
    let facts = PackageFacts { wire, connections: &connections };
    let package = connection.and_then(|c| package_module(&header, req, c, &facts));
    let mut set_modules: Vec<(String, String)> = Vec::new();
    for c in connections.iter().filter(|c| c.set.is_some()) {
        let module = c.module();
        // Core refuses the name too; this catches a request built by hand.
        if emitted.iter().any(|(ns, _)| comline_codegen::facts::namespace_segments(ns).next() == Some(module.as_str())) {
            return Err(eyre::eyre!(
                "a schema named `{module}` would take the module of the connection set `{}` - rename either",
                c.set.unwrap_or_default()
            ));
        }
        set_modules.extend(package_module(&header, req, c, &facts).map(|contents| (module, contents)));
    }
    // Loose files or a `src/` tree, the package module has a file of its own,
    // which a schema of that name would be.
    if package.is_some() && emitted.iter().any(|(namespace, _)| namespace == PACKAGE_MODULE) {
        return Err(eyre::eyre!(
            "a schema named `{PACKAGE_MODULE}` would be overwritten by the package's \
             `{PACKAGE_MODULE}.ts` (its `Services` and `serve`) - rename the schema"
        ));
    }
    if facts.wire.is_some() && emitted.iter().any(|(namespace, _)| namespace == WIRE_MODULE) {
        return Err(eyre::eyre!(
            "a schema named `{WIRE_MODULE}` would be overwritten by the package's \
             `{WIRE_MODULE}.ts` (its `Format` and `CONNECTION_IR_HASH`) - rename the schema"
        ));
    }

    match req.mode {
        Mode::Code => Ok(emitted
            .iter()
            .map(|(namespace, units)| {
                let source = schema_source(&header, namespace, units, req, external_std, &facts);
                // `code` mode has no manifest to add the dependency to, so
                // the file says what it needs - the same courtesy the Rust
                // generator extends for `Cargo.toml`.
                let contents = if source.contains(&format!("\"{STD_PACKAGE}/")) {
                    format!(
                        "// This file imports `{STD_PACKAGE}` - add it to your package.json:\n\
                         //   npm install {STD_PACKAGE}@{STD_VERSION}\n{source}"
                    )
                } else {
                    source
                };
                GeneratedFile {
                    path: PathBuf::from(format!("{namespace}.ts")),
                    contents,
                }
            })
            .chain(package.map(|contents| GeneratedFile {
                path: PathBuf::from(format!("{PACKAGE_MODULE}.ts")),
                contents,
            }))
            .chain(set_modules.into_iter().map(|(module, contents)| GeneratedFile {
                path: PathBuf::from(format!("{module}.ts")),
                contents,
            }))
            .chain(facts.wire.map(|constants| GeneratedFile {
                path: PathBuf::from(format!("{WIRE_MODULE}.ts")),
                contents: wire_module(&header, req, constants, codec),
            }))
            .collect()),

        Mode::Lib => {
            let tree = NamespaceTree::build(emitted, &TsLayout)?;

            // The render closure takes every schema in the request, not just
            // the ones in this tree: a reference resolves against all of
            // them, including an external `std` this package emits no file
            // for.
            let mut sources = tree.emit("src", &TsLayout, &|namespace, units| {
                schema_source(&header, namespace, units, req, external_std, &facts)
            });
            // How the package was generated, which a package linking it
            // checks (generation#180).
            {
                let root = sources
                    .iter_mut()
                    .find(|f| f.path == std::path::Path::new("src/index.ts"))
                    .ok_or_else(|| eyre::eyre!("no root barrel to put the generation fingerprint in"))?;
                root.contents.push_str(&format!(
                    "\n/** How this package was generated: the generator, its API revision and the\n \
                     * options that shape its types. A package linking this one checks it, beside\n \
                     * each schema's `IR_HASH`. */\n\
                     export const GENERATION_FINGERPRINT = {}n;\n",
                    crate::generator_for(&req.target.language).fingerprint(req).hex()
                ));
            }
            // The package module beside the schemas, its names at the root.
            if let Some(contents) = package {
                let root = sources
                    .iter_mut()
                    .find(|f| f.path == std::path::Path::new("src/index.ts"))
                    .ok_or_else(|| eyre::eyre!("no root barrel to export the package's `serve` from"))?;
                root.contents.push_str(&format!("export * from \"./{PACKAGE_MODULE}.js\";\n"));
                sources.push(GeneratedFile { path: PathBuf::from(format!("src/{PACKAGE_MODULE}.ts")), contents });
            }
            // A connection set's under its own name, as a schema's.
            for (module, contents) in set_modules {
                let root = sources
                    .iter_mut()
                    .find(|f| f.path == std::path::Path::new("src/index.ts"))
                    .ok_or_else(|| eyre::eyre!("no root barrel to export the connection sets from"))?;
                root.contents.push_str(&format!("export * as {module} from \"./{module}.js\";\n"));
                sources.push(GeneratedFile { path: PathBuf::from(format!("src/{module}.ts")), contents });
            }
            // The shared constants beside it, at the root too: through the
            // package module where there is one, which re-exports them.
            if let Some(constants) = facts.wire {
                if connection.is_none() {
                    let root = sources
                        .iter_mut()
                        .find(|f| f.path == std::path::Path::new("src/index.ts"))
                        .ok_or_else(|| eyre::eyre!("no root barrel to export the package's `Format` from"))?;
                    root.contents.push_str(&format!("export * from \"./{WIRE_MODULE}.js\";\n"));
                }
                sources.push(GeneratedFile {
                    path: PathBuf::from(format!("src/{WIRE_MODULE}.ts")),
                    contents: wire_module(&header, req, constants, codec),
                });
            }
            // What the package's entry says to start from.
            if let Some(entry) = entry_points(req, emitted, &connections) {
                let root = sources
                    .iter_mut()
                    .find(|f| f.path == std::path::Path::new("src/index.ts"))
                    .ok_or_else(|| eyre::eyre!("no root barrel to name the package's entry points in"))?;
                // After the generated header's own lines, before the exports.
                let at = root.contents.find("\n\n").map_or(0, |i| i + 2);
                root.contents.insert_str(at, &format!("{entry}\n"));
            }
            // A protocol needs the runtime. A type's `Layout` only names it
            // in an erased `import type`, so types alone make it an optional
            // peer: whoever encodes them has the runtime already.
            let layouts_only = [
                format!("import type {{ Layout }} from \"{RUNTIME_PACKAGE}\";"),
                format!("import type {{ Layout as $Layout }} from \"{RUNTIME_PACKAGE}\";"),
            ];
            let imports_runtime = |f: &GeneratedFile| {
                layouts_only
                    .iter()
                    .fold(f.contents.clone(), |contents, line| contents.replace(line, ""))
                    .contains(&format!("from \"{RUNTIME_PACKAGE}\""))
            };
            let runtime = if sources.iter().any(imports_runtime) {
                RuntimeDep::Required
            } else if sources.iter().any(|f| layouts_only.iter().any(|line| f.contents.contains(line))) {
                RuntimeDep::Peer
            } else {
                RuntimeDep::None
            };

            // Each mapped wire entry's package a file imports a class from,
            // beside the runtime and std, which are dependencies already.
            let mut mapped: Vec<(&str, Option<&str>)> = Vec::new();
            for mapping in req.wire.values() {
                let Some(package) = mapping.package.as_deref() else { continue };
                let imported = sources.iter().any(|f| f.contents.contains(&format!("from \"{package}\"")));
                if imported && package != RUNTIME_PACKAGE && package != STD_PACKAGE && !mapped.iter().any(|(p, _)| *p == package) {
                    mapped.push((package, mapping.version.as_deref()));
                }
            }

            let mut files = vec![
                GeneratedFile {
                    path: PathBuf::from("package.json"),
                    contents: package_json(&req.package, &req.target.version, runtime, std.needs_std_dependency, &mapped),
                },
                GeneratedFile {
                    path: PathBuf::from("tsconfig.json"),
                    contents: TSCONFIG.to_string(),
                },
            ];
            files.extend(sources);
            Ok(files)
        }
    }
}

/// What TypeScript decides differently about the `src/` tree
/// ([`comline_codegen::modules`] holds the rest).
///
/// Four things, and no more: the extension, a barrel *inside* each directory
/// rather than a file beside it (`src/std/index.ts`, not `src/std.ts`), the
/// `export * as` line, and the specifier that line needs — which is the one
/// place the child's own kind shows through, since a leaf is `./x.js` and a
/// grouping is `./x/index.js`.
///
/// Mirroring namespaces rather than flattening every name into the package
/// root is what makes a collision between, say, your own `Request` and
/// `std/http`'s impossible: TypeScript refuses ambiguous `export *`
/// re-exports (TS2308), and `std` is implicit in every package. Nothing is
/// reserved at the root — TypeScript has no equivalent of Rust's crate root.
struct TsLayout;

impl TreeLayout for TsLayout {
    fn ext(&self) -> &str {
        "ts"
    }

    /// Inside the directory, at every level: `src/index.ts`,
    /// `src/std/index.ts`. The root is not a special case.
    fn group_file(&self, prefix: &str, _is_root: bool) -> String {
        format!("{prefix}/index.ts")
    }

    fn declare_child(&self, segment: &str, child_is_leaf: bool) -> String {
        let module = if child_is_leaf {
            format!("./{segment}.js")
        } else {
            format!("./{segment}/index.js")
        };
        format!("export * as {segment} from \"{module}\";\n")
    }

    /// A node that is both a schema and a grouping would give
    /// `export * as <name>` two candidate modules and no way to choose.
    fn ambiguity_reason(&self, path: &str) -> String {
        format!(
            "the barrel's `export * as {}` has no single module to name",
            path.rsplit('/').next().unwrap_or(path)
        )
    }
}

const TSCONFIG: &str = "{\n\
    \x20 \"compilerOptions\": {\n\
    \x20   \"target\": \"ES2020\",\n\
    \x20   \"module\": \"NodeNext\",\n\
    \x20   \"moduleResolution\": \"NodeNext\",\n\
    \x20   \"outDir\": \"dist\",\n\
    \x20   \"rootDir\": \"src\",\n\
    \x20   \"declaration\": true,\n\
    \x20   \"strict\": true,\n\
    \x20   \"exactOptionalPropertyTypes\": true,\n\
    \x20   \"noUncheckedIndexedAccess\": true,\n\
    \x20   \"verbatimModuleSyntax\": true,\n\
    \x20   \"skipLibCheck\": true\n\
    \x20 },\n\
    \x20 \"include\": [\"src/**/*.ts\"]\n\
    }\n";

/// How a package depends on `@comline/runtime`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RuntimeDep {
    /// Nothing names it.
    None,
    /// Only erased type imports name it: an optional peer dependency.
    Peer,
    /// Code imports it: a dependency.
    Required,
}

/// The package's manifest. `typescript` is an optional peer dependency at the
/// declared version and up: npm then warns a consumer whose compiler is older,
/// and never refuses a newer one, which a ceiling would.
fn package_json(
    pkg: &PackageMeta,
    lang_version: &str,
    runtime: RuntimeDep,
    needs_std_dep: bool,
    mapped: &[(&str, Option<&str>)],
) -> String {
    let name = pkg.name.to_lowercase();
    let mut entries: Vec<String> = Vec::new();
    if runtime == RuntimeDep::Required {
        entries.push(format!("    \"{RUNTIME_PACKAGE}\": \"{RUNTIME_VERSION}\""));
    }
    if needs_std_dep {
        entries.push(format!("    \"{STD_PACKAGE}\": \"{STD_VERSION}\""));
    }
    // A wire entry's implementation: the package a mapping names, at the
    // version it asks for (any, if it asks for none).
    for (package, version) in mapped {
        entries.push(format!("    \"{package}\": \"{}\"", version.unwrap_or("*")));
    }
    let dep = if entries.is_empty() {
        String::new()
    } else {
        format!("\n  \"dependencies\": {{\n{}\n  }},", entries.join(",\n"))
    };
    let (runtime_peer, runtime_peer_meta) = if runtime == RuntimeDep::Peer {
        (
            format!("    \"{RUNTIME_PACKAGE}\": \"{RUNTIME_VERSION}\",\n"),
            format!("    \"{RUNTIME_PACKAGE}\": {{ \"optional\": true }},\n"),
        )
    } else {
        (String::new(), String::new())
    };
    format!(
        "{{\n\
        \x20 \"name\": \"{name}\",\n\
        \x20 \"version\": \"{}\",\n\
        \x20 \"type\": \"module\",\n\
        \x20 \"exports\": {{\n\
        \x20   \".\": {{\n\
        \x20     \"types\": \"./dist/index.d.ts\",\n\
        \x20     \"import\": \"./dist/index.js\"\n\
        \x20   }},\n\
        \x20   \"./*\": {{\n\
        \x20     \"types\": \"./dist/*.d.ts\",\n\
        \x20     \"import\": \"./dist/*.js\"\n\
        \x20   }}\n\
        \x20 }},\n\
        \x20 \"files\": [\"dist\", \"src\"],\n\
        \x20 \"scripts\": {{\n\
        \x20   \"build\": \"tsc\"\n\
        \x20 }},{dep}\n\
        \x20 \"peerDependencies\": {{\n{runtime_peer}\
        \x20   \"typescript\": \">={lang_version}\"\n\
        \x20 }},\n\
        \x20 \"peerDependenciesMeta\": {{\n{runtime_peer_meta}\
        \x20   \"typescript\": {{ \"optional\": true }}\n\
        \x20 }},\n\
        \x20 \"devDependencies\": {{\n\
        \x20   \"typescript\": \"^5.6.0\"\n\
        \x20 }}\n\
        }}\n",
        pkg.version
    )
}

/// One schema's `.ts` file: the cross-schema import header, then everything
/// the schema itself declares.
///
/// `namespace` is this schema's own (`"std/http"`), needed to place the
/// relative specifiers in the header; `schemas` is every schema in the
/// request, which is what a reference resolves against.
/// Every name this generator will invent for `units`, each described the way a
/// person reading a build failure needs it.
///
/// This is the half of collision checking that cannot live in
/// `comline-codegen`: what gets derived is a fact about *TypeScript* output.
/// The shapes differ from Rust's - there is no per-function error type and no
/// protocol-wide union here, but every `error` grows an `Error` suffix, which
/// Rust has no equivalent of. Keep it in step with the emitters below.
fn derived_names(namespace: &str, units: &[FrozenUnit], req: &GenerateRequest) -> Vec<Derived> {
    let mut derived = Vec::new();
    let mut any_protocol = false;
    let mut any_connection = false;
    let mut any_formatted = false;

    for unit in units {
        // `struct class` is `class_` in TypeScript, which a declared `class_`
        // would collide with.
        let name = match unit {
            FrozenUnit::Struct(unit_items::Struct { name, .. })
            | FrozenUnit::Enum(unit_items::Enum { name, .. })
            | FrozenUnit::TypeAlias(unit_items::TypeAlias { name, .. })
            | FrozenUnit::Error(unit_items::Error { name, imported_from: None, .. })
            | FrozenUnit::Constant(unit_items::Constant { name, .. })
            | FrozenUnit::Protocol(unit_items::Protocol { name, .. }) => Some(name),
            _ => None,
        };
        if let Some(name) = name.filter(|name| is_reserved(name)) {
            derived.push(Derived::new(ident(name), format!("`{name}`, a word TypeScript reserves")));
        }
        match unit {
            // `error Rude` -> `export class RudeError extends Error`, which a
            // declared `RudeError` of any kind would collide with.
            FrozenUnit::Error(unit_items::Error { name, .. }) => {
                derived.push(Derived::new(format!("{name}Error"), format!("the thrown class for error `{name}`")));
                derived.push(Derived::new(format!("{name}Layout"), format!("error `{name}`'s layout")));
            }
            FrozenUnit::Struct(unit_items::Struct { name, .. })
            | FrozenUnit::Enum(unit_items::Enum { name, .. })
            | FrozenUnit::TypeAlias(unit_items::TypeAlias { name, .. }) => {
                derived.push(Derived::new(format!("{name}Layout"), format!("`{name}`'s layout")));
            }
            FrozenUnit::Protocol(unit_items::Protocol {
                name: proto,
                functions,
                parameters,
                ..
            }) => {
                any_protocol = true;
                // One in a connection set runs on its set's wire, which the
                // set's module names and this file doesn't.
                let in_a_set = in_a_set(req, namespace, proto);
                any_formatted |= !in_a_set && uses_format(parameters, &req.wire);
                derived.push(Derived::new(
                    format!("{proto}Dispatcher"),
                    format!("protocol `{proto}`'s dispatcher"),
                ));
                if in_a_set || on_connection(req, parameters) {
                    any_connection |= !in_a_set;
                    derived.push(Derived::new(
                        format!("{proto}Sender"),
                        format!("protocol `{proto}`'s sender"),
                    ));
                } else {
                    derived.push(Derived::new(
                        format!("{proto}Client"),
                        format!("protocol `{proto}`'s client"),
                    ));
                    derived.push(Derived::new(
                        format!("serve{proto}"),
                        format!("protocol `{proto}`'s serve helper"),
                    ));
                }
                derived.push(Derived::new(
                    format!("{}_CALLS", screaming_snake(proto)),
                    format!("protocol `{proto}`'s call table"),
                ));
                for function in functions {
                    let FrozenUnit::Function(unit_items::Function {
                        name, arguments, ..
                    }) = function
                    else {
                        continue;
                    };
                    if !arguments.is_empty() {
                        derived.push(Derived::new(
                            format!("{proto}{}Params", pascal(name)),
                            format!("protocol `{proto}`, function `{name}`'s params type"),
                        ));
                        derived.push(Derived::new(
                            format!("{proto}{}ParamsLayout", pascal(name)),
                            format!("protocol `{proto}`, function `{name}`'s params layout"),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    if any_protocol {
        derived.push(Derived::new("IR_HASH", "the schema's IR hash constant"));
    }
    if any_connection {
        derived.push(Derived::new("CONNECTION_IR_HASH", "the package's connection hash constant"));
    }
    if any_formatted {
        derived.push(Derived::new("Format", "the package's codec"));
    }
    derived
}

fn schema_source(
    header: &str,
    namespace: &str,
    units: &[FrozenUnit],
    req: &GenerateRequest,
    external_std: bool,
    package: &PackageFacts,
) -> String {
    let schemas = &req.schemas;
    let wire = &req.wire;
    let types = TypeMapper::new(namespace, units, req, external_std);
    let errors = error_names(units);

    // The declarations, built before the headers: rendering them is what
    // tells `types` which imported names this file actually refers to, and
    // whether it declares a `Layout`.
    let mut decls = String::new();
    for unit in units {
        match unit {
            FrozenUnit::Struct(unit_items::Struct { name, fields, parameters, .. }) => {
                decls.push_str(&interface(name, fields, &types));
                decls.push_str(&struct_layout(name, fields, max_depth(parameters), &types));
            }
            FrozenUnit::Error(unit_items::Error {
                name,
                fields,
                ordinal,
                ..
            }) => {
                decls.push_str(&interface(name, fields, &types));
                decls.push_str(&fields_layout(name, fields, &types));
                decls.push_str(&error_class(name, *ordinal));
            }
            FrozenUnit::Enum(unit_items::Enum { name, variants, .. }) => {
                decls.push_str(&string_enum(name, variants));
                let names: Vec<String> = variants
                    .iter()
                    .filter_map(|v| match v {
                        FrozenUnit::EnumVariant(v, _) => Some(format!("\"{v}\"")),
                        _ => None,
                    })
                    .collect();
                decls.push_str(&types.layout_decl(name, &format!("{{ enum: [{}] }}", names.join(", "))));
            }
            FrozenUnit::TypeAlias(unit_items::TypeAlias { name, target, .. }) => {
                decls.push_str(&type_alias(name, target, &types));
                decls.push_str(&types.layout_decl(name, &types.layout(target, true)));
                decls.push_str(&branded_factory(name, target, &types));
            }
            FrozenUnit::Constant(unit_items::Constant {
                docstring,
                name,
                ty,
                value,
                ..
            }) => {
                decls.push_str(&constant(docstring.as_deref(), name, ty, value.as_ref(), namespace, schemas));
            }
            FrozenUnit::Protocol(unit_items::Protocol {
                name,
                functions,
                parameters,
                ..
            }) => {
                let on: Vec<&EmittedConnection> =
                    package.connections.iter().filter(|c| c.covers(namespace, name)).collect();
                let (req, parameters) = package.view(req, namespace, name, parameters);
                // `facts::check` has vouched for every protocol that needs facts.
                let addressing = on_connection(req, parameters)
                    .then(|| {
                        comline_codegen::facts::addressing_in(
                            req,
                            namespace,
                            name,
                            parameters,
                            functions,
                        )
                        .ok()
                    })
                    .flatten();
                // An envelope that names its calls does so bare, or qualified by
                // protocol.
                let method_names = MethodNames::of_protocol(parameters);
                decls.push_str(&protocol(
                    name,
                    namespace,
                    functions,
                    parameters,
                    &envelope_choice(parameters, req, &types),
                    method_names,
                    addressing,
                    &errors,
                    &types,
                    &on,
                    package.wire.map(|_| relative_specifier(namespace, WIRE_MODULE)),
                ));
            }
            _ => {}
        }
    }

    let has_protocol = units
        .iter()
        .any(|u| matches!(u, FrozenUnit::Protocol(unit_items::Protocol { .. })));

    // Which envelopes the protocols in this file reach for: the lockstep ones
    // only, since a protocol on a connection names none of its own.
    let protocols = || {
        units.iter().filter_map(|u| match u {
            FrozenUnit::Protocol(unit_items::Protocol { name, parameters, .. }) => {
                Some((name, package.view(req, namespace, name, parameters)))
            }
            _ => None,
        })
    };
    let picks: Vec<EnvelopeChoice> = protocols()
        .filter(|(_, (req, parameters))| !on_connection(req, parameters))
        .map(|(_, (req, parameters))| envelope_choice(parameters, req, &types))
        .collect();
    let has_lockstep = !picks.is_empty();
    let has_connection = protocols().any(|(_, (req, parameters))| on_connection(req, parameters));
    // What the file needs of the package's wire: a protocol in a connection
    // set runs on its set's, whose module defines it.
    let needs = constants_of(namespace, units, req);

    // The runtime import and the `IR_HASH` const, which only depend on the
    // schema's own shape.
    let mut runtime_import = String::new();
    let mut external: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut ir_hash = String::new();
    if has_protocol {
        let mut values = Vec::new();
        if has_lockstep {
            values.extend(["Client", "Server"]);
        }
        values.extend(["RuntimeError", "resolveKind"]);
        // Only a protocol the package reaches is checked against its facts: a
        // dependency's is addressed by position, so has nothing to check.
        if protocols().any(|(name, (req, parameters))| {
            on_connection(req, parameters)
                && connections::reached(req.packages(), namespace, name)
                && opening(req, parameters).per_protocol
        }) {
            values.push("checkCall");
        }
        values.extend(types.checks());
        // Each lockstep envelope's class, then the package's codec, and the
        // codec of one that writes a grammar: the runtime's from the runtime
        // import, any other package's from an import of its own.
        for pick in picks.iter().filter(|p| p.own_format.is_none()).chain(picks.iter().filter(|p| p.own_format.is_some())) {
            import_class(wire, &pick.name, &mut values, &mut external);
        }
        // The package's codec, where this file defines `Format` itself.
        if needs.format && package.wire.is_none() {
            import_class(wire, &req.wire_format, &mut values, &mut external);
        }
        for format in picks.iter().filter_map(|p| p.own_format.as_deref()) {
            import_class(wire, format, &mut values, &mut external);
        }
        // A lockstep protocol's own handshake, which its helpers construct.
        for (name, _) in picks.iter().filter_map(|p| p.handshake.as_ref()) {
            import_class(wire, name, &mut values, &mut external);
        }
        if picks.iter().any(|p| p.no_handshake) {
            values.push("NoHandshake");
        }
        runtime_import.push_str("import {\n");
        for v in values {
            runtime_import.push_str(&format!("    {},\n", types.binding(v)));
        }
        let mut type_names = vec!["Codec"];
        if has_connection {
            type_names.push("Connection");
        }
        type_names.push("Dispatch");
        if has_lockstep {
            type_names.push("Envelope");
        }
        type_names.push("Kind");
        if types.declares_layouts() {
            type_names.push("Layout");
        }
        if has_connection {
            type_names.push("Peer");
        }
        type_names.push("Reply");
        if has_lockstep {
            type_names.push("Transport");
        }
        for t in type_names {
            runtime_import.push_str(&format!("    type {},\n", types.binding(t)));
        }
        runtime_import.push_str("} from \"@comline/runtime\";\n\n");
        runtime_import.push_str(&external_imports(&external, |name| types.binding(name)));
        // Its helpers' default codec, from where the package defines it.
        if package.wire.is_some() && picks.iter().any(|p| p.own_format.is_none()) {
            runtime_import.push_str(&format!(
                "import {{ Format }} from \"{}\";\n\n",
                relative_specifier(namespace, WIRE_MODULE)
            ));
        }

        ir_hash.push_str(&format!(
            "/** Canonical digest of the frozen IR this file was generated from — the\n\
             *  two ends of a connection must agree on it. */\n\
             export const IR_HASH = {:#018x}n;\n\n",
            schema_ir_hash(units)
        ));
        // Defined here unless the package keeps them in a module of their own.
        if needs.connection_hash && package.wire.is_none() {
            ir_hash.push_str(&format!(
                "/** Digest of every schema in the package — what a connection's handshake\n\
                 *  checks, so both ends agree on each protocol's number. */\n\
                 export const CONNECTION_IR_HASH = {:#018x}n;\n\n",
                connections::connection_ir_hash(schemas)
            ));
        }
        if needs.format && package.wire.is_none() {
            ir_hash.push_str(&format!(
                "/** The package's wire format (`wire.format`): what this file's helpers\n\
                 *  encode with, and what the peer has to speak too. */\n\
                 export const Format: {codec_t} = new {codec}();\n\n",
                codec_t = types.rt("Codec"),
                codec = class_ref(wire, &req.wire_format, &types),
            ));
        }
    } else {
        // A branded alias's factory calls a runtime check, a value import;
        // a `Layout` is only a type.
        let checks = types.checks();
        if !checks.is_empty() {
            let mut names: Vec<String> = checks.iter().map(|c| types.binding(c)).collect();
            if types.declares_layouts() {
                names.push(format!("type {}", types.binding("Layout")));
            }
            runtime_import.push_str(&format!("import {{ {} }} from \"{RUNTIME_PACKAGE}\";\n\n", names.join(", ")));
        } else if types.declares_layouts() {
            runtime_import.push_str(&format!("import type {{ {} }} from \"{RUNTIME_PACKAGE}\";\n\n", types.binding("Layout")));
        }
    }

    // External package first, then relative imports, then the file's own
    // content - the order a hand-written module would use.
    let mut output = format!("{header}\n");
    output.push_str(&runtime_import);
    output.push_str(&types.import_header(namespace));
    output.push_str(&ir_hash);
    output.push_str(&decls);
    output
}

// ── data types ─────────────────────────────────────────────────────────────

/// `export type NAME = TARGET;` - transparent like Rust's own `type` (not a
/// newtype): `ts_type` already maps any type to a real TS type
/// expression, named or primitive, so this is the same mapping every field
/// already goes through, just at the top level of the file instead of
/// inside an interface.
fn type_alias(name: &str, target: &TypeRef, types: &TypeMapper) -> String {
    if let Some(bound) = string_bound(target) {
        // A bounded string, named: a branded `string` (char-strings.md,
        // level 2), so a value of the type comes only from its checked
        // factory or from a decoder, which checks it too.
        let name = ident(name);
        return format!(
            "/** A string of {}: make one with `{name}.from`. */\n\
             export type {name} = string & {{ readonly __brand: \"{name}\" }};\n\n",
            bound.describe()
        );
    }
    format!("export type {} = {};\n\n", ident(name), types.ts_type(target))
}

/// What a bounded string (`char[max N]`, `char[N]`) allows.
#[derive(Clone, Copy)]
enum StringBound {
    Max(u64),
    Exactly(u64),
}

impl StringBound {
    fn describe(self) -> String {
        match self {
            StringBound::Max(n) => format!("at most {n} {}", if n == 1 { "character" } else { "characters" }),
            StringBound::Exactly(n) => format!("exactly {n} {}", if n == 1 { "character" } else { "characters" }),
        }
    }
}

/// The bound of `ty` if it's a bounded string: an array of `char` with a
/// maximum or a length.
fn string_bound(ty: &TypeRef) -> Option<StringBound> {
    match ty {
        TypeRef::Array { element, length, max } if **element == TypeRef::Primitive(PrimitiveType::Char) => {
            match (length, max) {
                (Some(n), _) => Some(StringBound::Exactly(*n)),
                (None, Some(n)) => Some(StringBound::Max(*n)),
                (None, None) => None,
            }
        }
        _ => None,
    }
}

/// The checked factory beside a branded alias: `Name.from(s)` gives `s` as a
/// `Name`, or throws the runtime's `boundExceeded` (or `serialization`, for
/// too few characters in a `char[N]`) when it isn't one.
fn branded_factory(name: &str, target: &TypeRef, types: &TypeMapper) -> String {
    let Some(bound) = string_bound(target) else {
        return String::new();
    };
    let name = ident(name);
    let check = match bound {
        StringBound::Max(n) => format!("{}(value, {n})", types.check("checkChars")),
        StringBound::Exactly(n) => format!("{}(value, {n})", types.check("checkCharsExact")),
    };
    format!(
        "export const {name} = {{\n\
        \x20   /** `value` as a `{name}`; throws a `RuntimeError` unless it holds {}. */\n\
        \x20   from(value: string): {name} {{\n\
        \x20       {check};\n\
        \x20       return value as {name};\n\
        \x20   }},\n\
        }};\n\n",
        bound.describe()
    )
}

/// A struct's `@max_depth`, if it has one: how deep a type that contains
/// itself may nest.
fn max_depth(parameters: &[FrozenUnit]) -> Option<i64> {
    parameters.iter().find_map(|p| match p {
        FrozenUnit::Property { name, value: comline_core::schema::ir::frozen::unit::ConfigValue::Integer(d) }
            if name == "max_depth" =>
        {
            Some(*d)
        }
        _ => None,
    })
}

/// `const MAX_RETRIES: u8 = 5` -> `export const MAX_RETRIES = 5;`.
///
/// Declarations used to vanish here: a schema of nothing but constants
/// generated an empty file. The IR carries the declared type next to the
/// literal, so a `u8` constant and a `u64` one stay distinguishable.
///
/// **No type annotation, deliberately.** TypeScript has no `u8`, so
/// annotating would mean writing `number` and throwing away what the
/// inferred literal type (`5`) already says more precisely. The exception is
/// a 64- or 128-bit integer, which [`primitive_ts_type`] maps to `bigint` and
/// which therefore needs the `n` suffix on the literal to *be* one.
fn constant(
    docstring: Option<&str>,
    name: &str,
    ty: &TypeRef,
    value: Option<&Literal>,
    namespace: &str,
    schemas: &[(String, Vec<FrozenUnit>)],
) -> String {
    // Validation refuses a constant that isn't a primitive with a value of
    // its type, so neither early return is reachable from a real build.
    let Some(primitive) = ty.as_primitive() else {
        return String::new();
    };
    // A constant can name another, or an integer type's bound (core#168):
    // it's emitted with the value that comes to, as a literal is.
    let Some(Ok(value)) = value.map(|literal| Validation::new(schemas).value(namespace, literal)) else {
        return String::new();
    };
    let value = match (primitive, value) {
        (PrimitiveType::String, Value::String(text)) => format!("{text:?}"),
        // `bigint` is a distinct type from `number`, and `7` is not one.
        (p, Value::Integer(i)) if is_wide(p) => format!("{i}n"),
        (p, Value::Integer(i)) if p.is_integer() || p.is_float() => i.to_string(),
        (PrimitiveType::Bool, Value::Bool(b)) => b.to_string(),
        _ => return String::new(),
    };

    let mut s = String::new();
    // A docstring is carried as JSDoc so editors show it. Note that structs,
    // enums and protocols still drop theirs - a separate gap, not one this
    // should quietly match.
    if let Some(doc) = docstring.filter(|d| !d.trim().is_empty()) {
        s.push_str("/**\n");
        for line in doc.lines() {
            s.push_str(&format!(" * {line}\n"));
        }
        s.push_str(" */\n");
    }
    s.push_str(&format!("export const {} = {value};\n\n", ident(name)));
    s
}

fn interface(name: &str, fields: &[FrozenUnit], types: &TypeMapper) -> String {
    let mut s = format!("export interface {} {{\n", ident(name));
    for field in fields {
        if let FrozenUnit::Field(unit_items::Field {
            name,
            ty,
            optional,
            ..
        }) = field
        {
            let opt = if *optional { "?" } else { "" };
            s.push_str(&format!("    {name}{opt}: {};\n", types.ts_type(ty)));
        }
    }
    s.push_str("}\n\n");
    s
}

/// A struct's `Layout`: its fields', under its depth limit if it has one.
fn struct_layout(name: &str, fields: &[FrozenUnit], depth: Option<i64>, types: &TypeMapper) -> String {
    let Some(depth) = depth else {
        return fields_layout(name, fields, types);
    };
    types.layout_decl(name, &format!("{{ depth: {depth}, of: {} }}", fields_struct(fields, types)))
}

/// The `Layout` of a struct, an `error` or a params interface: its fields,
/// in declaration order, an optional one wrapped.
fn fields_layout(name: &str, fields: &[FrozenUnit], types: &TypeMapper) -> String {
    let members: Vec<(&str, &TypeRef, bool)> = fields
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Field(unit_items::Field { name, ty, optional, .. }) => Some((name.as_str(), ty, *optional)),
            _ => None,
        })
        .collect();
    args_layout(name, &members, types)
}

fn fields_struct(fields: &[FrozenUnit], types: &TypeMapper) -> String {
    let members: Vec<(&str, &TypeRef, bool)> = fields
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Field(unit_items::Field { name, ty, optional, .. }) => Some((name.as_str(), ty, *optional)),
            _ => None,
        })
        .collect();
    args_struct(&members, types)
}

fn args_layout(name: &str, fields: &[(&str, &TypeRef, bool)], types: &TypeMapper) -> String {
    types.layout_decl(name, &args_struct(fields, types))
}

fn args_struct(fields: &[(&str, &TypeRef, bool)], types: &TypeMapper) -> String {
    let members: Vec<String> = fields
        .iter()
        .map(|(field, ty, optional)| {
            let layout = types.layout(ty, true);
            let layout = if *optional { format!("{{ option: {layout} }}") } else { layout };
            format!("[\"{field}\", {layout}]")
        })
        .collect();
    format!("{{ struct: [{}] }}", members.join(", "))
}

/// The throwable for an `error`: a provider `throw`s `new <Name>Error(data)`;
/// the dispatcher catches it and the client re-raises it, both keyed by
/// `<Name>Error.ordinal`.
fn error_class(name: &str, ordinal: u16) -> String {
    let ty = ident(name);
    format!(
        "export class {name}Error extends Error {{\n\
        \x20   static readonly ordinal = {ordinal};\n\
        \x20   readonly data: {ty};\n\
        \x20   constructor(data: {ty}) {{\n\
        \x20       super(\"{name}\");\n\
        \x20       this.data = data;\n\
        \x20       this.name = \"{name}Error\";\n\
        \x20   }}\n\
        }}\n\n"
    )
}

/// An `enum` as a `const` object of its variants' wire names, and the union
/// of those names as a type of the same name.
fn string_enum(name: &str, variants: &[FrozenUnit]) -> String {
    let name = ident(name);
    let mut s = format!("export const {name} = {{\n");
    for variant in variants {
        if let FrozenUnit::EnumVariant(v, _) = variant {
            s.push_str(&format!("    {v}: \"{v}\",\n"));
        }
    }
    s.push_str(&format!("}} as const;\nexport type {name} = (typeof {name})[keyof typeof {name}];\n\n"));
    s
}

// ── envelope selection ──────────────────────────────────────────────────────

/// What a protocol opens with, as this file writes it: the kernel's
/// [`Opening`], each entry by the class it maps to.
struct EnvelopeChoice {
    /// The wire entry's canonical name: `comline.call@2`, `jsonrpc@1`, or a
    /// namespaced one.
    name: String,
    /// The class it maps to: `Call1Envelope`, `JsonRpcEnvelope`.
    ctor: String,
    /// The class it runs on a connection with, unless that's the one
    /// `Connection` defaults to ([`connection_envelope`]).
    connection: Option<String>,
    /// The canonical name of the format it encodes with when it writes a
    /// grammar of its own (JSON); `None` for the package's `Format`.
    own_format: Option<String>,
    /// What its helpers encode with when not told: that format's codec, or
    /// the package's `Format`.
    codec: String,
    /// No handshake runs (`@handshake = "none"`): the runtime's
    /// `NoHandshake` is passed.
    no_handshake: bool,
    /// The protocol's handshake when it isn't the one the runtime defaults
    /// to: its canonical name and the class it maps to.
    handshake: Option<(String, String)>,
}

/// What a protocol with these `parameters` opens with. `generate_typescript`
/// has made sure every protocol's resolves.
fn opening<'r>(req: &'r GenerateRequest, parameters: &[FrozenUnit]) -> Opening<'r> {
    Opening::of_protocol(req, parameters).expect("checked before rendering")
}

fn envelope_choice(parameters: &[FrozenUnit], req: &GenerateRequest, types: &TypeMapper) -> EnvelopeChoice {
    let wire = &req.wire;
    let opening = opening(req, parameters);
    let own_format = opening.grammar.as_ref().map(|_| opening.format.name.to_string());
    EnvelopeChoice {
        name: opening.envelope.name.to_string(),
        ctor: class_ref(wire, opening.envelope.name, types),
        connection: connection_envelope(opening.envelope).map(str::to_string),
        codec: match &own_format {
            Some(format) => format!("new {}()", class_ref(wire, format, types)),
            None => "Format".to_string(),
        },
        own_format,
        no_handshake: opening.handshake.is_none(),
        handshake: opening
            .handshake
            .filter(|handshake| !is_runtime_class(*handshake, RUNTIME_HANDSHAKE))
            .map(|handshake| (handshake.name.to_string(), class_ref(wire, handshake.name, types))),
    }
}

/// The handshake class the runtime's `Client`, `Server` and `Connection` run
/// when none is passed.
const RUNTIME_HANDSHAKE: &str = "Handshake1";

/// The envelope class the runtime's `Connection` uses when none is passed.
const RUNTIME_CONNECTION_ENVELOPE: &str = "Call2Envelope";

/// Whether `entry` maps to the runtime's own `class`.
fn is_runtime_class(entry: Entry, class: &str) -> bool {
    entry.mapping.package.as_deref() == Some(RUNTIME_PACKAGE) && entry.mapping.type_path == class
}

/// The class a connection on `envelope` is given: the one it maps to, or
/// `None` where that's what `Connection` defaults to. The runtime has a
/// second class for JSON-RPC on a connection, beside the lockstep one its
/// mapping names.
fn connection_envelope(envelope: Entry<'_>) -> Option<&str> {
    if is_runtime_class(envelope, RUNTIME_CONNECTION_ENVELOPE) {
        None
    } else if is_runtime_class(envelope, "JsonRpcEnvelope") {
        Some("JsonRpcConnectionEnvelope")
    } else {
        Some(&envelope.mapping.type_path)
    }
}

/// Whether a protocol with these `parameters` is on a connection of `req`'s.
fn on_connection(req: &GenerateRequest, parameters: &[FrozenUnit]) -> bool {
    connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters)
}

/// Whether the protocol `namespace::name` is in a connection set.
fn in_a_set(req: &GenerateRequest, namespace: &str, name: &str) -> bool {
    req.connection_sets.iter().any(|set| sets::member(set, namespace, name).is_some())
}

/// Whether a protocol encodes with the package's `Format`: its envelope
/// carries bytes, and writes no grammar of its own.
fn uses_format(parameters: &[FrozenUnit], wire: &Wire) -> bool {
    comline_codegen::wire::grammar(wire, WireKind::Envelope, &connections::envelope_name(parameters)).is_none()
}

/// The class the wire entry `name` maps to, as this file refers to it: under the
/// alias it's imported as when a schema name here takes its name.
fn class_ref(wire: &Wire, name: &str, types: &TypeMapper) -> String {
    let class = type_of(wire, name);
    match wire.get(name).and_then(|mapping| mapping.package.as_ref()) {
        Some(_) => types.rt(class),
        None => class.to_string(),
    }
}

/// Import the class the wire entry `name` maps to: into `runtime` (the runtime
/// import's names) when the runtime provides it, under its package in
/// `external` when another package does. A mapping naming no package
/// imports nothing: the class is in scope already. Each class once.
fn import_class<'a>(
    wire: &'a Wire,
    name: &str,
    runtime: &mut Vec<&'a str>,
    external: &mut BTreeMap<&'a str, Vec<&'a str>>,
) {
    let Some(mapping) = wire.get(name) else { return };
    let class = mapping.type_path.as_str();
    let into = match mapping.package.as_deref() {
        Some(RUNTIME_PACKAGE) => runtime,
        Some(package) => external.entry(package).or_default(),
        None => return,
    };
    if !into.contains(&class) {
        into.push(class);
    }
}

/// One import per package other than the runtime that a mapped wire entry's
/// class comes from, in package order. Empty when there's none, as there is
/// for the official wire entries.
fn external_imports(external: &BTreeMap<&str, Vec<&str>>, binding: impl Fn(&str) -> String) -> String {
    let mut s = String::new();
    for (package, classes) in external {
        let classes: Vec<String> = classes.iter().map(|class| binding(class)).collect();
        s.push_str(&format!("import {{ {} }} from \"{package}\";\n", classes.join(", ")));
    }
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

// ── the package's connection ───────────────────────────────────────────────

/// The package module's file, beside the schemas: `connection.ts`. A
/// connection set's is `<set>_connection.ts`.
const PACKAGE_MODULE: &str = "connection";

/// The shared constants' module, beside the package module: `wire.ts`.
const WIRE_MODULE: &str = "wire";

/// A connection of the package's, its only one or a set's, as this package
/// emits it: what each side provides is narrowed to the protocols whose schemas
/// are emitted here (an external `std` provides nothing).
struct EmittedConnection<'r> {
    /// The connection set it's for; `None` for the package's one connection.
    set: Option<&'r str>,
    /// The request it's generated from: the package's, or the one of the set's
    /// protocols on the set's wire. Its schemas aren't the package's then: a
    /// hash of those is of the package's request.
    request: Cow<'r, GenerateRequest>,
    package: connections::PackageConnection,
    server: Vec<connections::Provided>,
    client: Vec<connections::Provided>,
}

impl EmittedConnection<'_> {
    /// Its module's name, which is its file's: `connection`, `admin_connection`.
    fn module(&self) -> String {
        match self.set {
            Some(set) => format!("{set}_{PACKAGE_MODULE}"),
            None => PACKAGE_MODULE.to_string(),
        }
    }

    /// Whether it provides the protocol `namespace::name`, on either side.
    fn covers(&self, namespace: &str, name: &str) -> bool {
        self.server.iter().chain(&self.client).any(|p| p.namespace == namespace && p.name == name)
    }

    /// What the protocol `namespace::name` states on this connection: its
    /// envelope and handshake are the connection's.
    fn parameters(&self, namespace: &str, name: &str) -> Option<&[FrozenUnit]> {
        let schemas = self.request.schemas.iter().filter(|(ns, _)| ns == namespace);
        schemas.flat_map(|(_, units)| units).find_map(|unit| match unit {
            FrozenUnit::Protocol(protocol) if protocol.name == name => Some(protocol.parameters.as_slice()),
            _ => None,
        })
    }
}

/// Every connection of the package: its one, or one per connection set. None
/// when no protocol this package emits is on a connection, or when its
/// protocols don't share one (`comline generation` says why). `facts::check`
/// has refused a set whose protocols don't.
fn package_connections<'r>(
    req: &'r GenerateRequest,
    emitted: &[(String, Vec<FrozenUnit>)],
) -> Vec<EmittedConnection<'r>> {
    let emitted_only = |side: &[connections::Provided]| -> Vec<connections::Provided> {
        side.iter().filter(|p| emitted.iter().any(|(ns, _)| *ns == p.namespace)).cloned().collect()
    };
    sets::of(req)
        .unwrap_or_default()
        .into_iter()
        .map(|sets::Connection { set, request, connection }| EmittedConnection {
            set: set.map(|set| set.name.as_str()),
            request,
            server: emitted_only(&connection.server),
            client: emitted_only(&connection.client),
            package: connection,
        })
        .filter(|c| !c.server.is_empty() || !c.client.is_empty())
        .collect()
}

/// Which of the package-wide constants a file defines for itself.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Constants {
    /// `Format`, the package's codec.
    format: bool,
    /// `CONNECTION_IR_HASH`, the digest of every schema in the package.
    connection_hash: bool,
}

/// What a schema file defines of them when nothing is shared: `Format` for a
/// protocol that encodes with the package's format, `CONNECTION_IR_HASH` for
/// one on a connection. One in a connection set needs neither: its set's module
/// has both.
fn constants_of(namespace: &str, units: &[FrozenUnit], req: &GenerateRequest) -> Constants {
    let mut constants = Constants::default();
    for unit in units {
        if let FrozenUnit::Protocol(unit_items::Protocol { name, parameters, .. }) = unit {
            if in_a_set(req, namespace, name) {
                continue;
            }
            constants.format |= uses_format(parameters, &req.wire);
            constants.connection_hash |= on_connection(req, parameters);
        }
    }
    constants
}

/// What the files of the package would each define for themselves - every
/// protocol file that needs them, and the package module, which defines both -
/// when it is more than one file: those go in a module of their own, which
/// they import from. A lone file keeps its own, so a package of one protocol
/// file reads as it always did.
///
/// A module of their own rather than `connection.ts`: the package module
/// imports every protocol's file (it builds their dispatchers), so a protocol
/// file importing it back would be an import cycle.
fn shared_constants(req: &GenerateRequest, emitted: &[(String, Vec<FrozenUnit>)], has_package_module: bool) -> Option<Constants> {
    let mut formats = usize::from(has_package_module);
    let mut hashes = usize::from(has_package_module);
    for (namespace, units) in emitted {
        let constants = constants_of(namespace, units, req);
        formats += usize::from(constants.format);
        hashes += usize::from(constants.connection_hash);
    }
    // One digest is defined once whoever needs it, and so is the format.
    (formats > 1 || hashes > 1).then_some(Constants { format: formats > 0, connection_hash: hashes > 0 })
}

/// What a schema file needs to know about the package it is part of.
struct PackageFacts<'c, 'r> {
    /// The constants defined in the module of their own, when there is one.
    wire: Option<Constants>,
    /// The package's connections. A protocol on one has its dispatcher built by
    /// that module's `provideServices`, not by a user.
    connections: &'c [EmittedConnection<'r>],
}

impl PackageFacts<'_, '_> {
    /// What the protocol `namespace::name` runs on: the package's request and
    /// its own `parameters`, or for one in connection sets, a set's. What's
    /// generated for it is the same whichever set that is: its calls carry the
    /// numbers it has in the package, and its codec is the connection's.
    fn view<'a>(
        &'a self,
        req: &'a GenerateRequest,
        namespace: &str,
        name: &str,
        parameters: &'a [FrozenUnit],
    ) -> (&'a GenerateRequest, &'a [FrozenUnit]) {
        let set = self.connections.iter().find(|c| c.set.is_some() && c.covers(namespace, name));
        set.and_then(|c| Some((&*c.request, c.parameters(namespace, name)?))).unwrap_or((req, parameters))
    }
}

/// The module of shared constants: the package's wire format and the digest
/// of every schema in it.
fn wire_module(header: &str, req: &GenerateRequest, constants: Constants, codec: &str) -> String {
    let wire = &req.wire;
    let mut values: Vec<&str> = Vec::new();
    let mut external: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    if constants.format {
        import_class(wire, &req.wire_format, &mut values, &mut external);
    }
    let mut s = format!("{header}\n");
    if constants.format {
        s.push_str("import {\n");
        for v in &values {
            s.push_str(&format!("    {v},\n"));
        }
        s.push_str("    type Codec,\n} from \"@comline/runtime\";\n");
        s.push_str(&external_imports(&external, str::to_string));
        if external.is_empty() {
            s.push('\n');
        }
        s.push_str(&format!(
            "/** The package's wire format (`wire.format`). */\n\
             export const Format: Codec = new {codec}();\n\n"
        ));
    }
    if constants.connection_hash {
        s.push_str(&format!(
            "/** Digest of every schema in the package — what a connection's handshake\n\
             *  checks, so both ends agree on each protocol's number. */\n\
             export const CONNECTION_IR_HASH = {:#018x}n;\n",
            connections::connection_ir_hash(&req.schemas)
        ));
    }
    s
}

/// A package module's source: `connection.ts`, or a connection set's. `whole` is
/// the package's request, whose schemas both ends' digests are of.
fn package_module(
    header: &str,
    whole: &GenerateRequest,
    connection: &EmittedConnection,
    facts: &PackageFacts,
) -> Option<String> {
    let package = &connection.package;
    let req = &*connection.request;
    let codec = type_of(&req.wire, &req.wire_format);
    let this = connection.module();
    // A set's format is its own, so nothing shares it.
    let shared = facts.wire.is_some() && connection.set.is_none();
    let (server, client) = (&connection.server, &connection.client);
    // `generate_typescript` has made sure it resolves.
    let opening = Opening::of_connection(req, package).ok()?;
    let unverified = opening.handshake.is_none();
    let per_protocol = opening.per_protocol;
    // Each schema the module reaches, under a name of its own.
    let module = |namespace: &str| format!("ns_{}", namespace.replace(['/', ':', '-', '.'], "_"));

    let wire = &req.wire;
    let mut values = vec!["Connection"];
    let mut external: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    // One that writes a grammar of its own encodes with a format writing it.
    let own_format = opening.grammar.is_some();
    let connection_codec =
        if own_format { format!("new {}()", opening.format.mapping.type_path) } else { "Format".to_string() };
    if own_format {
        import_class(wire, opening.format.name, &mut values, &mut external);
    }
    let envelope_class = connection_envelope(opening.envelope);
    match envelope_class {
        // The runtime's second class for JSON-RPC, which no mapping names.
        Some(class) if class != opening.envelope.mapping.type_path => values.push(class),
        Some(_) => import_class(wire, opening.envelope.name, &mut values, &mut external),
        None => {}
    }
    // The format's class, unless the shared module holds the constant.
    if !shared {
        import_class(wire, &req.wire_format, &mut values, &mut external);
    }
    if unverified {
        values.push("NoHandshake");
    }
    // A handshake the runtime doesn't default to is passed in, built from the
    // package's facts if it compares per protocol.
    let passed = opening.handshake.filter(|h| per_protocol || !is_runtime_class(*h, RUNTIME_HANDSHAKE));
    if let Some(handshake) = passed {
        import_class(wire, handshake.name, &mut values, &mut external);
    }
    let custom = passed.filter(|_| !per_protocol).map(|h| h.mapping.type_path.as_str());
    if per_protocol {
        values.push("Negotiated");
        values.push("buildHello");
        values.push("providedEntries");
        values.push("accepts");
    }
    // What `hello_parts` has vouched for: every protocol the package's `Services`
    // provide has its entry, from which each end's Hello is built.
    let parts = if per_protocol { Some(comline_codegen::facts::hello_parts(req, package).ok()?) } else { None };
    let mut s = format!("{header}\n{}\nimport {{\n", entry_doc(&connection_entry(req, connection, Spelling::Beside), false));
    for v in &values {
        s.push_str(&format!("    {v},\n"));
    }
    if !shared {
        s.push_str("    type Codec,\n");
    }
    if per_protocol {
        s.push_str("    type Peer,\n    type ProtocolEntry,\n");
    }
    s.push_str("    type Transport,\n} from \"@comline/runtime\";\n");
    s.push_str(external_imports(&external, str::to_string).trim_end_matches('\n'));
    if !external.is_empty() {
        s.push('\n');
    }
    let namespaces: BTreeSet<&str> = server.iter().chain(client.iter()).map(|p| p.namespace.as_str()).collect();
    for namespace in &namespaces {
        s.push_str(&format!(
            "import * as {} from \"{}\";\n",
            module(namespace),
            relative_specifier(&this, namespace)
        ));
    }
    if shared {
        // Defined once for every file of the package, and still found here.
        let used = if own_format { "CONNECTION_IR_HASH" } else { "CONNECTION_IR_HASH, Format" };
        s.push_str(&format!(
            "import {{ {used} }} from \"{}\";\n\n\
             /** The package's wire format and the digest of every schema in it, which every file of the package shares. */\n\
             export {{ CONNECTION_IR_HASH, Format }} from \"{}\";\n\n",
            relative_specifier(&this, WIRE_MODULE),
            relative_specifier(&this, WIRE_MODULE),
        ));
    } else {
        let format_doc = match connection.set {
            Some(set) => format!("The wire format of the `{set}` connection."),
            None => "The package's wire format (`wire.format`).".to_string(),
        };
        s.push_str(&format!(
            "\n/** {format_doc} */\n\
             export const Format: Codec = new {codec}();\n\n\
             /** Digest of every schema in the package — what a connection's handshake\n\
             *  checks, so both ends agree on each protocol's number. */\n\
             export const CONNECTION_IR_HASH = {:#018x}n;\n\n",
            connections::connection_ir_hash(&whole.schemas)
        ));
    }
    if let Some(parts) = &parts {
        s.push_str(&handshake2_items(req, parts, package, type_of(wire, &package.handshake)));
    }

    let mut side = |ty: &str, provide: &str, table: &str, provided: &[connections::Provided], who: &str| -> Option<bool> {
        if provided.is_empty() {
            return Some(false);
        }
        let hello = if per_protocol {
            format!(
                " * The Hello lists the ones given, and the protocols the {other} provides, which this side calls.\n",
                other = if ty == "Services" { "dialling side" } else { "accepting side" }
            )
        } else {
            String::new()
        };
        s.push_str(&format!(
            "/**\n * What {who} provides, a field per protocol: leave one out to not provide it.\n{hello} */\n\
             export interface {ty} {{\n"
        ));
        for p in provided {
            s.push_str(&format!("    {}?: {}.{};\n", camel(&p.field), module(&p.namespace), ident(&p.name)));
        }
        s.push_str("}\n\n");
        if let Some(parts) = &parts {
            s.push_str(&hello_table(table, ty, who, provided, parts)?);
        }
        let refused = if per_protocol {
            "\n * Except any the handshake didn't accept (one the peer refused): its calls can't come, so it's skipped."
        } else {
            ""
        };
        s.push_str(&format!(
            "/**\n\
             \x20* Provide each protocol `services` holds on `conn`: the peer's calls to them come here.{refused}\n\
             \x20* @internal\n\
             \x20*/\n\
             export function {provide}(conn: Connection, services: {ty}): void {{\n"
        ));
        for p in provided {
            // Under `comline.handshake@2`, a protocol the peer refused isn't provided: its
            // calls would never come, and that is not a reason to fail the connection.
            let (ns, name) = (module(&p.namespace), &p.name);
            let accepted =
                if per_protocol { format!(" && accepts(conn, {ns}.{name}Dispatcher.PROTOCOL)") } else { String::new() };
            s.push_str(&format!(
                "    if (services.{field} !== undefined{accepted}) new {ns}.{name}Dispatcher(services.{field}).provideOn(conn);\n",
                field = camel(&p.field)
            ));
        }
        s.push_str("}\n\n");
        Some(true)
    };
    let has_server = side("Services", "provideServices", "SERVICES_HELLO", server, "the accepting side")?;
    let has_client = side("ClientServices", "provideClientServices", "CLIENT_SERVICES_HELLO", client, "the dialling side")?;

    let envelope_arg = match envelope_class {
        Some(class) => format!(", new {class}()"),
        None if unverified || custom.is_some() || per_protocol => ", undefined".to_string(),
        None => String::new(),
    };
    let handshake_arg = match custom {
        Some(class) => format!(", new {class}()"),
        None if unverified => ", new NoHandshake()".to_string(),
        None if per_protocol => ", agreed".to_string(),
        None => String::new(),
    };
    // The function that opens a connection, up to its end: `provide` registers
    // what this end provides, if anything.
    let open = |side: &str, provide: Option<&str>| {
        let args = format!("transport, {connection_codec}, CONNECTION_IR_HASH{envelope_arg}{handshake_arg}");
        // What the handshake agreed goes with the connection, where senders
        // check each call against it.
        let agreed = if per_protocol { "conn.extensions.set(agreed.negotiated!);\n" } else { "" };
        let Some(provide) = provide else {
            let agreed = if per_protocol { format!("    {agreed}") } else { String::new() };
            return format!("    const conn = await Connection.{side}({args});\n{agreed}    return conn;\n");
        };
        // `prepare` is the sixth parameter, after the envelope and the handshake.
        let skipped = match (envelope_arg.is_empty(), handshake_arg.is_empty()) {
            (true, true) => ", undefined, undefined",
            (false, true) => ", undefined",
            (_, false) => "",
        };
        let agreed = if per_protocol { format!("        {agreed}") } else { String::new() };
        format!(
            "    // Provided before the peer's first call is read, which can already be waiting.\n\
             \x20   return await Connection.{side}({args}{skipped}, (conn) => {{\n\
             {agreed}\
             \x20       {provide}(conn, services);\n\
             \x20   }});\n"
        )
    };
    // The Hello lists what this end provides, given in `services`, and every
    // protocol of the other side, which it may call.
    let hello = |provides: bool, table: &str, called: bool, called_table: &str| {
        let provided = if provides { format!("providedEntries({table}, services)") } else { "[]".to_string() };
        let called = if called { format!("Object.values({called_table})") } else { "[]".to_string() };
        format!("    const agreed = handshake({provided}, {called});\n")
    };
    let (accept_opening, connect_opening) = if per_protocol {
        (
            hello(has_server, "SERVICES_HELLO", has_client, "CLIENT_SERVICES_HELLO"),
            hello(has_client, "CLIENT_SERVICES_HELLO", has_server, "SERVICES_HELLO"),
        )
    } else {
        (String::new(), String::new())
    };
    let (server_params, server_provide) = if has_server {
        ("transport: Transport, services: Services", Some("provideServices"))
    } else {
        ("transport: Transport", None)
    };
    // Dialling without providing anything is a subset too, and the usual one.
    let (client_params, client_provide) = if has_client {
        ("transport: Transport, services: ClientServices = {}", Some("provideClientServices"))
    } else {
        ("transport: Transport", None)
    };
    let pass = if has_server { "transport, services" } else { "transport" };
    // Only a package whose dialling side provides something takes `services`.
    let dial_doc = if has_client {
        "/**\n\
         * Dial over `transport`: run the handshake, then provide the protocols in\n\
         * `services`, which the server calls. Call the server's protocols through\n\
         * their senders.\n\
         */\n"
    } else {
        "/**\n\
         * Dial over `transport`: run the handshake. Call the server's protocols\n\
         * through their senders.\n\
         */\n"
    };
    s.push_str(&format!(
        "/**\n\
         * Accept a connection over `transport`: run the handshake, then provide\n\
         * the protocols in `services` on it. The connection comes back serving,\n\
         * so the server can call the client through it.\n\
         */\n\
         export async function accept({server_params}): Promise<Connection> {{\n\
         {accept_opening}\
         {}\
         }}\n\n\
         /** {{@link accept}}, then serve every call until the peer leaves. */\n\
         export async function serve({server_params}): Promise<void> {{\n\
         \x20   await (await accept({pass})).closed;\n\
         }}\n\n\
         {dial_doc}\
         export async function connect({client_params}): Promise<Connection> {{\n\
         {connect_opening}\
         {}\
         }}\n",
        open("accept", server_provide),
        open("connect", client_provide),
    ));
    Some(s)
}

// ── where to start ─────────────────────────────────────────────────────────

/// How a header names what a protocol's schema file declares: bare, where the
/// reader is looking at the package module beside it (which says which file),
/// or through the namespace the package's root barrel exports it under.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spelling {
    Beside,
    Barrel,
}

fn spelled(namespace: &str, name: &str, spelling: Spelling) -> String {
    match spelling {
        Spelling::Beside => name.to_string(),
        Spelling::Barrel => format!("{}.{name}", namespace.split('/').collect::<Vec<_>>().join(".")),
    }
}

/// The first call a protocol declares, to show a call in the header.
fn first_call(req: &GenerateRequest, namespace: &str, name: &str) -> Option<String> {
    let (_, units) = req.schemas.iter().find(|(ns, _)| ns == namespace)?;
    units.iter().find_map(|unit| match unit {
        FrozenUnit::Protocol(unit_items::Protocol { name: n, functions, .. }) if n == name => functions.iter().find_map(|f| match f {
            FrozenUnit::Function(unit_items::Function { name, .. }) => Some(method_ident(name)),
            _ => None,
        }),
        _ => None,
    })
}

/// What a reader of the package's connection starts from, one line each: what
/// to implement, how to serve and dial, and how to call.
///
/// A connection set's module is a namespace of the root barrel, and its
/// functions are named through it there.
fn connection_entry(req: &GenerateRequest, connection: &EmittedConnection, spelling: Spelling) -> Vec<String> {
    let (server, client) = (&connection.server, &connection.client);
    let within = match (connection.set, spelling) {
        (Some(_), Spelling::Barrel) => format!("{}.", connection.module()),
        _ => String::new(),
    };
    // Each protocol once, in the order the package lists them, under the
    // schema it is declared in.
    let mut by_namespace: Vec<(&str, Vec<&str>)> = Vec::new();
    for p in server.iter().chain(client) {
        match by_namespace.iter_mut().find(|(ns, _)| *ns == p.namespace) {
            Some((_, names)) if names.contains(&p.name.as_str()) => {}
            Some((_, names)) => names.push(&p.name),
            None => by_namespace.push((&p.namespace, vec![&p.name])),
        }
    }
    let implement = by_namespace
        .iter()
        .map(|(namespace, names)| {
            let names = names
                .iter()
                .map(|n| format!("`{}`", spelled(namespace, &ident(n), spelling)))
                .collect::<Vec<_>>()
                .join(", ");
            match spelling {
                Spelling::Beside => format!("{names} (in `{}`)", relative_specifier(&connection.module(), namespace)),
                Spelling::Barrel => names,
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    let fields = |provided: &[connections::Provided]| {
        let fields = provided.iter().map(|p| camel(&p.field)).collect::<Vec<_>>().join(", ");
        if provided.is_empty() { "transport".to_string() } else { format!("transport, {{ {fields} }}") }
    };
    let on = match (connection.set, spelling) {
        (Some(set), Spelling::Barrel) => format!(" on the `{set}` connection"),
        _ => String::new(),
    };
    let mut lines = vec![format!("Implement what you provide{on}: {implement}.")];
    lines.push(format!(
        "Serve with `{within}serve({0})`; `{within}accept({0})` takes the same and hands back the connection.",
        fields(server)
    ));
    lines.push(format!("Dial with `{within}connect({})`.", fields(client)));
    // What the other end provides is what a caller reaches: the server's
    // protocols from the dialling side, the client's from the serving one.
    if let Some(p) = server.first().or_else(|| client.first()) {
        let sender = spelled(&p.namespace, &format!("{}Sender", p.name), spelling);
        let call = first_call(req, &p.namespace, &p.name).map(|f| format!(".{f}(…)")).unwrap_or_default();
        lines.push(format!(
            "Call the other end with `new {}(conn){call}`, on the connection `connect` returns or the peer a handler is given.",
            sender
        ));
    }
    lines
}

/// A comment block of bullet lines, ending with what the plumbing is.
fn entry_doc(lines: &[String], package_documentation: bool) -> String {
    let mut doc = String::from("/**\n * Where to start:\n *\n");
    for line in lines {
        doc.push_str(&format!(" * - {line}\n"));
    }
    doc.push_str(
        " *\n * What is marked internal is wire plumbing: exported for hand-written use, and not what\n * a user calls.\n",
    );
    if package_documentation {
        doc.push_str(" *\n * @packageDocumentation\n");
    }
    doc.push_str(" */\n");
    doc
}

/// The package entry's header (`src/index.ts`, in `lib` mode): the
/// connection's entry points where the package has one, and each lockstep
/// protocol's. `None` when no protocol is emitted at all.
fn entry_points(
    req: &GenerateRequest,
    emitted: &[(String, Vec<FrozenUnit>)],
    connections: &[EmittedConnection],
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for connection in connections {
        for line in connection_entry(req, connection, Spelling::Barrel) {
            // A call reads the same on each of a protocol's connections: said
            // once, after the last.
            lines.retain(|said| *said != line);
            lines.push(line);
        }
    }
    for (namespace, units) in emitted {
        for unit in units {
            let FrozenUnit::Protocol(unit_items::Protocol { name, parameters, functions, .. }) = unit else { continue };
            let lockstep = !in_a_set(req, namespace, name) && !on_connection(req, parameters);
            if !lockstep || !functions.iter().any(|f| matches!(f, FrozenUnit::Function(unit_items::Function { .. }))) {
                continue;
            }
            let (interface, client, serve, dispatcher) = (
                spelled(namespace, &ident(name), Spelling::Barrel),
                spelled(namespace, &format!("{name}Client"), Spelling::Barrel),
                spelled(namespace, &format!("serve{name}"), Spelling::Barrel),
                spelled(namespace, &format!("{name}Dispatcher"), Spelling::Barrel),
            );
            let call = first_call(req, namespace, name).map(|f| format!(" and call `client.{f}(…)`")).unwrap_or_default();
            lines.push(format!(
                "`{interface}` has its own envelope: implement it and run `{serve}(impl, transport)` (which serves `{dispatcher}`), \
                 or dial with `await {client}.connect(transport)`{call}.",
            ));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(entry_doc(&lines, true))
}

/// A protocol's path as the generated text shows it: `chat::admin::Admin`,
/// every segment joined by `::` however the namespace is spelled (a request's
/// is `/`-joined, the facts' `::`-joined). Display only; no number, order or
/// hash is made from it.
fn display_path(namespace: &str, name: &str) -> String {
    let mut path = comline_codegen::facts::namespace_segments(namespace).collect::<Vec<_>>().join("::");
    path.push_str("::");
    path.push_str(name);
    path
}

/// A Hello entry's line in a doc comment: its wire number, path, line, the
/// numbers of its functions and what their calls gained.
fn hello_entry_doc(p: &comline_codegen::facts::HelloEntry) -> String {
    let functions: Vec<String> = p.functions.iter().map(|f| format!("`{}` {}", f.name, f.number)).collect();
    let mut doc =
        format!("{} `{}`, line {}: {}", p.number, display_path(&p.namespace, &p.name), p.line, functions.join(", "));
    if !p.additions.is_empty() {
        let added: Vec<String> = p.additions.iter().map(ToString::to_string).collect();
        doc.push_str(&format!(". Added to their calls since they were released: {}", added.join(", ")));
    }
    doc
}

/// `bytes` as the rows of a `Uint8Array` literal, twelve to a row.
fn byte_rows(bytes: &[u8], indent: &str) -> String {
    let mut s = String::new();
    for chunk in bytes.chunks(12) {
        let row: Vec<String> = chunk.iter().map(|b| format!("{b:#04x}")).collect();
        s.push_str(&format!("{indent}{},\n", row.join(", ")));
    }
    s
}

/// What a Hello holds whichever protocols it lists, as the runtime's
/// `buildHello` takes it: the bytes up to the list of protocols.
fn hello_header(parts: &comline_codegen::facts::HelloParts) -> Vec<u8> {
    // The Hello of no protocol ends with its count, a single zero byte.
    let mut header = parts.assemble([]);
    assert_eq!(header.pop(), Some(0), "an empty protocol list is the byte 0");
    header
}

/// A side's protocols as a Hello lists each, by the `Services` field that
/// provides it: `name` is the constant, `interface` the `Services` type its
/// keys are the fields of. `None` where a protocol has no entry on the package's
/// connection, which `hello_parts` says is every one it provides.
fn hello_table(
    name: &str,
    interface: &str,
    who: &str,
    provided: &[connections::Provided],
    parts: &comline_codegen::facts::HelloParts,
) -> Option<String> {
    let mut doc = format!(
        "/**\n * The protocols {who} provides, as a Hello lists each, by their field in `{interface}`:\n *\n"
    );
    let mut rows = String::new();
    for p in provided {
        let entry = parts.protocols.iter().find(|e| e.namespace == p.namespace && e.name == p.name)?;
        doc.push_str(&format!(" * - `{}`: {}\n", camel(&p.field), hello_entry_doc(entry)));
        let mut bytes = vec![];
        entry.encode(&mut bytes);
        rows.push_str(&format!(
            "    {}: {{\n        number: {},\n        bytes: new Uint8Array([\n{}        ]),\n    }},\n",
            camel(&p.field),
            entry.number,
            byte_rows(&bytes, "            ")
        ));
    }
    Some(format!(
        "{doc} *\n * @internal\n */\nexport const {name}: Record<keyof {interface}, ProtocolEntry> = {{\n{rows}}};\n\n"
    ))
}

/// The package module's `comline.handshake@2` items: the Hello's header (the facts it
/// was generated from, which every end shares), `handshake()` with the
/// protocols an end provides and calls and the parameters the package states,
/// and `negotiated` / `warnings` for what a connection agreed. Each side's
/// protocols, as a Hello lists them, are emitted with its `Services`.
fn handshake2_items(
    req: &GenerateRequest,
    parts: &comline_codegen::facts::HelloParts,
    package: &connections::PackageConnection,
    class: &str,
) -> String {
    // `hello_parts` had facts.
    let facts = req.facts.as_ref().expect("hello_parts had facts");
    let params = comline_codegen::facts::Handshake2Params::of(&package.handshake_value);
    let mut s = format!(
        "/**\n * This package's `comline.handshake@2` Hello up to its list of protocols: version {} of package\n * `{}`, as its history records it. {{@link buildHello}} adds the protocols an end\n * provides and calls.\n *\n * @internal\n */\nexport const HELLO_HEADER = new Uint8Array([\n",
        facts.version,
        facts.id.as_deref().unwrap_or_default()
    );
    s.push_str(&byte_rows(&hello_header(parts), "    "));
    s.push_str("]);\n\n");
    s.push_str(&format!(
        "/**\n\
         \x20* The `comline.handshake@2` handshake of an end that provides `provided` and calls `called`, with their\n\
         \x20* Hello ({{@link HELLO_HEADER}}, then those protocols) and the parameters the package states.\n\
         \x20* @internal\n\
         \x20*/\n\
         export function handshake(provided: readonly ProtocolEntry[], called: readonly ProtocolEntry[]): {class} {{\n\
         \x20   return new {class}(buildHello(HELLO_HEADER, provided, called), {{\n\
         \x20       scope: \"{}\",\n\
         \x20       newerConsumer: \"{}\",\n\
         \x20       sameVersionDiffers: \"{}\",\n\
         \x20       exchange: \"{}\",\n\
         \x20   }});\n\
         }}\n\n",
        params.scope, params.newer_consumer, params.same_version_differs, params.exchange,
    ));
    let paths: Vec<String> = parts
        .protocols
        .iter()
        .map(|p| format!("[{}, \"{}\"]", p.number, display_path(&p.namespace, &p.name)))
        .collect();
    s.push_str(&format!(
        "/** The package's protocols on the connection, by wire number. */\n\
         const PROTOCOLS = new Map<number, string>([{}]);\n\n\
         /** What the connection's `comline.handshake@2` handshake agreed, if `accept` / `connect` opened it. */\n\
         export function negotiated(conn: Peer): Negotiated | undefined {{\n\
         \x20   return conn.extensions.get(Negotiated);\n\
         }}\n\n\
         /**\n\
         \x20* The protocols that connected although their wire shape differs from the\n\
         \x20* peer's at the same version (`same_version_differs = warn`), by path.\n\
         \x20*/\n\
         export function warnings(conn: Peer): string[] {{\n\
         \x20   return (negotiated(conn)?.warnings ?? []).map((n) => PROTOCOLS.get(n) ?? `#${{n}}`);\n\
         }}\n\n",
        paths.join(", ")
    ));
    s
}

// ── protocol ───────────────────────────────────────────────────────────────

struct FnInfo {
    /// The method's identifier ([`method_ident`]).
    name: String,
    /// What a call names it on the wire, and the call table holds: `name`,
    /// or under JSON-RPC's qualified method names `ns.Proto/name`.
    method: String,
    params_ty: Option<String>,
    args: Vec<(String, String)>,
    /// The params interface's `Layout` declaration, beside the interface.
    params_layout: Option<String>,
    /// The declared return type; `void` for a one-way call or a `()` return.
    ret: String,
    /// The return value's `Layout`, as a call passes it.
    ret_layout: String,
    one_way: bool,
    /// `(ordinal, error interface name)` for each `!`. Empty for a one-way
    /// call.
    throws: Vec<(u16, String)>,
}

/// A doc comment naming what an `@unverified` protocol gives up, and why,
/// for its dispatcher and client. Empty for one that gives nothing up.
///
/// The reasons are the ones the protocol was frozen with
/// ([`unverified::frozen_reasons`]); nothing is recomputed from the
/// wire, which a request doesn't carry.
fn unverified_doc(parameters: &[FrozenUnit]) -> String {
    let set = unverified::frozen_set(parameters);
    if set.is_empty() {
        return String::new();
    }
    let mut doc = format!("/**\n * **Unverified:** gives up {}.\n", unverified::describe(set));
    // One reason for everything given up reads once; a keyed one, per
    // guarantee that says something different.
    let mut groups: Vec<(Vec<Guarantee>, String)> = vec![];
    for (guarantee, reason) in unverified::frozen_reasons(parameters) {
        let Some(reason) = reason else { continue };
        match groups.iter_mut().find(|(_, r)| *r == reason) {
            Some((guarantees, _)) => guarantees.push(guarantee),
            None => groups.push((vec![guarantee], reason)),
        }
    }
    let several = groups.len() > 1 || groups.iter().any(|(guarantees, _)| guarantees.len() < set.len());
    for (guarantees, reason) in groups {
        if several {
            doc.push_str(&format!(" * Reason given for {}: {reason}\n", unverified::describe(&guarantees)));
        } else {
            doc.push_str(&format!(" * Reason given: {reason}\n"));
        }
    }
    doc.push_str(" */\n");
    doc
}

/// The doc comment of a dispatcher: the `@unverified` one, if it has one,
/// and `@internal` where the package's `Services` builds it, so that a user
/// never needs to.
fn dispatcher_doc(unverified: &str, internal: bool) -> String {
    match (unverified.strip_suffix(" */\n"), internal) {
        (_, false) => unverified.to_string(),
        (Some(open), true) => format!("{open} *\n * @internal\n */\n"),
        (None, true) => "/** @internal */\n".to_string(),
    }
}

/// `number` is the protocol's number on a connection, for a protocol that
/// runs on one: its handlers take the peer, its dispatcher is provided on a
/// `Connection`, and a `<Proto>Sender` calls it through any `Peer`. `on` is the
/// package's connections it's on, whose `provideServices` builds its dispatcher.
#[allow(clippy::too_many_arguments)]
fn protocol(
    proto: &str,
    namespace: &str,
    functions: &[FrozenUnit],
    parameters: &[FrozenUnit],
    envelope: &EnvelopeChoice,
    method_names: MethodNames,
    addressing: Option<comline_codegen::facts::Addressing>,
    errors: &HashMap<u16, String>,
    types: &TypeMapper,
    on: &[&EmittedConnection],
    wire: Option<String>,
) -> String {
    let number = addressing.as_ref().map(|a| a.protocol);
    let by_id = addressing.as_ref().is_some_and(|a| a.by_id);
    // The provider interface's identifier; the classes and helpers named
    // after the protocol (`<Proto>Client`) never need escaping.
    let proto_ty = ident(proto);
    // The runtime's names and the globals this code uses, as this file
    // refers to them: aliased where a schema name takes one.
    let [kind_t, codec_t, reply_t, peer_t, dispatch_t, connection_t, transport_t, envelope_t, client_t, server_t] =
        ["Kind", "Codec", "Reply", "Peer", "Dispatch", "Connection", "Transport", "Envelope", "Client", "Server"]
            .map(|name| types.rt(name));
    let [runtime_error, resolve_kind, no_handshake_t, check_call] =
        ["RuntimeError", "resolveKind", "NoHandshake", "checkCall"].map(|name| types.rt(name));
    let [promise, bytes] = ["Promise", "Uint8Array"].map(|name| types.global(name));
    let fns: Vec<FnInfo> = functions
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Function(unit_items::Function {
                name,
                arguments,
                _return,
                throws,
                ..
            }) => {
                let one_way = _return.is_none();
                let args: Vec<(String, String)> = arguments
                    .iter()
                    .map(|a| (a.name.clone(), types.ts_type(&a.ty)))
                    .collect();
                let params_ty =
                    (!args.is_empty()).then(|| format!("{proto}{}Params", pascal(name)));
                let params_layout = params_ty.as_ref().map(|ty| {
                    let fields: Vec<(&str, &TypeRef, bool)> =
                        arguments.iter().map(|a| (a.name.as_str(), &a.ty, false)).collect();
                    format!("/** @internal */\n{}", args_layout(ty, &fields, types))
                });
                let (ret, ret_layout) = match _return {
                    None | Some(TypeRef::Unit) => ("void".to_string(), "\"unit\"".to_string()),
                    Some(ty) => (types.ts_type(ty), types.layout(ty, false)),
                };
                let throws: Vec<(u16, String)> = if one_way {
                    Vec::new()
                } else {
                    throws
                        .iter()
                        .map(|o| {
                            let name = errors
                                .get(o)
                                .cloned()
                                .unwrap_or_else(|| format!("UnknownError{o}"));
                            (*o, name)
                        })
                        .collect()
                };
                Some(FnInfo {
                    name: method_ident(name),
                    method: connections::method_name(namespace, proto, name, method_names),
                    params_ty,
                    args,
                    params_layout,
                    ret,
                    ret_layout,
                    one_way,
                    throws,
                })
            }
            _ => None,
        })
        .collect();

    let mut s = String::new();

    // 1. a params interface per function that takes arguments
    for f in &fns {
        if let Some(ty) = &f.params_ty {
            s.push_str(&format!("export interface {ty} {{\n"));
            for (name, tsty) in &f.args {
                s.push_str(&format!("    {name}: {tsty};\n"));
            }
            s.push_str("}\n\n");
            if let Some(layout) = &f.params_layout {
                s.push_str(layout);
            }
        }
    }

    if fns.is_empty() {
        s.push_str(&format!("export interface {} {{}}\n\n", ident(proto)));
        return s;
    }

    // 2. the provider interface — every call is async
    s.push_str(&format!("export interface {} {{\n", ident(proto)));
    for f in &fns {
        if !f.throws.is_empty() {
            let names = f
                .throws
                .iter()
                .map(|(_, n)| format!("{n}Error"))
                .collect::<Vec<_>>()
                .join(" | ");
            s.push_str(&format!("    /** @throws {{{names}}} */\n"));
        }
        let mut params: Vec<String> = Vec::new();
        if number.is_some() {
            params.push(format!("peer: {peer_t}"));
        }
        params.extend(f.params_ty.as_ref().map(|t| format!("params: {t}")));
        s.push_str(&format!("    {}({}): {promise}<{}>;\n", f.name, params.join(", "), f.ret));
    }
    s.push_str("}\n\n");

    // 3. the call table
    let calls_const = format!("{}_CALLS", screaming_snake(proto));
    let call_names = fns
        .iter()
        .map(|f| format!("\"{}\"", f.method))
        .collect::<Vec<_>>()
        .join(", ");
    s.push_str(&format!(
        "/** @internal */\nexport const {calls_const} = [{call_names}] as const;\n\n"
    ));

    let doc = unverified_doc(parameters);
    let (handshake_arg, handshake_note) = if envelope.no_handshake {
        (format!(", new {no_handshake_t}()"), "        // No handshake: `@handshake = \"none\"`.\n")
    } else if let Some((_, class)) = &envelope.handshake {
        (format!(", new {class}()"), "")
    } else {
        (String::new(), "")
    };

    // 4. the dispatcher
    s.push_str(&dispatcher_doc(&doc, !on.is_empty()));
    s.push_str(&format!(
        "export class {proto}Dispatcher implements {dispatch_t} {{\n"
    ));
    if let Some(number) = number {
        s.push_str(&format!(
            "    /** This protocol's number on a connection. */\n\
            \x20   static readonly PROTOCOL = {number};\n\n"
        ));
    }
    s.push_str(&format!(
        "    private readonly impl: {proto_ty};\n\n\
        \x20   constructor(impl: {proto_ty}) {{\n\
        \x20       this.impl = impl;\n\
        \x20   }}\n\n\
        \x20   calls(): readonly string[] {{\n\
        \x20       return {calls_const};\n\
        \x20   }}\n\n"
    ));
    if number.is_some() {
        // Its handlers take the peer, which only a connection has.
        s.push_str(&format!(
            "    /** Only served on a connection, whose handlers are given the peer: anywhere else the caller hears a fault. */\n\
            \x20   async dispatch(_call: {kind_t}, _params: {bytes}, _codec: {codec_t}, reply: {reply_t}): {promise}<void> {{\n\
            \x20       reply.fault();\n\
            \x20   }}\n\n\
            \x20   async dispatchWith(call: {kind_t}, params: {bytes}, reply: {reply_t}, peer: {peer_t}): {promise}<void> {{\n\
            \x20       const codec = peer.codec;\n",
        ));
    } else {
        s.push_str(&format!(
            "    async dispatch(call: {kind_t}, params: {bytes}, codec: {codec_t}, reply: {reply_t}): {promise}<void> {{\n",
        ));
    }
    if by_id {
        // A call carries its function's wire number, which isn't its
        // position: matched as it is.
        s.push_str("        switch (\"id\" in call ? call.id : -1) {\n");
    } else {
        s.push_str(&format!("        switch ({resolve_kind}(call, {calls_const})) {{\n"));
    }
    let peer_arg = if number.is_some() { Some("peer") } else { None };
    let calls: Vec<u16> = match &addressing {
        Some(a) => a.calls.clone(),
        None => (0..fns.len() as u16).collect(),
    };
    for (i, f) in fns.iter().enumerate() {
        let case = if by_id { calls[i] } else { i as u16 };
        s.push_str(&format!("            case {case}: {{\n"));
        // Emitted *inside* the `try` below, so params that will not decode are
        // handled with the same arity awareness as a handler that throws.
        let decode_line = match &f.params_ty {
            Some(ty) => format!("                    const p = codec.decode<{ty}>(params, {ty}Layout);\n"),
            None => String::new(),
        };
        let call_arg = peer_arg
            .into_iter()
            .chain(f.params_ty.is_some().then_some("p"))
            .collect::<Vec<_>>()
            .join(", ");
        if f.one_way {
            // No response frame, so nothing a failure could be reported in.
            s.push_str("                try {\n");
            s.push_str(&decode_line);
            s.push_str(&format!(
                "                    await this.impl.{}({call_arg});\n",
                f.name
            ));
            s.push_str("                } catch {\n");
            s.push_str("                    /* one-way: nowhere to report this */\n");
            s.push_str("                }\n");
            s.push_str("                return;\n");
        } else {
            // Every request/response call answers, whatever the handler threw:
            // a declared error at its ordinal, anything else as a fault. The
            // arity is why this belongs here rather than in `Server` - the
            // server cannot see it, and a stray frame sent after a one-way
            // call would desynchronise the stream.
            s.push_str("                try {\n");
            s.push_str(&decode_line);
            // A `void` result can't be tested for nullishness before
            // TypeScript 5.5 (TS1345), so a `()` return answers `null` after
            // the call rather than `?? null` on it.
            if f.ret == "void" {
                s.push_str(&format!(
                    "                    await this.impl.{}({call_arg});\n\
                    \x20                   reply.ok(codec.encode(null, \"unit\"));\n",
                    f.name
                ));
            } else {
                s.push_str(&format!(
                    "                    reply.ok(codec.encode((await this.impl.{}({call_arg})) ?? null, {}));\n",
                    f.name, f.ret_layout
                ));
            }
            // Only bind the exception when there is a declared error to test
            // it against; an unused binding is a lint failure in the output.
            if f.throws.is_empty() {
                s.push_str("                } catch {\n");
            } else {
                s.push_str("                } catch (e) {\n");
            }
            for (_, err) in &f.throws {
                s.push_str(&format!(
                    "                    if (e instanceof {err}Error) {{ reply.err({err}Error.ordinal, codec.encode(e.data, {err}Layout)); return; }}\n"
                ));
            }
            s.push_str("                    reply.fault();\n");
            s.push_str("                }\n");
            s.push_str("                return;\n");
        }
        s.push_str("            }\n");
    }
    s.push_str(&format!(
        "            default:\n\
        \x20               throw {runtime_error}.unknownCall();\n\
        \x20       }}\n\
        \x20   }}\n",
    ));
    if number.is_some() {
        let handshake = match &envelope.handshake {
            _ if envelope.no_handshake => Some("NoHandshake"),
            Some((_, class)) => Some(class.as_str()),
            None => None,
        };
        let mut args = vec!["transport".to_string(), envelope.codec.clone(), "CONNECTION_IR_HASH".to_string()];
        match &envelope.connection {
            Some(class) => args.push(format!("new {class}()")),
            None if handshake.is_some() => args.push("undefined".to_string()),
            None => {}
        }
        args.extend(handshake.map(|class| format!("new {class}()")));
        let open = format!("`Connection.accept({})`", args.join(", "));
        // Whose `accept` and `connect` open it: each of its sets', if it's in some.
        let sets: Vec<String> =
            on.iter().filter(|c| c.set.is_some()).map(|c| format!("`{}`'s", c.module())).collect();
        let (opened_by, by) = match sets.is_empty() {
            true => ("the package's".to_string(), "the package's"),
            false => (sets.join(" or "), "its"),
        };
        // The side that provides it opens: a client-provided protocol dials.
        let open = if connections::Provider::of(parameters) == connections::Provider::Client {
            open.replace("Connection.accept", "Connection.connect")
        } else {
            open
        };
        let open = if addressing.as_ref().is_some_and(|a| a.checks.is_some()) {
            // Only a handshake that compares per protocol has checks.
            let handshake = envelope.handshake.as_ref().map_or("its handshake", |(name, _)| name.as_str());
            format!("{opened_by} `accept` / `connect`, which run `{handshake}` with this package's facts")
        } else {
            match &wire {
                // `Format` and `CONNECTION_IR_HASH` aren't defined in this file.
                Some(specifier) => format!("{open} (`Format` and `CONNECTION_IR_HASH` are in `{specifier}`)"),
                None => open,
            }
        };
        s.push_str(&format!(
            "\n    /** Provide this protocol on `conn`: the peer's calls to it come here. Open `conn` with {open}, or let {by} `serve` / `connect` do it. */\n\
            \x20   provideOn(conn: {connection_t}): void {{\n\
            \x20       conn.provide({proto}Dispatcher.PROTOCOL, this);\n\
            \x20   }}\n"
        ));
    }
    s.push_str("}\n\n");

    // 5. the client, or on a connection, the sender
    s.push_str(&doc);
    let (field, call_prefix) = match number {
        Some(number) => {
            s.push_str(&format!(
                "/** Calls protocol `{proto}` on the other end of a connection: the peer a `Connection` reaches, or the one a handler was given. */\n\
                export class {proto}Sender {{\n\
                \x20   /** This protocol's number on a connection. */\n\
                \x20   static readonly PROTOCOL = {number};\n\n\
                \x20   private readonly peer: {peer_t};\n\n\
                \x20   constructor(peer: {peer_t}) {{\n\
                \x20       this.peer = peer;\n\
                \x20   }}\n"
            ));
            ("peer", format!("{proto}Sender.PROTOCOL, "))
        }
        None => {
            let codec = &envelope.codec;
            s.push_str(&format!(
                "export class {proto}Client {{\n\
                \x20   private readonly client: {client_t};\n\n\
                \x20   constructor(client: {client_t}) {{\n\
                \x20       this.client = client;\n\
                \x20   }}\n\n\
                \x20   static async connect(transport: {transport_t}, codec: {codec_t} = {codec}, envelope: {envelope_t} = new {ctor}()): {promise}<{proto}Client> {{\n\
                {handshake_note}\
                \x20       return new {proto}Client(await {client_t}.connect(transport, codec, IR_HASH, envelope{handshake_arg}));\n\
                \x20   }}\n",
                ctor = envelope.ctor
            ));
            ("client", String::new())
        }
    };
    let checks = addressing.as_ref().and_then(|a| a.checks.clone());
    let fn_names: Vec<&str> = functions
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Function(unit_items::Function { name, .. }) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let path = display_path(namespace, proto);
    for (i, f) in fns.iter().enumerate() {
        let id = calls[i];
        // Under `comline.handshake@2`, checked against what the connection agreed
        // before it's written.
        let check = match &checks {
            Some(c) => format!(
                "        {check_call}(this.peer, {proto}Sender.PROTOCOL, {}, \"{}\", \"{}\");\n",
                c[i], path, fn_names[i]
            ),
            None => String::new(),
        };
        let sig_params = f
            .params_ty
            .as_ref()
            .map_or(String::new(), |t| format!("params: {t}"));
        let arg = if f.params_ty.is_some() {
            "params"
        } else {
            "null"
        };
        let layout = f.params_ty.as_ref().map_or("\"unit\"".to_string(), |ty| format!("{ty}Layout"));
        s.push('\n');
        if f.one_way {
            s.push_str(&format!(
                "    async {}({sig_params}): {promise}<void> {{\n\
                 {check}\
                 \x20       await this.{field}.notify({call_prefix}{{ id: {id}, name: \"{}\" }}, {arg}, {{ layout: {layout} }});\n\
                 \x20   }}\n",
                f.name, f.method
            ));
            continue;
        }
        s.push_str(&format!(
            "    async {}({sig_params}): {promise}<{}> {{\n\
             {check}\
             \x20       const env = await this.{field}.call({call_prefix}{{ id: {id}, name: \"{}\" }}, {arg}, {{ layout: {layout} }});\n",
            f.name, f.ret, f.method
        ));
        if f.ret == "void" {
            s.push_str("        if (\"ok\" in env) return;\n");
        } else {
            s.push_str(&format!(
                "        if (\"ok\" in env) return this.{field}.codec.decode<{}>(env.ok, {});\n",
                f.ret, f.ret_layout
            ));
        }
        // A fault is not an `err`, so it has to be taken off the union before
        // anything reads `env.err` - and a peer can send one for any call,
        // including one that declares no `!`.
        s.push_str(&format!("        if (\"fault\" in env) throw {runtime_error}.provider();\n"));
        if f.throws.is_empty() {
            s.push_str(&format!("        throw {runtime_error}.remote(env.err.id);\n"));
        } else {
            s.push_str("        switch (env.err.id) {\n");
            for (_, err) in &f.throws {
                let err_ty = ident(err);
                s.push_str(&format!(
                    "            case {err}Error.ordinal:\n\
                     \x20               throw new {err}Error(this.{field}.codec.decode<{err_ty}>(env.err.body, {err}Layout));\n"
                ));
            }
            s.push_str("            default:\n");
            s.push_str(&format!("                throw {runtime_error}.remote(env.err.id);\n"));
            s.push_str("        }\n");
        }
        s.push_str("    }\n");
    }
    s.push_str("}\n\n");

    // 6. the serve helper, for the lockstep `Server`
    if number.is_none() {
        s.push_str(&format!(
            "export function serve{proto}(impl: {proto_ty}, transport: {transport_t}, codec: {codec_t} = {codec}, envelope: {envelope_t} = new {ctor}()): {promise}<void> {{\n\
            {handshake_note}\
            \x20   return new {server_t}(new {proto}Dispatcher(impl), codec, envelope).serve(transport, IR_HASH{handshake_arg});\n\
            }}\n\n",
            ctor = envelope.ctor,
            codec = envelope.codec,
        ));
    }

    s
}

// ── type mapping ───────────────────────────────────────────────────────────

/// Maps a type to a TypeScript type expression, and remembers which
/// of this schema's imported names the mapping actually reached for — the
/// import header is built from that, so an unused `use` produces no import.
///
/// Interior mutability rather than `&mut` threading: every caller
/// (`interface`, `type_alias`, `protocol`) only ever reads, and the
/// alternative is a `&mut` parameter on each of them for no gain.
struct TypeMapper {
    uses: UseTracker,
    /// Which schema a path names, for a type named by its full path.
    resolver: imports::Resolver,
    /// The schema this file is.
    namespace: String,
    /// Types named by their full path with no `use` (`shared::geo::Point`),
    /// by that path: the name the file binds each to, and where it's from.
    qualified: RefCell<BTreeMap<String, (String, Origin)>>,
    /// Whether a std namespace resolves to `@comline/std` instead of a file
    /// in this package.
    external_std: bool,
    /// Imported names whose `<Name>Layout` value this file uses, so it's
    /// imported beside the type.
    layouts: RefCell<BTreeSet<String>>,
    /// Whether this file declares a `Layout`, and so imports the type.
    declares_layouts: Cell<bool>,
    /// The runtime's bound checks a branded alias's factory calls
    /// (`checkChars`, `checkCharsExact`), imported as values.
    checks: RefCell<BTreeSet<&'static str>>,
    /// The identifiers this file's schema declares or imports from another
    /// schema. A name the runtime exports, or a global the generated code
    /// uses, is referred to another way where one of these takes it
    /// (comline-typescript#116).
    taken: BTreeSet<String>,
}

impl TypeMapper {
    fn new(namespace: &str, units: &[FrozenUnit], req: &GenerateRequest, external_std: bool) -> Self {
        // Each import as the schema it names is spelled in the request: in a
        // dependency's schema, it's written relative to the dependency.
        let resolver = imports::Resolver::new(req, namespace);
        let resolved = resolver.imports_resolved(units);
        // With `external_std`, std is nameable even though no file is
        // emitted for it - the one case where a namespace resolves without
        // being in the output.
        let table = SymbolTable::with_external(&resolved, &req.schemas, |namespace| {
            external_std && is_std_namespace(namespace)
        });
        let taken = units
            .iter()
            .filter_map(|unit| match unit {
                FrozenUnit::Struct(unit_items::Struct { name, .. })
                | FrozenUnit::Enum(unit_items::Enum { name, .. })
                | FrozenUnit::TypeAlias(unit_items::TypeAlias { name, .. })
                | FrozenUnit::Error(unit_items::Error { name, imported_from: None, .. })
                | FrozenUnit::Constant(unit_items::Constant { name, .. })
                | FrozenUnit::Protocol(unit_items::Protocol { name, .. }) => Some(name.as_str()),
                FrozenUnit::Import(unit_items::Import { path, alias, .. }) => {
                    Some(alias.as_deref().unwrap_or_else(|| path.rsplit("::").next().unwrap_or(path)))
                }
                _ => None,
            })
            .map(ident)
            .collect();
        Self {
            uses: UseTracker::new(table),
            resolver,
            namespace: namespace.to_string(),
            qualified: RefCell::default(),
            external_std,
            layouts: RefCell::new(BTreeSet::new()),
            declares_layouts: Cell::new(false),
            checks: RefCell::new(BTreeSet::new()),
            taken,
        }
    }

    /// A name this file imports from a package (`Layout`, `Connection`,
    /// `Call1Envelope`), as the file refers to it: `$Layout` where a schema
    /// name takes `Layout`, which no schema name can be (an IDL name has no
    /// `$`), otherwise itself.
    fn rt(&self, name: &str) -> String {
        if self.taken.contains(name) {
            format!("${name}")
        } else {
            name.to_string()
        }
    }

    /// How `name` is bound in an import from a package: `Layout as $Layout`
    /// where [`rt`](Self::rt) aliases it.
    fn binding(&self, name: &str) -> String {
        match self.rt(name) {
            alias if alias != name => format!("{name} as {alias}"),
            _ => name.to_string(),
        }
    }

    /// A global the generated code uses (`Promise`, `Uint8Array`), through
    /// `globalThis` where a schema name takes it.
    fn global(&self, name: &str) -> String {
        if self.taken.contains(name) {
            format!("globalThis.{name}")
        } else {
            name.to_string()
        }
    }

    /// The `Layout` of a value of `ty`: everything about it the bytes of a
    /// positional format leave out, which `@comline/runtime`'s codecs read
    /// (the JSON codec only for where a `bigint` goes).
    ///
    /// `lazy` refers to a named type through a function, `() => MessageLayout`,
    /// so the reference resolves when encoding rather than when the module
    /// loads: declarations can name each other in any order, across files,
    /// and recursively. At a call every module has loaded, so it's direct.
    fn layout(&self, ty: &TypeRef, lazy: bool) -> String {
        match ty {
            TypeRef::Primitive(p) => format!("\"{}\"", primitive_layout(*p)),
            TypeRef::Named(name) => {
                let name = self.named(name);
                self.layouts.borrow_mut().insert(name.clone());
                if lazy {
                    format!("() => {name}Layout")
                } else {
                    format!("{name}Layout")
                }
            }
            // An array of `char` is a string, sent as text: bounded, or of
            // an exact length.
            TypeRef::Array { element, length, max } if **element == TypeRef::Primitive(PrimitiveType::Char) => {
                match (length, max) {
                    (Some(n), _) => format!("{{ chars: {{ length: {n} }} }}"),
                    (None, Some(n)) => format!("{{ chars: {{ max: {n} }} }}"),
                    (None, None) => "\"string\"".to_string(),
                }
            }
            TypeRef::Array { element, length: None, max: Some(n) } => {
                format!("{{ array: {}, max: {n} }}", self.layout(element, lazy))
            }
            TypeRef::Array { element, length: None, .. } => format!("{{ array: {} }}", self.layout(element, lazy)),
            TypeRef::Array { element, length: Some(n), .. } => {
                format!("{{ fixed: {}, length: {n} }}", self.layout(element, lazy))
            }
            TypeRef::Union(members) => format!(
                "{{ union: [{}] }}",
                members.iter().map(|m| self.layout(m, lazy)).collect::<Vec<_>>().join(", ")
            ),
            TypeRef::Unit => "\"unit\"".to_string(),
        }
    }

    /// `export const NAMELayout: Layout = LAYOUT;`, beside the type `name`
    /// declares.
    fn layout_decl(&self, name: &str, layout: &str) -> String {
        self.declares_layouts.set(true);
        format!("export const {name}Layout: {} = {layout};\n\n", self.rt("Layout"))
    }

    fn declares_layouts(&self) -> bool {
        self.declares_layouts.get()
    }

    /// A bound check from the runtime, as this file refers to it, recorded
    /// for the import.
    fn check(&self, name: &'static str) -> String {
        self.checks.borrow_mut().insert(name);
        self.rt(name)
    }

    /// The runtime checks this file calls, sorted.
    fn checks(&self) -> Vec<&'static str> {
        self.checks.borrow().iter().copied().collect()
    }

    /// The name this file writes for the type `name`, recording what it
    /// reached for: the name an import binds, a type named by its full path
    /// (`shared::geo::Point`) by the name it's imported as, or the schema's
    /// own.
    fn named(&self, name: &str) -> String {
        if self.uses.resolve(name).is_some() || !name.contains("::") {
            return name.to_string();
        }
        if let Some((bound, _)) = self.qualified.borrow().get(name) {
            return bound.clone();
        }
        let Some(origin) = self.resolver.resolve(name) else {
            return name.to_string();
        };
        if origin.namespace == self.namespace {
            return origin.declared;
        }

        // By the name it declares, unless the file has that name for
        // something else; then by its path.
        let mut qualified = self.qualified.borrow_mut();
        let free = !self.taken.contains(&ident(&origin.declared))
            && !qualified.values().any(|(bound, other)| *bound == origin.declared && *other != origin);
        let bound = match free {
            true => origin.declared.clone(),
            false => format!("{}_{}", origin.namespace.replace('/', "_"), origin.declared),
        };
        qualified.insert(name.to_string(), (bound.clone(), origin));
        bound
    }

    /// `import type` lines for every imported name the rendering reached for,
    /// one per source module, relative to `namespace`.
    fn import_header(&self, namespace: &str) -> String {
        // (declared, bound) pairs per source namespace; sorted, so output is
        // stable. `reached` has already dropped anything resolving back to
        // this schema, which would otherwise be a circular self-import.
        let mut by_module: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
        let qualified = self.qualified.borrow();
        let qualified = qualified.values().filter(|(_, origin)| origin.namespace != namespace).cloned();
        for (bound, origin) in self.uses.reached(namespace).into_iter().chain(qualified) {
            by_module
                .entry(origin.namespace)
                .or_default()
                .insert((origin.declared, bound));
        }

        let layouts = self.layouts.borrow();
        let mut s = String::new();
        for (module, names) in by_module {
            let specifier = self.specifier_for(namespace, &module);
            // A type is imported by its identifier; its `Layout`'s name is
            // never a reserved word.
            let named = |(declared, bound): &(String, String), suffix: &str| {
                let (declared, bound) = match suffix {
                    "" => (ident(declared), ident(bound)),
                    _ => (format!("{declared}{suffix}"), format!("{bound}{suffix}")),
                };
                if declared == bound {
                    declared
                } else {
                    format!("{declared} as {bound}")
                }
            };
            // A name whose `Layout` is used imports that as a value; every
            // name is imported as a type.
            let values: Vec<String> =
                names.iter().filter(|(_, bound)| layouts.contains(bound)).map(|n| named(n, "Layout")).collect();
            let types: Vec<String> = names.iter().map(|n| named(n, "")).collect();
            if !values.is_empty() {
                s.push_str(&format!("import {{ {} }} from \"{specifier}\";\n", values.join(", ")));
            }
            s.push_str(&format!("import type {{ {} }} from \"{specifier}\";\n", types.join(", ")));
        }
        if !s.is_empty() {
            s.push('\n');
        }
        s
    }

    /// Where `to` is imported from: `@comline/std/<rest>` when it is std and
    /// std is external, otherwise a path relative to `from`.
    fn specifier_for(&self, from: &str, to: &str) -> String {
        if self.external_std && is_std_namespace(to) {
            // `@comline/std` is its own package root, not a `std` directory
            // inside one, so the leading segment goes - exactly as
            // `comline_std::http::Request` drops it on the Rust side.
            let rest = to.strip_prefix("std/").unwrap_or("");
            return if rest.is_empty() {
                STD_PACKAGE.to_string()
            } else {
                format!("{STD_PACKAGE}/{rest}")
            };
        }
        relative_specifier(from, to)
    }

    fn ts_type(&self, ty: &TypeRef) -> String {
        match ty {
            TypeRef::Primitive(p) => primitive_ts_type(*p).to_string(),
            // Resolving is what records the name for the header; the emitted
            // name is the same either way (the binding, aliased or not),
            // because an alias is this schema's own name for it.
            TypeRef::Named(name) => ident(&self.named(name)),
            // TypeScript has no fixed-length array short of a tuple, so `T[N]`
            // is `T[]` too. A union element needs its parentheses.
            TypeRef::Array { element, .. } => match **element {
                // An array of `char` is a string.
                TypeRef::Primitive(PrimitiveType::Char) => "string".to_string(),
                TypeRef::Union(_) => format!("({})[]", self.ts_type(element)),
                _ => format!("{}[]", self.ts_type(element)),
            },
            TypeRef::Union(members) => {
                members.iter().map(|m| self.ts_type(m)).collect::<Vec<_>>().join(" | ")
            }
            TypeRef::Unit => "void".to_string(),
        }
    }
}

/// The namespace an `import type` specifier should point at, relative to the
/// importing schema, as a module specifier NodeNext accepts (`.js`, and
/// explicitly relative).
///
/// Both namespaces are rooted at the same directory — `src/` in `lib` mode,
/// and in `code` mode whatever the consumer's `layout` renders, where
/// `{{namespace}}` is the only component that varies between two schemas of
/// one target. So the offset between them is the namespaces' own, and a
/// specifier computed here survives any layout that keeps a namespace in the
/// file-name position (every layout the CLI ships).
fn relative_specifier(from: &str, to: &str) -> String {
    let from_segments: Vec<&str> = from.split('/').collect();
    // The importing *file*'s directory, not the file itself.
    let from_dir = &from_segments[..from_segments.len() - 1];
    let to_segments: Vec<&str> = to.split('/').collect();

    let shared = from_dir
        .iter()
        .zip(to_segments.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let mut s = String::new();
    for _ in shared..from_dir.len() {
        s.push_str("../");
    }
    if s.is_empty() {
        s.push_str("./");
    }
    s.push_str(&to_segments[shared..].join("/"));
    s.push_str(".js");
    s
}

/// A primitive's `Layout` name: the IDL's own (`s32`, not `i32`).
fn primitive_layout(p: PrimitiveType) -> &'static str {
    match p {
        PrimitiveType::S8 => "s8",
        PrimitiveType::S16 => "s16",
        PrimitiveType::S32 => "s32",
        PrimitiveType::S64 => "s64",
        PrimitiveType::S128 => "s128",
        PrimitiveType::U8 => "u8",
        PrimitiveType::U16 => "u16",
        PrimitiveType::U32 => "u32",
        PrimitiveType::U64 => "u64",
        PrimitiveType::U128 => "u128",
        PrimitiveType::F32 => "f32",
        PrimitiveType::F64 => "f64",
        PrimitiveType::Bool => "bool",
        PrimitiveType::String => "string",
        PrimitiveType::Char => "char",
    }
}

/// The TypeScript type for an IDL primitive.
fn primitive_ts_type(p: PrimitiveType) -> &'static str {
    match p {
        // A single `char` is a string of exactly one code point, checked by
        // the codecs: TypeScript has no character type.
        PrimitiveType::String | PrimitiveType::Char => "string",
        PrimitiveType::Bool => "boolean",
        // 64- and 128-bit integers overflow `number`'s 2^53 exact range.
        p if is_wide(p) => "bigint",
        // TypeScript has one plain numeric type; every other width maps to it.
        _ => "number",
    }
}

/// Whether `p` is a `bigint` in TypeScript: an integer `number` can't hold
/// exactly.
fn is_wide(p: PrimitiveType) -> bool {
    matches!(
        p,
        PrimitiveType::U64 | PrimitiveType::S64 | PrimitiveType::U128 | PrimitiveType::S128
    )
}
