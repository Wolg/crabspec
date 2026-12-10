//! Body-field defaults, checked against their schema when generating.
//!
//! A default never changes a field's type: an optional property stays `Option<T>` (or
//! `rt::Presence<T>`), so a handler can still tell "left out" from "sent the default value",
//! which a partial `PUT` or a merge-patch `PATCH` needs. Instead, each usable default gets an
//! accessor, `<field>_or_default()`. A default that fails its own schema, or has a type
//! crabspec can't check (unions), gets no accessor, with a warning.

use std::collections::HashSet;

use serde_json::Value;

use crate::emit_models::resolve;
use crate::ir::*;

/// Keeps the body-field defaults that satisfy their schema; warns about the others.
pub fn apply(api: &mut Api) {
    let mut warnings = Vec::new();
    // Checked against a snapshot: a struct default is checked against the other models,
    // whose own defaults don't matter for that.
    let models = api.models.clone();
    for model in api.models.values_mut() {
        let ModelKind::Struct { fields, .. } = &mut model.kind else {
            continue;
        };
        for field in fields.iter_mut() {
            let Some(value) = field.default.clone() else {
                continue;
            };
            if field.required {
                // A required property is always sent: its default can never apply.
                field.default = None;
                continue;
            }
            if value.is_null() {
                // `default: null` says what absent already means for a nullable field; on a
                // non-nullable one it can't be honoured.
                if !field.nullable {
                    warnings.push(format!(
                        "{}.{}: default `null` isn't allowed by the schema; it has no `_or_default()` accessor",
                        model.name, field.wire
                    ));
                }
                field.default = None;
                continue;
            }
            // Checked as the field's Rust type holds it: `16777217` in an `f32` is
            // `16777216`, which may break a bound or make two array items equal.
            let held = as_held(&value, &field.ty, &models, 0);
            if let Err(reason) = check(&held, &field.ty, false, &field.constraints, &models, 0) {
                warnings.push(format!(
                    "{}.{}: default `{}` is not used ({reason}); it has no `_or_default()` accessor",
                    model.name,
                    field.wire,
                    crate::naming::one_line(&value.to_string(), 80)
                ));
                field.default = None;
            }
        }
    }
    api.warnings.extend(warnings);
}

/// `value` as the generated type holds it once parsed: numbers in `f32` positions rounded
/// to `f32`, at every level (array items, map values, struct fields).
fn as_held(value: &Value, ty: &Ty, models: &Models, depth: usize) -> Value {
    if depth > 32 {
        return value.clone();
    }
    match (resolve(ty, models), value) {
        (Ty::F32, Value::Number(n)) => n
            .as_f64()
            .and_then(|x| serde_json::Number::from_f64(f64::from(x as f32)))
            .map_or_else(|| value.clone(), Value::Number),
        // An integer in an `f64` position becomes that `f64`: 9007199254740993 is
        // 9007199254740992.0. (Integer positions hold JSON integers exactly, and
        // `serde_json::Value` keeps the number as written.)
        (Ty::F64, Value::Number(n)) if !n.is_f64() => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| value.clone(), Value::Number),
        (Ty::Vec(inner), Value::Array(items)) => Value::Array(
            items
                .iter()
                .map(|item| as_held(item, inner, models, depth + 1))
                .collect(),
        ),
        (Ty::Map(inner), Value::Object(map)) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), as_held(v, inner, models, depth + 1)))
                .collect(),
        ),
        (Ty::Named(name), _) => match (models.get(name).map(|m| &m.kind), value) {
            (
                Some(ModelKind::Struct {
                    fields, additional, ..
                }),
                Value::Object(map),
            ) => Value::Object(
                map.iter()
                    .map(|(k, v)| {
                        let ty = fields
                            .iter()
                            .find(|f| &f.wire == k)
                            .map(|f| &f.ty)
                            .or(additional.as_ref());
                        let v =
                            ty.map_or_else(|| v.clone(), |ty| as_held(v, ty, models, depth + 1));
                        (k.clone(), v)
                    })
                    .collect(),
            ),
            (Some(ModelKind::Newtype(inner)), _) => as_held(value, inner, models, depth + 1),
            _ => value.clone(),
        },
        _ => value.clone(),
    }
}

