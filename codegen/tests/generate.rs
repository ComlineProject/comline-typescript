use comline_codegen::{GeneratedFile, GenerateRequest, Mode, PackageMeta, TargetLanguage};
use comline_codegen_typescript::generate_typescript;
use comline_core::schema::ir::frozen::types::{Literal, PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::unit::{ConfigValue, FrozenArgument, FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;
use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
use comline_core::schema::ir::compiler::Compile;
use comline_core::wire::WireKind;

mod common;

fn code_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Code,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "test".into(),
            version: "0.1.0".into(),
        },
        target: TargetLanguage { language: "typescript".into(), version: comline_codegen_typescript::LANG_VERSION.into() },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("typescript"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    }
}

fn lib_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        mode: Mode::Lib,
        schemas: schemas.to_vec(),
        package: PackageMeta {
            name: "chat".into(),
            version: "0.3.0".into(),
        },
        target: TargetLanguage { language: "typescript".into(), version: comline_codegen_typescript::LANG_VERSION.into() },
        wire_format: "comline.packed@1".into(),
        external_std: false,
        validate_on_decode: Default::default(),
        async_api: false,
        wire: comline_codegen::wire::official_for("typescript"),
        facts: None,
        dependencies: vec![],
        provenance: Default::default(),
        linked: Default::default(),
        connection_sets: vec![],
    }
}

fn external_std_req(schemas: &[(String, Vec<FrozenUnit>)]) -> GenerateRequest {
    GenerateRequest {
        external_std: true,
        ..lib_req(schemas)
    }
}

/// The schema's own file; a protocol on a connection brings the package's
/// `connection.ts` too, and the `wire.ts` they share their constants in.
fn one(units: Vec<FrozenUnit>) -> String {
    let schemas = vec![("account".to_string(), units)];
    let mut files = generate_typescript(&code_req(&schemas)).unwrap();
    assert_eq!(files[0].path.to_str().unwrap(), "account.ts");
    assert!(files.iter().skip(1).all(|f| matches!(f.path.to_str(), Some("connection.ts" | "wire.ts"))));
    files.remove(0).contents
}

/// Every file generated for a fixture, kept in `runtime/test/generated/<dir>/`
/// so the Node job type-checks and runs them together. Regenerate with
/// `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
fn bless_fixture(dir: &str, files: &[comline_codegen::GeneratedFile]) {
    for file in files {
        let path = format!("{}/../runtime/test/generated/{dir}/{}", env!("CARGO_MANIFEST_DIR"), file.path.display());
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, &file.contents).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            file.contents, committed,
            "generated {dir}/{} drifted from {path} - re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript",
            file.path.display()
        );
    }
}

/// The type a schema spells `written` - a primitive name, a named type, or
/// either followed by `[]` / `[N]`.
fn type_of(written: &str) -> TypeRef {
    if let Some(rest) = written.strip_suffix(']') {
        let (element, length) = rest.rsplit_once('[').expect("an array type");
        return TypeRef::Array {
            element: Box::new(type_of(element)),
            length: (!length.is_empty()).then(|| length.parse().expect("an array length")),
            max: None,
        };
    }
    match PrimitiveType::from_name(written) {
        Some(p) => TypeRef::Primitive(p),
        None => TypeRef::Named(written.to_string()),
    }
}

fn field(name: &str, ty: &str) -> FrozenUnit {
    FrozenUnit::Field(unit_items::Field {
        docstring: None,
        parameters: vec![],
        optional: false,
        name: name.into(),
        ty: type_of(ty),
        default: None,
        span: (0, 0),
    })
}

fn arg(name: &str, ty: TypeRef) -> FrozenArgument {
    FrozenArgument {
        name: name.into(),
        ty,
        span: (0, 0),
        parameters: vec![],
    }
}

fn function(
    name: &str,
    args: Vec<FrozenArgument>,
    ret: Option<TypeRef>,
    throws: Vec<u16>,
) -> FrozenUnit {
    FrozenUnit::Function(unit_items::Function {
        docstring: String::new(),
        parameters: vec![],
        name: name.into(),
        arguments: args,
        _return: ret,
        throws,
        span: (0, 0),
    })
}

#[test]
fn interface_from_struct() {
    let out = one(vec![FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "User".to_string(),
        fields: vec![
            field("id", "s32"),
            field("username", "string"),
            FrozenUnit::Field(unit_items::Field {
                docstring: None,
                parameters: vec![],
                optional: true,
                name: "tags".to_string(),
                ty: TypeRef::Array { element: Box::new(TypeRef::Primitive(PrimitiveType::String)), length: None, max: None }, default: None,
                span: (0, 0),
            }),
        ],
        span: (0, 0),
    })]);

    assert!(out.contains("export interface User {"));
    assert!(out.contains("id: number;"));
    assert!(out.contains("username: string;"));
    assert!(out.contains("tags?: string[];"));
}

#[test]
fn type_alias_emits_and_fields_reference_it_by_name() {
    let out = one(vec![
        FrozenUnit::TypeAlias(unit_items::TypeAlias {
            docstring: None,
            parameters: vec![],
            name: "UserId".to_string(),
            target: TypeRef::Primitive(PrimitiveType::U64),
            span: (0, 0),
        }),
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Greeting".to_string(),
            fields: vec![field("sender", "UserId")],
            span: (0, 0),
        }),
    ]);

    assert!(out.contains("export type UserId = bigint;"), "got: {out}");
    assert!(out.contains("sender: UserId;"), "got: {out}");
    // Each declaration carries its `Layout`, the alias's its target's.
    assert!(out.contains("import type { Layout } from \"@comline/runtime\";"), "got: {out}");
    assert!(out.contains("export const UserIdLayout: Layout = \"u64\";"), "got: {out}");
    assert!(
        out.contains("export const GreetingLayout: Layout = { struct: [[\"sender\", () => UserIdLayout]] };"),
        "got: {out}"
    );
}

fn struct_of(name: &str, fields: Vec<FrozenUnit>) -> FrozenUnit {
    FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: name.to_string(),
        fields,
        span: (0, 0),
    })
}

/// Nothing wide, nothing extra: no `Shape`, no runtime import.
#[test]
fn every_type_declares_its_layout() {
    let out = one(vec![struct_of("Point", vec![field("x", "u32"), field("y", "f64")])]);
    assert!(out.contains("x: number;"), "got: {out}");
    assert!(out.contains("export const PointLayout: Layout = { struct: [[\"x\", \"u32\"], [\"y\", \"f64\"]] };"), "got: {out}");
    // Only the type: the runtime isn't loaded for it.
    assert!(out.contains("import type { Layout } from \"@comline/runtime\";"), "got: {out}");
}

/// Only the fields that hold a `bigint` are listed, however deep it is.
#[test]
fn a_layout_follows_arrays_options_and_named_types() {
    let mut tree = struct_of(
        "Tree",
        vec![
            field("leaves", "Leaf[]"),
            field("big", "u128[4]"),
            // Recursive: the function form is what makes this load.
            field("children", "Tree[]"),
        ],
    );
    if let FrozenUnit::Struct(unit_items::Struct { fields, .. }) = &mut tree {
        if let FrozenUnit::Field(unit_items::Field { optional, .. }) = &mut fields[0] {
            *optional = true;
        }
    }
    let out = one(vec![struct_of("Leaf", vec![field("id", "s64"), field("label", "string")]), tree]);
    assert!(
        out.contains("export const LeafLayout: Layout = { struct: [[\"id\", \"s64\"], [\"label\", \"string\"]] };"),
        "got: {out}"
    );
    assert!(
        out.contains(
            "export const TreeLayout: Layout = { struct: [[\"leaves\", { option: { array: () => LeafLayout } }], \
             [\"big\", { fixed: \"u128\", length: 4 }], [\"children\", { array: () => TreeLayout }]] };"
        ),
        "got: {out}"
    );
}

/// A union's members are told apart by kind, so each member is described.
#[test]
fn a_union_lists_every_member() {
    let mut s = struct_of("Holder", vec![]);
    if let FrozenUnit::Struct(unit_items::Struct { fields, .. }) = &mut s {
        fields.push(FrozenUnit::Field(unit_items::Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "value".into(),
            ty: TypeRef::Union(vec![type_of("string"), type_of("u64"), type_of("bool")]),
            default: None,
            span: (0, 0),
        }));
    }
    let out = one(vec![s]);
    assert!(
        out.contains("export const HolderLayout: Layout = { struct: [[\"value\", { union: [\"string\", \"u64\", \"bool\"] }]] };"),
        "got: {out}"
    );
}

/// The client decodes a result, and an error's data, with their shapes;
/// the dispatcher decodes params with theirs.
#[test]
fn every_call_passes_its_layout() {
    let out = one(chat_units());
    assert!(out.contains("codec.decode<ChatHistoryParams>(params, ChatHistoryParamsLayout)"), "got: {out}");
    assert!(out.contains("codec.encode((await this.impl.send(p)) ?? null, MessageLayout)"), "got: {out}");
    assert!(out.contains("codec.encode(null, \"unit\")"), "got: {out}");
    assert!(out.contains("call({ id: 0, name: \"send\" }, params, { layout: ChatSendParamsLayout })"), "got: {out}");
    assert!(out.contains("call({ id: 2, name: \"wipe\" }, null, { layout: \"unit\" })"), "got: {out}");
    assert!(out.contains("notify({ id: 3, name: \"note\" }, params, { layout: ChatNoteParamsLayout })"), "got: {out}");
    assert!(out.contains("decode<Message>(env.ok, MessageLayout)"), "got: {out}");
    assert!(out.contains("decode<Message[]>(env.ok, { array: MessageLayout })"), "got: {out}");
    assert!(out.contains("decode<Rejected>(env.err.body, RejectedLayout)"), "got: {out}");
}

#[test]
fn string_enum_from_enum() {
    let out = one(vec![FrozenUnit::Enum(unit_items::Enum {
        docstring: None,
        name: "Status".to_string(),
        variants: vec![
            FrozenUnit::EnumVariant("Active".to_string(), (0, 0)),
            FrozenUnit::EnumVariant("Inactive".to_string(), (0, 0)),
        ],
        span: (0, 0),
    })]);

    // Erasable syntax: a `const` object and a union, not an `enum`.
    assert!(!out.contains("enum Status"));
    assert!(out.contains("export const Status = {"));
    assert!(out.contains("Active: \"Active\","));
    assert!(out.contains("Inactive: \"Inactive\","));
    assert!(out.contains("export type Status = (typeof Status)[keyof typeof Status];"));
}

/// A struct, an `error`, and a protocol exercising: a throwing call with args, a
/// non-throwing call returning a list, a `()` return, and a one-way call.
fn chat_units() -> Vec<FrozenUnit> {
    vec![
        FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Message".into(),
            fields: vec![field("body", "string"), field("seq", "u64")],
            span: (0, 0),
        }),
        FrozenUnit::Error(unit_items::Error {
            docstring: None,
            parameters: vec![],
            ordinal: 0,
            imported_from: None,
            name: "Rejected".into(),
            message: "rejected: {self.reason}".into(),
            fields: vec![field("reason", "string")],
            span: Some((0, 0)),
            message_span: None,
            uninterpolated: vec![],
        }),
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: "Chat".into(),
            name: "Chat".into(),
            // The lockstep `Client` / `Server`, which `comline.call@1` keeps now
            // that a connection is the default.
            parameters: vec![FrozenUnit::Property {
                name: "envelope".into(),
                value: ConfigValue::Str("comline.call@1".into()),
            }],
            functions: vec![
                function(
                    "send",
                    vec![arg("text", TypeRef::Primitive(PrimitiveType::String))],
                    Some(TypeRef::Named("Message".to_string())),
                    vec![0],
                ),
                function(
                    "history",
                    vec![arg("limit", TypeRef::Primitive(PrimitiveType::U32))],
                    Some(TypeRef::Array { element: Box::new(TypeRef::Named("Message".to_string())), length: None, max: None }),
                    vec![],
                ),
                function("wipe", vec![], Some(TypeRef::Unit), vec![]),
                function(
                    "note",
                    vec![arg("text", TypeRef::Primitive(PrimitiveType::String))],
                    None,
                    vec![],
                ),
            ],
            span: (0, 0),
        }),
    ]
}

#[test]
fn protocol_emits_the_rpc_shape() {
    let out = one(chat_units());

    // handshake digest + the runtime import
    assert!(out.contains("export const IR_HASH = 0x"));
    assert!(out.contains("} from \"@comline/runtime\";"));

    // the wire payload interface + the throwable class, keyed by ordinal
    assert!(out.contains("export interface Rejected {\n    reason: string;\n}"));
    assert!(out.contains("export class RejectedError extends Error {"));
    assert!(out.contains("static readonly ordinal = 0;"));

    // params interfaces + provider interface
    assert!(out.contains("export interface ChatSendParams {\n    text: string;\n}"));
    assert!(out.contains("    /** @throws {RejectedError} */"));
    assert!(out.contains("    send(params: ChatSendParams): Promise<Message>;"));
    assert!(out.contains("    wipe(): Promise<void>;"));
    assert!(out.contains("    note(params: ChatNoteParams): Promise<void>;"));

    // call table + dispatcher
    assert!(out.contains(
        "export const CHAT_CALLS = [\"send\", \"history\", \"wipe\", \"note\"] as const;"
    ));
    assert!(out.contains("export class ChatDispatcher implements Dispatch {"));
    assert!(out.contains("if (e instanceof RejectedError) { reply.err(RejectedError.ordinal, codec.encode(e.data, RejectedLayout)); return; }"));
    assert!(out.contains("await this.impl.note(p);")); // one-way: no reply

    // client + serve helper, on `comline.call@1` and the package's `Format`
    // unless told otherwise
    assert!(out.contains("export const Format: Codec = new PackedCodec();"));
    assert!(out.contains("export class ChatClient {"));
    assert!(out.contains("codec: Codec = Format, envelope: Envelope = new Call1Envelope()"));
    assert!(out.contains("case RejectedError.ordinal:"));
    assert!(out.contains("await this.client.notify({ id: 3, name: \"note\" }, params, { layout: ChatNoteParamsLayout });"));
    assert!(out.contains(
        "export function serveChat(impl: Chat, transport: Transport, codec: Codec = Format, envelope: Envelope = new Call1Envelope()): Promise<void> {"
    ));
}

