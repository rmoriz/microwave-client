use serde_json::Value;

use super::string;

#[derive(Debug)]
pub struct Client {
    pub raw: Value,
}

impl Client {
    pub fn from_value(raw: Value) -> Self {
        Self { raw }
    }

    pub fn name(&self) -> String {
        string(&self.raw, &["name"]).unwrap_or("").to_string()
    }

    pub fn admin(&self) -> bool {
        self.raw
            .get("admin")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn validator(&self) -> bool {
        self.raw
            .get("validator")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}
