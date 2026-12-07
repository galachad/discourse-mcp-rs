//! Typed access to validated tool arguments.

use serde_json::{Map, Value};

#[derive(Clone, Debug, Default)]
pub struct Args(pub Map<String, Value>);

impl Args {
    pub fn from_value(v: &Value) -> Self {
        match v {
            Value::Object(m) => Self(m.clone()),
            _ => Self(Map::new()),
        }
    }
    /// The raw value, treating JSON null as absent.
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.0.get(k).filter(|v| !v.is_null())
    }
    /// The raw value including explicit nulls.
    pub fn raw(&self, k: &str) -> Option<&Value> {
        self.0.get(k)
    }
    pub fn has(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }
    pub fn str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Value::as_str)
    }
    pub fn string(&self, k: &str) -> Option<String> {
        self.str(k).map(str::to_string)
    }
    pub fn i64(&self, k: &str) -> Option<i64> {
        crate::js::i64v(self.get(k))
    }
    pub fn u64(&self, k: &str) -> Option<u64> {
        self.i64(k).map(|v| v.max(0) as u64)
    }
    pub fn f64(&self, k: &str) -> Option<f64> {
        self.get(k).and_then(Value::as_f64)
    }
    pub fn bool(&self, k: &str) -> Option<bool> {
        self.get(k).and_then(Value::as_bool)
    }
    pub fn flag(&self, k: &str) -> bool {
        self.bool(k).unwrap_or(false)
    }
    pub fn array(&self, k: &str) -> Option<&Vec<Value>> {
        self.get(k).and_then(Value::as_array)
    }
    pub fn strings(&self, k: &str) -> Option<Vec<String>> {
        self.array(k).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
    }
    pub fn ints(&self, k: &str) -> Option<Vec<i64>> {
        self.array(k).map(|a| a.iter().filter_map(|v| crate::js::i64v(Some(v))).collect())
    }
    pub fn value(&self) -> Value {
        Value::Object(self.0.clone())
    }
    pub fn without(&self, keys: &[&str]) -> Map<String, Value> {
        let mut m = self.0.clone();
        for k in keys {
            m.shift_remove(*k);
        }
        m
    }
}
