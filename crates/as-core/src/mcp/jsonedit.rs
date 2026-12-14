//! Format-preserving edits of JSON / JSONC config files (`~/.claude.json`, `.mcp.json`, `settings.json`,
//! `opencode.json(c)`): comments, key order and indentation of everything we do not touch stay as written.

use std::path::Path;

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use serde_json::Value;

/// Parse JSON or JSONC (comments, trailing commas) into a value; an empty file is `{}`.
pub fn parse_value(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    jsonc_parser::parse_to_serde_value::<Value>(text, &ParseOptions::default())
        .map_err(|e| e.to_string())
}

/// Read a JSON(C) file; a missing file is `Ok(None)`.
pub fn read_value(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_value(&text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn to_input(v: &Value) -> CstInputValue {
    match v {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(n.to_string()),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(a) => CstInputValue::Array(a.iter().map(to_input).collect()),
        Value::Object(o) => {
            CstInputValue::Object(o.iter().map(|(k, v)| (k.clone(), to_input(v))).collect())
        }
    }
}

/// A JSON(C) document being edited.
pub struct JsonDoc {
    root: CstRootNode,
    pub existed: bool,
}

impl JsonDoc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = if text.trim().is_empty() { "{}\n" } else { text };
        let root = CstRootNode::parse(text, &ParseOptions::default()).map_err(|e| e.to_string())?;
        Ok(Self {
            root,
            existed: true,
        })
    }

    /// Load a file; a missing one starts as `{}`.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut doc = Self::parse("{}\n")?;
                doc.existed = false;
                Ok(doc)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn root_object(&self) -> CstObject {
        self.root.object_value_or_set()
    }

    /// The object at `path` (keys from the root), created when missing.
    pub fn object_at(&self, path: &[&str]) -> CstObject {
        let mut obj = self.root_object();
        for key in path {
            obj = obj.object_value_or_set(key);
        }
        obj
    }

    /// The object at `path`, if every step exists and is an object.
    pub fn find_object(&self, path: &[&str]) -> Option<CstObject> {
        let mut obj = self.root.object_value()?;
        for key in path {
            obj = obj.object_value(key)?;
        }
        Some(obj)
    }

    /// Set `key` of the object at `path` (replacing an existing value in place).
    pub fn set(&self, path: &[&str], key: &str, value: &Value) {
        let obj = self.object_at(path);
        match obj.get(key) {
            Some(prop) => prop.set_value(to_input(value)),
            None => {
                obj.append(key, to_input(value));
            }
        }
    }

    /// Remove `key` of the object at `path`; whether it was there.
    pub fn remove(&self, path: &[&str], key: &str) -> bool {
        match self.find_object(path).and_then(|o| o.get(key)) {
            Some(prop) => {
                prop.remove();
                true
            }
            None => false,
        }
    }

    pub fn value(&self) -> Value {
        self.root
            .to_serde_value()
            .unwrap_or(Value::Object(Default::default()))
    }

    pub fn text(&self) -> String {
        let mut t = self.root.to_string();
        if !t.ends_with('\n') {
            t.push('\n');
        }
        t
    }
}

/// Write `text` to `path` atomically (temp file in the same folder, then rename), keeping the
/// permissions of the file it replaces (`~/.claude.json` is private).
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".into());
    let tmp = path.with_file_name(format!(".{name}.as-tmp{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn edits_keep_comments_and_order() {
        let doc = JsonDoc::parse(
            "{\n  // keep me\n  \"z\": 1,\n  \"mcp\": {\n    \"a\": { \"type\": \"local\" }, // trailing\n  },\n}\n",
        )
        .unwrap();
        doc.set(
            &["mcp"],
            "b",
            &json!({"type": "remote", "url": "https://x"}),
        );
        doc.set(&["mcp", "a"], "enabled", &json!(false));
        let text = doc.text();
        assert!(text.contains("// keep me"));
        assert!(text.contains("// trailing"));
        assert!(text.find("\"z\"").unwrap() < text.find("\"mcp\"").unwrap());
        let v = parse_value(&text).unwrap();
        assert_eq!(v["mcp"]["a"]["enabled"], json!(false));
        assert_eq!(v["mcp"]["b"]["url"], "https://x");
        assert!(doc.remove(&["mcp"], "a"));
        assert!(!doc.remove(&["mcp"], "a"));
        assert!(!doc.remove(&["nope"], "a"));
        assert!(parse_value(&doc.text()).unwrap()["mcp"].get("a").is_none());
    }

    #[test]
    fn creates_nested_objects_and_empty_files() {
        let doc = JsonDoc::parse("").unwrap();
        doc.set(&["projects", "/p"], "mcpServers", &json!({}));
        assert_eq!(doc.value(), json!({"projects": {"/p": {"mcpServers": {}}}}));
        assert_eq!(parse_value("  ").unwrap(), json!({}));
        assert!(parse_value("{ nope").is_err());
    }

    #[test]
    fn atomic_write_replaces_and_keeps_permissions() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub").join("a.json");
        write_atomic(&p, "{}\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        // The replace runs on every OS; only the permission check is Unix-only.
        write_atomic(&p, "{\"a\":1}\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(read_value(&p).unwrap().unwrap()["a"], 1);
        assert_eq!(read_value(&d.path().join("missing.json")).unwrap(), None);
    }
}
