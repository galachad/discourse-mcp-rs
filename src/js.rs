//! Small helpers that reproduce the JavaScript value semantics the original
//! TypeScript implementation relies on (`??`, `||`, truthiness, `String(x)`),
//! so projections stay byte-for-byte compatible.

use serde_json::{Map, Value, json};

/// `value ?? null`: missing or null becomes JSON null.
pub fn nul(v: Option<&Value>) -> Value {
    v.cloned().unwrap_or(Value::Null)
}

/// Field access that treats a missing key like JS `undefined`.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).filter(|_| true),
        _ => None,
    }
}

/// Like [`get`] but also treats JSON null as "undefined" (for `??` chains).
pub fn def<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    get(v, key).filter(|x| !x.is_null())
}

/// Nested path access (`a?.b?.c`).
pub fn path<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for k in keys {
        cur = get(cur, k)?;
    }
    Some(cur)
}

/// `a ?? b ?? ...`: first value that is present and not null.
pub fn coalesce<'a>(items: impl IntoIterator<Item = Option<&'a Value>>) -> Value {
    for item in items.into_iter().flatten() {
        if !item.is_null() {
            return item.clone();
        }
    }
    Value::Null
}

/// JavaScript truthiness.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub fn truthy_opt(v: Option<&Value>) -> bool {
    v.map(truthy).unwrap_or(false)
}

/// `a || b || ...`; returns the last candidate (or null) when none is truthy.
pub fn or<'a>(items: impl IntoIterator<Item = Option<&'a Value>>) -> Value {
    let mut last = Value::Null;
    for item in items {
        match item {
            Some(v) if truthy(v) => return v.clone(),
            Some(v) => last = v.clone(),
            None => last = Value::Null,
        }
    }
    last
}

/// `a || fallback`.
pub fn or_else(v: Option<&Value>, fallback: Value) -> Value {
    match v {
        Some(x) if truthy(x) => x.clone(),
        _ => fallback,
    }
}

/// `String(value)` for JSON values.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                let f = n.as_f64().unwrap_or(0.0);
                if f.fract() == 0.0 && f.abs() < 1e21 {
                    if f == 0.0 { "0".to_string() } else { format!("{f:.0}") }
                } else {
                    f.to_string()
                }
            }
        }
        Value::Array(a) => a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// Array view (`Array.isArray(x) ? x : []`).
pub fn arr(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::Array(a)) => a.as_slice(),
        _ => &[],
    }
}

pub fn is_array(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Array(_)))
}

pub fn has_key(v: &Value, key: &str) -> bool {
    matches!(v, Value::Object(m) if m.contains_key(key))
}

/// JS `Number.isInteger`.
pub fn is_integer(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.is_i64() || n.is_u64() || n.as_f64().map(|f| f.fract() == 0.0 && f.is_finite()).unwrap_or(false),
        _ => false,
    }
}

pub fn is_positive_integer(v: Option<&Value>) -> bool {
    is_integer(v) && v.and_then(Value::as_f64).unwrap_or(0.0) > 0.0
}

pub fn is_string(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(_)))
}

pub fn as_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

pub fn is_finite_number(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Number(n)) if n.as_f64().map(f64::is_finite).unwrap_or(false))
}

pub fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

pub fn i64v(v: Option<&Value>) -> Option<i64> {
    v.and_then(|x| x.as_i64().or_else(|| x.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)))
}

/// Copy `key` from `src` into `dst` only when present (`"k" in obj`).
pub fn copy_if_present(dst: &mut Map<String, Value>, src: &Value, key: &str) {
    if let Some(v) = get(src, key) {
        dst.insert(key.to_string(), v.clone());
    }
}

/// Copy `key` when the value is not undefined/null, mirroring `...(x !== undefined ? {k:x} : {})`.
pub fn insert_some(dst: &mut Map<String, Value>, key: &str, v: Option<Value>) {
    if let Some(v) = v {
        dst.insert(key.to_string(), v);
    }
}

