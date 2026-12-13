// ------------------------------------------------------------------------------ string formats
//
// The string formats crabspec checks. This file is shared: the generator uses it to check
// defaults when generating, and it is appended to the generated `rt.rs`. Plain `std`, no
// allocation except for base64, and every check is linear in the length of the text.

/// The value of a run of ASCII digits; `None` when empty or not all digits.
fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// RFC 3339 `full-date`: `YYYY-MM-DD`, with real month lengths and leap years.
#[doc(hidden)]
pub fn is_date(s: &str) -> bool {
    date_parts(s).is_some()
}

/// `(year, month, day)` of an RFC 3339 `full-date`; `None` when `s` isn't one.
#[doc(hidden)]
pub fn date_parts(s: &str) -> Option<(i32, u8, u8)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (year, month, day) = (digits(&s[0..4])?, digits(&s[5..7])?, digits(&s[8..10])?);
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (1..=days)
        .contains(&day)
        .then_some((year as i32, month as u8, day as u8))
}

/// A `date-time` or `full-time` taken apart: what typed formats (`chrono`, `time`) are
/// built from, so they accept exactly what the string check accepts.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeParts {
    pub hour: u8,
    pub minute: u8,
    /// `60` for a leap second.
    pub second: u8,
    /// The fraction's first nine digits; later digits are dropped.
    pub nanosecond: u32,
    /// The offset from UTC in minutes (`Z` is 0).
    pub offset_minutes: i32,
}

/// RFC 3339 `full-time`: `HH:MM:SS[.frac](Z|+HH:MM|-HH:MM)`. A leap second (`:60`) is allowed.
#[doc(hidden)]
pub fn is_time(s: &str) -> bool {
    time_parts(s).is_some()
}

/// The parts of an RFC 3339 `full-time`; `None` when `s` isn't one. A leap second is only
/// accepted at the end of a UTC day (`23:59:60Z`, `00:59:60+01:00`).
#[doc(hidden)]
pub fn time_parts(s: &str) -> Option<TimeParts> {
    let b = s.as_bytes();
    if b.len() < 9 || b[2] != b':' || b[5] != b':' || !s.is_char_boundary(8) {
        return None;
    }
    let (hour, minute, second) = (digits(&s[0..2])?, digits(&s[3..5])?, digits(&s[6..8])?);
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = &s[8..];
    let mut nanosecond = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let end = fraction
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(fraction.len());
        if end == 0 {
            return None;
        }
        // The first nine digits, scaled to nanoseconds: `.5` is 500000000.
        let kept = &fraction[..end.min(9)];
        nanosecond = digits(kept)? * 10_u32.pow(9 - kept.len() as u32);
        rest = &fraction[end..];
    }
    let offset_minutes: i32 = if rest.eq_ignore_ascii_case("z") {
        0
    } else {
        let rb = rest.as_bytes();
        if rb.len() != 6 || !(rb[0] == b'+' || rb[0] == b'-') || rb[3] != b':' {
            return None;
        }
        let (h, m) = (digits(&rest[1..3])?, digits(&rest[4..6])?);
        if h > 23 || m > 59 {
            return None;
        }
        let total = (h * 60 + m) as i32;
        if rb[0] == b'-' { -total } else { total }
    };
    // A leap second (`:60`) only exists at the end of a UTC day: 23:59:60Z.
    let local_minute = (hour * 60 + minute) as i32;
    if second == 60 && (local_minute - offset_minutes).rem_euclid(24 * 60) != 23 * 60 + 59 {
        return None;
    }
    Some(TimeParts {
        hour: hour as u8,
        minute: minute as u8,
        second: second as u8,
        nanosecond,
        offset_minutes,
    })
}

/// RFC 3339 `date-time`: a date, `T` (or `t`), and a time with an offset. JSON Schema's
/// `date-time` doesn't allow RFC 3339's optional space separator.
#[doc(hidden)]
pub fn is_date_time(s: &str) -> bool {
    date_time_parts(s).is_some()
}

/// The parts of an RFC 3339 `date-time`; `None` when `s` isn't one.
#[doc(hidden)]
pub fn date_time_parts(s: &str) -> Option<((i32, u8, u8), TimeParts)> {
    if s.len() <= 11 || !s.is_char_boundary(10) || !matches!(s.as_bytes()[10], b'T' | b't') {
        return None;
    }
    Some((date_parts(&s[..10])?, time_parts(&s[11..])?))
}

