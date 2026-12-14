use serde_json::Value;
use std::fs;
use std::path::Path;

/// Lector de solo lectura para `config.json` compatible con `ConfigManager.get`.
#[derive(Debug, Clone)]
pub struct Config {
    data: Value,
}

impl Config {
    /// Carga `config.json` desde disco sin modificarlo jamás.
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("No se pudo leer '{}': {e}", path.display()))?;
        let data: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("JSON inválido en '{}': {e}", path.display()))?;
        Ok(Self { data })
    }

    pub fn get_value(&self, section: &str, key: &str) -> Option<&Value> {
        self.data.get(section)?.as_object()?.get(key)
    }

    pub fn get_f64(&self, section: &str, key: &str, default: f64) -> f64 {
        match self.get_value(section, key) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(default),
            Some(Value::Bool(b)) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            _ => default,
        }
    }

    pub fn get_bool(&self, section: &str, key: &str, default: bool) -> bool {
        match self.get_value(section, key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(default),
            Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "si" => true,
                "false" | "0" | "no" | "" => false,
                _ => default,
            },
            _ => default,
        }
    }

    pub fn get_str<'a>(&'a self, section: &str, key: &str, default: &'a str) -> &'a str {
        match self.get_value(section, key) {
            Some(Value::String(s)) => s.as_str(),
            _ => default,
        }
    }

    pub fn items(&self) -> &[Value] {
        self.data
            .get("items")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
