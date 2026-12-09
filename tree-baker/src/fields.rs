//! Typed, range-checked reads from a parsed JSON object, with the field path in every error.

use crate::error::BakeError;
use crate::json::JsonValue;
use std::collections::BTreeMap;

pub(crate) struct Section<'a> {
    path: String,
    map: &'a BTreeMap<String, JsonValue>,
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'+')
}

impl<'a> Section<'a> {
    pub(crate) fn new(
        path: &str,
        value: &'a JsonValue,
        allowed: Option<&[&str]>,
    ) -> Result<Self, BakeError> {
        let map = value
            .as_object()
            .ok_or_else(|| BakeError::invalid(format!("{path} must be an object")))?;
        if let Some(allowed) = allowed {
            for key in map.keys() {
                if !allowed.contains(&key.as_str()) {
                    return Err(BakeError::invalid(format!(
                        "{path}.{key} is not a known field"
                    )));
                }
            }
        }
        Ok(Self {
            path: path.to_string(),
            map,
        })
    }

    pub(crate) fn child(
        &self,
        key: &str,
        allowed: Option<&[&str]>,
    ) -> Result<Section<'a>, BakeError> {
        let value = self.value(key)?;
        Section::new(&format!("{}.{key}", self.path), value, allowed)
    }

    pub(crate) fn value(&self, key: &str) -> Result<&'a JsonValue, BakeError> {
        self.map
            .get(key)
            .ok_or_else(|| BakeError::invalid(format!("{}.{key} is missing", self.path)))
    }

    pub(crate) fn get(&self, key: &str) -> Option<&'a JsonValue> {
        self.map.get(key)
    }

    pub(crate) fn num(&self, key: &str, lo: f32, hi: f32) -> Result<f32, BakeError> {
        let v = self.value(key)?.as_f32().ok_or_else(|| {
            BakeError::invalid(format!("{}.{key} must be a finite number", self.path))
        })?;
        if !(lo..=hi).contains(&v) {
            return Err(BakeError::invalid(format!(
                "{}.{key} is {v}, outside {lo} to {hi}",
                self.path
            )));
        }
        Ok(v)
    }

    pub(crate) fn int(&self, key: &str, lo: u32, hi: u32) -> Result<u32, BakeError> {
        let v = self.value(key)?.as_f64().ok_or_else(|| {
            BakeError::invalid(format!("{}.{key} must be a whole number", self.path))
        })?;
        if v.fract() != 0.0 || v < lo as f64 || v > hi as f64 {
            return Err(BakeError::invalid(format!(
                "{}.{key} is {v}, not a whole number from {lo} to {hi}",
                self.path
            )));
        }
        Ok(v as u32)
    }

    pub(crate) fn string(&self, key: &str) -> Result<&'a str, BakeError> {
        self.value(key)?
            .as_str()
            .ok_or_else(|| BakeError::invalid(format!("{}.{key} must be a string", self.path)))
    }

    pub(crate) fn id(&self, key: &str) -> Result<&'a str, BakeError> {
        let s = self.string(key)?;
        if !valid_id(s) {
            return Err(BakeError::invalid(format!(
                "{}.{key} must be 1 to 96 characters of A-Z, a-z, 0-9, '_', '-' or '+'",
                self.path
            )));
        }
        Ok(s)
    }

    pub(crate) fn boolean(&self, key: &str) -> Result<bool, BakeError> {
        match self.value(key)? {
            JsonValue::Bool(b) => Ok(*b),
            _ => Err(BakeError::invalid(format!(
                "{}.{key} must be true or false",
                self.path
            ))),
        }
    }

    pub(crate) fn array(&self, key: &str) -> Result<&'a [JsonValue], BakeError> {
        self.value(key)?
            .as_array()
            .ok_or_else(|| BakeError::invalid(format!("{}.{key} must be an array", self.path)))
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

pub(crate) fn parse_document(
    text: &str,
    what: &str,
    max_bytes: usize,
) -> Result<JsonValue, BakeError> {
    if text.len() > max_bytes {
        return Err(BakeError::limit(format!(
            "{what} is {} bytes, over the limit of {max_bytes}",
            text.len()
        )));
    }
    JsonValue::parse(text).map_err(|e| BakeError::invalid(format!("{what}: {e}")))
}

pub(crate) fn num_json(v: f32) -> JsonValue {
    JsonValue::Number(v as f64)
}

pub(crate) fn vec3_json(v: crate::math::Vec3) -> JsonValue {
    JsonValue::Array(vec![num_json(v.x), num_json(v.y), num_json(v.z)])
}

pub(crate) fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}