#[test]
fn envelope_annotation_and_package_default_pick_jsonrpc() {
    // @envelope = "jsonrpc" on the protocol (core writes the package's
    // `wire.envelope` the same way)
    let mut units = chat_units();
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[2] {
        parameters[0] = FrozenUnit::Property {
            name: "envelope".into(),
            value: ConfigValue::Str("jsonrpc".into()),
        };
    }
    let out = one(units);
    assert!(out.contains("    JsonRpcEnvelope,"));
    assert!(out.contains("envelope: Envelope = new JsonRpcEnvelope()"));
    assert!(!out.contains("new Call1Envelope()"));
    // JSON-RPC carries JSON, whatever the package's format.
    assert!(out.contains("codec: Codec = new JsonCodec()"), "{out}");
    assert!(!out.contains("Format"), "{out}");

}

#[test]
fn an_unknown_wire_format_is_an_error() {
    let schemas = vec![("account".to_string(), chat_units())];
    let req = GenerateRequest { wire_format: "packed".into(), ..code_req(&schemas) };
    let error = generate_typescript(&req).unwrap_err();
    assert_eq!(
        error.to_string(),
        "wire entry `packed` has no typescript mapping in the request: map it in comline.toml, as \
         `wire = { \"packed\" = \"<type>\" }`"
    );
}

/// `chat_units` over `envelope`, which nothing in this generator knows.
fn acme_units(envelope: &str) -> Vec<FrozenUnit> {
    let mut units = chat_units();
    for unit in &mut units {
        if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = unit {
            parameters.retain(|p| !matches!(p, FrozenUnit::Property { name, .. } if name == "envelope"));
            parameters.push(FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str(envelope.into()) });
        }
    }
    units
}

fn acme_req(mode: Mode) -> GenerateRequest {
    let acme = |class: &str| comline_codegen::protocol::WireMapping {
        type_path: class.into(),
        package: Some("acme-wire".into()),
        version: Some("^0.2.0".into()),
        ..Default::default()
    };
    let schemas = vec![("account".to_string(), acme_units("com.acme.lines@1"))];
    let mut req = GenerateRequest { mode, wire_format: "com.acme.cbor@1".into(), ..lib_req(&schemas) };
    req.wire.insert("com.acme.lines@1".into(), acme("LinesEnvelope"));
    req.wire.insert("com.acme.cbor@1".into(), acme("CborCodec"));
    req
}

/// A third party's envelope, by what its mapping says its profile states.
fn stating(grammar: Option<&str>, calls: &str) -> comline_codegen::protocol::WireMapping {
    comline_codegen::protocol::WireMapping {
        type_path: "LinesEnvelope".into(),
        package: Some("acme-wire".into()),
        version: Some("^0.2.0".into()),
        grammar: grammar.map(str::to_string),
        calls: Some(calls.to_string()),
        ..Default::default()
    }
}

#[test]
fn a_third_party_envelope_writing_json_encodes_with_json() {
    let schemas = vec![("account".to_string(), acme_units("com.acme.lines@1"))];
    let source = |grammar| {
        let mut req = lib_req(&schemas);
        req.mode = Mode::Code;
        req.wire.insert("com.acme.lines@1".into(), stating(grammar, "by_index"));
        generate_typescript(&req).unwrap().remove(0).contents
    };
    let writes_json = source(Some("json"));
    assert!(writes_json.contains("new JsonCodec()"), "{writes_json}");
    assert!(!writes_json.contains("export const Format"), "{writes_json}");
    let opaque = source(None);
    assert!(opaque.contains("Format"), "{opaque}");
    assert!(!opaque.contains("new JsonCodec()"), "{opaque}");
}

#[test]
fn a_third_party_envelope_naming_its_calls_takes_method_names() {
    let mut units = acme_units("com.acme.lines@1");
    for unit in &mut units {
        if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = unit {
            parameters.retain(|p| !matches!(p, FrozenUnit::Property { name, .. } if name == "envelope" || name == "provider"));
            parameters.push(FrozenUnit::Property { name: "provider".into(), value: ConfigValue::Name("Client".into()) });
            parameters.push(FrozenUnit::Property {
                name: "envelope".into(),
                value: ConfigValue::Dict(vec![
                    ("name".into(), ConfigValue::Str("com.acme.lines@1".into())),
                    ("method_names".into(), ConfigValue::Name("qualified".into())),
                ]),
            });
        }
    }
    let schemas = vec![("account".to_string(), units)];
    let mut req = lib_req(&schemas);
    req.mode = Mode::Code;
    req.wire.insert("com.acme.lines@1".into(), stating(None, "by_name"));
    let source = generate_typescript(&req).unwrap().remove(0).contents;
    assert!(source.contains(r#"name: "account."#), "{source}");
}

#[test]
fn an_unmapped_envelope_is_an_error_not_a_fallback() {
    let schemas = vec![("account".to_string(), acme_units("com.acme.lines@1"))];
    let error = generate_typescript(&code_req(&schemas)).unwrap_err().to_string();
    assert!(error.starts_with("wire entry `com.acme.lines@1` has no typescript mapping in the request"), "{error}");
}

/// A third-party envelope and codec, imported from the package their mapping
/// names, kept in `runtime/test/generated/acme.ts` so the Node job
/// type-checks it against a stub of that package
/// (`runtime/test/generated/acme-wire.ts`). Regenerate with
/// `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn a_third_party_envelope_and_codec_are_imported_from_their_package() {
    let mut files = generate_typescript(&acme_req(Mode::Code)).unwrap();
    let generated = files.remove(0).contents;
    assert!(generated.contains("import { LinesEnvelope, CborCodec } from \"acme-wire\";\n"), "{generated}");
    assert!(generated.contains("envelope: Envelope = new LinesEnvelope()"), "{generated}");
    assert!(generated.contains("export const Format: Codec = new CborCodec();"), "{generated}");
    assert!(!generated.contains("Call1Envelope"), "{generated}");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/test/generated/acme.ts");
    if std::env::var_os("TS_BLESS").is_some() {
        std::fs::write(path, &generated).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        generated, committed,
        "generated acme drifted from runtime/test/generated/acme.ts — \
         re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
    );
}

/// `Clock`, lockstep (`comline.call@1`), and `Link`, on a connection (the
/// default), both running `handshake`.
fn hello_units(handshake: &str) -> Vec<FrozenUnit> {
    let protocol = |name: &str, envelope: Option<&str>| {
        let mut parameters =
            vec![FrozenUnit::Property { name: "handshake".into(), value: ConfigValue::Str(handshake.into()) }];
        if let Some(envelope) = envelope {
            parameters.push(FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str(envelope.into()) });
        }
        FrozenUnit::Protocol(unit_items::Protocol {
            docstring: name.into(),
            name: name.into(),
            parameters,
            functions: vec![function("now", vec![], Some(TypeRef::Primitive(PrimitiveType::U32)), vec![])],
            span: (0, 0),
        })
    };
    vec![protocol("Clock", Some("comline.call@1")), protocol("Link", None)]
}

#[test]
fn an_unmapped_handshake_is_an_error_not_a_fallback() {
    let schemas = vec![("hello".to_string(), hello_units("com.acme.hello@1"))];
    let error = generate_typescript(&code_req(&schemas)).unwrap_err().to_string();
    assert!(error.starts_with("wire entry `com.acme.hello@1` has no typescript mapping in the request"), "{error}");
}

/// A third-party handshake, imported from the package its mapping names and
/// passed wherever generated code opens: the lockstep `Client` / `Server`,
/// and the package's `accept` / `connect`. Kept in
/// `runtime/test/generated/hello/` so the Node job type-checks it against
/// the stub package (`runtime/test/generated/acme-wire.ts`), whose
/// `HelloHandshake` implements the runtime's `Handshake`. Regenerate with
/// `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn a_third_party_handshake_is_imported_and_run() {
    let schemas = vec![("hello".to_string(), hello_units("com.acme.hello@1"))];
    let mut req = code_req(&schemas);
    req.wire.insert(
        "com.acme.hello@1".into(),
        comline_codegen::protocol::WireMapping {
            type_path: "HelloHandshake".into(),
            package: Some("acme-wire".into()),
            version: Some("^0.2.0".into()),
            ..Default::default()
        },
    );
    let files = generate_typescript(&req).unwrap();
    let file = |name: &str| files.iter().find(|f| f.path.to_str() == Some(name)).unwrap().contents.clone();
    let (hello, connection, wire) = (file("hello.ts"), file("connection.ts"), file("wire.ts"));
    assert!(hello.contains("import { HelloHandshake } from \"acme-wire\";\n"), "{hello}");
    assert!(hello.contains("await Client.connect(transport, codec, IR_HASH, envelope, new HelloHandshake())"), "{hello}");
    assert!(hello.contains(".serve(transport, IR_HASH, new HelloHandshake());"), "{hello}");
    assert!(connection.contains("import { HelloHandshake } from \"acme-wire\";\n"), "{connection}");
    assert!(
        connection.contains("await Connection.accept(transport, Format, CONNECTION_IR_HASH, undefined, new HelloHandshake(), (conn) => {"),
        "{connection}"
    );
    for (name, generated) in [("hello.ts", &hello), ("connection.ts", &connection), ("wire.ts", &wire)] {
        let path = format!("{}/../runtime/test/generated/hello/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, generated).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            *generated, committed,
            "generated {name} drifted from runtime/test/generated/hello/ — \
             re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
        );
    }
}

/// `Link`, on a connection over `envelope`, with the request's mappings and
/// `declared`, each by name, kind, class and the grammar it writes. They come
/// from `package`, and every envelope frames both ways and names the protocol.
fn on_a_declared_connection(
    wire_format: &str,
    envelope: &str,
    package: &str,
    declared: &[(&str, WireKind, &str, Option<&str>)],
) -> Vec<GeneratedFile> {
    let mut units = hello_units("comline.handshake@1");
    units.retain(|u| matches!(u, FrozenUnit::Protocol(unit_items::Protocol { name, .. }) if name == "Link"));
    if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
        parameters.push(FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str(envelope.into()) });
        // JSON-RPC is on a connection only where the client provides something.
        parameters.push(FrozenUnit::Property { name: "provider".into(), value: ConfigValue::Name("Multiple".into()) });
    }
    let schemas = vec![("framed".to_string(), units)];
    let mut req = GenerateRequest { wire_format: wire_format.into(), ..code_req(&schemas) };
    for (name, kind, class, grammar) in declared {
        let facts: &[(&str, &str)] = match kind {
            WireKind::Envelope => &[("directions", "both"), ("protocol", "named")],
            _ => &[],
        };
        req.wire.insert(
            name.to_string(),
            comline_codegen::protocol::WireMapping {
                type_path: class.to_string(),
                package: Some(package.into()),
                kind: Some(*kind),
                grammar: grammar.map(str::to_string),
                facts: facts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                ..Default::default()
            },
        );
    }
    generate_typescript(&req).unwrap()
}

fn contents<'a>(files: &'a [GeneratedFile], name: &str) -> &'a str {
    &files.iter().find(|f| f.path.to_str() == Some(name)).unwrap().contents
}

/// A package's own envelope on a connection is passed to it, rather than left
/// to the runtime's default (comline-typescript#252). Kept in
/// `runtime/test/generated/framed/`, which `runtime/test/declared-wire.test.ts`
/// runs over an envelope and a format no official one could be taken for.
/// Regenerate with `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn a_declared_envelope_opens_the_connection() {
    // Imported by path, so that Node finds the stub when the test runs.
    let files = on_a_declared_connection("com.acme.tagged@1", "com.acme.framed@1", "../acme-wire.js", &[
        ("com.acme.framed@1", WireKind::Envelope, "FramedEnvelope", None),
        ("com.acme.tagged@1", WireKind::Format, "TaggedCodec", None),
    ]);
    let connection = contents(&files, "connection.ts");
    assert!(connection.contains("import { FramedEnvelope } from \"../acme-wire.js\";\n"), "{connection}");
    for side in ["accept", "connect"] {
        let open = format!("await Connection.{side}(transport, Format, CONNECTION_IR_HASH, new FramedEnvelope()");
        assert!(connection.contains(&open), "{connection}");
    }
    for name in ["framed.ts", "connection.ts", "wire.ts"] {
        let generated = contents(&files, name);
        let path = format!("{}/../runtime/test/generated/framed/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, generated).unwrap();
            continue;
        }
        assert_eq!(
            generated,
            std::fs::read_to_string(&path).unwrap_or_default(),
            "generated {name} drifted from runtime/test/generated/framed/ — \
             re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
        );
    }
}

