use serde_json::Value;

use super::{string, strings};

#[derive(Debug)]
pub struct Node {
    pub raw: Value,
}

impl Node {
    pub fn from_value(raw: Value) -> Self {
        Self { raw }
    }

    pub fn name(&self) -> String {
        string(&self.raw, &["name"]).unwrap_or("").to_string()
    }

    pub fn environment(&self) -> String {
        string(&self.raw, &["chef_environment"])
            .unwrap_or("_default")
            .to_string()
    }

    pub fn run_list(&self) -> Vec<String> {
        strings(&self.raw, &["run_list"])
    }

    pub fn tags(&self) -> Vec<String> {
        let tags = strings(&self.raw, &["normal", "tags"]);
        if tags.is_empty() {
            strings(&self.raw, &["tags"])
        } else {
            tags
        }
    }

    pub fn attribute(&self, path: &[&str]) -> Option<&Value> {
        super::dig(&self.raw, path)
    }

    pub fn attribute_string(&self, path: &[&str]) -> Option<&str> {
        super::string(&self.raw, path)
    }
}
