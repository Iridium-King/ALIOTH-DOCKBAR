use alioth_core::todo_store;
use alioth_todo::mcp;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg_path: Option<PathBuf> = None;
    let mut inbox_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" if i + 1 < args.len() => {
                i += 1;
                cfg_path = Some(PathBuf::from(&args[i]));
            }
            "--inbox" if i + 1 < args.len() => {
                i += 1;
                inbox_path = Some(PathBuf::from(&args[i]));
            }
            _ => {}
        }
        i += 1;
    }

    let cfg = cfg_path.unwrap_or_else(todo_store::default_config_path);
    let inbox = inbox_path.unwrap_or_else(todo_store::default_inbox_path);
    mcp::serve_stdio(&cfg, &inbox);
}
