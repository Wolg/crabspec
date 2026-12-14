//! Turning spec names into Rust identifiers.

use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span};

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen",
];

/// Keywords that cannot be written as raw identifiers.
const NOT_RAW: &[&str] = &["crate", "self", "Self", "super", "_"];

/// Type names that would shadow prelude items or crabspec's own helpers in generated code.
const RESERVED_TYPES: &[&str] = &[
    "Option",
    "Result",
    "String",
    "Vec",
    "Box",
    "Some",
    "None",
    "Ok",
    "Err",
    "Default",
    "Clone",
    "Copy",
    "Debug",
    "Send",
    "Sync",
    "Sized",
    "Drop",
    "Fn",
    "Into",
    "From",
    "Iterator",
    "ToString",
    "PartialEq",
    "Eq",
    "Ord",
    "Hash",
    "Serialize",
    "Deserialize",
    "Validate",
    "ValidationError",
    "HashMap",
    "Value",
];

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect()
}

/// `pet-store.v1` -> `PetStoreV1`. Never empty, never starts with a digit.
pub fn pascal(s: &str) -> String {
    let mut out = clean(s).to_upper_camel_case();
    if out.is_empty() {
        out = "Unnamed".into();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'V');
    }
    out
}

/// Name for a top-level generated type.
pub fn type_name(s: &str) -> String {
    let mut out = pascal(s);
    if RESERVED_TYPES.contains(&out.as_str()) || out == "Self" {
        out.push_str("Model");
    }
    out
}

/// Name for an enum variant.
pub fn variant_name(s: &str) -> String {
    let out = pascal(s);
    if out == "Self" { "Self_".into() } else { out }
}

/// `createdAt` -> `created_at`. Keywords are returned unchanged; [`ident`] makes them raw.
pub fn snake(s: &str) -> String {
    // Keep well-known mixed-case words whole: `OAuth2` -> `oauth2`, not `o_auth2`.
    let s = s
        .replace("OAuth", "Oauth")
        .replace("OpenID", "Openid")
        .replace("OpenId", "Openid");
    let mut out = clean(&s).to_snake_case();
    if out.is_empty() {
        out = "value".into();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "n_");
    }
    if NOT_RAW.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

/// Builds an identifier, using `r#` for keywords.
pub fn ident(s: &str) -> Ident {
    if KEYWORDS.contains(&s) && !NOT_RAW.contains(&s) {
        Ident::new_raw(s, Span::call_site())
    } else {
        Ident::new(s, Span::call_site())
    }
}

/// A module (and file) name for `base`: snake case, never a keyword or one of `reserved`
/// (those get a trailing `_`), and unique within `taken`.
pub fn module_name(
    base: &str,
    reserved: &[&str],
    taken: &mut std::collections::HashSet<String>,
) -> String {
    let mut name = snake(base);
    if KEYWORDS.contains(&name.as_str()) || reserved.contains(&name.as_str()) {
        name.push('_');
    }
    unique(&shorten(&name), taken)
}

/// Keeps file names well under filesystem limits (255 bytes): a long name is cut and gets
/// a hash of the full name, so distinct long names stay distinct.
fn shorten(name: &str) -> String {
    const MAX: usize = 96;
    if name.len() <= MAX {
        return name.to_string();
    }
    // FNV-1a: stable across runs and platforms, unlike `DefaultHasher`.
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut cut = MAX - 17;
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}_{hash:016x}", name[..cut].trim_end_matches('_'))
}

/// Picks `base`, or `base2`, `base3`, ... if taken.
pub fn unique(base: &str, taken: &mut std::collections::HashSet<String>) -> String {
    if taken.insert(base.to_string()) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base}{i}"))
        .find(|candidate| taken.insert(candidate.clone()))
        .expect("infinite range")
}

/// Response variant name for a status code key such as `200`, `4XX` or `default`.
pub fn status_variant(key: &str) -> String {
    let named = match key {
        "default" => "Other",
        "1XX" | "1xx" => "Informational",
        "2XX" | "2xx" => "Success",
        "3XX" | "3xx" => "Redirection",
        "4XX" | "4xx" => "ClientError",
        "5XX" | "5xx" => "ServerError",
        "200" => "Ok",
        "201" => "Created",
        "202" => "Accepted",
        "203" => "NonAuthoritativeInformation",
        "204" => "NoContent",
        "205" => "ResetContent",
        "206" => "PartialContent",
        "300" => "MultipleChoices",
        "301" => "MovedPermanently",
        "302" => "Found",
        "303" => "SeeOther",
        "304" => "NotModified",
        "307" => "TemporaryRedirect",
        "308" => "PermanentRedirect",
        "400" => "BadRequest",
        "401" => "Unauthorized",
        "402" => "PaymentRequired",
        "403" => "Forbidden",
        "404" => "NotFound",
        "405" => "MethodNotAllowed",
        "406" => "NotAcceptable",
        "408" => "RequestTimeout",
        "409" => "Conflict",
        "410" => "Gone",
        "411" => "LengthRequired",
        "412" => "PreconditionFailed",
        "413" => "PayloadTooLarge",
        "414" => "UriTooLong",
        "415" => "UnsupportedMediaType",
        "416" => "RangeNotSatisfiable",
        "417" => "ExpectationFailed",
        "418" => "ImATeapot",
        "421" => "MisdirectedRequest",
        "422" => "UnprocessableEntity",
        "423" => "Locked",
        "424" => "FailedDependency",
        "425" => "TooEarly",
        "426" => "UpgradeRequired",
        "428" => "PreconditionRequired",
        "429" => "TooManyRequests",
        "431" => "RequestHeaderFieldsTooLarge",
        "451" => "UnavailableForLegalReasons",
        "500" => "InternalServerError",
        "501" => "NotImplemented",
        "502" => "BadGateway",
        "503" => "ServiceUnavailable",
        "504" => "GatewayTimeout",
        other => return format!("Status{}", clean(other).replace(' ', "")),
    };
    named.into()
}

/// Spec text (a title, a summary, a path) made safe to put in a `//` comment or a Markdown
/// line: one line, no control characters, no backticks (which would end a code span), at
/// most `max` characters. It can't add code to a comment or break out of its line or code
/// span in AGENTS.md. It is still the spec's text: AGENTS.md labels it as data.
pub fn one_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = match c {
            '`' => '\'',
            c if c.is_control() || c.is_whitespace() => ' ',
            c => c,
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        out.push(c);
    }
    let out = out.trim_end();
    match out.char_indices().nth(max) {
        Some((at, _)) => format!("{}...", &out[..at]),
        None => out.to_string(),
    }
}

/// A recorded command, if it can be shown in Markdown as is: no control characters (a
/// newline could close a fenced block) and no backticks (which close a code span). Paths
/// with such characters are possible, so callers show a placeholder instead.
pub fn markdown_command(command: &str) -> Option<&str> {
    (!command.chars().any(|c| c.is_control() || c == '`')).then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(pascal("pet-store.v1"), "PetStoreV1");
        assert_eq!(pascal("1password"), "V1password");
        assert_eq!(type_name("Option"), "OptionModel");
        assert_eq!(snake("createdAt"), "created_at");
        assert_eq!(snake("self"), "self_");
        assert_eq!(snake("OAuth2"), "oauth2");
        assert_eq!(snake("OpenIdConnect"), "openid_connect");
        assert_eq!(ident("type").to_string(), "r#type");
        assert_eq!(status_variant("404"), "NotFound");
        assert_eq!(status_variant("4XX"), "ClientError");
        assert_eq!(status_variant("299"), "Status299");
    }
}
