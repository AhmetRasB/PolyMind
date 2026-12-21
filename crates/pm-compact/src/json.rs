//! JSON tool outputs: lossless minify, then (full mode) structural elision of big arrays and
//! long strings. The result stays valid JSON; elided runs become a single marker string.

use serde_json::Value;

use crate::tokens::estimate_tokens;

/// Parse check used by the detector.
pub(crate) fn parse(s: &str) -> Option<Value> {
    let t = s.trim_start();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    serde_json::from_str::<Value>(s).ok()
}

/// Remove insignificant whitespace without touching string contents or key order.
pub(crate) fn minify_lossless(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut esc = false;
    for c in s.chars() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

fn looks_important(v: &Value) -> bool {
    let s = v.to_string().to_lowercase();
    ["error", "exception", "failed", "failure", "fatal", "panic", "denied", "timeout", "critical"].iter().any(|k| s.contains(k))
}

fn shrink(v: &Value, head: usize, tail: usize, max_str: usize) -> Value {
    match v {
        Value::String(s) if s.chars().count() > max_str => {
            let cut: String = s.chars().take(max_str).collect();
            Value::String(format!("{cut}…(+{} chars)", s.chars().count() - max_str))
        }
        Value::Array(a) => {
            if a.len() <= head + tail + 2 {
                return Value::Array(a.iter().map(|x| shrink(x, head, tail, max_str)).collect());
            }
            let mut idx: Vec<usize> = (0..head).collect();
            idx.extend(a.len() - tail..a.len());
            // keep a few items that carry errors even if they sit in the middle
            let mut extra = 0;
            for (i, x) in a.iter().enumerate().take(a.len() - tail).skip(head) {
                if extra < 5 && looks_important(x) {
                    idx.push(i);
                    extra += 1;
                }
            }
            idx.sort_unstable();
            idx.dedup();
            let mut out = Vec::new();
            let mut prev: Option<usize> = None;
            for i in idx {
                let gap = i - prev.map(|p| p + 1).unwrap_or(0);
                if gap > 0 {
                    out.push(Value::String(format!("… {gap} items elided …")));
                }
                out.push(shrink(&a[i], head, tail, max_str));
                prev = Some(i);
            }
            let after = a.len() - prev.map(|p| p + 1).unwrap_or(0);
            if after > 0 {
                out.push(Value::String(format!("… {after} items elided …")));
            }
            Value::Array(out)
        }
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), shrink(x, head, tail, max_str))).collect()),
        other => other.clone(),
    }
}

/// Compact a JSON document to roughly `max_tokens` (full) or just minify it (lite).
pub(crate) fn compact(original: &str, v: &Value, full: bool, max_tokens: u64) -> String {
    let lossless = minify_lossless(original);
    if !full || estimate_tokens(&lossless) <= max_tokens {
        return lossless;
    }
    let mut best = lossless;
    for (h, t, s) in [(3, 1, 240), (2, 1, 120), (1, 1, 60), (1, 0, 32)] {
        let shrunk = shrink(v, h, t, s).to_string();
        best = shrunk;
        if estimate_tokens(&best) <= max_tokens {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minify_keeps_strings_and_order() {
        let src = "{\n  \"z\": \"a  b\\\" c\",\n  \"a\": [1, 2,\n 3]\n}";
        assert_eq!(minify_lossless(src), r#"{"z":"a  b\" c","a":[1,2,3]}"#);
        assert_eq!(serde_json::from_str::<Value>(src).unwrap(), serde_json::from_str::<Value>(&minify_lossless(src)).unwrap());
    }

    #[test]
    fn shrink_elides_arrays_and_keeps_errors() {
        let mut items: Vec<Value> = (0..300).map(|i| serde_json::json!({"id": i, "name": format!("user{i}"), "status": "ok"})).collect();
        items[150] = serde_json::json!({"id": 150, "status": "error", "message": "disk failure"});
        let doc = Value::Array(items);
        let pretty = serde_json::to_string_pretty(&doc).unwrap();
        let out = compact(&pretty, &doc, true, 300);
        assert!(serde_json::from_str::<Value>(&out).is_ok());
        assert!(out.contains("disk failure") && out.contains("items elided"));
        assert!(estimate_tokens(&out) < estimate_tokens(&pretty) / 5);
    }
}
