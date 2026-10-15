//! A stand-in for the model sidecar, for tests: the same protocol on stdin and stdout, no
//! model. For each step it picks the first choice its item's text names (any case), else
//! `none`, else the first choice, with p = 0.9. With `FAKE_SIDECAR_LOG` set it appends every
//! request it receives to that file, so a test can read exactly what a model would be shown.

use std::io::{BufRead, Write};

fn main() {
    let log = std::env::var_os("FAKE_SIDECAR_LOG");
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(path) = &log {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "{line}");
            }
        }
        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let _ = writeln!(out, "{}", serde_json::json!({ "error": "bad request" }));
                std::process::exit(1);
            }
        };
        let reply = match req["op"].as_str() {
            Some("prefix") => serde_json::json!({ "ok": true, "tokens": 1 }),
            Some("item") => {
                let text = req["text"].as_str().unwrap_or("").to_lowercase();
                let answers: Vec<serde_json::Value> = req["steps"]
                    .as_array()
                    .map(|s| s.as_slice())
                    .unwrap_or(&[])
                    .iter()
                    .map(|step| {
                        let choices: Vec<&str> = step["choices"]
                            .as_array()
                            .map(|c| c.iter().filter_map(|x| x.as_str()).collect())
                            .unwrap_or_default();
                        let pick = choices
                            .iter()
                            .find(|c| **c != "none" && text.contains(&c.to_lowercase()))
                            .or_else(|| choices.iter().find(|c| **c == "none"))
                            .or_else(|| choices.first())
                            .copied()
                            .unwrap_or("");
                        serde_json::json!({ "choice": pick, "p": 0.9 })
                    })
                    .collect();
                serde_json::json!({ "id": req["id"], "answers": answers })
            }
            _ => serde_json::json!({ "error": "unknown op" }),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
}
