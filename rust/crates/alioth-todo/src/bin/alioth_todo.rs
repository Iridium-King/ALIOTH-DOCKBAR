use alioth_core::todo_store::{self, AddTaskOpts};
use serde_json::Value;
use std::path::PathBuf;
use std::process;

fn print_usage() {
    println!(
        "Alioth Dockbar To-Do CLI (Rust)
Uso:
  alioth-todo [--config <ruta>] <subcomando> [opciones]

Subcomandos:
  list         [--notebook|-n <nb>] [--status|-s pending|completed|all] [--query|-q <texto>] [--json]
  add <texto>  [--notebook|-n <nb>] [--tag|-t <prio>] [--ext-id <id>] [--from <rem>] [--no-dedup] [--switch] [--json]
  done <id|txt>    [--notebook|-n <nb>] [--json]
  undone <id|txt>  [--notebook|-n <nb>] [--json]
  delete <id|txt>  [--notebook|-n <nb>] [--json]
  clear-done       [--notebook|-n <nb>] [--json]
  notebooks        [--json]
  notebook-add <nombre> [--color <hex>] [--switch] [--json]
  ingest           [--file|-f <ruta>] [--notebook|-n <nb>] [--json]"
    );
}

fn print_output(data: &Value, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(data).unwrap_or_else(|_| "{}".into())
        );
        return;
    }
    if let Some(nbs) = data.get("notebooks").and_then(|v| v.as_array()) {
        for nb in nbs {
            let mark = if nb.get("active").and_then(|v| v.as_bool()).unwrap_or(false) {
                "*"
            } else {
                " "
            };
            let name = nb.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let color = nb.get("color").and_then(|v| v.as_str()).unwrap_or("");
            let p = nb
                .get("pending_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let c = nb
                .get("completed_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            println!("{mark} [{name}] ({color}) — {p} pendientes, {c} completadas");
        }
        return;
    }
    if let Some(tasks) = data.get("tasks").and_then(|v| v.as_array()) {
        if tasks.is_empty() {
            println!("Sin tareas que coincidan.");
            return;
        }
        for t in tasks {
            let chk = if t.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
                "✓"
            } else {
                "☐"
            };
            let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let tag = t
                .get("tag_label")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| format!(" [{s}]"))
                .unwrap_or_default();
            let nb = t
                .get("notebook_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| format!(" ({s})"))
                .unwrap_or_default();
            println!("{chk} {id} | {text}{tag}{nb}");
        }
        return;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(data).unwrap_or_else(|_| "{}".into())
    );
}

fn next_val(args: &[String], i: &mut usize, flag: &str) -> String {
    if *i + 1 >= args.len() {
        eprintln!("Falta valor para {flag}");
        process::exit(2);
    }
    *i += 1;
    args[*i].clone()
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.is_empty() {
        print_usage();
        process::exit(2);
    }

    let mut config_override: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--config" => {
                config_override = Some(PathBuf::from(next_val(&raw_args, &mut i, "--config")))
            }
            "-h" | "--help" => {
                print_usage();
                return;
            }
            _ => rest.push(raw_args[i].clone()),
        }
        i += 1;
    }

    if rest.is_empty() {
        print_usage();
        process::exit(2);
    }

    let cfg_path = config_override.unwrap_or_else(todo_store::default_config_path);
    let cmd = rest[0].as_str();
    let sub = &rest[1..];

    let mut notebook = String::new();
    let mut status = "pending".to_string();
    let mut query = String::new();
    let mut tag = String::new();
    let mut ext_id = String::new();
    let mut sender = String::new();
    let mut no_dedup = false;
    let mut switch_active = false;
    let mut color = "#3b82f6".to_string();
    let mut inbox_file = todo_store::default_inbox_path();
    let mut as_json = false;
    let mut positionals: Vec<String> = Vec::new();

    let mut j = 0;
    while j < sub.len() {
        match sub[j].as_str() {
            "--notebook" | "-n" => notebook = next_val(sub, &mut j, "--notebook"),
            "--status" | "-s" => status = next_val(sub, &mut j, "--status"),
            "--query" | "-q" => query = next_val(sub, &mut j, "--query"),
            "--tag" | "-t" => tag = next_val(sub, &mut j, "--tag"),
            "--ext-id" => ext_id = next_val(sub, &mut j, "--ext-id"),
            "--from" => sender = next_val(sub, &mut j, "--from"),
            "--color" => color = next_val(sub, &mut j, "--color"),
            "--file" | "-f" => inbox_file = PathBuf::from(next_val(sub, &mut j, "--file")),
            "--no-dedup" => no_dedup = true,
            "--switch" => switch_active = true,
            "--json" => as_json = true,
            s if s.starts_with('-') => {
                eprintln!("Opción desconocida: {s}");
                process::exit(2);
            }
            pos => positionals.push(pos.to_string()),
        }
        j += 1;
    }

    let nb_opt = (!notebook.trim().is_empty()).then_some(notebook.as_str());
    let need_pos = |idx: usize, label: &str| -> String {
        if let Some(v) = positionals.get(idx) {
            v.clone()
        } else {
            eprintln!("Falta argumento requerido: {label}");
            process::exit(2);
        }
    };

    let res = match cmd {
        "list" => todo_store::list_tasks(&cfg_path, nb_opt, &status, &query),
        "add" => {
            let text = need_pos(0, "<texto>");
            let nb_target = if notebook.trim().is_empty() {
                "General".to_string()
            } else {
                notebook.clone()
            };
            todo_store::add_task(
                &cfg_path,
                &AddTaskOpts {
                    text,
                    notebook: nb_target,
                    tag,
                    external_id: ext_id,
                    sender,
                    source: "cli".into(),
                    deduplicate: !no_dedup,
                    switch_active,
                },
            )
        }
        "done" => {
            todo_store::set_task_done(&cfg_path, &need_pos(0, "<identificador>"), true, nb_opt)
        }
        "undone" => {
            todo_store::set_task_done(&cfg_path, &need_pos(0, "<identificador>"), false, nb_opt)
        }
        "delete" => todo_store::delete_task(&cfg_path, &need_pos(0, "<identificador>"), nb_opt),
        "clear-done" => todo_store::clear_completed(&cfg_path, nb_opt),
        "notebooks" => todo_store::list_notebooks(&cfg_path),
        "notebook-add" => todo_store::manage_notebook(
            &cfg_path,
            "add",
            &need_pos(0, "<nombre>"),
            None,
            Some(&color),
            switch_active,
        ),
        "ingest" => {
            let nb_target = if notebook.trim().is_empty() {
                "Outlook"
            } else {
                notebook.as_str()
            };
            todo_store::ingest_inbox(&cfg_path, &inbox_file, nb_target)
        }
        other => {
            eprintln!("Subcomando desconocido: {other}");
            print_usage();
            process::exit(2);
        }
    };

    match res {
        Ok(val) => print_output(&val, as_json),
        Err(e) => {
            eprintln!("Error: {e}");
            process::exit(1);
        }
    }
}
