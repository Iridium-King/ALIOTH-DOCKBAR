use crate::instance::InterProcessLock;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CONFIG_MUTEX_NAME: &str = "Local\\AliothTodoStore_Mutex";

/// Lector/escritor atómico para `config.json` compatible con `ConfigManager`.
#[derive(Debug, Clone)]
pub struct Config {
    path: PathBuf,
    data: Value,
}

impl Config {
    /// Carga `config.json` desde disco.
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("No se pudo leer '{}': {e}", path.display()))?;
        let data: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("JSON inválido en '{}': {e}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            data,
        })
    }

    pub fn from_value(path: PathBuf, data: Value) -> Self {
        Self { path, data }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn raw_data(&self) -> &Value {
        &self.data
    }

    pub fn raw_data_mut(&mut self) -> &mut Value {
        &mut self.data
    }

    pub fn reload(&mut self) -> Result<(), String> {
        let fresh = Self::load(&self.path)?;
        self.data = fresh.data;
        Ok(())
    }

    /// Muta `config.json` en disco bajo mutex interproceso y escritura atómica,
    /// preservando intactas todas las secciones/claves no modificadas.
    pub fn mutate_file<F>(path: &Path, f: F) -> Result<Value, String>
    where
        F: FnOnce(&mut Value) -> Result<(), String>,
    {
        let _lock = InterProcessLock::acquire(CONFIG_MUTEX_NAME, 4000)?;
        let mut root = if path.exists() {
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("No se pudo leer '{}': {e}", path.display()))?;
            let val: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("JSON inválido en '{}': {e}", path.display()))?;
            if !val.is_object() {
                return Err("La configuración debe ser un objeto JSON.".to_string());
            }
            val
        } else {
            Value::Object(Map::new())
        };

        f(&mut root)?;
        if !root.is_object() {
            return Err("La configuración resultante debe ser un objeto JSON.".to_string());
        }

        let pretty = serde_json::to_string_pretty(&root)
            .map_err(|e| format!("No se pudo serializar config: {e}"))?;

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }

        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.json");
        let tmp_path = path.with_file_name(format!("{file_name}.{}.rs.tmp", std::process::id()));
        fs::write(&tmp_path, pretty.as_bytes())
            .map_err(|e| format!("Error escribiendo temporal '{}': {e}", tmp_path.display()))?;

        let mut last_err: Option<std::io::Error> = None;
        for attempt in 0..6 {
            match fs::rename(&tmp_path, path) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(80 * (attempt + 1)));
                }
            }
        }
        if let Some(err) = last_err {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Error reemplazando '{}': {err}", path.display()));
        }

        Ok(root)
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

    pub fn get_i64(&self, section: &str, key: &str, default: i64) -> i64 {
        match self.get_value(section, key) {
            Some(Value::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f.round() as i64))
                .unwrap_or(default),
            Some(Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .or_else(|_| s.trim().parse::<f64>().map(|f| f.round() as i64))
                .unwrap_or(default),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutate_file_preserves_untouched_sections() {
        let dir = std::env::temp_dir().join(format!(
            "alioth_core_cfg_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        fs::write(
            &cfg_path,
            r##"{"version":"1.0","general":{"autohide":true},"appearance":{"bg_color":"#1e222d","max_zoom":1.85},"extra_v28":{"keep_me":42}}"##,
        )
        .unwrap();

        let updated = Config::mutate_file(&cfg_path, |root| {
            let app = root
                .as_object_mut()
                .unwrap()
                .entry("appearance")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .unwrap();
            app.insert("bg_color".to_string(), Value::String("#10141c".to_string()));
            Ok(())
        })
        .unwrap();

        assert_eq!(updated["appearance"]["bg_color"], "#10141c");
        assert_eq!(updated["appearance"]["max_zoom"], 1.85);
        assert_eq!(updated["general"]["autohide"], true);
        assert_eq!(updated["extra_v28"]["keep_me"], 42);

        let reloaded = Config::load(&cfg_path).unwrap();
        assert_eq!(reloaded.get_str("appearance", "bg_color", ""), "#10141c");
        assert_eq!(reloaded.raw_data()["extra_v28"]["keep_me"], 42);

        let _ = fs::remove_dir_all(&dir);
    }
}
