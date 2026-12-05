//! The intermediate representation: what the generator decided, independent of syntax.

use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    String,
    Bool,
    I32,
    I64,
    F32,
    F64,
    /// Any JSON value.
    Json,
    Named(String),
    Vec(Box<Ty>),
    Map(Box<Ty>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Constraints {
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub exclusive_minimum: bool,
    pub exclusive_maximum: bool,
    pub min_items: Option<u64>,
    pub max_items: Option<u64>,
}

impl Constraints {
    pub fn is_empty(&self) -> bool {
        *self == Constraints::default()
    }
}

#[derive(Debug, Clone)]
pub struct Field {
    /// Name on the wire.
    pub wire: String,
    /// Rust field name (may be a keyword; emitted as a raw identifier).
    pub ident: String,
    pub ty: Ty,
    pub required: bool,
    pub nullable: bool,
    /// Set by the cycle pass when the type must be boxed to have a finite size.
    pub boxed: bool,
    pub constraints: Constraints,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TaggedVariant {
    pub wire: String,
    pub ident: String,
    pub model: String,
    pub boxed: bool,
    /// Whether the variant struct carries the tag field itself.
    pub has_tag_field: bool,
    /// Whether `wire` is the schema-name default because the spec gives no explicit mapping.
    pub implicit_wire: bool,
}

#[derive(Debug, Clone)]
pub struct UntaggedVariant {
    pub ident: String,
    pub ty: Ty,
    pub boxed: bool,
    /// Constraints that pick between variants, e.g. `uint8` vs the literal `-1`.
    pub constraints: Constraints,
}

#[derive(Debug, Clone)]
pub enum ModelKind {
    Struct {
        fields: Vec<Field>,
        additional: Option<Ty>,
    },
    StringEnum {
        variants: Vec<(String, String)>,
    },
    /// A string that can only hold one value, e.g. a discriminator `kind: "cat"`.
    Const {
        value: String,
    },
    /// A boolean that can only hold one value, e.g. TypeSpec's `result: true`.
    BoolConst {
        value: bool,
    },
    IntEnum {
        variants: Vec<(i64, String)>,
    },
    Tagged {
        tag: String,
        variants: Vec<TaggedVariant>,
    },
    Untagged {
        variants: Vec<UntaggedVariant>,
    },
    Alias(Ty),
    /// A recursive alias, emitted as a transparent tuple struct.
    Newtype(Ty),
}

#[derive(Debug, Clone)]
pub struct Model {
    pub name: String,
    pub doc: Option<String>,
    pub kind: ModelKind,
}

pub type Models = IndexMap<String, Model>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamLocation {
    Path,
    Query,
    Header,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub wire: String,
    pub ident: String,
    pub location: ParamLocation,
    pub ty: Ty,
    pub required: bool,
    /// Default value as JSON, used when the parameter is absent.
    pub default: Option<serde_json::Value>,
    /// For arrays in the query: `true` means `?a=1&a=2`, `false` means `?a=1,2`.
    pub explode: bool,
    pub constraints: Constraints,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub enum BodyKind {
    Json(Ty),
    /// Passed through as bytes; the content type is recorded for documentation.
    Raw(String),
}

#[derive(Debug, Clone)]
pub struct RequestBody {
    pub kind: BodyKind,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Code(u16),
    /// A range such as 4XX; holds the class digit (4).
    Range(u16),
    Default,
}

#[derive(Debug, Clone)]
pub struct ResponseHeader {
    pub wire: String,
    pub ident: String,
    pub ty: Ty,
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub variant: String,
    pub status: Status,
    pub body: Option<BodyKind>,
    pub headers: Vec<ResponseHeader>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Operation {
    /// Trait the operation belongs to, e.g. `PetsApi`.
    pub group: String,
    /// Trait method name, e.g. `list`.
    pub method_name: String,
    /// Prefix of the generated request/response types and handler, e.g. `PetsList`.
    pub type_prefix: String,
    pub http_method: String,
    pub path: String,
    pub params: Vec<Param>,
    pub body: Option<RequestBody>,
    pub responses: Vec<Response>,
    pub doc: Option<String>,
}

#[derive(Debug, Default)]
pub struct Api {
    pub title: String,
    pub models: Models,
    pub operations: Vec<Operation>,
    pub warnings: Vec<String>,
}