/// Whether `value` is valid for a field of type `ty` with constraints `c`: the type (exactly
/// as the generated code reads it), every constraint crabspec enforces, and, for objects,
/// required and unknown properties. Unions are not supported.
pub fn check(
    value: &Value,
    ty: &Ty,
    nullable: bool,
    c: &Constraints,
    models: &Models,
    depth: usize,
) -> Result<(), String> {
    if depth > 32 {
        return Err("it is nested too deeply".into());
    }
    if value.is_null() {
        return if nullable || matches!(resolve(ty, models), Ty::Json) {
            Ok(())
        } else {
            Err("null isn't allowed".into())
        };
    }
    match resolve(ty, models) {
        Ty::Json => Ok(()),
        Ty::Bool => value
            .is_boolean()
            .then_some(())
            .ok_or_else(|| "not a boolean".into()),
        Ty::String => {
            let s = value.as_str().ok_or("not a string")?;
            check_string(s, c)
        }
        Ty::I32 | Ty::I64 => {
            // Strict, as the generated code is: `3.0` doesn't deserialize into an integer.
            let n = value.as_i64().ok_or("not an integer (or out of range)")?;
            if matches!(resolve(ty, models), Ty::I32) && i32::try_from(n).is_err() {
                return Err("out of range for a 32-bit integer".into());
            }
            check_integer(n, c)
        }
        Ty::F32 | Ty::F64 => {
            let mut x = value.as_f64().ok_or("not a number")?;
            if matches!(resolve(ty, models), Ty::F32) {
                if x.abs() > f64::from(f32::MAX) {
                    return Err("out of range for a 32-bit float".into());
                }
                // Checked as the accessor returns it: `16777217` is `16777216.0` in an `f32`.
                x = f64::from(x as f32);
            }
            check_float(x, c, matches!(resolve(ty, models), Ty::F32))
        }
        Ty::Vec(inner) => {
            let items = value.as_array().ok_or("not an array")?;
            let len = items.len() as u64;
            if c.min_items.is_some_and(|min| len < min) || c.max_items.is_some_and(|max| len > max)
            {
                return Err("wrong number of items".into());
            }
            if c.unique_items {
                let mut seen = HashSet::new();
                if !items.iter().all(|item| seen.insert(canonical(item))) {
                    return Err("items aren't unique".into());
                }
            }
            let item_c = c.items.as_deref().cloned().unwrap_or_default();
            items
                .iter()
                .try_for_each(|item| check(item, inner, false, &item_c, models, depth + 1))
        }
        Ty::Map(inner) => {
            let map = value.as_object().ok_or("not an object")?;
            let item_c = c.items.as_deref().cloned().unwrap_or_default();
            map.values()
                .try_for_each(|v| check(v, inner, false, &item_c, models, depth + 1))
        }
        Ty::Named(name) => {
            let Some(model) = models.get(name) else {
                return Err("unknown type".into());
            };
            match &model.kind {
                ModelKind::StringEnum { variants } => {
                    let s = value.as_str().ok_or("not a string")?;
                    if !variants.iter().any(|(wire, _)| wire == s) {
                        return Err(format!("not one of {name}'s values"));
                    }
                    check_string(s, c)
                }
                ModelKind::Const { value: expected } => {
                    let s = value.as_str().ok_or("not a string")?;
                    if s != expected {
                        return Err(format!("not \"{expected}\""));
                    }
                    check_string(s, c)
                }
                ModelKind::BoolConst { value: expected } => (value.as_bool() == Some(*expected))
                    .then_some(())
                    .ok_or_else(|| format!("not {expected}")),
                ModelKind::IntEnum { variants } => {
                    let n = value.as_i64().ok_or("not an integer")?;
                    if !variants.iter().any(|(v, _)| *v == n) {
                        return Err(format!("not one of {name}'s values"));
                    }
                    check_integer(n, c)
                }
                ModelKind::Struct {
                    fields,
                    additional,
                    additional_constraints,
                    closed,
                    extra_keys,
                } => {
                    let map = value.as_object().ok_or("not an object")?;
                    for field in fields {
                        match map.get(&field.wire) {
                            Some(v) => check(
                                v,
                                &field.ty,
                                field.nullable,
                                &field.constraints,
                                models,
                                depth + 1,
                            )
                            .map_err(|e| format!("`{}`: {e}", field.wire))?,
                            None if field.required => {
                                return Err(format!("`{}` is missing", field.wire));
                            }
                            None => {}
                        }
                    }
                    for (key, v) in map {
                        if fields.iter().any(|f| &f.wire == key) {
                            continue;
                        }
                        match additional {
                            Some(ty) => {
                                check(v, ty, false, additional_constraints, models, depth + 1)
                                    .map_err(|e| format!("`{key}`: {e}"))?
                            }
                            None if *closed && !extra_keys.contains(key) => {
                                return Err(format!("`{key}` isn't a property of {name}"));
                            }
                            None => {}
                        }
                    }
                    Ok(())
                }
                ModelKind::Newtype(inner) => check(value, inner, nullable, c, models, depth + 1),
                ModelKind::Alias(inner) => check(value, inner, nullable, c, models, depth + 1),
                ModelKind::Tagged { .. } | ModelKind::Untagged { .. } => {
                    Err("defaults of union type aren't supported".into())
                }
            }
        }
    }
}

