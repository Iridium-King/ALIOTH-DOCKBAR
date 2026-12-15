use crate::config::Config;
use crate::paths::{app_dir, data_dir, resource_dir};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(not(test))]
use windows::core::{w, PCWSTR};
#[cfg(not(test))]
use windows::Win32::Foundation::{LPARAM, WPARAM};
#[cfg(not(test))]
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

const WM_APP_RELOAD_CONFIG: u32 = 0x8000 + 1;

pub fn default_config_path() -> PathBuf {
    let data_cfg = data_dir().join("config.json");
    if data_cfg.exists() {
        return data_cfg;
    }
    let res_cfg = resource_dir().join("config.json");
    if res_cfg.exists() {
        return res_cfg;
    }
    app_dir().join("config.json")
}

pub fn default_inbox_path() -> PathBuf {
    let data_inbox = data_dir().join("todo_inbox.json");
    if data_inbox.exists() {
        return data_inbox;
    }
    let res_inbox = resource_dir().join("todo_inbox.json");
    if res_inbox.exists() {
        return res_inbox;
    }
    data_dir().join("todo_inbox.json")
}

#[allow(dead_code)]
fn notify_running_dockbar() {
    #[cfg(not(test))]
    {
        if let Ok(hwnd) = unsafe { FindWindowW(w!("AliothDockbarProtoWnd"), PCWSTR::null()) } {
            if !hwnd.0.is_null() {
                let _ =
                    unsafe { PostMessageW(Some(hwnd), WM_APP_RELOAD_CONFIG, WPARAM(0), LPARAM(0)) };
            }
        }
    }
    let _ = WM_APP_RELOAD_CONFIG;
}

pub fn norm_text(s: &str) -> String {
    s.split_whitespace()
        .map(|w| w.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

/// SHA-1 (RFC 3174) en minúsculas hexadecimales para compatibilidad 1:1 con `todo_store.py`.
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

pub fn resolve_tag(raw: &str) -> (String, String, String) {
    let key = norm_text(raw);
    if key.is_empty() || matches!(key.as_str(), "none" | "ninguna" | "sin etiqueta") {
        return (String::new(), String::new(), String::new());
    }
    match key.as_str() {
        "urgente" | "high" | "alta" => ("urgente".into(), "Urgente".into(), "#ef4444".into()),
        "importante" | "medium" | "media" => {
            ("importante".into(), "Importante".into(), "#f59e0b".into())
        }
        "normal" => ("normal".into(), "Normal".into(), "#3b82f6".into()),
        "enfoque" | "focus" => ("enfoque".into(), "Enfoque".into(), "#a855f7".into()),
        "rapida" | "rápida" | "low" | "baja" => {
            ("rapida".into(), "Rápida".into(), "#10b981".into())
        }
        _ => (
            "normal".into(),
            raw.trim().chars().take(14).collect(),
            "#3b82f6".into(),
        ),
    }
}

pub fn compute_dedup_key(
    text: &str,
    external_id: &str,
    sender: &str,
    notebook_name: &str,
) -> String {
    let ext = external_id.trim().trim_matches(['<', '>']).trim();
    if !ext.is_empty() {
        let digest = sha1_hex(ext.to_lowercase().as_bytes());
        return format!("id:{}", &digest[..20]);
    }
    let payload = format!(
        "{}|{}|{}",
        norm_text(notebook_name),
        norm_text(sender),
        norm_text(text)
    );
    let digest = sha1_hex(payload.as_bytes());
    format!("txt:{}", &digest[..20])
}

fn short_hex_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let digest = sha1_hex(format!("{prefix}:{nanos}").as_bytes());
    format!("{prefix}_{}", &digest[..6])
}

fn raw_task_hex_id(seed: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let digest = sha1_hex(format!("{seed}:{nanos}").as_bytes());
    digest[..8].to_string()
}

pub fn ensure_todo_structure(todo_cfg: &mut Value) -> String {
    if !todo_cfg.is_object() {
        *todo_cfg = json!({});
    }
    let legacy_tasks = todo_cfg
        .get("tasks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let needs_default_nbs = todo_cfg
        .get("notebooks")
        .and_then(|v| v.as_array())
        .map(|a| a.is_empty())
        .unwrap_or(true);

    if needs_default_nbs {
        todo_cfg["notebooks"] = json!([
            { "id": "nb_general", "name": "General", "color": "#3b82f6", "tasks": legacy_tasks },
            { "id": "nb_trabajo", "name": "Trabajo", "color": "#10b981", "tasks": [] },
            { "id": "nb_outlook", "name": "Outlook", "color": "#0ea5e9", "tasks": [] },
            { "id": "nb_ideas", "name": "Ideas", "color": "#a855f7", "tasks": [] },
        ]);
    }

    if let Some(arr) = todo_cfg.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
        for (i, nb) in arr.iter_mut().enumerate() {
            if !nb.is_object() {
                *nb = json!({});
            }
            if nb
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .is_empty()
            {
                nb["id"] = json!(format!("nb_{i}_{}", short_hex_id("nb")));
            }
            if nb
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .is_empty()
            {
                nb["name"] = json!("Lista");
            }
            if nb
                .get("color")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .is_empty()
            {
                nb["color"] = json!("#3b82f6");
            }
            if !nb.get("tasks").map(|v| v.is_array()).unwrap_or(false) {
                nb["tasks"] = json!([]);
            }
        }
    }

    let first_id = todo_cfg["notebooks"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|n| n.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("nb_general")
        .to_string();

    let cur_active = todo_cfg
        .get("active_notebook_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let has_active = todo_cfg["notebooks"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .any(|n| n.get("id").and_then(|v| v.as_str()) == Some(cur_active.as_str()))
        })
        .unwrap_or(false);
    let active_id = if has_active { cur_active } else { first_id };
    todo_cfg["active_notebook_id"] = json!(active_id);

    let active_tasks = todo_cfg["notebooks"]
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|n| n.get("id").and_then(|v| v.as_str()) == Some(active_id.as_str()))
                .and_then(|n| n.get("tasks"))
                .cloned()
        })
        .unwrap_or_else(|| json!([]));
    todo_cfg["tasks"] = active_tasks;

    if !todo_cfg
        .get("processed_inbox_ids")
        .map(|v| v.is_array())
        .unwrap_or(false)
    {
        todo_cfg["processed_inbox_ids"] = json!([]);
    }

    active_id
}

