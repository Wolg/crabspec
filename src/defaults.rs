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
                    warnings.push(crate::diagnostics::Diagnostic::new("default-null-disallowed", crate::diagnostics::Impact::Other, format!(
                        "{}.{}: default `null` isn't allowed by the schema; it has no `_or_default()` accessor",
                        model.name, field.wire
                    )));
                }
                field.default = None;
                continue;
            }
            // Checked as the field's Rust type holds it: `16777217` in an `f32` is
            // `16777216`, which may break a bound or make two array items equal.
            let held = as_held(&value, &field.ty, &models, 0);
            if let Err(reason) = check(&held, &field.ty, false, &field.constraints, &models, 0) {
                warnings.push(crate::diagnostics::Diagnostic::new("default-unused", crate::diagnostics::Impact::Other, format!(
                    "{}.{}: default `{}` is not used ({reason}); it has no `_or_default()` accessor",
                    model.name,
                    field.wire,
                    crate::naming::one_line(&value.to_string(), 80)
                )));
                field.default = None;
            }
        }
    }
    // Parameter defaults are filled in by the generated code when the parameter is left out,
    // so one that doesn't fit would be rejected (or fail to parse) on every such request.
    // Dropped instead: the parameter becomes an `Option` without a default.
    for op in &mut api.operations {
        for param in &mut op.params {
            let Some(value) = param.default.clone() else {
                continue;
            };
            if param.required {
                // Always sent: the default never applies.
                param.default = None;
                continue;
            }
            let held = as_held(&value, &param.ty, &models, 0);
            if let Err(reason) = check(&held, &param.ty, false, &param.constraints, &models, 0) {
                warnings.push(crate::diagnostics::Diagnostic::new("parameter-default-unused", crate::diagnostics::Impact::Other, format!(
                    "{}: parameter `{}` default `{}` is not used ({reason}); the parameter is an `Option` instead",
                    op.type_prefix,
                    param.wire,
                    crate::naming::one_line(&value.to_string(), 80)
                )));
                param.default = None;
            }
        }
    }
    api.warnings.extend(warnings);
}

/// An item's identity for `uniqueItems` as the generated type compares it: typed formats
/// by value (`held_format`), everything else as canonical JSON.
fn unique_key(value: &Value, ty: &Ty, models: &Models, depth: usize) -> String {
    if depth > 32 {
        return canonical(value);
    }
    match (resolve(ty, models), value) {
        (Ty::Format(format), Value::String(s)) => held_format(*format, s),
        (Ty::Nullable(inner), _) => unique_key(value, inner, models, depth + 1),
        (Ty::Vec(inner), Value::Array(items)) => {
            let keys: Vec<String> = items
                .iter()
                .map(|item| unique_key(item, inner, models, depth + 1))
                .collect();
            format!("[{}]", keys.join(","))
        }
        (Ty::Map(inner), Value::Object(map)) => {
            let mut keys: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{k:?}:{}", unique_key(v, inner, models, depth + 1)))
                .collect();
            keys.sort();
            format!("{{{}}}", keys.join(","))
        }
        _ => canonical(value),
    }
}

