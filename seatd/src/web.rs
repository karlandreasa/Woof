//! Webbgränssnittet: platser, enheter, Moonlight, språk, ström, uppdateringar och lagring.
//! Enkel HTTP, tänkt att nås via LAN eller Tailscale (inte direkt från internet).
//! Inloggning: standard "admin" / "JesusRules!", ändras i webbgränssnittet.

use crate::config::{
    ClientConfig, DesktopConfig, LoginKind, PowerConfig, SeatConfig, StorageConfig, UpdateConfig,
    UserConfig,
};
use crate::daemon::{Shared, WebCommand};
use anyhow::{Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::{Arc, Mutex};

const INDEX_HTML: &str = include_str!("../web/index.html");
pub const DEFAULT_USER: &str = "admin";
pub const DEFAULT_PASSWORD: &str = "JesusRules!";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Auth {
    user: String,
    salt: String,
    hash: String,
}

fn hash(salt: &str, password: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(b":");
    h.update(password.as_bytes());
    crate::packets::to_hex(&h.finalize())
}

fn random_salt() -> String {
    let mut b = [0u8; 12];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    crate::packets::to_hex(&b)
}

impl Auth {
    fn new(user: &str, password: &str) -> Self {
        let salt = random_salt();
        Self {
            user: user.into(),
            hash: hash(&salt, password),
            salt,
        }
    }

    fn load(path: &str) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| Self::new(DEFAULT_USER, DEFAULT_PASSWORD))
    }

    fn save(&self, path: &str) -> Result<()> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    fn check(&self, user: &str, password: &str) -> bool {
        user == self.user && hash(&self.salt, password) == self.hash
    }

    fn is_default(&self) -> bool {
        self.check(DEFAULT_USER, DEFAULT_PASSWORD)
    }
}

/// Användare och lösenord ur ett "Authorization: Basic ..."-huvud.
fn basic_credentials(value: &str) -> Option<(String, String)> {
    let b64 = value.strip_prefix("Basic ")?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let text = String::from_utf8(raw).ok()?;
    let (u, p) = text.split_once(':')?;
    Some((u.to_string(), p.to_string()))
}

