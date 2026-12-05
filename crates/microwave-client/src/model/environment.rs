use serde_json::Value;

use super::string;

#[derive(Debug)]
pub struct Environment {
    pub raw: Value,
}

impl Environment {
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

    pub fn cookbook_versions(&self) -> Vec<(String, String)> {
        self.raw
            .get("cookbook_versions")
            .and_then(Value::as_object)
            .map(|versions| {
                versions
                    .iter()
                    .filter_map(|(name, constraint)| {
                        constraint
                            .as_str()
                            .map(|constraint| (name.clone(), constraint.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