/// The one text per value a typed format holds; invalid text is returned unchanged (the
/// check rejects it anyway).
fn held_format(format: TypedFormat, s: &str) -> String {
    use crate::rt_formats as f;
    match format {
        TypedFormat::Uuid => s.to_ascii_lowercase(),
        TypedFormat::Ipv4 => s
            .parse::<std::net::Ipv4Addr>()
            .map_or_else(|_| s.to_owned(), |ip| ip.to_string()),
        TypedFormat::Ipv6 => s
            .parse::<std::net::Ipv6Addr>()
            .map_or_else(|_| s.to_owned(), |ip| ip.to_string()),
        TypedFormat::ChronoDateTime | TypedFormat::TimeDateTime => {
            let Some(((y, mo, d), t)) = f::date_time_parts(s) else {
                return s.to_owned();
            };
            // Days from civil (proleptic Gregorian), then seconds, minus the offset.
            let (y, mo) = if mo <= 2 {
                (i64::from(y) - 1, i64::from(mo) + 9)
            } else {
                (i64::from(y), i64::from(mo) - 3)
            };
            let era = y.div_euclid(400);
            let yoe = y - era * 400;
            let doy = (153 * mo + 2) / 5 + i64::from(d) - 1;
            let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy;
            let secs = days * 86_400
                + i64::from(t.hour) * 3600
                + i64::from(t.minute) * 60
                + i64::from(t.second)
                - i64::from(t.offset_minutes) * 60;
            // A leap second is held apart from the next second's :00, so mark it.
            let leap = if t.second == 60 { "L" } else { "" };
            format!("{secs}.{:09}{leap}", t.nanosecond)
        }
        TypedFormat::ChronoDate | TypedFormat::TimeDate | TypedFormat::Bytes => s.to_owned(),
    }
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
        (Ty::Nullable(inner), _) => as_held(value, inner, models, depth + 1),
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
        return if nullable || matches!(resolve(ty, models), Ty::Json | Ty::Nullable(_)) {
            Ok(())
        } else {
            Err("null isn't allowed".into())
        };
    }
    for rule in &c.not {
        if check(value, ty, false, &rule.constraints, models, depth + 1).is_ok() {
            return Err(format!("it matches `not: {}`", rule.shown));
        }
    }
    match resolve(ty, models) {
        Ty::Json => Ok(()),
        Ty::Upload => Err("a file can't have a default".into()),
        Ty::Nullable(inner) => check(value, inner, false, c, models, depth + 1),
        Ty::Bool => value
            .is_boolean()
            .then_some(())
            .ok_or_else(|| "not a boolean".into()),
        Ty::String => {
            let s = value.as_str().ok_or("not a string")?;
            check_string(s, c)
        }
        // Read by the same checks the generated code runs (`rt_formats`), so a default that
        // passes them parses.
        Ty::Format(format) => {
            let s = value.as_str().ok_or("not a string")?;
            if !format.format().matches(s) {
                return Err(format!("not a valid {:?}", format.format()));
            }
            check_string(s, c)
        }
        Ty::I32 | Ty::I64 | Ty::U64 => {
            // Strict, as the generated code is: `3.0` doesn't deserialize into an integer.
            let n = value
                .as_i64()
                .map(i128::from)
                .or_else(|| value.as_u64().map(i128::from))
                .ok_or("not an integer (or out of range)")?;
            let fits = match resolve(ty, models) {
                Ty::I32 => i32::try_from(n).is_ok(),
                Ty::I64 => i64::try_from(n).is_ok(),
                _ => u64::try_from(n).is_ok(),
            };
            if !fits {
                return Err("out of range for its integer type".into());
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
                if !items
                    .iter()
                    .all(|item| seen.insert(unique_key(item, inner, models, depth)))
                {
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
            let keys = map.len() as u64;
            if c.min_properties.is_some_and(|min| keys < min)
                || c.max_properties.is_some_and(|max| keys > max)
            {
                return Err(format!("has {keys} properties"));
            }
            if let Some(key_c) = c.keys.as_deref() {
                map.keys().try_for_each(|k| {
                    check(
                        &Value::String(k.clone()),
                        &Ty::String,
                        false,
                        key_c,
                        models,
                        depth + 1,
                    )
                    .map_err(|e| format!("key `{k}`: {e}"))
                })?;
            }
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
                    check_integer(i128::from(n), c)
                }
                ModelKind::Struct {
                    fields,
                    additional,
                    additional_constraints,
                    closed,
                    extra_keys,
                    key_rules,
                } => {
                    let map = value.as_object().ok_or("not an object")?;
                    let keys = map.len() as u64;
                    if key_rules.min.is_some_and(|min| keys < min)
                        || key_rules.max.is_some_and(|max| keys > max)
                    {
                        return Err(format!("has {keys} properties"));
                    }
                    for (key, required) in &key_rules.dependent {
                        if map.contains_key(key)
                            && let Some(missing) = required.iter().find(|r| !map.contains_key(*r))
                        {
                            return Err(format!("`{missing}` is missing, which `{key}` requires"));
                        }
                    }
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
        if !format.matches(s) {
            return Err(format!("not a valid {format:?}"));
        }
    }
    Ok(())
}

fn check_integer(n: i128, c: &Constraints) -> Result<(), String> {
    let v = n;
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
            None => decimal_multiple((n.unsigned_abs(), 0), decimal(d.value)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_defaults_are_unique_by_value() {
        let models = Models::default();
        let key = |format: TypedFormat, text: &str| {
            unique_key(&Value::String(text.into()), &Ty::Format(format), &models, 0)
        };
        let uuid = "6f9619ff-8b86-d011-b42d-00cf4fc964ff";
        assert_eq!(
            key(TypedFormat::Uuid, uuid),
            key(TypedFormat::Uuid, &uuid.to_uppercase())
        );
        assert_eq!(
            key(TypedFormat::Ipv6, "::0:1"),
            key(TypedFormat::Ipv6, "::1")
        );
        let dt = TypedFormat::ChronoDateTime;
        assert_eq!(
            key(dt, "2024-01-01T02:00:00+02:00"),
            key(dt, "2024-01-01T00:00:00Z")
        );
        assert_ne!(
            key(dt, "2024-01-01T00:00:01Z"),
            key(dt, "2024-01-01T00:00:00Z")
        );
        assert_ne!(
            key(dt, "2016-12-31T23:59:60Z"),
            key(dt, "2017-01-01T00:00:00Z")
        );
        let list = |a: &str, b: &str| {
            let v = serde_json::json!([a, b]);
            let ty = Ty::Vec(Box::new(Ty::Format(TypedFormat::Uuid)));
            let c = Constraints {
                unique_items: true,
                ..Default::default()
            };
            check(&v, &ty, false, &c, &models, 0)
        };
        assert!(list(uuid, &uuid.to_uppercase()).is_err());
        assert!(list(uuid, "00000000-0000-0000-0000-000000000000").is_ok());
    }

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