/// `String(x).slice(0, n)` measured in characters.
pub fn slice_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// JSON number from usize.
pub fn n(v: usize) -> Value {
    json!(v)
}

/// Build an object from (key, value) pairs, keeping insertion order.
pub fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

pub fn into_map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Spread `b` into `a` (`{...a, ...b}`).
pub fn spread(mut a: Map<String, Value>, b: Value) -> Map<String, Value> {
    if let Value::Object(m) = b {
        for (k, v) in m {
            a.insert(k, v);
        }
    }
    a
}

/// `encodeURIComponent`.
pub fn encode_component(s: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const SET: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    utf8_percent_encode(s, SET).to_string()
}

/// A `URLSearchParams` builder (application/x-www-form-urlencoded, space = `+`).
#[derive(Default, Clone)]
pub struct Params(Vec<(String, String)>);

impl Params {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, k: &str, v: impl Into<String>) -> &mut Self {
        let v = v.into();
        if let Some(pos) = self.0.iter().position(|(key, _)| key == k) {
            self.0[pos].1 = v;
            let k2 = k.to_string();
            let mut seen = false;
            self.0.retain(|(key, _)| {
                if *key == k2 {
                    if seen {
                        return false;
                    }
                    seen = true;
                }
                true
            });
        } else {
            self.0.push((k.to_string(), v));
        }
        self
    }
    pub fn append(&mut self, k: &str, v: impl Into<String>) -> &mut Self {
        self.0.push((k.to_string(), v.into()));
        self
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn encode(&self) -> String {
        let mut s = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &self.0 {
            s.append_pair(k, v);
        }
        s.finish()
    }
}

/// `queryString` helper from the original: skips undefined/null/"" and expands arrays as `key[]`.
pub fn query_string(values: &[(&str, Option<Value>)]) -> String {
    let mut p = Params::new();
    for (k, v) in values {
        match v {
            None | Some(Value::Null) => continue,
            Some(Value::String(s)) if s.is_empty() => continue,
            Some(Value::Array(items)) => {
                for item in items {
                    p.append(&format!("{k}[]"), js_string(item));
                }
            }
            Some(other) => {
                p.set(k, js_string(other));
            }
        }
    }
    let e = p.encode();
    if e.is_empty() { String::new() } else { format!("?{e}") }
}