pub fn spawn(shared: Arc<Mutex<Shared>>) -> Result<()> {
    let (listen, auth_file) = {
        let s = shared.lock().unwrap();
        (s.cfg.web.listen.clone(), s.cfg.web.auth_file.clone())
    };
    if listen.is_empty() {
        log::info!("webbgränssnittet är avstängt");
        return Ok(());
    }
    let auth = Arc::new(Mutex::new(Auth::load(&auth_file)));
    let server = tiny_http::Server::http(&listen)
        .map_err(|e| anyhow::anyhow!("kan inte lyssna på {listen}: {e}"))?;
    log::info!("webbgränssnittet: http://{listen}/");

    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let creds = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .and_then(|h| basic_credentials(h.value.as_str()));
            let authorized = creds
                .as_ref()
                .is_some_and(|(u, p)| auth.lock().unwrap().check(u, p));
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
            let result = handle(&shared, &auth, &auth_file, &method, &url, &body);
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
struct SshRequest {
    enabled: bool,
    keys: String,
}

/// Skapar (utan id) eller ändrar en användare.
#[derive(Deserialize)]
struct UserRequest {
    #[serde(default)]
    id: String,
    name: String,
    #[serde(default)]
    app: String,
    login: LoginKind,
    /// Ny kod eller nytt lösenord. Tomt = behåll.
    #[serde(default)]
    code: String,
}

#[derive(Deserialize)]
struct UserDeleteRequest {
    id: String,
    /// Namnet, som bekräftelse.
    name: String,
}

#[derive(Deserialize)]
struct IdRequest {
    id: String,
}

#[derive(Deserialize)]
struct NameRequest {
    name: String,
}

#[derive(Deserialize)]
struct LocalRequest {
    name: String,
    on: bool,
}

#[derive(Deserialize)]
struct PairRequest {
    secret: String,
    pin: String,
}

#[derive(Deserialize)]
struct AuthRequest {
    current: String,
    user: String,
    password: String,
}

/// Användarna som de visas i gränssnittet (utan hash).
fn users(s: &Shared) -> Value {
    let seats = s.view["seats"].as_array();
    s.cfg
        .users
        .iter()
        .map(|u| {
            let seat = s.cfg.seats.iter().find(|x| x.user() == u.id);
            let running = seats.is_some_and(|a| {
                a.iter()
                    .any(|x| x["user"] == u.id.as_str() && x["running"] == json!(true))
            });
            json!({
                "id": u.id, "name": u.name, "app": u.app, "login": u.login,
                "seat": seat.map(|x| &x.name), "running": running, "size": s.sizes.get(&u.id),
            })
        })
        .collect()
}

/// Räknar en hemmapps storlek i bakgrunden (kan ta en stund med många spel).
fn measure(shared: &Arc<Mutex<Shared>>, s: &mut Shared, id: &str) -> Result<()> {
    anyhow::ensure!(s.cfg.user(id).is_some(), "okänd användare");
    if s.sizes.get(id) == Some(&None) {
        return Ok(());
    }
    s.sizes.insert(id.into(), None);
    let home = s.cfg.homes().join(crate::wolf::seat_folder(id));
    let (shared, id) = (shared.clone(), id.to_string());
    std::thread::spawn(move || {
        let bytes = std::process::Command::new("du")
            .arg("-sxk")
            .arg(&home)
            .output()
            .ok()
            .and_then(|o| {
                let text = String::from_utf8_lossy(&o.stdout).to_string();
                let kb: u64 = text.split_whitespace().next()?.parse().ok()?;
                Some(kb * 1024)
            })
            .unwrap_or(0);
        shared.lock().unwrap().sizes.insert(id, Some(bytes));
    });
    Ok(())
}

fn ok() -> Result<Reply> {
    Ok(Reply::Json(json!({ "ok": true })))
}

fn handle(
    shared: &Arc<Mutex<Shared>>,
    auth: &Arc<Mutex<Auth>>,
    auth_file: &str,
    method: &str,
    url: &str,
    body: &str,
) -> Result<Reply> {
    let path = url.split('?').next().unwrap_or("");
    let mut s = shared.lock().unwrap();
    let cmd = |s: &mut Shared, c: WebCommand| {
        s.commands.push(c);
        ok()
    };
    match (method, path) {
        ("GET", "/") => Ok(Reply::Html(INDEX_HTML.to_string())),
        ("GET", "/api/state") => {
            let mut v = s.view.clone();
            v["config_seats"] = json!(s.cfg.seats);
            v["users"] = users(&s);
            let a = auth.lock().unwrap();
            v["auth_user"] = json!(a.user);
            v["default_password"] = json!(a.is_default());
            Ok(Reply::Json(v))
        }
        ("POST", "/api/seats") => {
            let mut seats: Vec<SeatConfig> =
                serde_json::from_str(body).context("ogiltiga platser")?;
            for seat in &mut seats {
                // Hör till användaren numera (kan komma från en gammal sida i webbläsaren).
                seat.app = None;
                seat.pin.clear();
            }
            s.update_cfg(|c| {
                c.seats = seats;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/user/save") => {
            let r: UserRequest = serde_json::from_str(body).context("ogiltig användare")?;
            s.update_cfg(|c| {
                let id = if r.id.is_empty() {
                    let id = c.free_user_id(&r.name);
                    c.users.push(UserConfig {
                        id: id.clone(),
                        ..Default::default()
                    });
                    id
                } else {
                    r.id.clone()
                };
                let u = c
                    .users
                    .iter_mut()
                    .find(|u| u.id == id)
                    .context("okänd användare")?;
                u.name = r.name.trim().into();
                u.app = r.app.clone();
                u.set_login(r.login, &r.code)
            })?;
            ok()
        }
        ("POST", "/api/user/size") => {
            let r: IdRequest = serde_json::from_str(body)?;
            measure(shared, &mut s, &r.id)?;
            ok()
        }
        ("POST", "/api/user/delete") => {
            let r: UserDeleteRequest = serde_json::from_str(body)?;
            s.update_cfg(|c| {
                let u = c.user(&r.id).context("okänd användare")?;
                anyhow::ensure!(u.name == r.name.trim(), "namnet stämmer inte");
                if let Some(seat) = c.seats.iter().find(|x| x.user() == r.id) {
                    anyhow::bail!(
                        "användaren används på {}. Välj en annan där först",
                        seat.name
                    );
                }
                anyhow::ensure!(c.users.len() > 1, "det måste finnas minst en användare");
                c.users.retain(|u| u.id != r.id);
                for client in c.clients.iter_mut().filter(|x| x.user == r.id) {
                    client.user.clear();
                }
                Ok(())
            })?;
            s.sizes.remove(&r.id);
            cmd(&mut s, WebCommand::DeleteHome(r.id))
        }
        ("POST", "/api/desktop") => {
            let d: DesktopConfig = serde_json::from_str(body).context("ogiltiga inställningar")?;
            s.update_cfg(|c| {
                c.desktop = d;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/power") => {
            let p: PowerConfig = serde_json::from_str(body).context("ogiltiga inställningar")?;
            s.update_cfg(|c| {
                c.power = p;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/updates/config") => {
            let u: UpdateConfig = serde_json::from_str(body).context("ogiltiga inställningar")?;
            s.update_cfg(|c| {
                c.updates = u;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/storage") => {
            let st: StorageConfig = serde_json::from_str(body).context("ogiltiga inställningar")?;
            s.update_cfg(|c| {
                c.storage = st;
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
            cmd(&mut s, WebCommand::RestartSeat(n.name))
        }
        ("POST", "/api/seat/local") => {
            let l: LocalRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::SetLocal(l.name, l.on))
        }
        ("POST", "/api/clients") => {
            let clients: Vec<ClientConfig> =
                serde_json::from_str(body).context("ogiltiga klienter")?;
            s.update_cfg(|c| {
                c.clients = clients;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/seat/close") => {
            let n: NameRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::CloseDesktop(n.name))
        }
        ("POST", "/api/seat/kick") => {
            let n: NameRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::KickMoonlight(n.name))
        }
        ("POST", "/api/wolf/timestamps") => {
            #[derive(serde::Deserialize)]
            struct Timestamps {
                on: bool,
            }
            let t: Timestamps = serde_json::from_str(body)?;
            s.update_cfg(|c| {
                c.wolf.real_timestamps = t.on;
                Ok(())
            })?;
            ok()
        }
        ("POST", "/api/wolf/restart") => cmd(&mut s, WebCommand::RestartWolf),
        ("POST", "/api/apps/delete") => {
            let n: NameRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::DeleteApp(n.name))
        }
        ("POST", "/api/apps/add") => {
            let n: NameRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::AddApp(n.name))
        }
        ("POST", "/api/pair") => {
            let p: PairRequest = serde_json::from_str(body)?;
            anyhow::ensure!(
                p.pin.len() == 4 && p.pin.chars().all(|c| c.is_ascii_digit()),
                "PIN-koden ska vara fyra siffror"
            );
            cmd(
                &mut s,
                WebCommand::Pair {
                    secret: p.secret,
                    pin: p.pin,
                },
            )
        }
        ("POST", "/api/unpair") => {
            let n: NameRequest = serde_json::from_str(body)?;
            cmd(&mut s, WebCommand::Unpair(n.name))
        }
        ("POST", "/api/updates/check") => cmd(&mut s, WebCommand::CheckUpdates),
        ("POST", "/api/updates/apply") => cmd(&mut s, WebCommand::UpdateNow),
        ("POST", "/api/reboot") => cmd(&mut s, WebCommand::Reboot),
        // /api/dev/seatd: äldre namn, så att gamla sidor som ligger kvar i webbläsaren fungerar.
        ("POST", "/api/testpaket" | "/api/dev/seatd") => cmd(&mut s, WebCommand::Testpaket),
        ("POST", "/api/ssh") => {
            let r: SshRequest = serde_json::from_str(body)?;
            cmd(
                &mut s,
                WebCommand::Ssh {
                    enabled: r.enabled,
                    keys: r.keys,
                },
            )
        }
        ("POST", "/api/auth") => {
            let r: AuthRequest = serde_json::from_str(body)?;
            let mut a = auth.lock().unwrap();
            anyhow::ensure!(
                a.check(&a.user.clone(), &r.current),
                "nuvarande lösenord stämmer inte"
            );
            anyhow::ensure!(
                !r.user.trim().is_empty() && !r.user.contains(':'),
                "användarnamnet får inte vara tomt eller innehålla kolon"
            );
            anyhow::ensure!(
                r.password.chars().count() >= 6,
                "lösenordet ska vara minst 6 tecken"
            );
            let new = Auth::new(r.user.trim(), &r.password);
            new.save(auth_file)?;
            *a = new;
            ok()
        }
        _ => anyhow::bail!("okänd adress {method} {path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_login_and_change() {
        let a = Auth::new(DEFAULT_USER, DEFAULT_PASSWORD);
        assert!(a.check("admin", "JesusRules!"));
        assert!(a.is_default());
        assert!(!a.check("admin", "fel"));
        let b = Auth::new("andreas", "hemligt123");
        assert!(b.check("andreas", "hemligt123"));
        assert!(!b.is_default());
    }

    #[test]
    fn parses_basic_header() {
        let v = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("admin:Jesus:Rules")
        );
        assert_eq!(
            basic_credentials(&v),
            Some(("admin".into(), "Jesus:Rules".into()))
        );
    }
}
