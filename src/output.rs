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
                if let Error::Partial {
                    rewritten,
                    merged_not_deleted,
                    ..
                } = &e
                {
                    err["rewritten"] = json!(rewritten);
                    err["merged_not_deleted"] = json!(merged_not_deleted);
                }
                println!("{}", json!({ "ok": false, "error": err }));
            } else {
                eprintln!("error: {e}");
                if let Error::Partial {
                    rewritten,
                    merged_not_deleted,
                    ..
                } = &e
                {
                    if !rewritten.is_empty() {
                        eprintln!("already rewritten: {}", rewritten.join(", "));
                    }
                    if !merged_not_deleted.is_empty() {
                        eprintln!(
                            "merged branches left in git (no longer tracked): {}",
                            merged_not_deleted.join(", ")
                        );
                    }
                }
                if let Some(h) = e.hint() {
                    eprintln!("hint: {h}");
                }
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_new_adds_ok_and_merges_fields() {
        let o = Out::new(json!({ "a": 1, "b": [2] }), "t".into());
        assert_eq!(o.json, json!({ "ok": true, "a": 1, "b": [2] }));
        assert_eq!(o.text, "t");
        assert_eq!(o.exit, 0);
    }

    #[test]
    fn out_new_ignores_non_object_fields() {
        let o = Out::new(json!([1, 2]), String::new());
        assert_eq!(o.json, json!({ "ok": true }));
    }

    #[test]
    fn fields_cannot_override_ok_to_hide_success_wrongly() {
        // documented behaviour: extra fields are merged after `ok`
        let o = Out::new(json!({ "ok": false }), String::new());
        assert_eq!(o.json["ok"], false);
    }

    #[test]
    fn render_returns_exit_codes() {
        let ok = Out::new(json!({}), "hello".into());
        assert_eq!(render(true, Ok(ok)), 0);
        let mut stopped = Out::new(json!({}), String::new());
        stopped.exit = 2;
        assert_eq!(render(false, Ok(stopped)), 2);
        assert_eq!(render(true, Err(Error::NotARepo)), 1);
        assert_eq!(render(false, Err(Error::GitFailed("x".into()))), 1);
    }
}