/// `bounded(value, limit)`.
pub fn bounded(v: Option<&Value>, limit: usize) -> Value {
    match v {
        None | Some(Value::Null) => Value::Null,
        Some(x) => Value::String(slice_chars(&js_string(x), limit)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthiness() {
        assert!(!truthy(&json!(0)));
        assert!(!truthy(&json!("")));
        assert!(truthy(&json!([])));
        assert!(truthy(&json!("a")));
    }

    #[test]
    fn query_string_skips_empty_and_expands_arrays() {
        let q = query_string(&[("a", Some(json!("x y"))), ("b", None), ("c", Some(json!(""))), ("ids", Some(json!([1, 2])))]);
        assert_eq!(q, "?a=x+y&ids%5B%5D=1&ids%5B%5D=2");
        assert_eq!(query_string(&[]), "");
    }

    #[test]
    fn encode_component_matches_js() {
        assert_eq!(encode_component("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        assert_eq!(encode_component("A-z_.!~*'()"), "A-z_.!~*'()");
    }

    #[test]
    fn js_string_numbers() {
        assert_eq!(js_string(&json!(3.0)), "3");
        assert_eq!(js_string(&json!(1.5)), "1.5");
        assert_eq!(js_string(&json!([1, null, "a"])), "1,,a");
    }
}

/// Exact `a ?? b ?? c` semantics where the result may be `undefined` (None):
/// the first non-nullish operand, otherwise the last operand as-is.
pub fn coal(items: &[Option<&Value>]) -> Option<Value> {
    for item in items.iter().flatten() {
        if !item.is_null() {
            return Some((*item).clone());
        }
    }
    items.last().and_then(|x| x.cloned())
}

/// Exact `a || b || c` semantics where the result may be `undefined` (None).
pub fn or_opt(items: &[Option<&Value>]) -> Option<Value> {
    for item in items.iter().flatten() {
        if truthy(item) {
            return Some((*item).clone());
        }
    }
    items.last().and_then(|x| x.cloned())
}

/// JS `Number(value)` (`None` is `undefined`).
pub fn to_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => string_to_number(s),
        Some(Value::Array(a)) => match a.len() {
            0 => 0.0,
            1 => to_number(Some(&Value::String(js_string(&a[0])))),
            _ => f64::NAN,
        },
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// JS `Number(string)`.
pub fn string_to_number(s: &str) -> f64 {
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> f64 {
        if p.is_empty() {
            return f64::NAN;
        }
        u128::from_str_radix(p, r).map(|v| v as f64).unwrap_or(f64::NAN)
    };
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return radix(h, 16);
    }
    if let Some(o) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        return radix(o, 8);
    }
    if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        return radix(b, 2);
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let valid = regex::Regex::new(r"^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$").unwrap();
    if valid.is_match(t) { t.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

pub fn is_js_integer(f: f64) -> bool {
    f.is_finite() && f.fract() == 0.0
}

/// A JS number as JSON (`NaN`/`Infinity` serialize as `null`).
pub fn num_value(f: f64) -> Value {
    if !f.is_finite() {
        Value::Null
    } else if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 {
        Value::from(f as i64)
    } else {
        serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)
    }
}

fn is_array_index(k: &str) -> Option<u32> {
    if k == "0" {
        return Some(0);
    }
    if k.is_empty() || k.starts_with('0') || !k.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    k.parse::<u32>().ok().filter(|n| *n < u32::MAX)
}

/// Reorder object keys the way JS objects enumerate them: array-index keys
/// ascending first, then the rest in insertion order.
pub fn js_key_order(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(js_key_order),
        Value::Object(m) => {
            let needs = m.keys().any(|k| is_array_index(k).is_some());
            if needs {
                let old = std::mem::take(m);
                let mut idx: Vec<(u32, String, Value)> = Vec::new();
                let mut rest: Vec<(String, Value)> = Vec::new();
                for (k, val) in old {
                    match is_array_index(&k) {
                        Some(n) => idx.push((n, k, val)),
                        None => rest.push((k, val)),
                    }
                }
                idx.sort_by_key(|(n, _, _)| *n);
                for (_, k, val) in idx {
                    m.insert(k, val);
                }
                for (k, val) in rest {
                    m.insert(k, val);
                }
            }
            m.values_mut().for_each(js_key_order);
        }
        // JS has one number type: `2.0` parses to the integer 2.
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64()
                && f.fract() == 0.0
                && f.abs() < 9.007_199_254_740_992e15
            {
                *v = Value::from(f as i64);
            }
        }
        _ => {}
    }
}

/// `JSON.parse` with JS key ordering.
pub fn json_parse(s: &str) -> Option<Value> {
    let mut v: Value = serde_json::from_str(s).ok()?;
    js_key_order(&mut v);
    Some(v)
}

/// JS `string.length` (UTF-16 code units).
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// JS `string.slice(0, n)` counted in UTF-16 units (never splits a pair).
pub fn utf16_slice(s: &str, n: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in s.chars() {
        let w = c.len_utf16();
        if used + w > n {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

/// Node `path.basename` (POSIX).
pub fn basename(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return String::new();
    }
    t.rsplit('/').next().unwrap_or(t).to_string()
}

/// `value !== null && typeof value === "object" && !Array.isArray(value)`.
pub fn record(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

/// `a ?? b ?? default`: first non-null item, else the default.
pub fn coal_or(items: &[Option<&Value>], default: Value) -> Value {
    items.iter().flatten().find(|v| !v.is_null()).map(|v| (*v).clone()).unwrap_or(default)
}

/// First non-null item (treating trailing nulls as absent).
pub fn coal_nn(items: &[Option<&Value>]) -> Option<Value> {
    items.iter().flatten().find(|v| !v.is_null()).map(|v| (*v).clone())
}