fn ensure_todo_path(root: &mut Value) {
    if !root.is_object() {
        *root = json!({});
    }
    if !root.get("widgets").map(|v| v.is_object()).unwrap_or(false) {
        root["widgets"] = json!({});
    }
    if !root["widgets"]
        .get("todo_list")
        .map(|v| v.is_object())
        .unwrap_or(false)
    {
        root["widgets"]["todo_list"] = json!({});
    }
}

fn find_notebook_index(notebooks: &[Value], name_or_id: &str) -> Option<usize> {
    let target = norm_text(name_or_id);
    if target.is_empty() {
        return Some(0);
    }
    notebooks.iter().position(|nb| {
        let id = norm_text(nb.get("id").and_then(|v| v.as_str()).unwrap_or(""));
        let nm = norm_text(nb.get("name").and_then(|v| v.as_str()).unwrap_or(""));
        id == target || nm == target
    })
}

fn find_or_create_notebook(todo_cfg: &mut Value, name_or_id: &str, default_color: &str) -> usize {
    let existing = todo_cfg["notebooks"]
        .as_array()
        .and_then(|arr| find_notebook_index(arr, name_or_id));
    if let Some(idx) = existing {
        return idx;
    }
    let target = norm_text(name_or_id);
    let new_nb = if target == "outlook" {
        json!({ "id": "nb_outlook", "name": "Outlook", "color": "#0ea5e9", "tasks": [] })
    } else {
        json!({
            "id": short_hex_id("nb"),
            "name": name_or_id.trim().chars().take(22).collect::<String>(),
            "color": default_color,
            "tasks": []
        })
    };
    let arr = todo_cfg["notebooks"]
        .as_array_mut()
        .expect("notebooks array");
    arr.push(new_nb);
    arr.len() - 1
}

#[derive(Clone, Debug)]
pub struct AddTaskOpts {
    pub text: String,
    pub notebook: String,
    pub tag: String,
    pub external_id: String,
    pub sender: String,
    pub source: String,
    pub deduplicate: bool,
    pub switch_active: bool,
}

impl Default for AddTaskOpts {
    fn default() -> Self {
        Self {
            text: String::new(),
            notebook: "General".into(),
            tag: String::new(),
            external_id: String::new(),
            sender: String::new(),
            source: "cli".into(),
            deduplicate: true,
            switch_active: false,
        }
    }
}

