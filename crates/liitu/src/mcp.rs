//! `liitu mcp`: MCP-palvelin (stdio, JSON-RPC 2.0), jonka kautta AI-työkalu
//! (esim. Claude Code) voi avata tiedostoja ja korostaa koodia editorissa.
//!
//! Editoriin itseensä ei tule AI-koodia: tämä on ohut silta, joka kääntää
//! MCP-työkalukutsut socket-protokollan pyynnöiksi. Toimii samoin hostilla ja
//! kontissa: kontissa pyyntö menee hostin editoriin, jos tiedosto on jo auki
//! siellä (devenvin liittämä socket), muuten kontin omaan editoriin.

use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use crate::client;
use crate::protocol::Request;

const PROTOCOL_VERSION: &str = "2025-06-18";

fn tools() -> Value {
    json!([
        {
            "name": "open_file",
            "description": "Open a file (or a folder) in the user's liitu text editor and bring it into view. Optionally jump to a line, or select a line range. Use absolute paths. Starts the editor if it is not running.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Absolute path to a file or directory."},
                    "line": {"type": "integer", "minimum": 1, "description": "1-based line to jump to."},
                    "end_line": {"type": "integer", "minimum": 1, "description": "If given with line, select lines line..=end_line."}
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "highlight",
            "description": "Highlight a range of lines in a file in the user's editor (opening it if needed) and scroll to it, optionally with a short note shown under the editor. Use this to point the user at code you are talking about. Highlights accumulate until cleared. Inside a dev container, goes to the user's host editor if the file is already open there, otherwise to the container's own editor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Absolute path to the file."},
                    "start_line": {"type": "integer", "minimum": 1},
                    "end_line": {"type": "integer", "minimum": 1, "description": "Inclusive."},
                    "note": {"type": "string", "maxLength": 2000, "description": "Short explanation shown to the user."}
                },
                "required": ["path", "start_line", "end_line"],
                "additionalProperties": false
            }
        },
        {
            "name": "clear_highlights",
            "description": "Remove highlights from one file, or from all open files if path is omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "additionalProperties": false
            }
        },
        {
            "name": "get_editor_state",
            "description": "Return what the user has open in the editor: open files (with unsaved-changes flags), the active file, cursor line and the current selection (text included). Useful when the user says 'this function' or 'the selected code'. Inside a dev container there can be two editors: the result then has host_editor (the user's own editor on the host) and container_editor, each with its own state; look for the selection in both.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }
    ])
}

fn call_tool(name: &str, args: &Value) -> Result<String, String> {
    let req: Request = {
        let mut obj = args.as_object().cloned().unwrap_or_default();
        let cmd = match name {
            "open_file" => "open",
            "highlight" => "highlight",
            "clear_highlights" => "clear_highlights",
            "get_editor_state" => "get_state",
            _ => return Err(crate::tr!("tuntematon työkalu: {name}", "unknown tool: {name}")),
        };
        obj.insert("cmd".into(), Value::String(cmd.into()));
        serde_json::from_value(Value::Object(obj)).map_err(|e| format!("virheelliset parametrit: {e}"))?
    };
    req.validate()?;
    let may_start = matches!(req, Request::Open { .. } | Request::Highlight { .. });
    let resp = client::Router::new().send(&req, may_start)?;
    if resp.ok {
        let result = resp.result.unwrap_or(Value::Null);
        Ok(serde_json::to_string_pretty(&result).unwrap_or_default())
    } else {
        Err(resp.error.unwrap_or_else(|| "tuntematon virhe".into()))
    }
}

fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    // Notifikaatioihin (ei id:tä) ei vastata.
    let id = id?;
    let result = match method {
        "initialize" => {
            let version = msg
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "liitu", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Controls the user's liitu text editor. Use highlight to show the user the code you are discussing; use get_editor_state to see what they have open or selected."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let (text, is_error) = match call_tool(name, &args) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("method not found: {method}")}
            }));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn run() -> ExitCode {
    let stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    for line in stdin.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(e) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": {"code": -32700, "message": format!("parse error: {e}")}
            })),
        };
        if let Some(r) = reply {
            if writeln!(stdout, "{r}").and_then(|_| stdout.flush()).is_err() {
                break;
            }
        }
    }
    ExitCode::SUCCESS
}
