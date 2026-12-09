//! JavaScript-compatible primitives. The engine replaced a TypeScript implementation whose outputs
//! (ids, chunk text, scores) are already stored in graphs, so string lengths, slicing, whitespace,
//! number coercion and rounding follow JavaScript semantics exactly.

use serde_json::Value;

/// `\s` in JavaScript (WhiteSpace + LineTerminator). Differs from Rust's `char::is_whitespace`
/// (U+FEFF is in, U+0085 is out).
pub fn is_ws(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// The same set as a regex character class body.
pub const WS_CLASS: &str =
    r"\t\n\x0B\x0C\r \xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_ws)
}

/// `s.length`: UTF-16 code units.
pub fn len16(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `s.slice(start, end)` in UTF-16 code units. A cut through a surrogate pair yields U+FFFD.
pub fn slice16(s: &str, start: usize, end: usize) -> String {
    let u: Vec<u16> = s.encode_utf16().collect();
    let end = end.min(u.len());
    let start = start.min(end);
    String::from_utf16_lossy(&u[start..end])
}

/// `Math.round` for the non-negative values the engine rounds.
pub fn round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// `Number(v)` for a JSON value.
pub fn to_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => string_to_number(s),
        Value::Array(a) => match a.len() {
            0 => 0.0,
            1 => match &a[0] {
                Value::Null => 0.0,
                Value::Bool(_) | Value::Object(_) => f64::NAN, // "true" / "[object Object]"
                x => to_number(x),
            },
            _ => f64::NAN, // joined with a comma
        },
        Value::Object(_) => f64::NAN,
    }
}

/// `Number(string)`: trimmed decimal literal, Infinity, or 0x/0o/0b integer; "" is 0.
pub fn string_to_number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(d) = t.strip_prefix(prefix) {
            if d.is_empty() || !d.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return d.chars().fold(0.0, |acc, c| acc * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0)));
        }
    }
    let (sign, body) = match t.as_bytes()[0] {
        b'+' => (1.0, &t[1..]),
        b'-' => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    // StrUnsignedDecimalLiteral: digits [. digits] [e[+-]digits], or . digits [...]
    let b = body.as_bytes();
    let mut i = 0;
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - f;
    }
    if int_digits + frac_digits == 0 {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let e = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e {
            return f64::NAN;
        }
    }
    if i != b.len() {
        return f64::NAN;
    }
    body.parse::<f64>().map(|x| sign * x).unwrap_or(f64::NAN)
}

/// An insertion-ordered set of strings, like a JS `Set<string>`.
#[derive(Default, Clone, Debug)]
pub struct OrderedSet(indexmap::IndexSet<String>);

impl OrderedSet {
    pub fn insert(&mut self, s: impl Into<String>) {
        self.0.insert(s.into());
    }
    pub fn into_vec(self) -> Vec<String> {
        self.0.into_iter().collect()
    }
}

// ---------- dates ----------

const DAY_MS: i64 = 86_400_000;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `new Date(ms).toISOString()`.
pub fn iso_string(ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let rem = ms.rem_euclid(DAY_MS);
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) { format!("{y:04}") } else if y < 0 { format!("-{:06}", -y) } else { format!("+{y:06}") };
    format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month_name(w: &str) -> Option<i64> {
    let w = w.trim_end_matches('.').to_ascii_lowercase();
    if w.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| w.starts_with(m) && m.starts_with(&w[..3])).map(|i| i as i64 + 1)
}