/// An envelope that writes JSON encodes with the package's format where that
/// writes JSON, and with `json@1` only where it doesn't (generation#119).
#[test]
fn a_declared_json_format_is_used_on_an_envelope_writing_json() {
    let opens = |wire_format: &str, envelope: &str| {
        let files = on_a_declared_connection(wire_format, envelope, "acme-wire", &[
            ("com.acme.fastjson@1", WireKind::Format, "FastJson", Some("json")),
            ("com.acme.jsonlines@1", WireKind::Envelope, "JsonLines", Some("json")),
        ]);
        let connection = contents(&files, "connection.ts");
        let at = connection.find("Connection.accept(").unwrap();
        connection[at..].split(", undefined, (conn) =>").next().unwrap().to_string() + ")"
    };
    assert_eq!(
        opens("com.acme.fastjson@1", "jsonrpc@1"),
        "Connection.accept(transport, new FastJson(), CONNECTION_IR_HASH, new JsonRpcConnectionEnvelope())"
    );
    assert_eq!(
        opens("comline.packed@1", "jsonrpc@1"),
        "Connection.accept(transport, new JsonCodec(), CONNECTION_IR_HASH, new JsonRpcConnectionEnvelope())"
    );
    assert_eq!(
        opens("com.acme.fastjson@1", "com.acme.jsonlines@1"),
        "Connection.accept(transport, new FastJson(), CONNECTION_IR_HASH, new JsonLines())"
    );
    assert_eq!(
        opens("comline.packed@1", "com.acme.jsonlines@1"),
        "Connection.accept(transport, new JsonCodec(), CONNECTION_IR_HASH, new JsonLines())"
    );
}

#[test]
fn lib_output_depends_on_a_mapped_package() {
    let files = generate_typescript(&acme_req(Mode::Lib)).unwrap();
    let manifest = &files.iter().find(|f| f.path.to_str() == Some("package.json")).unwrap().contents;
    assert!(manifest.contains("    \"acme-wire\": \"^0.2.0\""), "{manifest}");
    assert_eq!(manifest.matches("@comline/runtime").count(), 1, "{manifest}");
}

#[test]
fn msgpack_is_refused_until_the_runtime_has_a_codec() {
    let schemas = vec![("account".to_string(), chat_units())];
    let req = GenerateRequest { wire_format: "msgpack@1".into(), ..code_req(&schemas) };
    let error = generate_typescript(&req).unwrap_err().to_string();
    assert!(error.contains("no MessagePack codec"), "{error}");
}

#[test]
fn a_schema_without_a_protocol_has_no_ir_hash_or_runtime_import() {
    let out = one(vec![FrozenUnit::Enum(unit_items::Enum {
        docstring: None,
        name: "Status".to_string(),
        variants: vec![FrozenUnit::EnumVariant("Active".to_string(),
            (0, 0),
        )],
        span: (0, 0),
    })]);
    assert!(!out.contains("IR_HASH"));
    // Only its `Layout`'s type, which loads nothing.
    assert!(out.contains("import type { Layout } from \"@comline/runtime\";\n"), "{out}");
    assert_eq!(out.matches("import").count(), 1, "{out}");
}

/// The generated `Chat` client / dispatcher, kept in
/// `runtime/test/generated/chat.ts` so the Node job type-checks and runs it.
/// Regenerate with `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn generated_chat_matches_the_runtime_test_fixture() {
    let generated = one(chat_units());
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/test/generated/chat.ts"
    );
    if std::env::var_os("TS_BLESS").is_some() {
        std::fs::write(path, &generated).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        generated, committed,
        "generated Chat drifted from runtime/test/generated/chat.ts — \
         re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
    );
}

#[test]
fn lib_mode_emits_an_npm_package() {
    let schemas = vec![
        ("chat".to_string(), chat_units()),
        ("billing".to_string(), vec![]),
    ];
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let by_path = |p: &str| {
        &files
            .iter()
            .find(|f| f.path.to_str().unwrap() == p)
            .unwrap()
            .contents
    };

    let pkg = by_path("package.json");
    assert!(pkg.contains("\"name\": \"chat\""));
    assert!(pkg.contains("\"version\": \"0.3.0\""));
    assert!(pkg.contains("\"type\": \"module\""));
    assert!(pkg.contains("\"@comline/runtime\": \"^0.1.0\"")); // a protocol pulls it in

    assert!(
        pkg.contains("\"./*\""),
        "subpath exports, for `chat/billing`: {pkg}"
    );

    // The declared version and up, never a ceiling: npm would refuse a newer compiler.
    assert!(pkg.contains("\"peerDependencies\": {\n    \"typescript\": \">=5.0\"\n  }"));
    assert!(pkg.contains("\"typescript\": { \"optional\": true }"));
    let tsconfig = by_path("tsconfig.json");
    assert!(tsconfig.contains("\"NodeNext\""));
    assert!(tsconfig.contains("\"target\": \"ES2020\""));
    assert!(tsconfig.contains("\"exactOptionalPropertyTypes\": true"));
    assert!(by_path("src/chat.ts")
        .starts_with("// Generated by Comline\n// For TypeScript 5.0 or later; verified up to 5.9.\n"));

    let index = by_path("src/index.ts");
    assert!(index.contains("export * as chat from \"./chat.js\";"));
    assert!(index.contains("export * as billing from \"./billing.js\";"));

    assert!(by_path("src/chat.ts").contains("export class ChatClient {"));
    assert!(files
        .iter()
        .any(|f| f.path.to_str().unwrap() == "src/billing.ts"));
}

#[test]
fn lib_mode_omits_the_runtime_dep_without_a_protocol() {
    let schemas = vec![("data".to_string(), vec![])];
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let pkg = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "package.json")
        .unwrap()
        .contents;
    assert!(!pkg.contains("@comline/runtime"));
}

/// `use <path>` as core freezes it: one leaf entry per bound name.
fn import(path: &str, alias: Option<&str>) -> FrozenUnit {
    FrozenUnit::Import((path.into(), alias.map(Into::into), (0, 0)).into())
}

fn struct_with(name: &str, fields: Vec<FrozenUnit>) -> FrozenUnit {
    FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: name.into(),
        fields,
        span: (0, 0),
    })
}

/// A package shaped like a real one: the consumer's own schemas plus the
/// implicit std library, which is nested and present in *every* package -
/// the reason flat-only `lib` mode could never generate anything.
fn nested_package() -> Vec<(String, Vec<FrozenUnit>)> {
    vec![
        (
            "none".to_string(),
            vec![
                import("types::Greeting", None),
                struct_with("Test", vec![field("greeting", "Greeting")]),
            ],
        ),
        (
            "types".to_string(),
            vec![struct_with("Greeting", vec![field("message", "string")])],
        ),
        (
            "std/http".to_string(),
            vec![struct_with("Request", vec![field("uri", "str")])],
        ),
        (
            "std/validators".to_string(),
            vec![struct_with("StringBounds", vec![field("max", "u32")])],
        ),
    ]
}

#[test]
fn lib_mode_mirrors_nested_namespaces() {
    let schemas = nested_package();
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f.path.to_str().unwrap()).collect();

    for expected in [
        "src/index.ts",
        "src/none.ts",
        "src/types.ts",
        "src/std/index.ts",
        "src/std/http.ts",
        "src/std/validators.ts",
    ] {
        assert!(paths.contains(&expected), "missing {expected}: {paths:?}");
    }

    let by_path = |p: &str| {
        &files
            .iter()
            .find(|f| f.path.to_str().unwrap() == p)
            .unwrap()
            .contents
    };

    // Each level names its children, so nothing is flattened into the
    // package root and `std/http`'s `Request` can't collide with yours.
    let root = by_path("src/index.ts");
    assert!(
        root.contains("export * as none from \"./none.js\";"),
        "got: {root}"
    );
    assert!(
        root.contains("export * as types from \"./types.js\";"),
        "got: {root}"
    );
    assert!(
        root.contains("export * as std from \"./std/index.js\";"),
        "a grouping node points at its own barrel: {root}"
    );
    assert!(
        !root.contains("std/http"),
        "the root names `std`, not its children: {root}"
    );

    let std_index = by_path("src/std/index.ts");
    assert!(
        std_index.contains("export * as http from \"./http.js\";"),
        "got: {std_index}"
    );
    assert!(
        std_index.contains("export * as validators from \"./validators.js\";"),
        "got: {std_index}"
    );
}

#[test]
fn lib_mode_refuses_a_schema_that_is_also_a_namespace() {
    let schemas = vec![
        ("std".to_string(), vec![]),
        ("std/http".to_string(), vec![]),
    ];
    let err = generate_typescript(&lib_req(&schemas))
        .unwrap_err()
        .to_string();
    assert!(err.contains("both a schema and a namespace"), "got: {err}");
    assert!(
        err.contains("export * as std"),
        "names the line it can't write: {err}"
    );
}

// ── cross-schema references ────────────────────────────────────────────────

/// The file a schema generates, by namespace, in `code` mode.
fn code_file(schemas: &[(String, Vec<FrozenUnit>)], namespace: &str) -> String {
    let files = generate_typescript(&code_req(schemas)).unwrap();
    files
        .iter()
        .find(|f| f.path.to_str().unwrap() == format!("{namespace}.ts"))
        .unwrap_or_else(|| panic!("no file for {namespace}"))
        .contents
        .clone()
}

#[test]
fn a_cross_schema_reference_is_imported() {
    let schemas = nested_package();
    let out = code_file(&schemas, "none");
    assert!(
        out.contains("import type { Greeting } from \"./types.js\";"),
        "a referenced type from another schema must be imported: {out}"
    );
    assert!(out.contains("greeting: Greeting;"), "got: {out}");
}

#[test]
fn a_cross_schema_import_is_imported_in_lib_mode_too() {
    let schemas = nested_package();
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let none = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "src/none.ts")
        .unwrap()
        .contents;
    assert!(
        none.contains("import type { Greeting } from \"./types.js\";"),
        "got: {none}"
    );
}

#[test]
fn an_import_specifier_is_relative_to_the_importing_schema() {
    // `std/http` sits a directory down, so reaching a root-level schema is
    // `../`, and a sibling under `std/` is `./`.
    let schemas = vec![
        (
            "std/http".to_string(),
            vec![
                import("types::Greeting", None),
                import("std::validators::StringBounds", None),
                struct_with(
                    "Request",
                    vec![
                        field("greeting", "Greeting"),
                        field("bounds", "StringBounds"),
                    ],
                ),
            ],
        ),
        (
            "types".to_string(),
            vec![struct_with("Greeting", vec![field("message", "string")])],
        ),
        (
            "std/validators".to_string(),
            vec![struct_with("StringBounds", vec![field("max", "u32")])],
        ),
    ];
    let out = code_file(&schemas, "std/http");
    assert!(
        out.contains("import type { Greeting } from \"../types.js\";"),
        "got: {out}"
    );
    assert!(
        out.contains("import type { StringBounds } from \"./validators.js\";"),
        "a sibling namespace is `./`, not `../std/`: {out}"
    );
}

#[test]
fn an_alias_imports_the_name_the_other_schema_declares() {
    let schemas = vec![
        (
            "none".to_string(),
            vec![
                import("types::Greeting", Some("G")),
                struct_with("Test", vec![field("greeting", "G")]),
            ],
        ),
        (
            "types".to_string(),
            vec![struct_with("Greeting", vec![field("message", "string")])],
        ),
    ];
    let out = code_file(&schemas, "none");
    assert!(
        out.contains("import type { Greeting as G } from \"./types.js\";"),
        "`Greeting` is the only name the other module exports: {out}"
    );
    assert!(out.contains("greeting: G;"), "got: {out}");
}

#[test]
fn a_glob_use_binds_the_names_the_other_schema_declares() {
    // Core expands `use types::*` into the `::*` marker **plus** one leaf
    // `Import` per name the target declares - the marker alone binds
    // nothing. That is `resolve_use_declaration`, and it holds for `std` too:
    // a real project with `use std::http::*` generates
    // `crate::std::http::Request`, resolved from the leaves.
    //
    // The leaves were missing here, so this fixture was asserting against
    // input core never produces. It is the generator's own glob expansion
    // this used to exercise - redundant with core's, and now gone.
    let schemas = vec![
        (
            "none".to_string(),
            vec![
                import("types::*", None),
                import("types::Greeting", None),
                import("types::Unused", None),
                struct_with("Test", vec![field("greeting", "Greeting")]),
            ],
        ),
        (
            "types".to_string(),
            vec![
                struct_with("Greeting", vec![field("message", "string")]),
                struct_with("Unused", vec![]),
            ],
        ),
    ];
    let out = code_file(&schemas, "none");
    assert!(
        out.contains("import type { Greeting } from \"./types.js\";"),
        "got: {out}"
    );
    assert!(
        !out.contains("Unused"),
        "a glob still imports only what is used: {out}"
    );
}

#[test]
fn an_unused_use_emits_no_import() {
    // `use std::http::HttpMethod` with nothing referring to it - common in
    // real schemas, and an import for it would be dead weight.
    let schemas = vec![
        (
            "none".to_string(),
            vec![
                import("std::http::HttpMethod", None),
                struct_with("Test", vec![field("message", "string")]),
            ],
        ),
        (
            "std/http".to_string(),
            vec![FrozenUnit::Enum(unit_items::Enum {
                docstring: None,
                name: "HttpMethod".into(),
                variants: vec![],
                span: (0, 0),
            })],
        ),
    ];
    let out = code_file(&schemas, "none");
    assert!(
        !out.contains("http") && !out.contains("HttpMethod"),
        "nothing is referenced, so nothing is imported: {out}"
    );
}

#[test]
fn a_reference_to_a_schema_the_package_does_not_carry_stays_bare() {
    // A generator that doesn't inline some dependency emits no file for it,
    // so an import pointing there would never resolve.
    let schemas = vec![(
        "none".to_string(),
        vec![
            import("elsewhere::Thing", None),
            struct_with("Test", vec![field("thing", "Thing")]),
        ],
    )];
    let out = code_file(&schemas, "none");
    assert!(!out.contains("elsewhere"), "got: {out}");
    assert!(out.contains("thing: Thing;"), "got: {out}");
}