/// Writes an RFC 3339 `date-time` the way typed formats serialize: `Z` for a zero offset,
/// and a fraction of 3, 6 or 9 digits only when there is one (`2026-12-05T13:02:00.500Z`).
#[doc(hidden)]
pub fn write_date_time(
    out: &mut dyn std::fmt::Write,
    (year, month, day): (i32, u8, u8),
    t: TimeParts,
) -> std::fmt::Result {
    write!(
        out,
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        t.hour, t.minute, t.second
    )?;
    let nanos = t.nanosecond % 1_000_000_000;
    if nanos != 0 {
        if nanos.is_multiple_of(1_000_000) {
            write!(out, ".{:03}", nanos / 1_000_000)?;
        } else if nanos.is_multiple_of(1_000) {
            write!(out, ".{:06}", nanos / 1_000)?;
        } else {
            write!(out, ".{nanos:09}")?;
        }
    }
    match t.offset_minutes {
        0 => out.write_str("Z"),
        m => {
            let sign = if m < 0 { '-' } else { '+' };
            write!(out, "{sign}{:02}:{:02}", m.abs() / 60, m.abs() % 60)
        }
    }
}

/// `8-4-4-4-12` hexadecimal digits.
#[doc(hidden)]
pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A dotted-quad IPv4 address (RFC 2673): four decimal numbers from 0 to 255, without
/// leading zeros (`01.2.3.4` is ambiguous, octal to some parsers).
#[doc(hidden)]
pub fn is_ipv4(s: &str) -> bool {
    s.parse::<std::net::Ipv4Addr>().is_ok()
}

/// An IPv6 address in RFC 4291 text form (`2001:db8::1`, `::ffff:192.0.2.1`), without a
/// zone (`%eth0`).
#[doc(hidden)]
pub fn is_ipv6(s: &str) -> bool {
    s.parse::<std::net::Ipv6Addr>().is_ok()
}

/// An RFC 1123 host name: dot-separated labels of letters, digits and hyphens, each 1 to 63
/// characters, not starting or ending with a hyphen, 253 characters at most. No trailing dot.
#[doc(hidden)]
pub fn is_hostname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// An RFC 5321 mailbox, ASCII only: a dot-atom (`first.last+tag`) or quoted (`"a b"`) local
/// part of at most 64 characters, `@`, and a host name or an address literal (`[192.0.2.1]`,
/// `[IPv6:2001:db8::1]`). 254 characters at most. Whether the domain exists isn't checked.
#[doc(hidden)]
pub fn is_email(s: &str) -> bool {
    let Some(at) = s.rfind('@') else {
        return false;
    };
    let (local, domain) = (&s[..at], &s[at + 1..]);
    if s.len() > 254 || local.is_empty() || local.len() > 64 {
        return false;
    }
    let atext = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b);
    let local_ok = if let Some(quoted) = local.strip_prefix('"').and_then(|l| l.strip_suffix('"')) {
        // qtext or a backslash escape of any printable character (or space).
        let mut bytes = quoted.bytes();
        let mut ok = true;
        while let Some(b) = bytes.next() {
            ok &= match b {
                b'\\' => bytes.next().is_some_and(|e| (32..=126).contains(&e)),
                b'"' => false,
                _ => (32..=126).contains(&b),
            };
        }
        ok
    } else {
        local
            .split('.')
            .all(|atom| !atom.is_empty() && atom.bytes().all(atext))
    };
    let domain_ok = match domain.strip_prefix('[').and_then(|d| d.strip_suffix(']')) {
        Some(literal) => match literal.strip_prefix("IPv6:") {
            Some(v6) => is_ipv6(v6),
            None => is_ipv4(literal),
        },
        None => is_hostname(domain),
    };
    local_ok && domain_ok
}