fn format_text_with_sender(raw_text: &str, sender: &str) -> String {
    let mut clean = raw_text.trim().to_string();
    if clean.is_empty() {
        return clean;
    }
    let s = sender.trim();
    if !s.is_empty() {
        let short = if let Some((left, _)) = s.split_once('<') {
            let trimmed = left.trim().trim_matches('"');
            if trimmed.is_empty() {
                s
            } else {
                trimmed
            }
        } else {
            s
        };
        if !short.is_empty() && !clean.to_lowercase().contains(&short.to_lowercase()) {
            let cap: String = short.chars().take(28).collect();
            clean = format!("{clean} ({cap})");
        }
    }
    clean
}

fn add_task_in_root(root: &mut Value, opts: &AddTaskOpts) -> Value {
    let clean_text = format_text_with_sender(&opts.text, &opts.sender);
    if clean_text.is_empty() {
        return json!({ "added": false, "reason": "empty_text", "task": Value::Null });
    }
    ensure_todo_path(root);
    let todo_cfg = &mut root["widgets"]["todo_list"];
    let active_id = ensure_todo_structure(todo_cfg);
    let nb_key = if opts.notebook.trim().is_empty() {
        active_id.as_str()
    } else {
        opts.notebook.trim()
    };
    let nb_idx = find_or_create_notebook(todo_cfg, nb_key, "#0ea5e9");
    let nb_name = todo_cfg["notebooks"][nb_idx]["name"]
        .as_str()
        .unwrap_or("General")
        .to_string();
    let nb_id = todo_cfg["notebooks"][nb_idx]["id"]
        .as_str()
        .unwrap_or("nb_general")
        .to_string();

    let dkey = compute_dedup_key(&clean_text, &opts.external_id, &opts.sender, &nb_name);

    if opts.deduplicate {
        if !opts.external_id.trim().is_empty() {
            let seen = todo_cfg["processed_inbox_ids"]
                .as_array()
                .map(|arr| arr.iter().any(|v| v.as_str() == Some(dkey.as_str())))
                .unwrap_or(false);
            if seen {
                return json!({
                    "added": false,
                    "reason": "duplicate_external_id",
                    "notebook": nb_name,
                    "dedup_key": dkey
                });
            }
        }
        let norm_cand = norm_text(&clean_text);
        if let Some(tasks) = todo_cfg["notebooks"][nb_idx]["tasks"].as_array() {
            for ex in tasks {
                let ex_key = ex.get("dedup_key").and_then(|v| v.as_str()).unwrap_or("");
                let ex_txt = norm_text(ex.get("text").and_then(|v| v.as_str()).unwrap_or(""));
                if ex_key == dkey || ex_txt == norm_cand {
                    return json!({
                        "added": false,
                        "reason": "duplicate_task",
                        "notebook": nb_name,
                        "task": ex
                    });
                }
            }
        }
    }

    let (tag_id, tag_label, tag_color) = resolve_tag(&opts.tag);
    let mut task_obj = json!({
        "id": raw_task_hex_id(&clean_text),
        "text": clean_text,
        "done": false,
        "tag": tag_id,
        "tag_label": tag_label,
        "tag_color": tag_color,
        "source": opts.source,
        "dedup_key": dkey,
    });
    if !opts.external_id.trim().is_empty() {
        let ext_trim: String = opts.external_id.trim().chars().take(120).collect();
        task_obj["external_id"] = json!(ext_trim);
        if let Some(seen) = todo_cfg["processed_inbox_ids"].as_array_mut() {
            if !seen.iter().any(|v| v.as_str() == Some(dkey.as_str())) {
                seen.push(json!(dkey));
            }
        }
    }

    if let Some(arr) = todo_cfg["notebooks"][nb_idx]["tasks"].as_array_mut() {
        arr.push(task_obj.clone());
    }
    if opts.switch_active {
        todo_cfg["active_notebook_id"] = json!(nb_id);
    }
    ensure_todo_structure(todo_cfg);
    json!({
        "added": true,
        "notebook": nb_name,
        "task": task_obj
    })
}

