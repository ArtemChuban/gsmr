use serde_json::{Map, Value, json};

use crate::error::Error;

/// Result of a successful command: a JSON object and its human rendering.
pub struct Out {
    pub json: Value,
    pub text: String,
    pub exit: i32,
}

impl Out {
    pub fn new(fields: Value, text: String) -> Out {
        let mut obj = Map::new();
        obj.insert("ok".into(), Value::Bool(true));
        if let Value::Object(m) = fields {
            obj.extend(m);
        }
        Out {
            json: Value::Object(obj),
            text,
            exit: 0,
        }
    }
}

/// Prints the result and returns the process exit code.
pub fn render(json_mode: bool, res: Result<Out, Error>) -> i32 {
    match res {
        Ok(out) => {
            if json_mode {
                println!("{}", out.json);
            } else if !out.text.is_empty() {
                println!("{}", out.text.trim_end());
            }
            out.exit
        }
        Err(e) => {
            if json_mode {
                let mut err = json!({ "code": e.code(), "message": e.to_string() });
                if let Some(h) = e.hint() {
                    err["hint"] = Value::String(h);
                }
                println!("{}", json!({ "ok": false, "error": err }));
            } else {
                eprintln!("error: {e}");
                if let Some(h) = e.hint() {
                    eprintln!("hint: {h}");
                }
            }
            1
        }
    }
}