fn check_string(s: &str, c: &Constraints) -> Result<(), String> {
    let len = s.chars().count() as u64;
    if c.min_length.is_some_and(|min| len < min) || c.max_length.is_some_and(|max| len > max) {
        return Err("wrong length".into());
    }
    for pattern in &c.patterns {
        // Untranslatable patterns were dropped (and reported) before this runs.
        if let Ok(translated) = crate::ecma::translate(pattern)
            && let Ok(regex) = regex::Regex::new(&translated)
            && !regex.is_match(s)
        {
            return Err(format!("doesn't match `{pattern}`"));
        }
    }
    for format in &c.formats {
        let ok = match format {
            StringFormat::DateTime => formats::is_date_time(s),
            StringFormat::Date => formats::is_date(s),
            StringFormat::Time => formats::is_time(s),
            StringFormat::Uuid => formats::is_uuid(s),
        };
        if !ok {
            return Err(format!("not a valid {format:?}"));
        }
    }
    Ok(())
}

fn check_integer(n: i64, c: &Constraints) -> Result<(), String> {
    let v = i128::from(n);
    let below = |bound: i128, exclusive: bool| v < bound || (exclusive && v == bound);
    let above = |bound: i128, exclusive: bool| v > bound || (exclusive && v == bound);
    let fails_min = match (c.exact_minimum, c.minimum) {
        (Some(m), _) => below(m, c.exclusive_minimum),
        (None, Some(m)) => (n as f64) < m || (c.exclusive_minimum && n as f64 == m),
        _ => false,
    };
    let fails_max = match (c.exact_maximum, c.maximum) {
        (Some(m), _) => above(m, c.exclusive_maximum),
        (None, Some(m)) => (n as f64) > m || (c.exclusive_maximum && n as f64 == m),
        _ => false,
    };
    if fails_min || fails_max {
        return Err("out of the schema's range".into());
    }
    for d in &c.multiple_of {
        let ok = match d.exact {
            Some(m) => m != 0 && v % m == 0,
            None => decimal_multiple((u128::from(n.unsigned_abs()), 0), decimal(d.value)),
        };
        if !ok {
            return Err(format!("not a multiple of {}", d.value));
        }
    }
    Ok(())
}

fn check_float(x: f64, c: &Constraints, f32: bool) -> Result<(), String> {
    if !x.is_finite() {
        return Err("not finite".into());
    }
    let fails_min = c
        .minimum
        .is_some_and(|m| x < m || (c.exclusive_minimum && x == m));
    let fails_max = c
        .maximum
        .is_some_and(|m| x > m || (c.exclusive_maximum && x == m));
    if fails_min || fails_max {
        return Err("out of the schema's range".into());
    }
    // As the generated code reads it: an `f32` by its own shortest decimal.
    let value = if f32 {
        decimal_text(&format!("{:e}", x as f32))
    } else {
        decimal(x)
    };
    if let Some(d) = c
        .multiple_of
        .iter()
        .find(|d| !decimal_multiple(value, decimal(d.value)))
    {
        return Err(format!("not a multiple of {}", d.value));
    }
    Ok(())
}

