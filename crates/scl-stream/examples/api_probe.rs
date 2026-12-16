//! Print the shape of SoundCloud API v2 endpoints (for discovery work).
//!
//! `cargo run -p scl-stream --example api_probe -- <endpoint> [key=value…]`
//! e.g. `mixed-selections`, `charts kind=top genre=soundcloud:genres:all-music`,
//! `tracks/123/related limit=10`.

use scl_stream::SoundCloudClient;

fn summarize(v: &serde_json::Value, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    match v {
        serde_json::Value::Object(m) => {
            if let Some(kind) = m.get("kind").and_then(|k| k.as_str()) {
                let name = ["title", "username", "urn", "id"].iter().find_map(|k| m.get(*k)).map(|x| x.to_string()).unwrap_or_default();
                out.push_str(&format!("{pad}<{kind}> {name}\n"));
                if depth > 3 || kind == "track" || kind == "user" {
                    return;
                }
            }
            for (k, x) in m {
                if x.is_object() || x.is_array() {
                    out.push_str(&format!("{pad}{k}:\n"));
                    summarize(x, depth + 1, out);
                } else if depth < 3 {
                    let s = x.to_string();
                    out.push_str(&format!("{pad}{k} = {}\n", &s[..s.len().min(90)]));
                }
            }
        }
        serde_json::Value::Array(a) => {
            out.push_str(&format!("{pad}[{} items]\n", a.len()));
            for x in a.iter().take(4) {
                summarize(x, depth + 1, out);
            }
        }
        _ => {}
    }
}

#[tokio::main]
async fn main() -> scl_stream::Result<()> {
    let mut args = std::env::args().skip(1);
    let endpoint = args.next().unwrap_or_else(|| "mixed-selections".into());
    let params: Vec<(String, String)> = args.filter_map(|a| a.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned()))).collect();
    let params: Vec<(&str, String)> = params.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let c = SoundCloudClient::new()?;
    match c.get_value(&endpoint, &params).await {
        Ok(v) if std::env::var_os("RAW").is_some() => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
        Ok(v) => {
            let mut out = String::new();
            summarize(&v, 0, &mut out);
            println!("{}", out.lines().take(80).collect::<Vec<_>>().join("\n"));
        }
        Err(e) => println!("{endpoint}: {e}"),
    }
    Ok(())
}
