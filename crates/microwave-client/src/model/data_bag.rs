use serde_json::Value;

pub struct DataBagItem {
    pub raw: Value,
}

impl DataBagItem {
    pub fn from_value(raw: Value) -> Self {
        Self { raw }
    }

    pub fn id(&self) -> String {
        self.raw
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}