/// An absolute RFC 3986 URI: `scheme:`, then an optional `//authority` (user info, a host
/// name, `[IPv6]` literal or IPv4 address, and a numeric port), a path, a `?query` and a
/// `#fragment`, each made of the characters RFC 3986 allows there, with valid `%XX` escapes.
/// ASCII only (IRIs are another format). Relative references are rejected.
#[doc(hidden)]
pub fn is_uri(s: &str) -> bool {
    // Bytes allowed as themselves in a path segment (`pchar` without `%`).
    fn pchar(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b)
    }
    // Every byte satisfies `allowed` or starts a valid `%XX` escape.
    fn chars(s: &str, allowed: impl Fn(u8) -> bool) -> bool {
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                if i + 2 >= b.len()
                    || !(b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit())
                {
                    return false;
                }
                i += 3;
            } else if allowed(b[i]) {
                i += 1;
            } else {
                return false;
            }
        }
        true
    }
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s.as_bytes()[..colon];
    if scheme.is_empty()
        || !scheme[0].is_ascii_alphabetic()
        || !scheme
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
    {
        return false;
    }
    let rest = &s[colon + 1..];
    let (rest, fragment) = match rest.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (rest, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, Some(query)),
        None => (rest, None),
    };
    let path = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            let (authority, path) = after.split_at(end);
            let host_port = match authority.rsplit_once('@') {
                Some((user, host_port)) => {
                    if !chars(user, |b| pchar(b) && b != b'@') {
                        return false;
                    }
                    host_port
                }
                None => authority,
            };
            let (host, port) = match host_port.strip_prefix('[') {
                Some(literal) => {
                    let Some((ip, port)) = literal.split_once(']') else {
                        return false;
                    };
                    let ip_ok = match ip.strip_prefix(['v', 'V']) {
                        // IPvFuture: `v` HEXDIG+ `.` (unreserved / sub-delims / `:`)+
                        Some(future) => future.split_once('.').is_some_and(|(v, text)| {
                            !v.is_empty()
                                && v.bytes().all(|b| b.is_ascii_hexdigit())
                                && !text.is_empty()
                                && text.bytes().all(|b| pchar(b) && b != b'@')
                        }),
                        None => is_ipv6(ip),
                    };
                    if !ip_ok {
                        return false;
                    }
                    (None, port)
                }
                None => match host_port.find(':') {
                    Some(i) => (Some(&host_port[..i]), &host_port[i..]),
                    None => (Some(host_port), ""),
                },
            };
            // A registered name (or IPv4 address): unreserved, sub-delims, escapes.
            if host.is_some_and(|host| !chars(host, |b| pchar(b) && b != b':' && b != b'@')) {
                return false;
            }
            if !(port.is_empty()
                || port
                    .strip_prefix(':')
                    .is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit())))
            {
                return false;
            }
            path
        }
        None => rest,
    };
    chars(path, |b| pchar(b) || b == b'/')
        && query.is_none_or(|q| chars(q, |b| pchar(b) || b == b'/' || b == b'?'))
        && fragment.is_none_or(|f| chars(f, |b| pchar(b) || b == b'/' || b == b'?'))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The 6-bit value of a base64 character (standard alphabet).
fn base64_value(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some(u32::from(b - b'A')),
        b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Base64 as OpenAPI's `format: byte` means it (RFC 4648 section 4): the standard alphabet,
/// padded with `=` to a multiple of 4 characters, no line breaks, and zero padding bits.
#[doc(hidden)]
pub fn is_base64(s: &str) -> bool {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(4) {
        return false;
    }
    let padding = b.iter().rev().take(2).take_while(|&&c| c == b'=').count();
    let data = &b[..b.len() - padding];
    // The bits a padded end leaves over must be zero (RFC 4648 section 3.5): `Zh==` would
    // decode like `Zg==`, so each byte string has exactly one encoding.
    let spare = match padding {
        2 => 0b1111,
        1 => 0b11,
        _ => 0,
    };
    data.iter().all(|&c| base64_value(c).is_some())
        && data
            .last()
            .and_then(|&c| base64_value(c))
            .is_none_or(|v| v & spare == 0)
}

/// Decodes base64 that passed [`is_base64`].
#[doc(hidden)]
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    if !is_base64(s) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for chunk in s.as_bytes().chunks(4) {
        let mut n = 0;
        let mut len = 0;
        for &c in chunk.iter().take_while(|&&c| c != b'=') {
            n |= base64_value(c)? << (18 - 6 * len);
            len += 1;
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..len * 3 / 4]);
    }
    Some(out)
}

/// Encodes bytes as padded standard base64.
#[doc(hidden)]
pub fn base64_encode(bytes: &[u8], out: &mut dyn std::fmt::Write) -> std::fmt::Result {
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.write_char(char::from(BASE64[(n >> (18 - 6 * i)) as usize & 63]))?;
            } else {
                out.write_char('=')?;
            }
        }
    }
    Ok(())
}
