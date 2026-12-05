use serde_json::Value;

use super::{string, strings};

#[derive(Debug)]
pub struct Role {
    pub raw: Value,
}

impl Role {
    pub fn from_value(raw: Value) -> Self {
        Self { raw }
    }

    pub fn name(&self) -> String {
        string(&self.raw, &["name"]).unwrap_or("").to_string()
    }

    pub fn description(&self) -> String {
        string(&self.raw, &["description"])
            .unwrap_or("")
            .to_string()
    }

    pub fn run_list(&self) -> Vec<String> {
        strings(&self.raw, &["run_list"])
    }
}