/// A float as `(digits, exponent)` of its shortest round-tripping decimal, as
/// `rt::is_multiple_of` reads it: `0.15` is `(15, -2)`.
fn decimal(x: f64) -> (u128, i32) {
    decimal_text(&format!("{x:e}"))
}

fn decimal_text(text: &str) -> (u128, i32) {
    let text = text.trim_start_matches('-');
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let fraction = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
    let mut digits: u128 = mantissa
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0);
    let mut exponent = exponent.parse::<i32>().unwrap_or(0) - fraction as i32;
    while digits != 0 && digits.is_multiple_of(10) {
        digits /= 10;
        exponent += 1;
    }
    (digits, exponent)
}

/// Whether `a * 10^p` is an integer multiple of `b * 10^q`, exactly (`rt::decimal_multiple`).
fn decimal_multiple((a, p): (u128, i32), (b, q): (u128, i32)) -> bool {
    if a == 0 {
        return true;
    }
    if b == 0 {
        return false;
    }
    let shift = p - q;
    if shift >= 0 {
        let (mut x, mut y) = (a, b);
        while y != 0 {
            (x, y) = (y, x % y);
        }
        let mut rest = b / x;
        let (mut twos, mut fives) = (0, 0);
        while rest.is_multiple_of(2) {
            rest /= 2;
            twos += 1;
        }
        while rest.is_multiple_of(5) {
            rest /= 5;
            fives += 1;
        }
        rest == 1 && twos <= shift && fives <= shift
    } else {
        10u128
            .checked_pow(shift.unsigned_abs())
            .and_then(|scale| scale.checked_mul(b))
            .is_some_and(|m| a.is_multiple_of(m))
    }
}