pub fn add_task(config_path: &Path, opts: &AddTaskOpts) -> Result<Value, String> {
    let mut result = json!({});
    let mut changed = false;
    Config::mutate_file(config_path, |root| {
        result = add_task_in_root(root, opts);
        changed = result
            .get("added")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        Ok(())
    })?;
    if changed {
        notify_running_dockbar();
    }
    Ok(result)
}

pub fn list_tasks(
    config_path: &Path,
    notebook: Option<&str>,
    status: &str,
    query: &str,
) -> Result<Value, String> {
    let mut data = Config::load(config_path)
        .map(|c| c.raw_data().clone())
        .unwrap_or_else(|_| json!({}));
    ensure_todo_path(&mut data);
    let todo_cfg = &mut data["widgets"]["todo_list"];
    let active_id = ensure_todo_structure(todo_cfg);
    let q_low = norm_text(query);
    let st_low = status.trim().to_ascii_lowercase();
    let nb_filter = notebook.map(norm_text).unwrap_or_default();

    let mut out = Vec::new();
    let notebooks = todo_cfg["notebooks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for nb in notebooks {
        let nb_id = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let nb_name = nb.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !nb_filter.is_empty() && norm_text(nb_id) != nb_filter && norm_text(nb_name) != nb_filter
        {
            continue;
        }
        let tasks = nb
            .get("tasks")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for t in tasks {
            let done = t.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
            if st_low == "pending" && done {
                continue;
            }
            if st_low == "completed" && !done {
                continue;
            }
            let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !q_low.is_empty() && !norm_text(text).contains(&q_low) {
                continue;
            }
            let mut item = t.clone();
            item["notebook_id"] = json!(nb_id);
            item["notebook_name"] = json!(nb_name);
            out.push(item);
        }
    }

    Ok(json!({
        "active_notebook_id": active_id,
        "count": out.len(),
        "tasks": out
    }))
}

fn match_task_index(tasks: &[Value], ident_trim: &str, ident_norm: &str) -> Option<usize> {
    if let Some(i) = tasks
        .iter()
        .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(ident_trim))
    {
        return Some(i);
    }
    if let Some(i) = tasks
        .iter()
        .position(|t| norm_text(t.get("text").and_then(|v| v.as_str()).unwrap_or("")) == ident_norm)
    {
        return Some(i);
    }
    tasks.iter().position(|t| {
        norm_text(t.get("text").and_then(|v| v.as_str()).unwrap_or("")).contains(ident_norm)
    })
}

pub fn set_task_done(
    config_path: &Path,
    identifier: &str,
    done: bool,
    notebook: Option<&str>,
) -> Result<Value, String> {
    let ident_trim = identifier.trim();
    let ident_norm = norm_text(ident_trim);
    if ident_norm.is_empty() {
        return Ok(json!({ "updated": false, "reason": "empty_identifier" }));
    }
    let nb_filter = notebook.map(norm_text).unwrap_or_default();
    let mut out = json!({ "updated": false, "reason": "not_found" });
    let mut changed = false;

    Config::mutate_file(config_path, |root| {
        ensure_todo_path(root);
        let todo_cfg = &mut root["widgets"]["todo_list"];
        ensure_todo_structure(todo_cfg);
        if let Some(nbs) = todo_cfg["notebooks"].as_array_mut() {
            for nb in nbs.iter_mut() {
                let nb_id = norm_text(nb.get("id").and_then(|v| v.as_str()).unwrap_or(""));
                let nb_name_norm = norm_text(nb.get("name").and_then(|v| v.as_str()).unwrap_or(""));
                if !nb_filter.is_empty() && nb_id != nb_filter && nb_name_norm != nb_filter {
                    continue;
                }
                let nb_label = nb
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(tasks) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    if let Some(idx) = match_task_index(tasks, ident_trim, &ident_norm) {
                        tasks[idx]["done"] = json!(done);
                        out = json!({
                            "updated": true,
                            "notebook": nb_label,
                            "task": tasks[idx].clone()
                        });
                        changed = true;
                        break;
                    }
                }
            }
        }
        ensure_todo_structure(todo_cfg);
        Ok(())
    })?;

    if changed {
        notify_running_dockbar();
    }
    Ok(out)
}

