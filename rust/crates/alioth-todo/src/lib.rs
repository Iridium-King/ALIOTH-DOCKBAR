pub mod mcp {
    use alioth_core::todo_store::{self, AddTaskOpts};
    use serde_json::{json, Value};
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::path::Path;

    pub fn tools_schema() -> Value {
        json!([
            {
                "name": "todo_list_tasks",
                "description": "Lista las tareas del widget To-Do de Alioth Dockbar filtrando por cuaderno/pestaña, estado (pending, completed, all) o texto.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "notebook": {"type": "string", "description": "Nombre o ID del cuaderno (ej. General, Trabajo, Outlook). Vacío = todos."},
                        "status": {"type": "string", "enum": ["pending", "completed", "all"], "default": "pending"},
                        "query": {"type": "string", "description": "Filtro opcional de búsqueda por texto."}
                    }
                }
            },
            {
                "name": "todo_add_task",
                "description": "Añade una nueva tarea al widget To-Do con deduplicación automática, selector de cuaderno/pestaña y etiqueta de prioridad.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "description": "Descripción o título de la tarea."},
                        "notebook": {"type": "string", "description": "Cuaderno destino (ej. General, Trabajo, Outlook, Ideas).", "default": "General"},
                        "tag": {"type": "string", "description": "Prioridad opcional: urgente, importante, normal, enfoque, rapida."},
                        "external_id": {"type": "string", "description": "ID externo opcional (ej. internetMessageId de Outlook) para deduplicar."},
                        "sender": {"type": "string", "description": "Remitente opcional."},
                        "switch_active": {"type": "boolean", "default": false}
                    },
                    "required": ["text"]
                }
            },
            {
                "name": "todo_complete_task",
                "description": "Marca una tarea como completada (done=true) o pendiente (done=false) por su ID o coincidencia de texto.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "identifier": {"type": "string", "description": "ID de la tarea o fragmento de su texto."},
                        "done": {"type": "boolean", "default": true},
                        "notebook": {"type": "string"}
                    },
                    "required": ["identifier"]
                }
            },
            {
                "name": "todo_delete_task",
                "description": "Elimina una tarea del widget To-Do por su ID o texto exacto.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "identifier": {"type": "string"},
                        "notebook": {"type": "string"}
                    },
                    "required": ["identifier"]
                }
            },
            {
                "name": "todo_clear_completed",
                "description": "Limpia todas las tareas completadas de un cuaderno o de todos los cuadernos.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "notebook": {"type": "string"}
                    }
                }
            },
            {
                "name": "todo_list_notebooks",
                "description": "Lista todas las pestañas/cuadernos del widget To-Do con sus colores y conteo de tareas.",
                "inputSchema": {"type": "object", "properties": {}}
            },
            {
                "name": "todo_manage_notebook",
                "description": "Crea, renombra, cambia el color, activa o elimina un cuaderno/pestaña del widget To-Do.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["add", "switch", "rename", "color", "delete"]},
                        "name": {"type": "string", "description": "Nombre o ID del cuaderno."},
                        "new_name": {"type": "string"},
                        "color": {"type": "string", "description": "Color Hex (ej. #0ea5e9)."},
                        "switch_active": {"type": "boolean", "default": false}
                    },
                    "required": ["action", "name"]
                }
            },
            {
                "name": "todo_ingest_inbox",
                "description": "Importa y deduplica de inmediato los correos/tareas pendientes en todo_inbox.json (integración Power Automate + Outlook).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "notebook": {"type": "string", "default": "Outlook"}
                    }
                }
            }
        ])
    }

    fn call_tool(
        name: &str,
        args: &Value,
        config_path: &Path,
        inbox_path: &Path,
    ) -> Result<Value, String> {
        let nb_opt = args
            .get("notebook")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());

        match name {
            "todo_list_tasks" => {
                let status = args
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("pending");
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                todo_store::list_tasks(config_path, nb_opt, status, query)
            }
            "todo_add_task" => todo_store::add_task(
                config_path,
                &AddTaskOpts {
                    text: args
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    notebook: args
                        .get("notebook")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("General")
                        .to_string(),
                    tag: args
                        .get("tag")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    external_id: args
                        .get("external_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    sender: args
                        .get("sender")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    source: "mcp".into(),
                    deduplicate: true,
                    switch_active: args
                        .get("switch_active")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                },
            ),
            "todo_complete_task" => {
                let ident = args
                    .get("identifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let done = args.get("done").and_then(|v| v.as_bool()).unwrap_or(true);
                todo_store::set_task_done(config_path, ident, done, nb_opt)
            }
            "todo_delete_task" => {
                let ident = args
                    .get("identifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                todo_store::delete_task(config_path, ident, nb_opt)
            }
            "todo_clear_completed" => todo_store::clear_completed(config_path, nb_opt),
            "todo_list_notebooks" => todo_store::list_notebooks(config_path),
            "todo_manage_notebook" => {
                let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
                let name_arg = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let new_name = args.get("new_name").and_then(|v| v.as_str());
                let color = args.get("color").and_then(|v| v.as_str());
                let switch_active = args
                    .get("switch_active")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                todo_store::manage_notebook(
                    config_path,
                    action,
                    name_arg,
                    new_name,
                    color,
                    switch_active,
                )
            }
            "todo_ingest_inbox" => {
                let def_nb = nb_opt.unwrap_or("Outlook");
                todo_store::ingest_inbox(config_path, inbox_path, def_nb)
            }
            other => Err(format!("Herramienta desconocida: {other}")),
        }
    }

    pub fn handle_rpc_message(msg: &Value, config_path: &Path, inbox_path: &Path) -> Option<Value> {
        let id = msg.get("id").cloned()?;
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        let result = match method {
            "initialize" => {
                let proto = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05");
                json!({
                    "protocolVersion": proto,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "alioth-todo-mcp",
                        "version": "1.0.0"
                    }
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools_schema() }),
            "tools/call" => {
                let t_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let t_args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match call_tool(t_name, &t_args, config_path, inbox_path) {
                    Ok(out) => {
                        let txt =
                            serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into());
                        json!({
                            "content": [{ "type": "text", "text": txt }],
                            "isError": false
                        })
                    }
                    Err(e) => json!({
                        "content": [{ "type": "text", "text": format!("Error: {e}") }],
                        "isError": true
                    }),
                }
            }
            "resources/list" => json!({
                "resources": [
                    {
                        "uri": "todo://notebooks",
                        "name": "Cuadernos To-Do (Alioth Dockbar)",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "todo://tasks/pending",
                        "name": "Tareas Pendientes (Alioth Dockbar)",
                        "mimeType": "application/json"
                    }
                ]
            }),
            "resources/read" => {
                let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                let payload = if uri == "todo://notebooks" {
                    todo_store::list_notebooks(config_path)
                } else {
                    todo_store::list_tasks(config_path, None, "pending", "")
                };
                match payload {
                    Ok(val) => {
                        let txt =
                            serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into());
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": "application/json",
                                "text": txt
                            }]
                        })
                    }
                    Err(e) => {
                        return Some(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32603, "message": e }
                        }));
                    }
                }
            }
            other => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("Method not found: {other}") }
                }));
            }
        };

        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }))
    }

    pub fn serve_stdio(config_path: &Path, inbox_path: &Path) {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut reader = BufReader::new(stdin.lock());
        let mut writer = stdout.lock();

        loop {
            let mut line = String::new();
            let Ok(n) = reader.read_line(&mut line) else {
                break;
            };
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let mut use_framed = false;
            let body_str: String = if let Some((_, rest)) = trimmed.split_once(':') {
                if trimmed.to_ascii_lowercase().starts_with("content-length:") {
                    use_framed = true;
                    let Ok(len) = rest.trim().parse::<usize>() else {
                        continue;
                    };
                    loop {
                        let mut hdr = String::new();
                        let Ok(hn) = reader.read_line(&mut hdr) else {
                            break;
                        };
                        if hn == 0 || hdr == "\r\n" || hdr == "\n" {
                            break;
                        }
                    }
                    let mut buf = vec![0u8; len];
                    if reader.read_exact(&mut buf).is_err() {
                        break;
                    }
                    String::from_utf8_lossy(&buf).to_string()
                } else {
                    trimmed.to_string()
                }
            } else {
                trimmed.to_string()
            };

            let Ok(msg) = serde_json::from_str::<Value>(&body_str) else {
                continue;
            };
            if let Some(resp) = handle_rpc_message(&msg, config_path, inbox_path) {
                let encoded = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into());
                if use_framed {
                    let hdr = format!("Content-Length: {}\r\n\r\n", encoded.len());
                    if writer.write_all(hdr.as_bytes()).is_err() {
                        break;
                    }
                }
                if writer.write_all(encoded.as_bytes()).is_err()
                    || (!use_framed && writer.write_all(b"\n").is_err())
                {
                    break;
                }
                let _ = writer.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mcp::handle_rpc_message;
    use serde_json::{json, Value};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_file(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("alioth_mcp_test_{tag}_{nanos}.json"))
    }

    #[test]
    fn mcp_rpc_initialize_tools_and_crud() {
        let cfg = tmp_file("cfg");
        let inbox = tmp_file("inbox");
        fs::write(&cfg, "{}").expect("write cfg");

        let init = handle_rpc_message(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            &cfg,
            &inbox,
        )
        .expect("init");
        assert_eq!(
            init["result"]["serverInfo"]["name"],
            json!("alioth-todo-mcp")
        );

        let list = handle_rpc_message(
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
            &cfg,
            &inbox,
        )
        .expect("tools/list");
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 8);

        let add = handle_rpc_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "todo_add_task",
                    "arguments": { "text": "Probar MCP Rust", "notebook": "Trabajo", "tag": "alta" }
                }
            }),
            &cfg,
            &inbox,
        )
        .expect("add");
        assert_eq!(add["result"]["isError"], json!(false));

        let read_res = handle_rpc_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "resources/read",
                "params": { "uri": "todo://tasks/pending" }
            }),
            &cfg,
            &inbox,
        )
        .expect("resources/read");
        let text = read_res["result"]["contents"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["count"], json!(1));

        let _ = fs::remove_file(&cfg);
        let _ = fs::remove_file(&inbox);
    }
}
