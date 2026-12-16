//! Security lowering: `components.securitySchemes` and `security` requirements.

use std::collections::HashSet;

use serde_json::Value;

use crate::ir::*;
use crate::naming::{snake, unique};
use crate::spec::str_field;

pub fn lower_schemes(
    doc: &Value,
    warnings: &mut Vec<crate::diagnostics::Diagnostic>,
) -> Vec<SecurityScheme> {
    let Some(schemes) = doc
        .pointer("/components/securitySchemes")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut methods = HashSet::new();
    schemes
        .iter()
        .map(|(name, scheme)| {
            let scheme = deref(doc, scheme);
            let kind = match str_field(scheme, "type") {
                Some("http") => match str_field(scheme, "scheme").map(str::to_ascii_lowercase).as_deref() {
                    Some("bearer") => SchemeKind::Bearer,
                    Some("basic") => SchemeKind::Basic,
                    Some(other) => SchemeKind::HttpOther { scheme: other.to_string() },
                    None => SchemeKind::Bearer,
                },
                Some("oauth2" | "openIdConnect") => SchemeKind::Bearer,
                Some("apiKey") => {
                    let location = match str_field(scheme, "in") {
                        Some("query") => KeyLocation::Query,
                        Some("cookie") => KeyLocation::Cookie,
                        _ => KeyLocation::Header,
                    };
                    let key_name = str_field(scheme, "name").unwrap_or(name).to_string();
                    SchemeKind::ApiKey { location, name: key_name }
                }
                other => {
                    let kind = other.unwrap_or("unknown").to_string();
                    warnings.push(crate::diagnostics::Diagnostic::new("security-scheme-unsupported", crate::diagnostics::Impact::RejectsValidInput, format!(
                        "security scheme {name}: `{kind}` can't be checked from the request; operations that require it always answer 401"
                    )).at(format!("/components/securitySchemes/{}", crate::spec::escape(name))));
                    SchemeKind::Unsupported { kind }
                }
            };
            SecurityScheme {
                method: unique(&snake(name), &mut methods),
                name: name.clone(),
                kind,
                doc: str_field(scheme, "description").map(str::to_string),
            }
        })
        .collect()
}

fn deref<'a>(doc: &'a Value, v: &'a Value) -> &'a Value {
    v.get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.strip_prefix('#'))
        .and_then(|p| doc.pointer(p))
        .unwrap_or(v)
}

/// The requirements for one operation: its own `security`, or the document's. An empty list
/// or a list holding only `{}` means no credentials are needed.
pub fn operation_security(
    doc: &Value,
    op: &Value,
    schemes: &[SecurityScheme],
    op_name: &str,
    warnings: &mut Vec<crate::diagnostics::Diagnostic>,
) -> Option<OperationSecurity> {
    let list = op
        .get("security")
        .or_else(|| doc.get("security"))
        .and_then(Value::as_array)?;
    let mut anonymous = false;
    let mut alternatives = Vec::new();
    for requirement in list {
        let Some(map) = requirement.as_object() else {
            continue;
        };
        if map.is_empty() {
            anonymous = true;
            continue;
        }
        let mut entries = Vec::new();
        for (name, scopes) in map {
            if !schemes.iter().any(|s| &s.name == name) {
                warnings.push(crate::diagnostics::Diagnostic::new("security-scheme-unknown", crate::diagnostics::Impact::RejectsValidInput, format!(
                    "{op_name}: security requirement names unknown scheme `{name}`; that alternative never passes"
                )));
            }
            let scopes = scopes
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            entries.push((name.clone(), scopes));
        }
        // An alternative naming an undeclared scheme can never be satisfied, but it stays in
        // the list: its declared schemes still count as "credentials were sent", which blocks
        // the anonymous fallback. Dropping it could turn a secured operation into an open one.
        alternatives.push(Requirement { schemes: entries });
    }
    if alternatives.is_empty() {
        return None;
    }
    Some(OperationSecurity {
        alternatives,
        anonymous,
    })
}