pub fn delete_task(
    config_path: &Path,
    identifier: &str,
    notebook: Option<&str>,
) -> Result<Value, String> {
    let ident_trim = identifier.trim();
    let ident_norm = norm_text(ident_trim);
    if ident_norm.is_empty() {
        return Ok(json!({ "deleted": false, "reason": "empty_identifier" }));
    }
    let nb_filter = notebook.map(norm_text).unwrap_or_default();
    let mut out = json!({ "deleted": false, "reason": "not_found" });
    let mut changed = false;

    Config::mutate_file(config_path, |root| {
        ensure_todo_path(root);
        let todo_cfg = &mut root["widgets"]["todo_list"];
        ensure_todo_structure(todo_cfg);
        if let Some(nbs) = todo_cfg["notebooks"].as_array_mut() {
            for nb in nbs.iter_mut() {
                let nb_id = norm_text(nb.get("id").and_then(|v| v.as_str()).unwrap_or(""));
                let nb_name_norm = norm_text(nb.get("name").and_then(|v| v.as_str()).unwrap_or(""));
                if !nb_filter.is_empty() && nb_id != nb_filter && nb_name_norm != nb_filter {
                    continue;
                }
                let nb_label = nb
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(tasks) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    let pos = tasks
                        .iter()
                        .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(ident_trim))
                        .or_else(|| {
                            tasks.iter().position(|t| {
                                norm_text(t.get("text").and_then(|v| v.as_str()).unwrap_or(""))
                                    == ident_norm
                            })
                        });
                    if let Some(idx) = pos {
                        let removed = tasks.remove(idx);
                        out = json!({
                            "deleted": true,
                            "notebook": nb_label,
                            "task": removed
                        });
                        changed = true;
                        break;
                    }
                }
            }
        }
        ensure_todo_structure(todo_cfg);
        Ok(())
    })?;

    if changed {
        notify_running_dockbar();
    }
    Ok(out)
}

pub fn clear_completed(config_path: &Path, notebook: Option<&str>) -> Result<Value, String> {
    let nb_filter = notebook.map(norm_text).unwrap_or_default();
    let mut removed_count = 0usize;

    Config::mutate_file(config_path, |root| {
        ensure_todo_path(root);
        let todo_cfg = &mut root["widgets"]["todo_list"];
        ensure_todo_structure(todo_cfg);
        if let Some(nbs) = todo_cfg["notebooks"].as_array_mut() {
            for nb in nbs.iter_mut() {
                let nb_id = norm_text(nb.get("id").and_then(|v| v.as_str()).unwrap_or(""));
                let nb_name_norm = norm_text(nb.get("name").and_then(|v| v.as_str()).unwrap_or(""));
                if !nb_filter.is_empty() && nb_id != nb_filter && nb_name_norm != nb_filter {
                    continue;
                }
                if let Some(tasks) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    let before = tasks.len();
                    tasks.retain(|t| !t.get("done").and_then(|v| v.as_bool()).unwrap_or(false));
                    removed_count += before - tasks.len();
                }
            }
        }
        ensure_todo_structure(todo_cfg);
        Ok(())
    })?;

    if removed_count > 0 {
        notify_running_dockbar();
    }
    Ok(json!({ "cleared": removed_count }))
}

pub fn list_notebooks(config_path: &Path) -> Result<Value, String> {
    let mut data = Config::load(config_path)
        .map(|c| c.raw_data().clone())
        .unwrap_or_else(|_| json!({}));
    ensure_todo_path(&mut data);
    let todo_cfg = &mut data["widgets"]["todo_list"];
    let active_id = ensure_todo_structure(todo_cfg);
    let mut items = Vec::new();
    if let Some(nbs) = todo_cfg["notebooks"].as_array() {
        for nb in nbs {
            let id = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = nb.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let color = nb
                .get("color")
                .and_then(|v| v.as_str())
                .unwrap_or("#3b82f6");
            let tasks = nb
                .get("tasks")
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let completed = tasks
                .iter()
                .filter(|t| t.get("done").and_then(|v| v.as_bool()).unwrap_or(false))
                .count();
            let pending = tasks.len().saturating_sub(completed);
            items.push(json!({
                "id": id,
                "name": name,
                "color": color,
                "active": id == active_id,
                "pending_count": pending,
                "completed_count": completed,
                "total_count": tasks.len()
            }));
        }
    }
    Ok(json!({
        "active_notebook_id": active_id,
        "notebooks": items
    }))
}

