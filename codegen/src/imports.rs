//! Which schema in the request an import names.
//!
//! A dependency's schemas are in the request under the dependency's name
//! (`shared/geo`), while the imports between them are written relative to it
//! (`geo::Point`, or `package::geo::Point`). Taken as written, such an import
//! names no schema in the request, and the type was emitted bare, with no
//! `import` for it (generation#176).

use comline_codegen::facts;
use comline_codegen::protocol::Provenance;
use comline_codegen::stdlib::is_std_namespace;
use comline_codegen::symbols::Origin;
use comline_codegen::GenerateRequest;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

/// Resolves the paths one schema names, against every schema in the request.
pub struct Resolver {
    /// Every schema's namespace, as the request spells it.
    namespaces: Vec<String>,
    /// The package the schema is in, when it isn't the one being generated.
    package: Option<String>,
}

impl Resolver {
    /// For the schema `namespace` of `req`.
    pub fn new(req: &GenerateRequest, namespace: &str) -> Self {
        Self {
            namespaces: req.schemas.iter().map(|(n, _)| n.clone()).collect(),
            package: package_of(req, namespace),
        }
    }

    /// Which schema `path` (`geo::Point`) names: in a dependency's schema,
    /// that dependency's first, and only then the request's as written
    /// (another package's, `std`'s). `None` for a bare name, or a path to no
    /// schema in the request.
    pub fn resolve(&self, path: &str) -> Option<Origin> {
        let (namespace, declared) = path.rsplit_once("::")?;
        let namespace = namespace.replace("::", "/");
        // `package` is the schema's own package, whichever that is.
        let namespace = match namespace.strip_prefix("package/") {
            Some(within) => within.to_string(),
            None => namespace,
        };

        let within = self.package.as_ref().map(|package| format!("{package}/{namespace}"));
        let namespace = within.into_iter().chain([namespace]).find_map(|candidate| {
            self.namespaces.iter().find(|n| same_namespace(n, &candidate)).cloned()
        })?;

        Some(Origin { namespace, declared: declared.to_string() })
    }

    /// `units`, with each import's path rewritten to the schema it names as
    /// the request spells it (`shared::geo::Point`); an import of no schema
    /// in the request is kept as written.
    pub fn imports_resolved(&self, units: &[FrozenUnit]) -> Vec<FrozenUnit> {
        units
            .iter()
            .map(|unit| match unit {
                FrozenUnit::Import(import) if !import.path.ends_with("::*") => match self.resolve(&import.path) {
                    Some(Origin { namespace, declared }) => FrozenUnit::Import(unit_items::Import {
                        path: format!("{}::{declared}", namespace.replace('/', "::")),
                        ..import.clone()
                    }),
                    None => unit.clone(),
                },
                _ => unit.clone(),
            })
            .collect()
    }
}

/// The package the schema `namespace` is in, when it isn't the one being
/// generated: a dependency's name, or `std`. Read from the request's
/// provenance, or from a request that predates it, the namespace's first
/// segment when it's a dependency's name.
fn package_of(req: &GenerateRequest, namespace: &str) -> Option<String> {
    match req.provenance.get(&facts::canonical_namespace(namespace)) {
        Some(Provenance::Own) => None,
        Some(Provenance::Dependency(name)) => Some(name.clone()),
        Some(Provenance::Std) => Some("std".to_string()),
        None => {
            let mut segments = facts::namespace_segments(namespace);
            let first = segments.next()?;
            segments.next()?;
            (is_std_namespace(first) || req.dependencies.iter().any(|d| d == first)).then(|| first.to_string())
        }
    }
}

/// Whether two namespaces are the same, in either spelling (`a/b`, `a::b`).
fn same_namespace(a: &str, b: &str) -> bool {
    facts::namespace_segments(a).eq(facts::namespace_segments(b))
}