/// A package depending on `shared`, whose schemas are in the request under
/// its name, and whose imports between them are written relative to it.
fn package_with_a_dependency(shapes: Vec<FrozenUnit>) -> GenerateRequest {
    let schemas = vec![
        (
            "api".to_string(),
            vec![
                import("shared::shapes::Line", None),
                struct_with("Shape", vec![field("line", "Line")]),
            ],
        ),
        (
            "shared/geo".to_string(),
            vec![struct_with("Point", vec![field("x", "u32")])],
        ),
        ("shared/shapes".to_string(), shapes),
    ];
    GenerateRequest { dependencies: vec!["shared".into()], ..code_req(&schemas) }
}

fn file_of(req: &GenerateRequest, namespace: &str) -> String {
    let files = generate_typescript(req).unwrap();
    files
        .iter()
        .find(|f| f.path.to_str().unwrap() == format!("{namespace}.ts"))
        .unwrap_or_else(|| panic!("no file for {namespace}"))
        .contents
        .clone()
}

#[test]
fn an_import_between_a_dependencys_schemas_is_imported_from_the_dependency() {
    // generation#176: `geo::Point` names no schema in the request, and was
    // left bare with no import.
    for path in ["geo::Point", "package::geo::Point"] {
        let req = package_with_a_dependency(vec![
            import(path, None),
            struct_with("Line", vec![field("a", "Point")]),
        ]);
        let out = file_of(&req, "shared/shapes");
        assert!(out.contains("import type { Point } from \"./geo.js\";"), "{path}: {out}");
        assert!(out.contains("a: Point;"), "{path}: {out}");

        let api = file_of(&req, "api");
        assert!(api.contains("import type { Line } from \"./shared/shapes.js\";"), "{api}");
    }
}

#[test]
fn provenance_names_the_dependency_a_schema_is_in() {
    let mut req = package_with_a_dependency(vec![
        import("geo::Point", None),
        struct_with("Line", vec![field("a", "Point")]),
    ]);
    // Without its name in `dependencies`, provenance is what says so.
    req.dependencies = vec![];
    req.provenance = [
        ("api".to_string(), comline_codegen::protocol::Provenance::Own),
        ("shared::geo".to_string(), comline_codegen::protocol::Provenance::Dependency("shared".into())),
        ("shared::shapes".to_string(), comline_codegen::protocol::Provenance::Dependency("shared".into())),
    ]
    .into();
    let out = file_of(&req, "shared/shapes");
    assert!(out.contains("import type { Point } from \"./geo.js\";"), "{out}");
}

#[test]
fn a_type_named_by_its_full_path_is_imported() {
    // No `use`: the type is named `shared::geo::Point` where it's used.
    let req = package_with_a_dependency(vec![
        struct_with("Line", vec![field("a", "shared::geo::Point"), field("b", "geo::Point[]")]),
    ]);
    let out = file_of(&req, "shared/shapes");
    assert!(out.contains("import { PointLayout } from \"./geo.js\";"), "{out}");
    assert!(out.contains("import type { Point } from \"./geo.js\";"), "{out}");
    assert!(out.contains("a: Point;"), "{out}");
    assert!(out.contains("b: Point[];"), "{out}");
    assert!(!out.contains("::"), "{out}");
}

#[test]
fn a_type_named_by_its_full_path_keeps_clear_of_a_name_the_schema_declares() {
    let req = package_with_a_dependency(vec![
        struct_with("Point", vec![field("x", "u32")]),
        struct_with("Line", vec![field("a", "geo::Point"), field("b", "Point")]),
    ]);
    let out = file_of(&req, "shared/shapes");
    assert!(out.contains("Point as shared_geo_Point"), "{out}");
    assert!(out.contains("a: shared_geo_Point;"), "{out}");
    assert!(out.contains("b: Point;"), "{out}");
}

// ── external std ───────────────────────────────────────────────────────────

/// A package whose own schema uses a std type, with std present as it always
/// is - the shape every real project has.
fn package_using_std() -> Vec<(String, Vec<FrozenUnit>)> {
    vec![
        (
            "none".to_string(),
            vec![
                import("std::http::Request", None),
                struct_with("Test", vec![field("req", "Request")]),
            ],
        ),
        (
            "std/http".to_string(),
            vec![struct_with("Request", vec![field("uri", "str")])],
        ),
        (
            "std/validators".to_string(),
            vec![struct_with("StringBounds", vec![field("max", "u32")])],
        ),
    ]
}

#[test]
fn external_std_emits_no_std_files() {
    let schemas = package_using_std();
    let files = generate_typescript(&external_std_req(&schemas)).unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f.path.to_str().unwrap()).collect();

    assert!(paths.contains(&"src/none.ts"), "{paths:?}");
    assert!(
        !paths.iter().any(|p| p.contains("std")),
        "std comes from its own package, so nothing here: {paths:?}"
    );

    // ... and the barrel doesn't name a module that was never written.
    let index = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "src/index.ts")
        .unwrap()
        .contents;
    assert!(!index.contains("std"), "got: {index}");
}

/// The regression this is most at risk of: std is filtered out of the emitted
/// set, and if references were resolved against *that* list instead of the
/// whole request, every std import would vanish and the bare names would be
/// back. Pairs with
/// `a_reference_to_a_schema_the_package_does_not_carry_stays_bare`, which
/// asserts the opposite case through the same code - together they pin the
/// distinction between "not emitted" and "not known".
#[test]
fn external_std_is_still_imported_though_no_file_is_emitted() {
    let schemas = package_using_std();
    let files = generate_typescript(&external_std_req(&schemas)).unwrap();
    let none = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "src/none.ts")
        .unwrap()
        .contents;

    assert!(
        none.contains("import type { Request } from \"@comline/std/http\";"),
        "the `std` segment is stripped - `@comline/std` is its own root: {none}"
    );
    assert!(none.contains("req: Request;"), "got: {none}");
}

#[test]
fn external_std_declares_the_dependency() {
    let schemas = package_using_std();
    let files = generate_typescript(&external_std_req(&schemas)).unwrap();
    let pkg = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "package.json")
        .unwrap()
        .contents;
    assert!(pkg.contains("\"@comline/std\": \"^0.1.0\""), "got: {pkg}");
}

#[test]
fn external_std_declares_nothing_when_there_was_no_std() {
    // A request with no std schemas at all: the flag is on, but there is
    // nothing it applied to, so the dependency would be a lie.
    let schemas = vec![(
        "none".to_string(),
        vec![struct_with("Test", vec![field("message", "string")])],
    )];
    let files = generate_typescript(&external_std_req(&schemas)).unwrap();
    let pkg = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "package.json")
        .unwrap()
        .contents;
    assert!(!pkg.contains("@comline/std"), "got: {pkg}");
}

#[test]
fn inlined_std_imports_by_relative_path() {
    // The default: std is part of this package, so it is reached the same way
    // any other schema is.
    let schemas = package_using_std();
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let none = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "src/none.ts")
        .unwrap()
        .contents;
    assert!(
        none.contains("import type { Request } from \"./std/http.js\";"),
        "got: {none}"
    );
    assert!(
        files
            .iter()
            .any(|f| f.path.to_str().unwrap() == "src/std/http.ts"),
        "and the file is written"
    );

    let pkg = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "package.json")
        .unwrap()
        .contents;
    assert!(
        !pkg.contains("@comline/std"),
        "nothing external to declare: {pkg}"
    );
}

#[test]
fn external_std_in_code_mode_says_what_to_install() {
    // `code` mode has no manifest to put the dependency in, so the file does
    // the telling.
    let schemas = package_using_std();
    let req = GenerateRequest {
        external_std: true,
        ..code_req(&schemas)
    };
    let files = generate_typescript(&req).unwrap();
    let none = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "none.ts")
        .unwrap()
        .contents;

    assert!(
        none.contains("npm install @comline/std@^0.1.0"),
        "got: {none}"
    );
    assert!(
        none.contains("import type { Request } from \"@comline/std/http\";"),
        "got: {none}"
    );
    assert!(
        !files
            .iter()
            .any(|f| f.path.to_str().unwrap().contains("std")),
        "still no std files in code mode"
    );
}

#[test]
fn a_file_not_touching_std_gets_no_install_note() {
    // `none` uses std; `plain` doesn't, and only `none` should carry the note.
    let mut schemas = package_using_std();
    schemas.push((
        "plain".to_string(),
        vec![struct_with("Plain", vec![field("message", "string")])],
    ));
    let req = GenerateRequest {
        external_std: true,
        ..code_req(&schemas)
    };
    let files = generate_typescript(&req).unwrap();
    let plain = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "plain.ts")
        .unwrap()
        .contents;
    assert!(!plain.contains("npm install"), "got: {plain}");
}

/// A schema of nothing but constants generated an empty file - the
/// declarations were dropped on the floor.
#[test]
fn constants_are_emitted() {
    let constant = |doc: Option<&str>, name: &str, ty: PrimitiveType, value: Literal| {
        FrozenUnit::Constant(unit_items::Constant {
            docstring: doc.map(str::to_string),
            name: name.to_string(),
            ty: TypeRef::Primitive(ty),
            value: Some(value),
            span: (0, 0),
        })
    };
    let schemas = vec![(
        "limits".to_string(),
        vec![
            constant(
                Some("How many times a client retries."),
                "MAX_RETRIES",
                PrimitiveType::U8,
                Literal::Integer(5),
            ),
            constant(
                None,
                "SERVICE_NAME",
                PrimitiveType::String,
                Literal::String("store".into()),
            ),
            constant(None, "DEBUG", PrimitiveType::Bool, Literal::Bool(true)),
            constant(None, "HUGE", PrimitiveType::U128, Literal::Integer(7)),
            constant(None, "BIG", PrimitiveType::U64, Literal::Integer(9)),
        ],
    )];
    let out = code_file(&schemas, "limits");

    assert!(
        out.contains(
            "/**\n * How many times a client retries.\n */\nexport const MAX_RETRIES = 5;"
        ),
        "got: {out}"
    );
    // No `: number` annotation - the inferred literal type says more.
    assert!(!out.contains("MAX_RETRIES: number"), "got: {out}");
    assert!(
        out.contains("export const SERVICE_NAME = \"store\";"),
        "got: {out}"
    );
    assert!(out.contains("export const DEBUG = true;"), "got: {out}");
    // `bigint`, so the literal needs the suffix to actually be one.
    assert!(out.contains("export const HUGE = 7n;"), "got: {out}");
    assert!(out.contains("export const BIG = 9n;"), "got: {out}");
}

/// A constant can name another constant or an integer type's bound
/// (core#168); it's emitted with the value that comes to, not dropped.
#[test]
fn a_constant_naming_another_is_emitted_with_its_value() {
    let constant = |name: &str, ty: PrimitiveType, value: Literal| FrozenUnit::Constant(unit_items::Constant {
        docstring: None,
        name: name.to_string(),
        ty: TypeRef::Primitive(ty),
        value: Some(value),
        span: (0, 0),
    });
    let reference = |r: &str| Literal::Reference(r.to_string());
    let schemas = vec![
        ("base".to_string(), vec![constant("BASE", PrimitiveType::U32, Literal::Integer(9))]),
        (
            "limits".to_string(),
            vec![
                FrozenUnit::Import(("base::BASE".to_string(), None, (0, 0)).into()),
                constant("A", PrimitiveType::U32, reference("BASE")),
                constant("WIDE", PrimitiveType::U64, reference("A")),
                constant("TOP", PrimitiveType::U64, reference("u64::MAX")),
                constant("NAME", PrimitiveType::String, Literal::String("n".to_string())),
                constant("LABEL", PrimitiveType::String, reference("NAME")),
            ],
        ),
    ];
    let out = code_file(&schemas, "limits");
    for line in [
        "export const A = 9;",
        // `bigint`, whatever the constant it names was.
        "export const WIDE = 9n;",
        "export const TOP = 18446744073709551615n;",
        "export const LABEL = \"n\";",
    ] {
        assert!(out.contains(line), "missing `{line}` in: {out}");
    }
}

/// `! A, B`. The IR has always modelled `throws` as a list, so this needed
/// nothing — but nothing proved it either, because the grammar could only
/// produce one.
#[test]
fn a_function_with_several_throws_documents_and_catches_each() {
    let error = |ordinal: u16, name: &str| FrozenUnit::Error(unit_items::Error {
        docstring: None,
        parameters: vec![],
        ordinal,
        imported_from: None,
        name: name.to_string(),
        message: format!("{name} happened"),
        fields: vec![],
        span: None,
        message_span: None,
        uninterpolated: vec![],
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Vault".to_string(),
        // The `!` clause's own order, which need not be ordinal order.
        functions: vec![function("open", vec![], Some(TypeRef::Unit), vec![1, 0])],
        span: (0, 0),
    });
    let src = one(vec![error(0, "NotFound"), error(1, "Denied"), proto]);

    // Both errors are documented on the interface, in clause order.
    assert!(
        src.contains("/** @throws {DeniedError | NotFoundError} */"),
        "{src}"
    );
    // The dispatcher tests for each, and still faults on anything else.
    assert!(
        src.contains("if (e instanceof DeniedError) { reply.err(DeniedError.ordinal,"),
        "{src}"
    );
    assert!(
        src.contains("if (e instanceof NotFoundError) { reply.err(NotFoundError.ordinal,"),
        "{src}"
    );
    assert!(src.contains("reply.fault();"), "{src}");
    // And the client maps both ordinals back to their thrown class.
    assert!(src.contains("case DeniedError.ordinal:"), "{src}");
    assert!(src.contains("case NotFoundError.ordinal:"), "{src}");
    // A peer's fault is a runtime error, taken off the union first.
    assert!(
        src.contains("if (\"fault\" in env) throw RuntimeError.provider();"),
        "{src}"
    );
}