/// A JSON value's identity for `uniqueItems`, as the generated code computes it
/// (`rt::canonical`): numbers by value (`1` equals `1.0`), objects regardless of key order.
fn canonical(value: &Value) -> String {
    fn write(value: &Value, out: &mut String) {
        use std::fmt::Write;
        match value {
            Value::Null => out.push('n'),
            Value::Bool(b) => out.push(if *b { 't' } else { 'f' }),
            Value::Number(n) => {
                // As `rt::number_decimal`: equal numbers, equal keys.
                let (digits, exponent) = match (n.as_i64(), n.as_u64(), n.as_f64()) {
                    (Some(i), _, _) => decimal_text(&i.to_string()),
                    (_, Some(u), _) => decimal_text(&u.to_string()),
                    (_, _, Some(f)) if f.fract() == 0.0 && f.abs() < 1.7e38 => {
                        decimal_text(&(f as i128).to_string())
                    }
                    (_, _, Some(f)) => decimal(f),
                    _ => decimal_text(&n.to_string()),
                };
                let negative = digits != 0 && n.as_f64().is_some_and(|f| f < 0.0);
                let sign = if negative { "-" } else { "" };
                write!(out, "#{sign}{digits}e{exponent};").ok();
            }
            Value::String(s) => {
                write!(out, "s{}:{s}", s.len()).ok();
            }
            Value::Array(items) => {
                out.push('[');
                items.iter().for_each(|item| write(item, out));
                out.push(']');
            }
            Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                out.push('{');
                for (key, v) in entries {
                    write!(out, "{}:{key}", key.len()).ok();
                    write(v, out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write(value, &mut out);
    out
}

/// The string formats `rt` checks, mirrored here to check defaults when generating.
mod formats {
    fn digits(s: &str) -> Option<u32> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    }

    pub fn is_date(s: &str) -> bool {
        let b = s.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return false;
        }
        let (Some(year), Some(month), Some(day)) =
            (digits(&s[0..4]), digits(&s[5..7]), digits(&s[8..10]))
        else {
            return false;
        };
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return false,
        };
        (1..=days).contains(&day)
    }

    pub fn is_time(s: &str) -> bool {
        let b = s.as_bytes();
        if b.len() < 9 || b[2] != b':' || b[5] != b':' || !s.is_char_boundary(8) {
            return false;
        }
        let (Some(hour), Some(minute), Some(second)) =
            (digits(&s[0..2]), digits(&s[3..5]), digits(&s[6..8]))
        else {
            return false;
        };
        if hour > 23 || minute > 59 || second > 60 {
            return false;
        }
        let local_minute = (hour * 60 + minute) as i32;
        let mut rest = &s[8..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let end = fraction
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(fraction.len());
            if end == 0 {
                return false;
            }
            rest = &fraction[end..];
        }
        let offset_minutes: i32 = if rest.eq_ignore_ascii_case("z") {
            0
        } else {
            let rb = rest.as_bytes();
            if rb.len() != 6 || !(rb[0] == b'+' || rb[0] == b'-') || rb[3] != b':' {
                return false;
            }
            let (Some(h), Some(m)) = (digits(&rest[1..3]), digits(&rest[4..6])) else {
                return false;
            };
            if h > 23 || m > 59 {
                return false;
            }
            let total = (h * 60 + m) as i32;
            if rb[0] == b'-' { -total } else { total }
        };
        second < 60 || (local_minute - offset_minutes).rem_euclid(24 * 60) == 23 * 60 + 59
    }

    pub fn is_date_time(s: &str) -> bool {
        s.len() > 11
            && s.is_char_boundary(10)
            && matches!(s.as_bytes()[10], b'T' | b't')
            && is_date(&s[..10])
            && is_time(&s[11..])
    }

    pub fn is_uuid(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() == 36
            && b.iter().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => *c == b'-',
                _ => c.is_ascii_hexdigit(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_json_equality() {
        let c = |text: &str| canonical(&serde_json::from_str(text).unwrap());
        assert_eq!(c("1"), c("1.0"));
        assert_eq!(c("-0.0"), c("0"));
        assert_eq!(c(r#"{"a": 1, "b": [2]}"#), c(r#"{"b": [2.0], "a": 1}"#));
        assert_ne!(c(r#"["ab"]"#), c(r#"["a", "b"]"#));
        assert_ne!(c("1.5"), c("1"));
        assert_ne!(c(r#""1""#), c("1"));
        // A u64, an f64 in exponent form and an i64-sized float: all the same number.
        assert_eq!(c("10000000000000000000"), c("1e19"));
        assert_eq!(c("10000000000000000000"), c("10000000000000000000.0"));
        assert_eq!(c("-5"), c("-5.0"));
        assert_eq!(c("-5"), c("-0.5e1"));
        assert_ne!(c("-5"), c("5"));
        assert_ne!(c("9007199254740993"), c("9007199254740992.0"));
        assert_eq!(c("0.1"), c("1e-1"));
        // Integral floats are compared as the integers they are.
        assert_eq!(c("9223372036854775808"), c("9223372036854775808.0"));
        // 2^64 - 1 (a u64) isn't 2^64 (the float `18446744073709551615.0` rounds to).
        assert_ne!(c("18446744073709551615"), c("18446744073709551615.0"));
        assert_eq!(c("1.8446744073709552e19"), c("18446744073709551616.0"));
        assert_eq!(c("-9223372036854775808"), c("-9223372036854775808.0"));
        assert_eq!(c("10000000000000000000"), c("1e19"));
        assert_ne!(
            c("9007199254740993"),
            c("9007199254740993.0"),
            "the float is 2^53"
        );
    }

    #[test]
    fn decimal_multiples_are_exact() {
        let m = |v: f64, d: f64| decimal_multiple(decimal(v), decimal(d));
        assert!(m(0.3, 0.1));
        assert!(m(19.99, 0.01));
        assert!(m(-4.5, 1.5));
        assert!(m(1e300, 0.1));
        assert!(m(0.0, 0.7));
        assert!(!m(0.30001, 0.1));
        assert!(!m(1e-7, 1e-3));
        assert!(!m(10_000_000.000_01, 0.1));
        // Large values don't degrade into accepting everything.
        assert!(!m(100_000_000_000_000.05, 0.1));
        assert!(m(100_000_000_000_000.1, 0.1));
        assert!(!m(7.5, 2.0));
        assert!(m(7.5, 2.5));
        assert!(!m(1.0, 0.3));
        // An `f32` 0.3 is read as 0.3, not as the 0.30000001192... it widens to.
        assert!(decimal_multiple(
            decimal_text(&format!("{:e}", 0.3_f32)),
            decimal(0.1)
        ));
    }
}