fn digits(s: &str) -> Option<i64> {
    if s.is_empty() || s.len() > 6 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `Date.parse` for the forms models write: ISO dates and date-times (`-` or `/`, 1-2 digit
/// month/day, `T`/space, optional seconds, fraction, `Z` or offset), and English month names
/// ("March 2026", "March 1, 2026", "1 March 2026"). Times without an offset are UTC (the server
/// runs in UTC). Day overflow rolls into the next month, as in V8. None = NaN.
pub fn parse_date(s: &str) -> Option<i64> {
    let t = trim(s);
    if t.is_empty() {
        return None;
    }
    if let Some(v) = parse_named(t) {
        return Some(v);
    }
    let (date, time) = match t.find(['T', 't', ' ']) {
        Some(i) => (&t[..i], Some(&t[i + 1..])),
        None => (t, None),
    };
    // a trailing Z on a bare date ("2026-12-01Z")
    let (date, date_z) = match (time, date.strip_suffix(['Z', 'z'])) {
        (None, Some(d)) => (d, true),
        _ => (date, false),
    };
    let (sign, date) = match date.as_bytes().first() {
        Some(b'+') => (1, &date[1..]),
        Some(b'-') if date.len() > 7 => (-1, &date[1..]),
        _ => (1, date),
    };
    let parts: Vec<&str> = date.split(['-', '/']).collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    if parts[0].len() != 4 && parts[0].len() != 6 {
        return None;
    }
    let y = sign * digits(parts[0])?;
    let m = match parts.get(1) {
        Some(p) if p.len() <= 2 => digits(p)?,
        Some(_) => return None,
        None => 1,
    };
    let d = match parts.get(2) {
        Some(p) if p.len() <= 2 => digits(p)?,
        Some(_) => return None,
        None => 1,
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut ms = days_from_civil(y, m, 1) * DAY_MS + (d - 1) * DAY_MS;
    if let Some(time) = time {
        if date_z {
            return None;
        }
        ms += parse_time(time)?;
    }
    Some(ms)
}

fn parse_time(t: &str) -> Option<i64> {
    let (clock, offset) = if let Some(c) = t.strip_suffix(['Z', 'z']) {
        (c, 0)
    } else if let Some(i) = t.rfind(['+', '-']) {
        let o = &t[i + 1..];
        let (oh, om) = match o.split_once(':') {
            Some((h, m)) if h.len() == 2 && m.len() == 2 => (digits(h)?, digits(m)?),
            None if o.len() == 4 => (digits(&o[..2])?, digits(&o[2..])?),
            None if o.len() == 2 => (digits(o)?, 0),
            _ => return None,
        };
        if oh > 23 || om > 59 {
            return None;
        }
        let sign = if &t[i..=i] == "+" { 1 } else { -1 };
        (&t[..i], sign * (oh * 60 + om) * 60_000)
    } else {
        (t, 0)
    };
    let (hms, frac) = match clock.split_once('.') {
        Some((a, f)) => {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let f3: String = f.chars().chain("000".chars()).take(3).collect();
            (a, f3.parse::<i64>().ok()?)
        }
        None => (clock, 0),
    };
    let p: Vec<&str> = hms.split(':').collect();
    if p.len() < 2 || p.len() > 3 || p.iter().any(|x| x.len() != 2) {
        return None;
    }
    let h = digits(p[0])?;
    let mi = digits(p[1])?;
    let s = p.get(2).map_or(Some(0), |x| digits(x))?;
    if h > 24 || mi > 59 || s > 59 || (h == 24 && (mi > 0 || s > 0 || frac > 0)) {
        return None;
    }
    Some(((h * 60 + mi) * 60 + s) * 1000 + frac - offset)
}

fn parse_named(t: &str) -> Option<i64> {
    let words: Vec<&str> = t.split(|c: char| c == ' ' || c == ',').filter(|w| !w.is_empty()).collect();
    let (y, m, d) = match words.as_slice() {
        [m, y] => (digits(y)?, month_name(m)?, 1),
        [m, d, y] if month_name(m).is_some() => (digits(y)?, month_name(m)?, digits(d)?),
        [d, m, y] => (digits(y)?, month_name(m)?, digits(d)?),
        _ => return None,
    };
    if !(1..=31).contains(&d) || !(1000..=99_999).contains(&y) {
        return None;
    }
    Some(days_from_civil(y, m, 1) * DAY_MS + (d - 1) * DAY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(string_to_number(" 7 "), 7.0);
        assert_eq!(string_to_number(""), 0.0);
        assert!(string_to_number("abc").is_nan());
        assert_eq!(string_to_number("0x1A"), 26.0);
        assert_eq!(string_to_number(".5"), 0.5);
        assert!(string_to_number("inf").is_nan());
        assert_eq!(to_number(&serde_json::json!([3])), 3.0);
        assert!(to_number(&serde_json::json!([true])).is_nan());
    }

    #[test]
    fn dates_match_v8() {
        let iso = |s: &str| parse_date(s).map(iso_string);
        assert_eq!(iso("2026-02-30").as_deref(), Some("2026-03-02T00:00:00.000Z"));
        assert_eq!(iso("2026-13-01"), None);
        assert_eq!(iso("2026-12-01T10:20").as_deref(), Some("2026-12-01T10:20:00.000Z"));
        assert_eq!(iso("2026-12-01 10:20").as_deref(), Some("2026-12-01T10:20:00.000Z"));
        assert_eq!(iso("2026-12-01T10:20:30.123456Z").as_deref(), Some("2026-12-01T10:20:30.123Z"));
        assert_eq!(iso("2026-12-01t10:20z").as_deref(), Some("2026-12-01T10:20:00.000Z"));
        assert_eq!(iso("+002026-12-01").as_deref(), Some("2026-12-01T00:00:00.000Z"));
        assert_eq!(iso("2026-1-1").as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(iso("2026/12/01").as_deref(), Some("2026-12-01T00:00:00.000Z"));
        assert_eq!(iso("March 2026").as_deref(), Some("2026-03-01T00:00:00.000Z"));
        assert_eq!(iso("20261201"), None);
        assert_eq!(iso("2026-12-01T24:00:00Z").as_deref(), Some("2026-12-02T00:00:00.000Z"));
        assert_eq!(iso("2026-12-01T10:20:30+0200").as_deref(), Some("2026-12-01T08:20:30.000Z"));
        assert_eq!(iso("2026-12-01T10:20:30.5+02:00").as_deref(), Some("2026-12-01T08:20:30.500Z"));
        assert_eq!(iso("2026-12-01T10:20:30.Z"), None);
        assert_eq!(iso("1899-12-31").as_deref(), Some("1899-12-31T00:00:00.000Z"));
        assert_eq!(iso(" 2026-12-01").as_deref(), Some("2026-12-01T00:00:00.000Z"));
        assert_eq!(iso("2026-12-01Z").as_deref(), Some("2026-12-01T00:00:00.000Z"));
        assert_eq!(iso("2026").as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(iso("next tuesday-ish"), None);
        assert_eq!(iso("March 1, 2026").as_deref(), Some("2026-03-01T00:00:00.000Z"));
    }
}