/// `error Rude` becomes `class RudeError`, so a declared `RudeError` of any
/// kind collides with it — the TypeScript route into the same bug Rust hits
/// via `<Proto>Error`.
#[test]
fn an_error_suffix_that_collides_with_a_declaration_is_refused() {
    let declared = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "RudeError".to_string(),
        fields: vec![],
        span: (0, 0),
    });
    let error = FrozenUnit::Error(unit_items::Error {
        docstring: None,
        parameters: vec![],
        ordinal: 0,
        imported_from: None,
        name: "Rude".to_string(),
        message: "no".into(),
        fields: vec![],
        span: None,
        message_span: None,
        uninterpolated: vec![],
    });
    let schemas = vec![("chat".to_string(), vec![declared, error])];
    let err = generate_typescript(&code_req(&schemas)).expect_err("the name is taken");
    let message = err.to_string();
    assert!(message.contains("declares struct `RudeError`"), "{message}");
    assert!(message.contains("error `Rude`"), "{message}");
}

/// The protocol-derived names are checked too, not just the `Error` suffix.
#[test]
fn a_protocol_derived_name_collides_too() {
    let declared = FrozenUnit::Struct(unit_items::Struct {
        docstring: None,
        parameters: vec![],
        name: "ChatDispatcher".to_string(),
        fields: vec![],
        span: (0, 0),
    });
    let proto = FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Chat".to_string(),
        functions: vec![],
        span: (0, 0),
    });
    let schemas = vec![("chat".to_string(), vec![declared, proto])];
    let err = generate_typescript(&code_req(&schemas)).expect_err("the name is taken");
    assert!(
        err.to_string().contains("declares struct `ChatDispatcher`"),
        "{err}"
    );
}

/// The fixture schema must keep generating — this check is additive, not a
/// new hurdle for schemas that were already fine.
#[test]
fn the_chat_fixture_has_no_collisions() {
    let schemas = vec![("chat".to_string(), chat_units())];
    assert!(generate_typescript(&code_req(&schemas)).is_ok());
}

/// Floats are `number`, a fixed array is `T[]` (TypeScript has no
/// fixed-length array short of a tuple), and a union is `A | B` -
/// parenthesised when it is an array's element. Unions rendered as
/// `unknown` before core froze types structurally.
#[test]
fn floats_fixed_arrays_and_unions_render() {
    let either = TypeRef::Union(vec![type_of("string"), type_of("u32")]);
    let union_field = |name: &str, ty: TypeRef| FrozenUnit::Field(unit_items::Field {
        docstring: None,
        parameters: vec![],
        optional: false,
        name: name.into(),
        ty,
        default: None,
        span: (0, 0),
    });
    let schemas = vec![(
        "shapes".to_string(),
        vec![FrozenUnit::Struct(unit_items::Struct {
            docstring: None,
            parameters: vec![],
            name: "Sample".to_string(),
            fields: vec![
                field("ratio", "f32"),
                field("digest", "u8[64]"),
                union_field("either", either.clone()),
                union_field(
                    "many",
                    TypeRef::Array { element: Box::new(either), length: None, max: None },
                ),
            ],
            span: (0, 0),
        })],
    )];
    let out = code_file(&schemas, "shapes");
    for line in [
        "    ratio: number;\n",
        "    digest: number[];\n",
        "    either: string | number;\n",
        "    many: (string | number)[];\n",
    ] {
        assert!(out.contains(line), "missing {line:?} in: {out}");
    }
}

fn wide_across_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    vec![
        (
            "ids".to_string(),
            vec![
                struct_of("Stamp", vec![field("at", "u64")]),
                struct_of("Tag", vec![field("n", "u8")]),
            ],
        ),
        (
            "events".to_string(),
            vec![
                import("ids::Stamp", None),
                import("ids::Tag", None),
                struct_of("Event", vec![field("stamp", "Stamp"), field("tag", "Tag")]),
            ],
        ),
    ]
}

/// A shape from another schema is a value, so its name can't come in through
/// `import type`; a name used only as a type still does.
#[test]
fn a_layout_from_another_schema_is_imported_as_a_value() {
    let schemas = wide_across_schemas();
    let out = code_file(&schemas, "events");
    assert!(out.contains("import { StampLayout, TagLayout } from \"./ids.js\";"), "got: {out}");
    assert!(out.contains("import type { Stamp, Tag } from \"./ids.js\";"), "got: {out}");
    assert!(
        out.contains("export const EventLayout: Layout = { struct: [[\"stamp\", () => StampLayout], [\"tag\", () => TagLayout]] };"),
        "got: {out}"
    );
}

/// A package of plain data names the runtime only in an erased
/// `import type { Layout }`: an optional peer, not a dependency.
#[test]
fn lib_mode_makes_the_runtime_an_optional_peer_for_layouts() {
    let schemas = wide_across_schemas();
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let pkg = &files
        .iter()
        .find(|f| f.path.to_str().unwrap() == "package.json")
        .unwrap()
        .contents;
    assert!(!pkg.contains("\"dependencies\""), "got: {pkg}");
    assert!(
        pkg.contains("\"peerDependencies\": {\n    \"@comline/runtime\": \"^0.1.0\",\n"),
        "got: {pkg}"
    );
    assert!(pkg.contains("\"@comline/runtime\": { \"optional\": true },"), "got: {pkg}");
}

#[test]
fn handshake_none_passes_no_handshake_and_documents_what_is_given_up() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    let out = one(vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![
            FrozenUnit::Property { name: "handshake".into(), value: ConfigValue::Str("none".into()) },
            FrozenUnit::Property {
                name: "unverified".into(),
                value: ConfigValue::Str("the 2009 gateway".into()),
            },
            FrozenUnit::Unverified(vec![Guarantee::SchemaAgreement, Guarantee::WireAgreement]),
        ],
        name: "Gate".into(),
        functions: vec![function("ping", vec![], Some(TypeRef::Primitive(PrimitiveType::U32)), vec![])],
        span: (0, 0),
    })]);
    // The lockstep `Client` / `Server` it was written against; on a connection
    // see `the_package_connection_runs_its_handshake`.
    let out = {
        let _ = out;
        let mut units = vec![FrozenUnit::Protocol(unit_items::Protocol {
            docstring: String::new(),
            parameters: vec![
                FrozenUnit::Property { name: "handshake".into(), value: ConfigValue::Str("none".into()) },
                FrozenUnit::Property {
                    name: "unverified".into(),
                    value: ConfigValue::Str("the 2009 gateway".into()),
                },
                FrozenUnit::Unverified(vec![Guarantee::SchemaAgreement, Guarantee::WireAgreement]),
            ],
            name: "Gate".into(),
            functions: vec![function("ping", vec![], Some(TypeRef::Primitive(PrimitiveType::U32)), vec![])],
            span: (0, 0),
        })];
        if let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = &mut units[0] {
            parameters.push(FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str("comline.call@1".into()) });
        }
        one(units)
    };

    assert!(out.contains("    NoHandshake,\n"), "{out}");
    assert!(out.contains("await Client.connect(transport, codec, IR_HASH, envelope, new NoHandshake())"));
    assert!(out.contains(".serve(transport, IR_HASH, new NoHandshake())"));
    let doc = "/**\n * **Unverified:** gives up schema agreement and wire agreement.\n \
               * Reason given: the 2009 gateway\n */\n";
    assert!(out.contains(&format!("{doc}export class GateDispatcher")), "{out}");
    assert!(out.contains(&format!("{doc}export class GateClient")), "{out}");
}

/// A lockstep `Gate` protocol with these `@unverified` parameters.
fn unverified_gate(marker: ConfigValue, set: Vec<comline_core::schema::ir::frozen::unit::Guarantee>) -> String {
    one(vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![
            FrozenUnit::Property { name: "unverified".into(), value: marker },
            FrozenUnit::Unverified(set),
            FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str("comline.call@1".into()) },
        ],
        name: "Gate".into(),
        functions: vec![function("ping", vec![], None, vec![])],
        span: (0, 0),
    })])
}

/// core#253: the cause was recomputed from the official wire entries, so a
/// protocol given up only for its size read as `(handshake ...)`.
#[test]
fn unverified_docs_render_the_frozen_reasons_not_a_handshake() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    let reason = "the uploader streams whatever it's given";

    let out = unverified_gate(ConfigValue::Str(reason.into()), vec![Guarantee::BoundedSize]);
    let doc = format!("/**\n * **Unverified:** gives up bounded size.\n * Reason given: {reason}\n */\n");
    assert!(out.contains(&format!("{doc}export class GateClient")), "{out}");
    assert!(!out.contains("(handshake"), "{out}");

    let out = unverified_gate(ConfigValue::Str("lines has no vectors".into()), vec![Guarantee::WireConformance]);
    assert!(out.contains(" * **Unverified:** gives up wire conformance.\n * Reason given: lines has no vectors\n"), "{out}");
    assert!(!out.contains("(handshake"), "{out}");

    // Nothing recorded beside a bounded size: what the build shows for it.
    let out = unverified_gate(ConfigValue::Dict(vec![]), vec![Guarantee::BoundedSize]);
    assert!(out.contains(" * Reason given: a string, list or nesting it reaches has no maximum\n"), "{out}");
}

/// A keyed `@unverified` says each guarantee's own reason.
#[test]
fn a_keyed_unverified_renders_each_guarantees_reason() {
    use comline_core::schema::ir::frozen::unit::Guarantee;
    let keyed = ConfigValue::Dict(vec![
        ("schema_agreement".into(), ConfigValue::Str("the gateway predates Comline".into())),
        ("bounded_size".into(), ConfigValue::Str("the uploader streams".into())),
    ]);
    let out = unverified_gate(keyed, vec![Guarantee::SchemaAgreement, Guarantee::BoundedSize]);
    let doc = "/**\n * **Unverified:** gives up schema agreement and bounded size.\n \
               * Reason given for schema agreement: the gateway predates Comline\n \
               * Reason given for bounded size: the uploader streams\n */\n";
    assert!(out.contains(&format!("{doc}export class GateClient")), "{out}");
}

#[test]
fn a_protocol_with_the_default_handshake_imports_no_no_handshake() {
    let out = one(vec![FrozenUnit::Protocol(unit_items::Protocol {
        docstring: String::new(),
        parameters: vec![],
        name: "Plain".into(),
        functions: vec![function("ping", vec![], None, vec![])],
        span: (0, 0),
    })]);
    assert!(!out.contains("NoHandshake"));
    assert!(!out.contains("Unverified"));
}

/// Two protocols on one connection: `Chat`, which the accepting side
/// provides, and `Events`, which the dialling side does.
const LINK: &str = r#"
@envelope = "comline.call@2"
protocol Chat {
    function send(text: string) -> u64;
    function count() -> u64;
}

@provider = Client
@envelope = "comline.call@2"
protocol Events {
    function message(text: string) -> bool;
    function ping();
}
"#;

fn link_units() -> Vec<FrozenUnit> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    IncrementalInterpreter::from_source(LINK)
}

#[test]
fn a_connection_protocol_gets_a_sender_and_peer_taking_handlers() {
    let out = one(link_units());
    assert!(out.contains("export class EventsSender {"));
    assert!(out.contains("message(peer: Peer, params: EventsMessageParams): Promise<boolean>;"));
    assert!(out.contains("static readonly PROTOCOL = 1;"));
    // The package's digest is defined once, in the module its files share.
    assert!(!out.contains("export const CONNECTION_IR_HASH = "));
    assert!(!out.contains("ChatClient"), "no lockstep client for a connection protocol");
    assert!(!out.contains("serveChat"));
}

/// `async` asks for what TypeScript always generates: handlers and senders
/// that return Promises. The output is the same with it or without.
#[test]
fn async_changes_nothing_in_typescript() {
    let schemas = vec![("link".to_string(), link_units())];
    let plain = generate_typescript(&code_req(&schemas)).unwrap();
    let asynchronous = generate_typescript(&GenerateRequest { async_api: true, ..code_req(&schemas) }).unwrap();
    assert_eq!(plain[0].contents, asynchronous[0].contents);
    assert!(plain[0].contents.contains("Promise<"));
}

/// [`LINK`] over JSON-RPC: `Chat` names only its envelope, and joins the
/// connection because `Events`, which the client provides, is on one;
/// `Events` qualifies its method names.
const LINK_JSONRPC: &str = r#"
@envelope = "jsonrpc"
protocol Chat {
    function send(text: string) -> u64;
    function count() -> u64;
}

@provider = Client
@envelope = { name = "jsonrpc", method_names = qualified }
protocol Events {
    function message(text: string) -> bool;
    function ping();
}
"#;

fn link_jsonrpc_units() -> Vec<FrozenUnit> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    IncrementalInterpreter::from_source(LINK_JSONRPC)
}

