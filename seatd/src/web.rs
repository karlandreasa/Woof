//! Webbgränssnittet: platser, enheter, språk/tangentbord och Moonlight-appar.
//! Enkel HTTP (inget exponeras mot internet; nå det via LAN eller Tailscale)
//! med inloggning: användare "woof", lösenordet i /var/lib/woof/web-password.

use crate::config::{DesktopConfig, SeatConfig};
use crate::daemon::{Shared, WebCommand};
use anyhow::{Context, Result};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::{Arc, Mutex};

const INDEX_HTML: &str = include_str!("../web/index.html");

pub fn password(path: &str) -> Result<String> {
    if let Ok(p) = std::fs::read_to_string(path) {
        let p = p.trim().to_string();
        if !p.is_empty() {
            return Ok(p);
        }
    }
    let mut bytes = [0u8; 12];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let p: String = bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect();
    if let Some(dir) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(dir).ok();
    }
    std::fs::write(path, format!("{p}\n"))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    log::info!("nytt lösenord för webbgränssnittet sparat i {path}");
    Ok(p)
}

pub fn spawn(shared: Arc<Mutex<Shared>>) -> Result<()> {
    let (listen, pw_file) = {
        let s = shared.lock().unwrap();
        (s.cfg.web.listen.clone(), s.cfg.web.password_file.clone())
    };
    if listen.is_empty() {
        log::info!("webbgränssnittet är avstängt");
        return Ok(());
    }
    let pw = password(&pw_file)?;
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("woof:{pw}"))
    );
    let server = tiny_http::Server::http(&listen)
        .map_err(|e| anyhow::anyhow!("kan inte lyssna på {listen}: {e}"))?;
    log::info!("webbgränssnittet: http://{listen}/ (användare woof)");

    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let authorized = req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str() == expected);
            if !authorized {
                let resp = tiny_http::Response::from_string("Inloggning krävs")
                    .with_status_code(401)
                    .with_header(header(
                        "WWW-Authenticate",
                        "Basic realm=\"Woof\", charset=\"UTF-8\"",
                    ));
                let _ = req.respond(resp);
                continue;
            }
            let mut body = String::new();
            let _ = req.as_reader().take(1 << 20).read_to_string(&mut body);
            let method = req.method().as_str().to_string();
            let url = req.url().to_string();
            let result = handle(&shared, &method, &url, &body);
            let resp = match result {
                Ok(Reply::Html(h)) => tiny_http::Response::from_string(h)
                    .with_header(header("Content-Type", "text/html; charset=utf-8")),
                Ok(Reply::Json(v)) => tiny_http::Response::from_string(v.to_string())
                    .with_header(header("Content-Type", "application/json")),
                Err(e) => tiny_http::Response::from_string(
                    json!({ "error": format!("{e:#}") }).to_string(),
                )
                .with_status_code(400)
                .with_header(header("Content-Type", "application/json")),
            };
            let _ = req.respond(resp);
        }
    });
    Ok(())
}

fn header(k: &str, v: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("giltigt huvud")
}

enum Reply {
    Html(String),
    Json(Value),
}

#[derive(Deserialize)]
struct AssignRequest {
    path: String,
    /// Plats att koppla enheten till, eller tom sträng för "ingen egen regel".
    seat: String,
    /// "device" (följer enheten) eller "port" (USB-porten, bara den här datorn).
    #[serde(default = "default_rule_kind")]
    rule: String,
}

fn default_rule_kind() -> String {
    "device".into()
}

#[derive(Deserialize)]
struct NameRequest {
    name: String,
}

fn ok() -> Result<Reply> {
    Ok(Reply::Json(json!({ "ok": true })))
}

fn handle(shared: &Arc<Mutex<Shared>>, method: &str, url: &str, body: &str) -> Result<Reply> {
    let path = url.split('?').next().unwrap_or("");
    let mut s = shared.lock().unwrap();
    match (method, path) {
        ("GET", "/") => Ok(Reply::Html(INDEX_HTML.to_string())),
        ("GET", "/api/state") => {
            let mut v = s.view.clone();
            v["config_seats"] = json!(s.cfg.seats);
            Ok(Reply::Json(v))
        }
        ("POST", "/api/seats") => {
            let seats: Vec<SeatConfig> = serde_json::from_str(body).context("ogiltiga platser")?;
            s.update_cfg(|c| {
                c.seats = seats;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/desktop") => {
            let d: DesktopConfig = serde_json::from_str(body).context("ogiltiga inställningar")?;
            s.update_cfg(|c| {
                c.desktop = d;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/device/assign") => {
            let a: AssignRequest = serde_json::from_str(body)?;
            let dev = s.view["devices"]
                .as_array()
                .and_then(|d| d.iter().find(|d| d["path"] == a.path.as_str()).cloned())
                .context("okänd enhet")?;
            let device_rule = dev["device_rule"].as_str().unwrap_or("").to_string();
            let port_rule = dev["port_rule"].as_str().map(str::to_string);
            let rule = match a.rule.as_str() {
                "port" => port_rule
                    .clone()
                    .context("enheten sitter inte i någon USB-port som går att peka ut")?,
                _ => device_rule.clone(),
            };
            s.update_cfg(|c| {
                // Ta bort tidigare regler som pekar ut just den här enheten.
                for seat in &mut c.seats {
                    seat.devices
                        .retain(|r| *r != device_rule && Some(r) != port_rule.as_ref());
                }
                if !a.seat.is_empty() {
                    let seat = c
                        .seats
                        .iter_mut()
                        .find(|x| x.name == a.seat)
                        .context("okänd plats")?;
                    seat.devices.push(rule);
                }
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/seat/restart") => {
            let n: NameRequest = serde_json::from_str(body)?;
            s.commands.push(WebCommand::RestartSeat(n.name));
            ok()
        }
        ("POST", "/api/wolf/restart") => {
            s.commands.push(WebCommand::RestartWolf);
            ok()
        }
        ("POST", "/api/apps/delete") => {
            let n: NameRequest = serde_json::from_str(body)?;
            s.commands.push(WebCommand::DeleteApp(n.name));
            ok()
        }
        ("POST", "/api/apps/add") => {
            let n: NameRequest = serde_json::from_str(body)?;
            s.commands.push(WebCommand::AddApp(n.name));
            ok()
        }
        _ => anyhow::bail!("okänd adress {method} {path}"),
    }
}
