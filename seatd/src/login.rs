//! Inloggningen som Moonlight-klienter möts av.
//!
//! Moonlight visar ett val, "Logga in". Det startar en liten app (login/woof-login.py) i en
//! egen container per klient. Appen frågar den här tjänsten, över en unix-socket, vilka som finns
//! och om koden stämmer. När någon loggat in ansluter huvudloopen klienten till rätt skrivbord.
//!
//! Vem som frågar avgörs av vilken container anropet kommer från, inte av vad appen säger.

use crate::daemon::{Shared, WebCommand};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const APP: &str = include_str!("../login/woof-login.py");
const STARTUP: &str = include_str!("../login/startup.sh");
/// Namnet på appens container i Wolf: `WoofLogin_<session>`.
pub const RUNNER: &str = "WoofLogin";
/// Så länge gäller en inloggning tills ett skrivbord valts.
const VALID: Duration = Duration::from_secs(120);

/// Pågående inloggningar.
#[derive(Default)]
pub struct State {
    /// Sessioner som skrivit rätt kod men inte öppnat något än: användare och när.
    ok: HashMap<String, (String, Instant)>,
    /// Felaktiga försök per användare, och när nästa får göras.
    fails: HashMap<String, (u32, Instant)>,
    /// Klienter med automatisk inloggning som loggat ut: de får välja själva.
    pub asked: HashSet<String>,
}

impl State {
    /// Sekunder kvar tills användaren får försöka igen.
    fn wait(&self, user: &str) -> Option<u64> {
        let (_, until) = self.fails.get(user)?;
        let left = until.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| left.as_secs() + 1)
    }

    fn failed(&mut self, user: &str) {
        let f = self.fails.entry(user.into()).or_insert((0, Instant::now()));
        f.0 += 1;
        f.1 = Instant::now() + Duration::from_secs(penalty(f.0));
    }

    fn user(&mut self, session: &str) -> Option<String> {
        self.ok.retain(|_, (_, t)| t.elapsed() < VALID);
        self.ok.get(session).map(|(u, _)| u.clone())
    }
}

/// Väntetid i sekunder efter så här många fel i rad: fem är gratis, sedan 30 s och dubbelt upp.
fn penalty(fails: u32) -> u64 {
    if fails < 5 {
        0
    } else {
        30 << (fails - 5).min(6)
    }
}

pub fn dir(run: &Path) -> PathBuf {
    run.join("login")
}

/// Det som monteras in i appens container. Skrivskyddat, så att den inte kan ändra appen.
/// Undantag: avbildningens start kör chmod på startskriptet. Det ägs av root och appen kör inte
/// som root, så den kan inte skriva i det.
pub fn mounts(run: &Path) -> Vec<String> {
    let d = dir(run);
    vec![
        format!("{}:/run/woof-login:ro", d.display()),
        format!("{}:/opt/gow/startup.sh:rw", d.join("startup.sh").display()),
    ]
}

pub fn spawn(run: &Path, shared: Arc<Mutex<Shared>>) -> Result<()> {
    let d = dir(run);
    std::fs::create_dir_all(&d)?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755))?;
    for (name, text, mode) in [
        ("woof-login.py", APP, 0o644),
        ("startup.sh", STARTUP, 0o755),
    ] {
        std::fs::write(d.join(name), text)?;
        std::fs::set_permissions(d.join(name), std::fs::Permissions::from_mode(mode))?;
    }
    let sock = d.join("login.sock");
    std::fs::remove_file(&sock).ok();
    let listener = UnixListener::bind(&sock).with_context(|| sock.display().to_string())?;
    // Appen körs inte som root i sin container.
    std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o666))?;
    let known = Arc::new(Mutex::new(HashMap::new()));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let (shared, known) = (shared.clone(), known.clone());
            std::thread::spawn(move || {
                if let Err(e) = serve(conn, &shared, &known) {
                    log::warn!("inloggning: {e:#}");
                }
            });
        }
    });
    Ok(())
}

fn serve(
    mut conn: UnixStream,
    shared: &Mutex<Shared>,
    known: &Mutex<HashMap<String, String>>,
) -> Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(10)))?;
    conn.set_write_timeout(Some(Duration::from_secs(10)))?;
    let session = caller(&conn, known)?;
    let mut line = String::new();
    BufReader::new((&conn).take(4096)).read_line(&mut line)?;
    let msg: Value = serde_json::from_str(&line).context("obegriplig fråga")?;
    let reply = handle(shared, &session, &msg);
    conn.write_all(format!("{reply}\n").as_bytes())?;
    Ok(())
}