#[test]
fn jsonrpc_on_a_connection_names_calls_by_method() {
    let schemas = vec![("link".to_string(), link_jsonrpc_units())];
    let out = generate_typescript(&code_req(&schemas)).unwrap().remove(0).contents;
    assert!(out.contains(r#"export const CHAT_CALLS = ["send", "count"] as const;"#), "{out}");
    assert!(out.contains(r#"export const EVENTS_CALLS = ["link.Events/message", "link.Events/ping"] as const;"#), "{out}");
    assert!(out.contains(r#"name: "link.Events/message""#), "the sender calls the qualified method: {out}");
    assert!(!out.contains("ChatClient"), "Chat is on the connection too");
    assert!(out.contains("new JsonRpcConnectionEnvelope()"), "the dispatcher's doc says how to open it: {out}");
}

/// Two JSON-RPC protocols the server provides on one connection, both with
/// a `send`: bare method names can't tell them apart.
#[test]
fn bare_jsonrpc_names_that_would_clash_on_a_connection_are_refused() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    let source = |admin_envelope: &str| {
        format!(
            "@envelope = \"jsonrpc\"\nprotocol Chat {{\n    function send(text: string) -> u64;\n}}\n\n\
             @envelope = {admin_envelope}\nprotocol Admin {{\n    function send(text: string) -> u64;\n}}\n\n\
             @provider = Client\n@envelope = \"jsonrpc\"\nprotocol Events {{\n    function ping();\n}}\n"
        )
    };
    let generate = |admin_envelope: &str| {
        let schemas = vec![("link".to_string(), IncrementalInterpreter::from_source(&source(admin_envelope)))];
        generate_typescript(&code_req(&schemas)).map(|_| ())
    };
    let err = generate("\"jsonrpc\"").unwrap_err().to_string();
    assert!(err.contains("`link::Chat` and `link::Admin` both have a function `send`"), "{err}");
    generate("{ name = \"jsonrpc\", method_names = qualified }").unwrap();
}

/// The generated connection protocols, kept in
/// `runtime/test/generated/link/` so the Node job type-checks and runs
/// them. Regenerate with `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn generated_link_matches_the_runtime_test_fixture() {
    let schemas = vec![("link".to_string(), link_units())];
    bless_fixture("link", &generate_typescript(&code_req(&schemas)).unwrap());
}

/// The same over JSON-RPC, in `runtime/test/generated/link_jsonrpc/`.
#[test]
fn generated_jsonrpc_link_matches_the_runtime_test_fixture() {
    let schemas = vec![("link".to_string(), link_jsonrpc_units())];
    bless_fixture("link_jsonrpc", &generate_typescript(&code_req(&schemas)).unwrap());
}

/// A package of protocols across schemas, none naming an envelope: on one
/// connection by default, served through the package's `Services`.
const GAME: &str = "protocol Account {\n    function login(name: string) -> u32;\n}\n\n\
                    protocol Player {\n    function level(id: u32) -> u64;\n}\n";
const ITEMS: &str = "struct Item {\n    name: string\n    count: u8\n}\n\n\
                     protocol Inventory {\n    function items(id: u32) -> Item[];\n}\n\n\
                     @provider = Client\nprotocol Events {\n    function changed(count: u8);\n}\n";

fn game_schemas() -> Vec<(String, Vec<FrozenUnit>)> {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    vec![
        ("game".to_string(), IncrementalInterpreter::from_source(GAME)),
        ("items".to_string(), IncrementalInterpreter::from_source(ITEMS)),
    ]
}

#[test]
fn the_package_connection_gets_services_and_serve() {
    let schemas = game_schemas();
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let module = &files.iter().find(|f| f.path.to_str() == Some("connection.ts")).unwrap().contents;
    for expected in [
        "import * as ns_game from \"./game.js\";",
        // The package's constants are defined once, in the module its files share.
        "export { CONNECTION_IR_HASH, Format } from \"./wire.js\";",
        "export interface Services {\n    account?: ns_game.Account;\n    player?: ns_game.Player;\n    inventory?: ns_items.Inventory;\n}",
        "export interface ClientServices {\n    events?: ns_items.Events;\n}",
        "    if (services.inventory !== undefined) new ns_items.InventoryDispatcher(services.inventory).provideOn(conn);",
        "export async function serve(transport: Transport, services: Services): Promise<void> {",
        // Provided before the peer's first call is read (comline-typescript#257).
        "    return await Connection.accept(transport, Format, CONNECTION_IR_HASH, undefined, undefined, (conn) => {\n        provideServices(conn, services);\n    });",
        "    return await Connection.connect(transport, Format, CONNECTION_IR_HASH, undefined, undefined, (conn) => {\n        provideClientServices(conn, services);\n    });",
    ] {
        assert!(module.contains(expected), "missing `{expected}` in:\n{module}");
    }

    assert!(!module.contains("export const Format"), "{module}");
    let wire = &files.iter().find(|f| f.path.to_str() == Some("wire.ts")).unwrap().contents;
    for expected in ["export const Format: Codec = new PackedCodec();", "export const CONNECTION_IR_HASH = 0x"] {
        assert!(wire.contains(expected), "missing `{expected}` in:\n{wire}");
    }
    for file in files.iter().filter(|f| matches!(f.path.to_str(), Some("game.ts" | "items.ts"))) {
        assert!(!file.contents.contains("export const CONNECTION_IR_HASH"), "{}", file.contents);
        assert!(!file.contents.contains("export const Format"), "{}", file.contents);
    }

    // In `lib` mode it's beside the schemas, its names at the root.
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let index = &files.iter().find(|f| f.path.to_str() == Some("src/index.ts")).unwrap().contents;
    assert!(index.ends_with("export * from \"./connection.js\";\n"), "{index}");
    assert!(files.iter().any(|f| f.path.to_str() == Some("src/connection.ts")));
}

/// The package's `serve` and `connect`, kept in
/// `runtime/test/generated/services/` so the Node job type-checks and runs
/// them over `comline.packed@1`. Regenerate with `TS_BLESS=1`.
#[test]
fn generated_services_match_the_runtime_test_fixture() {
    let schemas = game_schemas();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../runtime/test/generated/services");
    for file in generate_typescript(&code_req(&schemas)).unwrap() {
        let path = std::path::Path::new(dir).join(&file.path);
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(&path, &file.contents).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            file.contents, committed,
            "generated services drifted from {} — re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript",
            path.display()
        );
    }
}

/// Names TypeScript reserves (`class`, `interface`, `number`), declared in one
/// schema and imported by another (comline-typescript#115). Each becomes an
/// identifier with a trailing underscore wherever it's declared, referred to
/// or imported; wire names don't change. Kept in
/// `runtime/test/generated/reserved/` so the Node job type-checks it.
/// Regenerate with `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn reserved_words_are_escaped_where_they_become_identifiers() {
    const NAMES: &str = "enum class {\n    delete\n    new\n}\n\n\
        struct function {\n    default: u8\n    this: class\n    big: u64\n}\n\n\
        type number = u32\n\n\
        const let: u32 = 5\n\n\
        error interface {\n    message = \"e\"\n    code: number\n}\n\n\
        protocol static {\n    function typeof(default: u8, new: function) -> class ! interface;\n}\n";
    const API: &str = "use names::class\nuse names::function\n\n\
        struct uses {\n    c: class\n    f: function\n}\n";
    let schemas = vec![
        ("names".to_string(), IncrementalInterpreter::from_source(NAMES)),
        ("api".to_string(), IncrementalInterpreter::from_source(API)),
    ];
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let file = |name: &str| files.iter().find(|f| f.path.to_str() == Some(name)).unwrap().contents.clone();
    let (names, api) = (file("names.ts"), file("api.ts"));
    for line in [
        "export const class_ = {\n    delete: \"delete\",\n    new: \"new\",\n} as const;",
        "export type class_ = (typeof class_)[keyof typeof class_];",
        "export interface function_ {\n    default: number;\n    this: class_;\n    big: bigint;\n}",
        "export type number_ = number;",
        "export const let_ = 5;",
        "export interface interface_ {\n    code: number_;\n}",
        "    readonly data: interface_;",
        // The error's name on the wire is its own.
        "        super(\"interface\");",
        "export interface static_ {",
        "    typeof(peer: Peer, params: staticTypeofParams): Promise<class_>;",
        "export interface staticTypeofParams {\n    default: number;\n    new: function_;\n}",
    ] {
        assert!(names.contains(line), "missing `{line}` in: {names}");
    }
    assert!(api.contains("import type { class_, function_ } from \"./names.js\";"), "{api}");
    assert!(api.contains("export interface uses {\n    c: class_;\n    f: function_;\n}"), "{api}");

    for file in &files {
        let name = file.path.to_str().unwrap();
        let path = format!("{}/../runtime/test/generated/reserved/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, &file.contents).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            file.contents, committed,
            "generated {name} drifted from runtime/test/generated/reserved/ — \
             re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
        );
    }
}

/// A declared name that a reserved word's escape would take is refused with
/// a message, not emitted twice.
#[test]
fn a_name_an_escape_would_take_is_refused() {
    let schemas = vec![(
        "names".to_string(),
        IncrementalInterpreter::from_source("struct class {\n    a: u8\n}\nstruct class_ {\n    b: u8\n}\n"),
    )];
    let error = generate_typescript(&code_req(&schemas)).unwrap_err().to_string();
    assert!(error.contains("`class_`"), "{error}");
    assert!(error.contains("a word TypeScript reserves"), "{error}");
}

/// Schema names that the generated code also needs: what it imports from
/// `@comline/runtime` (`Layout`, `Peer`, `Client`, `Call1Envelope`), and
/// globals (`Promise`, `Uint8Array`). Declared in one schema and imported by
/// another, beside functions named `then`, `constructor`, `peer` and
/// `client` (comline-typescript#116). A schema keeps its names; the runtime's
/// are imported under an alias in a file where one is taken, a global is
/// read through `globalThis`, and such a function's method takes an
/// underscore. Kept in `runtime/test/generated/collisions/` so the Node job
/// type-checks it. Regenerate with
/// `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn schema_names_the_generated_code_also_needs_are_kept() {
    let structs = [
        "Layout", "Peer", "Dispatch", "Codec", "Connection", "Reply", "Kind", "Client", "Server", "Transport",
        "Envelope", "RuntimeError", "Call1Envelope", "PackedCodec", "Promise", "Uint8Array",
    ];
    let mut shapes: String = structs.iter().map(|name| format!("struct {name} {{\n    a: u8\n}}\n\n")).collect();
    shapes.push_str(
        "protocol Wire {\n    function then(l: Layout) -> Promise;\n    function constructor(p: Peer) -> Reply;\n    \
         function peer(c: Codec) -> Connection;\n    function client(k: Kind) -> Uint8Array;\n}\n\n\
         @envelope = \"comline.call@1\"\nprotocol Lock {\n    function then(c: Client) -> Server;\n    \
         function client(t: Transport) -> Envelope;\n    function peer(f: Call1Envelope, p: PackedCodec) -> RuntimeError;\n}\n",
    );
    const USER: &str = "use shapes::Layout\nuse shapes::Promise\n\n\
        struct Uses {\n    l: Layout\n    p: Promise\n}\n\n\
        protocol Again {\n    function get(u: Uses) -> Layout;\n}\n";
    let schemas = vec![
        ("shapes".to_string(), IncrementalInterpreter::from_source(&shapes)),
        ("user".to_string(), IncrementalInterpreter::from_source(USER)),
    ];
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let file = |name: &str| files.iter().find(|f| f.path.to_str() == Some(name)).unwrap().contents.clone();
    let (shapes, user) = (file("shapes.ts"), file("user.ts"));
    for line in [
        "    Client as $Client,",
        "    Call1Envelope as $Call1Envelope,",
        "    type Layout as $Layout,",
        "export interface Layout {",
        "export const LayoutLayout: $Layout = ",
        "    then_(peer: $Peer, params: WireThenParams): globalThis.Promise<Promise>;",
        "    constructor_(peer: $Peer, params: WireConstructorParams): globalThis.Promise<Reply>;",
        "export class WireDispatcher implements $Dispatch {",
        "    async dispatchWith(call: $Kind, params: globalThis.Uint8Array, reply: $Reply, peer: $Peer): globalThis.Promise<void> {",
        "    async then_(params: WireThenParams): globalThis.Promise<Promise> {",
        "    async peer_(params: WirePeerParams): globalThis.Promise<Connection> {",
        "    private readonly client: $Client;",
        "    async client_(params: LockClientParams): globalThis.Promise<Envelope> {",
        "export function serveLock(impl: Lock, transport: $Transport, codec: $Codec = Format, envelope: $Envelope = new $Call1Envelope()): globalThis.Promise<void> {",
        // `Lock` is lockstep, so its helper's default codec is the package's.
        "import { Format } from \"./wire.js\";",
        // The wire names are the schema's.
        "{ id: 0, name: \"then\" }",
    ] {
        assert!(shapes.contains(line), "missing `{line}` in: {shapes}");
    }
    // A file is aliased for what it imports from another schema too.
    assert!(user.contains("    type Layout as $Layout,"), "{user}");
    assert!(user.contains("import type { Layout, Promise } from \"./shapes.js\";"), "{user}");
    assert!(user.contains("get(peer: Peer, params: AgainGetParams): globalThis.Promise<Layout>;"), "{user}");

    for file in &files {
        let name = file.path.to_str().unwrap();
        let path = format!("{}/../runtime/test/generated/collisions/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("TS_BLESS").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, &file.contents).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            file.contents, committed,
            "generated {name} drifted from runtime/test/generated/collisions/ — \
             re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript"
        );
    }
}

/// Bounds and `char` (core#98): a named bounded string is branded with a
/// checked factory, every other bound lives in the `Layout`, which the codecs
/// check on every encode and decode, and a type that contains itself carries
/// its depth limit.
const BOUNDS: &str = r#"
type CountryCode = char[2]
type Name = char[max 32]

struct Customer {
    name: Name
    country: CountryCode
    grade: char
    tags: char[max 16][max 4]
    scores: u32[max 3]
    optional nickname: char[max 8]
}

@max_depth = 3
struct Folder {
    name: char[max 16]
    children: Folder[max 2]
}

protocol Directory {
    function find(query: char[max 8]) -> Customer[max 2];
    function tree(root: Folder) -> u32;
}
"#;

fn bounds_units() -> Vec<FrozenUnit> {
    IncrementalInterpreter::from_source(BOUNDS)
}

#[test]
fn bounds_are_in_the_layouts_and_a_named_string_is_branded() {
    let out = one(bounds_units());
    assert!(out.contains("export type Name = string & { readonly __brand: \"Name\" };"), "{out}");
    assert!(out.contains("checkCharsExact(value, 2);"), "{out}");
    assert!(out.contains("[\"grade\", \"char\"]"), "{out}");
    assert!(out.contains("[\"tags\", { array: { chars: { max: 16 } }, max: 4 }]"), "{out}");
    assert!(out.contains("export const FolderLayout: Layout = { depth: 3, of: { struct: "), "{out}");
    assert!(out.contains("{ array: CustomerLayout, max: 2 }"), "{out}");
    assert!(out.contains("[\"query\", { chars: { max: 8 } }]"), "{out}");
}

/// A schema without bounds or `char` generates what it did before them:
/// no check is imported, and every `Layout` is the plain one.
#[test]
fn a_schema_without_bounds_imports_no_check() {
    let out = one(chat_units());
    assert!(!out.contains("checkChars"), "{out}");
    assert!(!out.contains("max:"), "{out}");
}

/// The generated `Directory`, kept in `runtime/test/generated/bounds/` so
/// the Node job type-checks it (also at the TypeScript 5.0 floor) and runs it
/// against the codecs' bound checks. Regenerate with
/// `TS_BLESS=1 cargo test -p comline-codegen-typescript`.
#[test]
fn generated_bounds_match_the_runtime_test_fixture() {
    let schemas = vec![("account".to_string(), bounds_units())];
    bless_fixture("bounds", &generate_typescript(&code_req(&schemas)).unwrap());
}

// ── comline.call@3 + comline.handshake@2 ─────────────────────────────────────────────────

/// Version 0.1.0 of a package choosing `comline.call@3` and `comline.handshake@2`.
const CHAT_V1: &str = "@envelope = \"comline.call@3\"\n@handshake = { name = \"comline.handshake@2\", newer_consumer = \"degrade\" }\n\
    protocol Chat {\n    function hello(name: string) -> u32;\n    function shout(text: string) -> u32;\n}\n";
/// Version 0.2.0: `shout` moved first and `whisper` added. Each keeps its
/// wire number, so an old peer still answers the right one. `shout` can now
/// end with an error too.
const CHAT_V2: &str = "error Hoarse {\n    message = \"no voice left\"\n}\n\n\
    @envelope = \"comline.call@3\"\n@handshake = { name = \"comline.handshake@2\", newer_consumer = \"degrade\" }\n\
    protocol Chat {\n    function shout(text: string) -> u32 ! Hoarse;\n    function whisper(text: string) -> u32;\n    \
    function hello(name: string) -> u32;\n}\n";

/// Another build after 0.1.0, which added another function than [`CHAT_V2`]:
/// each got the next free number, so number 2 is `whisper` there and `kick` here.
/// So did the error that `shout` can end with: 0 is `Hoarse` there and `Banned` here.
const CHAT_FORK: &str = "error Banned {\n    message = \"not allowed to shout\"\n}\n\n\
    @envelope = \"comline.call@3\"\n@handshake = { name = \"comline.handshake@2\", newer_consumer = \"degrade\" }\n\
    protocol Chat {\n    function hello(name: string) -> u32;\n    function shout(text: string) -> u32 ! Banned;\n    \
    function kick(name: string) -> u32;\n}\n";

/// What a number stands for, in these tests' facts: the name, in hex. The
/// handshake takes the first 4 bytes.
fn hex(name: &str) -> String {
    name.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The facts core's history would give `chat::Chat` at `version`, with the
/// wire entries' real parameter hashes, where `shout` (1) has gained the
/// `errors` since 0.1.0. The same as comline-rust's test, so the two
/// languages' output can meet.
fn chat_facts(
    id: &str,
    version: &str,
    shape: &str,
    functions: &[(&str, u16)],
    errors: &[(&str, u32)],
) -> comline_codegen::facts::PackageFacts {
    use comline_codegen::facts::{
        AddedFacts, AdditionFacts, FunctionFacts, PackageFacts, ProtocolFacts, WireEntryFacts,
    };
    let wire_entry = |kind: &str, name: &str| {
        let e = comline_core::compat::wire_facts(kind, name, Default::default());
        WireEntryFacts {
            kind: e.kind,
            name: e.name,
            params: e.params,
            param_hash: e.param_hash,
        }
    };
    PackageFacts {
        id: Some(id.into()),
        version: version.into(),
        connection_sets: vec![],
        protocols: vec![ProtocolFacts {
            path: "chat::Chat".into(),
            namespace: "chat".into(),
            name: "Chat".into(),
            line: "0.1.0".into(),
            number: 0,
            identity: Some(hex("Chat")),
            shape_hash: shape.repeat(32),
            functions: functions
                .iter()
                .map(|(name, number)| FunctionFacts {
                    name: (*name).into(),
                    since: "0.1.0".into(),
                    number: *number,
                    identity: Some(hex(name)),
                })
                .collect(),
            additions: errors
                .iter()
                .map(|(name, number)| AdditionFacts {
                    path: format!("chat::{name}"),
                    place: format!("e44{number:05x}"),
                    functions: vec![1],
                    added: vec![AddedFacts {
                        name: (*name).into(),
                        number: *number,
                        identity: hex(name),
                    }],
                })
                .collect(),
        }],
        wire_entries: vec![
            wire_entry("format", "comline.packed@1"),
            wire_entry("envelope", "comline.call@3"),
            wire_entry("handshake", "comline.handshake@2"),
        ],
    }
}

fn chat_req(source: &str, facts: comline_codegen::facts::PackageFacts) -> GenerateRequest {
    let mut req = code_req(&[(
        "chat".to_string(),
        IncrementalInterpreter::from_source(source),
    )]);
    req.package.version = facts.version.clone();
    req.facts = Some(facts);
    req
}

/// Four packages' output, kept in `runtime/test/generated/handshake2/` so the
/// Node job runs them against each other (`generated-handshake2.test.ts`):
/// `old` (0.1.0), `new` (0.2.0, functions reordered, and one and an error
/// added), `fork` (another function and another error added instead) and
/// `alien` (the 0.1.0 schema under another package id). Regenerate with
/// `TS_BLESS=1`.
#[test]
fn generated_handshake2_matches_the_runtime_test_fixture() {
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const ALIEN: &str = "fedcba9876543210fedcba9876543210";
    let v1 = [("hello", 0), ("shout", 1)];
    let packages = [
        ("old", chat_req(CHAT_V1, chat_facts(ID, "0.1.0", "aa", &v1, &[]))),
        (
            "alien",
            chat_req(CHAT_V1, chat_facts(ALIEN, "0.1.0", "aa", &v1, &[])),
        ),
        (
            "new",
            chat_req(
                CHAT_V2,
                chat_facts(
                    ID,
                    "0.2.0",
                    "bb",
                    &[("shout", 1), ("whisper", 2), ("hello", 0)],
                    &[("Hoarse", 0)],
                ),
            ),
        ),
        (
            "fork",
            chat_req(
                CHAT_FORK,
                chat_facts(
                    ID,
                    "0.2.0-dev.1",
                    "cc",
                    &[("hello", 0), ("shout", 1), ("kick", 2)],
                    &[("Banned", 0)],
                ),
            ),
        ),
    ];
    for (name, req) in &packages {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../runtime/test/generated/handshake2")
            .join(name);
        for file in generate_typescript(req).unwrap() {
            let path = dir.join(&file.path);
            if std::env::var_os("TS_BLESS").is_some() {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &file.contents).unwrap();
                continue;
            }
            let committed = std::fs::read_to_string(&path).unwrap_or_default();
            assert_eq!(
                file.contents, committed,
                "generated comline.handshake@2 output drifted from {} — re-bless with TS_BLESS=1 cargo test -p comline-codegen-typescript",
                path.display()
            );
        }
    }
    let chat = generate_typescript(&packages[2].1).unwrap();
    let chat = &chat
        .iter()
        .find(|f| f.path.to_str() == Some("chat.ts"))
        .unwrap()
        .contents;
    // `whisper` is called by its wire number, 2, though it's declared second.
    assert!(chat.contains("{ id: 2, name: \"whisper\" }"), "{chat}");
    assert!(
        chat.contains("checkCall(this.peer, ChatSender.PROTOCOL, 2, \"chat::Chat\", \"whisper\");"),
        "{chat}"
    );
}

/// Two applications in one package, a protocol per side in each: `Chat` and
/// `Events` in `public`, `Admin` and `Alerts` in `admin`.
const PUBLIC: &str = "@envelope = \"comline.call@3\"\n@handshake = \"comline.handshake@2\"\n\
    protocol Chat {\n    function send(text: string) -> u32;\n}\n\n\
    @envelope = \"comline.call@3\"\n@handshake = \"comline.handshake@2\"\n@provider = Client\n\
    protocol Events {\n    function shown(n: u32) -> bool;\n}\n";
const ADMIN: &str = "@envelope = \"comline.call@3\"\n@handshake = \"comline.handshake@2\"\n\
    protocol Admin {\n    function kick(user: u32);\n}\n\n\
    @envelope = \"comline.call@3\"\n@handshake = \"comline.handshake@2\"\n@provider = Client\n\
    protocol Alerts {\n    function raised(code: u32);\n}\n";

/// The request for the two applications, with the facts core's history would
/// give: four protocols, wire numbers 0 to 3, one function each.
fn subset_req() -> GenerateRequest {
    use comline_codegen::facts::{WireEntryFacts, FunctionFacts, PackageFacts, ProtocolFacts};
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    let wire_entry = |kind: &str, name: &str| {
        let e = comline_core::compat::wire_facts(kind, name, Default::default());
        WireEntryFacts { kind: e.kind, name: e.name, params: e.params, param_hash: e.param_hash }
    };
    let protocol = |namespace: &str, name: &str, number: u16, shape: &str, function: &str| ProtocolFacts {
        path: format!("{namespace}::{name}"),
        namespace: namespace.into(),
        name: name.into(),
        line: "0.1.0".into(),
        number,
        identity: Some(hex(name)),
        shape_hash: shape.repeat(32),
        functions: vec![FunctionFacts {
            name: function.into(),
            since: "0.1.0".into(),
            number: 0,
            identity: Some(hex(function)),
        }],
        additions: vec![],
    };
    let facts = PackageFacts {
        id: Some("0123456789abcdef0123456789abcdef".into()),
        version: "0.1.0".into(),
        connection_sets: vec![],
        protocols: vec![
            protocol("public", "Chat", 0, "aa", "send"),
            protocol("public", "Events", 1, "bb", "shown"),
            protocol("admin", "Admin", 2, "cc", "kick"),
            protocol("admin", "Alerts", 3, "dd", "raised"),
        ],
        wire_entries: vec![
            wire_entry("format", "comline.packed@1"),
            wire_entry("envelope", "comline.call@3"),
            wire_entry("handshake", "comline.handshake@2"),
        ],
    };
    let mut req = code_req(&[
        ("public".to_string(), IncrementalInterpreter::from_source(PUBLIC)),
        ("admin".to_string(), IncrementalInterpreter::from_source(ADMIN)),
    ]);
    req.package.version = facts.version.clone();
    req.facts = Some(facts);
    req
}

/// A side takes a subset of the protocols it provides, and the Hello lists
/// that and what the side calls. Kept in `runtime/test/generated/subset/` so
/// the Node job runs it (`generated-subset.test.ts`). Regenerate with
/// `TS_BLESS=1`.
#[test]
fn generated_subset_matches_the_runtime_test_fixture() {
    let files = generate_typescript(&subset_req()).unwrap();
    bless_fixture("subset", &files);
    let module = &files.iter().find(|f| f.path.to_str() == Some("connection.ts")).unwrap().contents;
    for expected in [
        "export interface Services {\n    chat?: ns_public.Chat;\n    admin?: ns_admin.Admin;\n}",
        "export interface ClientServices {\n    events?: ns_public.Events;\n    alerts?: ns_admin.Alerts;\n}",
        "    const agreed = handshake(providedEntries(SERVICES_HELLO, services), Object.values(CLIENT_SERVICES_HELLO));",
        "    const agreed = handshake(providedEntries(CLIENT_SERVICES_HELLO, services), Object.values(SERVICES_HELLO));",
        "export async function connect(transport: Transport, services: ClientServices = {}): Promise<Connection> {",
    ] {
        assert!(module.contains(expected), "missing `{expected}` in:\n{module}");
    }
}

/// Wire numbers come from the facts or not at all.
#[test]
fn call3_without_its_facts_is_refused() {
    let mut req = chat_req(
        CHAT_V1,
        chat_facts(
            "0123456789abcdef0123456789abcdef",
            "0.1.0",
            "aa",
            &[("hello", 0), ("shout", 1)],
            &[],
        ),
    );
    req.facts = None;
    let err = generate_typescript(&req).unwrap_err().to_string();
    assert!(err.contains("the request carries no facts"), "{err}");
}

// ── where to start, what is plumbing, what is shared ───────────────────────

/// The package's header names what to implement, serve, dial and call: beside
/// the connection, in the connection's own words; at the entry, by the
/// namespaces the barrel exports.
#[test]
fn the_package_entry_points_are_named() {
    let schemas = game_schemas();
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let module = &files.iter().find(|f| f.path.to_str() == Some("connection.ts")).unwrap().contents;
    for expected in [
        " * - Implement what you provide: `Account`, `Player` (in `./game.js`); `Inventory`, `Events` (in `./items.js`).\n",
        " * - Serve with `serve(transport, { account, player, inventory })`; `accept(transport, { account, player, inventory })` takes the same and hands back the connection.\n",
        " * - Dial with `connect(transport, { events })`.\n",
        " * - Call the other end with `new AccountSender(conn).login(…)`,",
    ] {
        assert!(module.contains(expected), "missing `{expected}` in:\n{module}");
    }
    // The wording never says the marker itself, which a declaration file's
    // `stripInternal` would act on.
    assert!(!module[..module.find("import {").unwrap()].contains("@internal"), "{module}");

    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let index = &files.iter().find(|f| f.path.to_str() == Some("src/index.ts")).unwrap().contents;
    assert!(index.contains(" * - Implement what you provide: `game.Account`, `game.Player`; `items.Inventory`, `items.Events`.\n"), "{index}");
    assert!(index.contains(" * @packageDocumentation\n"), "{index}");
    assert!(index.starts_with("// Generated by Comline\n"), "{index}");
    assert!(index.ends_with("export * from \"./connection.js\";\n"), "{index}");
}

/// A lockstep protocol has no package module: the entry names its server
/// helper and dispatcher, and its client.
#[test]
fn a_lockstep_protocols_entry_points_are_named_at_the_package_entry() {
    let schemas = vec![("chat".to_string(), chat_units())];
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let index = &files.iter().find(|f| f.path.to_str() == Some("src/index.ts")).unwrap().contents;
    for expected in [
        "`chat.Chat` has its own envelope: implement it and run `chat.serveChat(impl, transport)` (which serves `chat.ChatDispatcher`), ",
        "or dial with `await chat.ChatClient.connect(transport)` and call `client.send(…)`.",
        " * @packageDocumentation\n",
    ] {
        assert!(index.contains(expected), "missing `{expected}` in:\n{index}");
    }
    // Nothing to start from, nothing said: types alone have no entry.
    let files = generate_typescript(&lib_req(&[("shapes".to_string(), vec![])])).unwrap();
    let index = &files.iter().find(|f| f.path.to_str() == Some("src/index.ts")).unwrap().contents;
    assert!(!index.contains("Where to start"), "{index}");
}

/// The wire plumbing is marked `@internal`, and what a declaration file's
/// `stripInternal` would take from the public signatures is not: a params
/// interface is named by the interface the user implements, and a type's
/// `Layout` by every package that uses the type.
#[test]
fn the_wire_plumbing_is_marked_internal_and_the_api_is_not() {
    let schemas = game_schemas();
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let game = &files.iter().find(|f| f.path.to_str() == Some("game.ts")).unwrap().contents;
    let items = &files.iter().find(|f| f.path.to_str() == Some("items.ts")).unwrap().contents;
    let connection = &files.iter().find(|f| f.path.to_str() == Some("connection.ts")).unwrap().contents;
    for (file, marked) in [
        (game, "/** @internal */\nexport const AccountLoginParamsLayout"),
        (game, "/** @internal */\nexport const ACCOUNT_CALLS"),
        // `Services` builds its dispatcher.
        (game, "/** @internal */\nexport class AccountDispatcher"),
        (items, "/** @internal */\nexport class EventsDispatcher"),
        (connection, " * @internal\n */\nexport function provideServices"),
        (connection, " * @internal\n */\nexport function provideClientServices"),
    ] {
        assert!(file.contains(marked), "missing `{marked}` in:\n{file}");
    }
    for (file, plain) in [
        (game, "\nexport interface AccountLoginParams {"),
        (game, "\nexport interface Account {"),
        (game, "\nexport class AccountSender {"),
        (items, "\nexport interface Item {"),
        (items, "\nexport const ItemLayout: Layout"),
        (connection, "\nexport interface Services {"),
        (connection, "\nexport async function serve("),
    ] {
        assert!(file.contains(plain), "missing `{plain}` in:\n{file}");
        let before = &file[..file.find(plain).unwrap()];
        assert!(!before.ends_with("/** @internal */"), "`{plain}` must not be internal:\n{file}");
    }
}

/// A lockstep protocol's dispatcher is what its server helper builds, and a
/// user may build it too: nothing covers it.
#[test]
fn a_dispatcher_nothing_provides_stays_public() {
    let out = one(chat_units());
    assert!(out.contains("\nexport class ChatDispatcher implements Dispatch {"), "{out}");
    assert!(!out.contains("/** @internal */\nexport class ChatDispatcher"), "{out}");
}

/// `Format` and `CONNECTION_IR_HASH` are defined once for the package: in
/// the module its files share when more than one would, which the package
/// module re-exports. The protocol files define neither, and import `Format`
/// only where a lockstep helper uses it.
#[test]
fn the_shared_constants_are_defined_once() {
    let schemas = game_schemas();
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    let paths: Vec<_> = files.iter().map(|f| f.path.to_str().unwrap()).collect();
    assert_eq!(paths, ["game.ts", "items.ts", "connection.ts", "wire.ts"]);
    let defined = |text: &str| text.matches("export const Format").count() + text.matches("export const CONNECTION_IR_HASH").count();
    assert_eq!(files.iter().map(|f| defined(&f.contents)).sum::<usize>(), 2, "one each");
    assert_eq!(defined(&files[3].contents), 2);
    assert!(files[..2].iter().all(|f| !f.contents.contains("import { Format }")), "a connection protocol uses neither");

    // In `lib` mode the module is beside the others; the package module's
    // re-export carries its names to the root.
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    assert!(files.iter().any(|f| f.path.to_str() == Some("src/wire.ts")));
    let index = &files.iter().find(|f| f.path.to_str() == Some("src/index.ts")).unwrap().contents;
    assert!(!index.contains("wire.js"), "{index}");

    // A lone file keeps its own: nothing is repeated, so nothing is moved.
    let schemas = vec![("chat".to_string(), chat_units())];
    let files = generate_typescript(&code_req(&schemas)).unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].contents.contains("export const Format: Codec = new PackedCodec();"));
}