pub fn manage_notebook(
    config_path: &Path,
    action: &str,
    name: &str,
    new_name: Option<&str>,
    color: Option<&str>,
    switch_active: bool,
) -> Result<Value, String> {
    let act = action.trim().to_ascii_lowercase();
    let mut out = json!({ "ok": false });
    let mut changed = false;

    Config::mutate_file(config_path, |root| {
        ensure_todo_path(root);
        let todo_cfg = &mut root["widgets"]["todo_list"];
        ensure_todo_structure(todo_cfg);

        match act.as_str() {
            "add" => {
                let col = color.unwrap_or("#3b82f6");
                let idx = find_or_create_notebook(todo_cfg, name, col);
                let id = todo_cfg["notebooks"][idx]["id"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if switch_active {
                    todo_cfg["active_notebook_id"] = json!(id);
                }
                ensure_todo_structure(todo_cfg);
                out = json!({ "ok": true, "notebook": todo_cfg["notebooks"][idx].clone() });
                changed = true;
            }
            "switch" => {
                let idx = todo_cfg["notebooks"]
                    .as_array()
                    .and_then(|a| find_notebook_index(a, name));
                if let Some(i) = idx {
                    let id = todo_cfg["notebooks"][i]["id"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    todo_cfg["active_notebook_id"] = json!(id);
                    ensure_todo_structure(todo_cfg);
                    out = json!({ "ok": true, "active_notebook_id": id });
                    changed = true;
                } else {
                    out = json!({ "ok": false, "reason": "not_found" });
                }
            }
            "rename" => {
                let idx = todo_cfg["notebooks"]
                    .as_array()
                    .and_then(|a| find_notebook_index(a, name));
                if let Some(i) = idx {
                    let nn: String = new_name.unwrap_or("").trim().chars().take(22).collect();
                    if !nn.is_empty() {
                        todo_cfg["notebooks"][i]["name"] = json!(nn);
                        changed = true;
                        out = json!({ "ok": true, "notebook": todo_cfg["notebooks"][i].clone() });
                    }
                } else {
                    out = json!({ "ok": false, "reason": "not_found" });
                }
            }
            "color" => {
                let idx = todo_cfg["notebooks"]
                    .as_array()
                    .and_then(|a| find_notebook_index(a, name));
                if let Some(i) = idx {
                    if let Some(c) = color.filter(|s| !s.trim().is_empty()) {
                        todo_cfg["notebooks"][i]["color"] = json!(c.trim());
                        changed = true;
                        out = json!({ "ok": true, "notebook": todo_cfg["notebooks"][i].clone() });
                    }
                } else {
                    out = json!({ "ok": false, "reason": "not_found" });
                }
            }
            "delete" => {
                let idx = todo_cfg["notebooks"]
                    .as_array()
                    .and_then(|a| find_notebook_index(a, name));
                let len = todo_cfg["notebooks"]
                    .as_array()
                    .map(|a| a.len())
                    .unwrap_or(0);
                if len <= 1 {
                    out = json!({ "ok": false, "reason": "last_notebook" });
                } else if let Some(i) = idx {
                    let removed = todo_cfg["notebooks"].as_array_mut().unwrap().remove(i);
                    ensure_todo_structure(todo_cfg);
                    changed = true;
                    out = json!({ "ok": true, "deleted": removed });
                } else {
                    out = json!({ "ok": false, "reason": "not_found" });
                }
            }
            _ => {
                out = json!({ "ok": false, "reason": "unsupported_action" });
            }
        }
        Ok(())
    })?;

    if changed {
        notify_running_dockbar();
    }
    Ok(out)
}

pub fn ingest_inbox(
    config_path: &Path,
    inbox_path: &Path,
    default_notebook: &str,
) -> Result<Value, String> {
    if !inbox_path.exists() {
        return Ok(json!({ "ingested": 0, "duplicates": 0, "total_in_inbox": 0 }));
    }
    let raw = fs::read_to_string(inbox_path)
        .map_err(|e| format!("No se pudo leer '{}': {e}", inbox_path.display()))?;
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(json!({ "ingested": 0, "duplicates": 0, "total_in_inbox": 0 }));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("JSON inválido en '{}': {e}", inbox_path.display()))?;

    let items: Vec<Value> = if let Some(arr) = parsed.as_array() {
        arr.clone()
    } else if let Some(arr) = parsed.get("items").and_then(|v| v.as_array()) {
        arr.clone()
    } else if let Some(arr) = parsed.get("tasks").and_then(|v| v.as_array()) {
        arr.clone()
    } else if parsed.is_object() {
        vec![parsed]
    } else {
        Vec::new()
    };

    if items.is_empty() {
        return Ok(json!({ "ingested": 0, "duplicates": 0, "total_in_inbox": 0 }));
    }

    let mut ingested = 0usize;
    let mut duplicates = 0usize;
    let total = items.len();

    Config::mutate_file(config_path, |root| {
        for item in &items {
            let text = item
                .get("text")
                .or_else(|| item.get("subject"))
                .or_else(|| item.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let nb = item
                .get("notebook")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_notebook)
                .to_string();
            let tag = item
                .get("tag")
                .or_else(|| item.get("importance"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let ext_id = item
                .get("external_id")
                .or_else(|| item.get("id"))
                .or_else(|| item.get("internetMessageId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let sender = item
                .get("sender")
                .or_else(|| item.get("from"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let res = add_task_in_root(
                root,
                &AddTaskOpts {
                    text,
                    notebook: nb,
                    tag,
                    external_id: ext_id,
                    sender,
                    source: "inbox".into(),
                    deduplicate: true,
                    switch_active: false,
                },
            );
            if res.get("added").and_then(|v| v.as_bool()).unwrap_or(false) {
                ingested += 1;
            } else {
                duplicates += 1;
            }
        }
        Ok(())
    })?;

    let _ = fs::write(inbox_path, "[]");
    if ingested > 0 {
        notify_running_dockbar();
    }
    Ok(json!({
        "ingested": ingested,
        "duplicates": duplicates,
        "total_in_inbox": total
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("alioth_todo_test_{name}_{nanos}.json"))
    }

    #[test]
    fn sha1_matches_rfc3174_vector() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    #[test]
    fn dedup_key_normalizes_external_id_and_text() {
        let k1 = compute_dedup_key("Test", "<MSG-123>", "", "Outlook");
        let k2 = compute_dedup_key("Otro texto", "msg-123", "", "General");
        assert_eq!(k1, k2);
        assert!(k1.starts_with("id:"));
    }

    #[test]
    fn full_todo_crud_dedup_and_ingest_lifecycle() {
        let cfg_path = temp_path("cfg");
        let inbox_path = temp_path("inbox");
        fs::write(&cfg_path, "{}").expect("write cfg");

        let added = add_task(
            &cfg_path,
            &AddTaskOpts {
                text: "Revisar presupuesto".into(),
                notebook: "Trabajo".into(),
                tag: "urgente".into(),
                external_id: "EXT-1".into(),
                sender: "Ana <ana@corp.com>".into(),
                ..Default::default()
            },
        )
        .expect("add_task");
        assert_eq!(added["added"], json!(true));
        assert_eq!(added["task"]["tag_label"], json!("Urgente"));

        let dup = add_task(
            &cfg_path,
            &AddTaskOpts {
                text: "Otro asunto".into(),
                notebook: "General".into(),
                external_id: "EXT-1".into(),
                ..Default::default()
            },
        )
        .expect("dup_task");
        assert_eq!(dup["added"], json!(false));
        assert_eq!(dup["reason"], json!("duplicate_external_id"));

        let listed = list_tasks(&cfg_path, Some("Trabajo"), "pending", "").expect("list");
        assert_eq!(listed["count"], json!(1));
        let tid = listed["tasks"][0]["id"].as_str().unwrap().to_string();

        let done = set_task_done(&cfg_path, &tid, true, None).expect("done");
        assert_eq!(done["updated"], json!(true));

        let clr = clear_completed(&cfg_path, Some("Trabajo")).expect("clear");
        assert_eq!(clr["cleared"], json!(1));

        fs::write(
            &inbox_path,
            json!([
                { "subject": "Correo nuevo", "importance": "high", "internetMessageId": "<M-9>" },
                { "subject": "Correo nuevo", "importance": "high", "internetMessageId": "<M-9>" }
            ])
            .to_string(),
        )
        .expect("write inbox");
        let ing = ingest_inbox(&cfg_path, &inbox_path, "Outlook").expect("ingest");
        assert_eq!(ing["ingested"], json!(1));
        assert_eq!(ing["duplicates"], json!(1));

        let _ = fs::remove_file(&cfg_path);
        let _ = fs::remove_file(&inbox_path);
    }
}