/// Wolf-sessionen vars inloggningsapp ringer.
fn caller(conn: &UnixStream, known: &Mutex<HashMap<String, String>>) -> Result<String> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe {
        libc::getsockopt(
            conn.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    anyhow::ensure!(r == 0, "vet inte vem som ringer");
    let proc_dir = std::env::var("WOOF_PROC_DIR").unwrap_or_else(|_| "/proc".into());
    let cgroup = std::fs::read_to_string(format!("{proc_dir}/{}/cgroup", cred.pid))?;
    let id = container_id(&cgroup).context("anropet kommer inte från en container")?;
    if let Some(s) = known.lock().unwrap().get(&id) {
        return Ok(s.clone());
    }
    let o = Command::new("podman")
        .args(["inspect", "-f", "{{.Name}}", &id])
        .output()?;
    let name = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let session = name
        .strip_prefix(RUNNER)
        .and_then(|n| n.strip_prefix('_'))
        .filter(|s| !s.is_empty())
        .with_context(|| format!("'{name}' är ingen inloggningsapp"))?
        .to_string();
    known.lock().unwrap().insert(id, session.clone());
    Ok(session)
}

fn container_id(cgroup: &str) -> Option<String> {
    let id: String = cgroup
        .split("libpod-")
        .nth(1)?
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    (id.len() == 64).then_some(id)
}

fn handle(shared: &Mutex<Shared>, session: &str, msg: &Value) -> Value {
    let text = |k: &str| msg[k].as_str().unwrap_or("").to_string();
    match msg["op"].as_str() {
        Some("users") => users(&shared.lock().unwrap(), session),
        Some("login") => login(shared, session, &text("user"), &text("code")),
        Some("open") => open(shared, session, text("choice")),
        _ => json!({ "error": "Okänd fråga" }),
    }
}

/// Körs användarens skrivbord?
fn running(s: &Shared, user: &str) -> bool {
    s.view["seats"].as_array().is_some_and(|a| {
        a.iter()
            .any(|x| x["user"] == user && x["running"] == json!(true))
    })
}

fn users(s: &Shared, session: &str) -> Value {
    let auto = s
        .cfg
        .clients
        .iter()
        .find(|c| c.id == session && !c.user.is_empty());
    if let Some(c) = auto.filter(|_| !s.login.asked.contains(session)) {
        return json!({ "wait": format!("Loggar in {}…", s.cfg.user_name(&c.user)) });
    }
    let list: Vec<Value> = s
        .cfg
        .users
        .iter()
        .map(|u| json!({ "id": u.id, "name": u.name, "kind": u.login, "running": running(s, &u.id) }))
        .collect();
    json!({ "users": list })
}

fn login(shared: &Mutex<Shared>, session: &str, id: &str, code: &str) -> Value {
    let user = {
        let mut s = shared.lock().unwrap();
        s.login.ok.remove(session);
        if let Some(n) = s.login.wait(id) {
            return json!({ "error": format!("För många försök. Vänta {n} s") });
        }
        let Some(u) = s.cfg.user(id).cloned() else {
            return json!({ "error": "Användaren finns inte längre" });
        };
        // Räknas som fel tills motsatsen är visad: många försök samtidigt ger inga extra.
        s.login.failed(id);
        u
    };
    // Tar en stund (med flit): lås inte resten av Woof under tiden.
    if !user.check(code) {
        log::info!("inloggning: fel kod för {id} (session {session})");
        return json!({ "error": if user.login == crate::config::LoginKind::Digits { "Fel kod" } else { "Fel lösenord" } });
    }
    let mut s = shared.lock().unwrap();
    s.login.fails.remove(id);
    s.login
        .ok
        .insert(session.into(), (id.into(), Instant::now()));
    let last = s.cfg.user_app(id).unwrap_or_else(|| s.cfg.wolf.app.clone());
    let mut choices: Vec<Value> = crate::daemon::CHOICES
        .iter()
        .map(|(app, name)| json!({ "id": app, "name": name }))
        .collect();
    if !choices.iter().any(|c| c["id"] == last.as_str()) {
        choices.insert(0, json!({ "id": last, "name": last }));
    }
    json!({ "running": running(&s, id), "choices": choices, "last": last })
}

fn open(shared: &Mutex<Shared>, session: &str, choice: String) -> Value {
    let (tx, rx) = sync_channel(1);
    {
        let mut s = shared.lock().unwrap();
        let Some(user) = s.login.user(session) else {
            return json!({ "error": "Logga in igen" });
        };
        s.commands.push(WebCommand::OpenDesktop {
            session: session.into(),
            user,
            app: (!choice.is_empty()).then_some(choice),
            reply: tx,
        });
    }
    let reply = rx
        .recv_timeout(Duration::from_secs(50))
        .unwrap_or_else(|_| json!({ "error": "Woof svarar inte. Försök igen" }));
    let mut s = shared.lock().unwrap();
    if reply["ok"] == json!(true) {
        s.login.ok.remove(session);
    } else if let Some(o) = s.login.ok.get_mut(session) {
        // Väntar på en hämtning: inloggningen gäller tills den är klar.
        o.1 = Instant::now();
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_container() {
        let id = "ab".repeat(32);
        let line = format!("0::/machine.slice/libpod-{id}.scope/container\n");
        assert_eq!(container_id(&line), Some(id));
        assert_eq!(container_id("0::/user.slice/session-1.scope"), None);
        assert_eq!(container_id("0::/machine.slice/libpod-abc.scope"), None);
    }

    #[test]
    fn delays_grow() {
        assert_eq!(
            [4, 5, 6, 7, 11, 99].map(penalty),
            [0, 30, 60, 120, 1920, 1920]
        );
        let mut s = State::default();
        for _ in 0..4 {
            s.failed("a");
        }
        assert_eq!(s.wait("a"), None);
        s.failed("a");
        assert!(s.wait("a").is_some_and(|n| n > 25) && s.wait("b").is_none());
    }
}