/// Lockstep protocols in more than one file share the codec too, and have no
/// package module to re-export it, so the entry does.
#[test]
fn lockstep_files_share_one_format() {
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;
    let source = |name: &str| format!("@envelope = \"comline.call@1\"\nprotocol {name} {{\n    function ping() -> u8;\n}}\n");
    let schemas = vec![
        ("one".to_string(), IncrementalInterpreter::from_source(&source("One"))),
        ("two".to_string(), IncrementalInterpreter::from_source(&source("Two"))),
    ];
    let files = generate_typescript(&lib_req(&schemas)).unwrap();
    let file = |path: &str| files.iter().find(|f| f.path.to_str() == Some(path)).unwrap().contents.clone();
    for name in ["src/one.ts", "src/two.ts"] {
        let text = file(name);
        assert!(text.contains("import { Format } from \"./wire.js\";\n"), "{text}");
        assert!(!text.contains("export const Format"), "{text}");
        assert!(!text.contains("PackedCodec"), "{text}");
    }
    let wire = file("src/wire.ts");
    assert!(wire.contains("export const Format: Codec = new PackedCodec();"), "{wire}");
    assert!(!wire.contains("CONNECTION_IR_HASH"), "no connection, no digest: {wire}");
    assert!(file("src/index.ts").ends_with("export * from \"./wire.js\";\n"));
}

#[test]
fn a_schema_named_like_the_shared_module_is_refused() {
    let mut schemas = game_schemas();
    schemas.push(("wire".to_string(), vec![]));
    let error = generate_typescript(&code_req(&schemas)).unwrap_err().to_string();
    assert!(error.contains("a schema named `wire` would be overwritten"), "{error}");
}

// ── a connection per set (comline-typescript#181) ──────────────────────────

/// The corpus's request for `fixture`: `Chat` in the sets `admin` and
/// `public`, `Admin` and `Alerts` in `admin`, `Events` in `public`.
fn sets_req(fixture: &str) -> GenerateRequest {
    let cases = comline_conformance::harness::cases(&common::GENERATOR);
    cases.into_iter().find(|case| case.fixture == fixture).expect("the corpus has it").request
}

/// [`sets_req`] as an npm package, whose second application is a sibling: a
/// schema and a namespace can't share a name there.
fn sets_lib_req(fixture: &str) -> GenerateRequest {
    let mut req = sets_req(fixture);
    req.mode = Mode::Lib;
    for (namespace, _) in &mut req.schemas {
        if namespace == "conformance/admin" {
            *namespace = "admin".into();
        }
    }
    for member in req.connection_sets.iter_mut().flat_map(|set| &mut set.members) {
        if member.namespace == "conformance::admin" {
            member.namespace = "admin".into();
        }
    }
    let facts = req.facts.as_mut().unwrap();
    let on_sets = facts.connection_sets.iter_mut().flat_map(|set| &mut set.protocols);
    for protocol in facts.protocols.iter_mut().chain(on_sets) {
        if protocol.namespace == "conformance::admin" {
            protocol.namespace = "admin".into();
            protocol.path = format!("admin::{}", protocol.name);
        }
    }
    req
}

/// `unit`, on `envelope` whatever it said before.
fn on_envelope(unit: &mut FrozenUnit, envelope: &str) {
    let FrozenUnit::Protocol(unit_items::Protocol { parameters, .. }) = unit else { return };
    parameters.retain(|p| !matches!(p, FrozenUnit::Property { name, .. } if name == "envelope"));
    parameters.push(FrozenUnit::Property { name: "envelope".into(), value: ConfigValue::Str(envelope.into()) });
}

/// A module per set. Kept in `runtime/test/generated/sets/` (both sets on one
/// wire) and `sets_own_wire/` (`admin` on `json@1`), so the Node job runs them
/// (`generated-sets.test.ts`). Regenerate with `TS_BLESS=1`.
#[test]
fn generated_sets_match_the_runtime_test_fixtures() {
    for (dir, fixture) in [("sets", "connection_sets"), ("sets_own_wire", "connection_sets_own_wire")] {
        let files = generate_typescript(&sets_req(fixture)).unwrap();
        bless_fixture(dir, &files);
        let paths: Vec<&str> = files.iter().map(|f| f.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["conformance.ts", "conformance/admin.ts", "admin_connection.ts", "public_connection.ts"]);
        // A schema's file names no connection's format: it's in several.
        assert!(!contents(&files, "conformance.ts").contains("export const Format"));
        assert!(contents(&files, "conformance.ts").contains(
            "Open `conn` with `admin_connection`'s or `public_connection`'s `accept` / `connect`, which run \
             `comline.handshake@2` with this package's facts, or let its `serve` / `connect` do it."
        ));
    }
}

/// As a package, each set is a namespace of the root, beside the schemas, and
/// the entry says how to serve and dial each. A protocol on no connection keeps
/// the package's own format, and one in a set runs on its set's envelope,
/// whatever the package's is.
#[test]
fn a_package_exports_each_sets_module() {
    let mut req = sets_lib_req("connection_sets_own_wire");
    let mut lonely = chat_units();
    lonely.iter_mut().for_each(|unit| on_envelope(unit, "comline.call@1"));
    req.schemas.push(("lonely".into(), lonely));
    let (_, units) = req.schemas.iter_mut().find(|(namespace, _)| namespace == "conformance").unwrap();
    units.iter_mut().for_each(|unit| on_envelope(unit, "comline.call@1"));
    req.wire = comline_codegen::wire::official_for("typescript");

    let files = generate_typescript(&req).unwrap();
    let root = contents(&files, "src/index.ts");
    for expected in [
        "export * as admin_connection from \"./admin_connection.js\";\n",
        "export * as public_connection from \"./public_connection.js\";\n",
        " * - Implement what you provide on the `admin` connection: `conformance.Chat`; `admin.Admin`, `admin.Alerts`.\n",
        " * - Serve with `admin_connection.serve(transport, { chat, admin })`; \
         `admin_connection.accept(transport, { chat, admin })` takes the same and hands back the connection.\n",
        " * - Dial with `public_connection.connect(transport, { events })`.\n",
        " * - `lonely.Chat` has its own envelope: ",
    ] {
        assert!(root.contains(expected), "missing `{expected}` in:\n{root}");
    }
    assert_eq!(root.matches("Call the other end with").count(), 1, "the same call, said once\n{root}");
    // Only `lonely` is on no connection.
    assert_eq!(root.matches("has its own envelope").count(), 1, "{root}");
    assert!(!root.contains("export * from"), "there's no connection of the whole package\n{root}");
    assert!(contents(&files, "src/lonely.ts").contains("export const Format: Codec = new PackedCodec();"));
    assert!(contents(&files, "src/conformance.ts").contains("export class ChatSender"));
    assert!(contents(&files, "src/admin_connection.ts").contains("export const Format: Codec = new JsonCodec();"));
}

/// Core refuses the name when a package is compiled; a request built by hand
/// is refused here, in both modes.
#[test]
fn a_schema_named_like_a_sets_module_is_refused() {
    for mut req in [sets_req("connection_sets"), sets_lib_req("connection_sets")] {
        req.schemas.push(("admin_connection".into(), vec![]));
        let error = generate_typescript(&req).unwrap_err().to_string();
        assert!(error.contains("connection set `admin`"), "{error}");
    }
}

/// Core lets each member of a set state its handshake's policies, and a
/// connection runs one handshake: a set whose members differ is refused rather
/// than generated without its module.
#[test]
fn a_set_whose_protocols_disagree_is_refused() {
    let mut req = sets_req("connection_sets");
    let admin = req.connection_sets.iter_mut().find(|set| set.name == "admin").unwrap();
    admin.members[0].handshake.params.insert("functions".into(), "strict".into());
    let error = generate_typescript(&req).unwrap_err().to_string();
    assert!(error.contains("different parameters"), "{error}");
}
