//! Klient för Wolfs HTTP-API över unix-socket, start av lokala sessioner och
//! hantering av Wolfs appar och fasta klienter.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::UdpSocket;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MOONLIGHT_PROFILE: &str = "moonlight-profile-id";

#[derive(Clone)]
pub struct WolfClient {
    socket: PathBuf,
}

impl WolfClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn is_up(&self) -> bool {
        self.get("/api/v1/apps").is_ok()
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.request("GET", path, None)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.request("POST", path, Some(body.to_string()))
    }

    fn request(&self, method: &str, path: &str, body: Option<String>) -> Result<Value> {
        let mut stream = UnixStream::connect(&self.socket)
            .with_context(|| format!("kan inte ansluta till Wolf på {}", self.socket.display()))?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let body = body.unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line)?;
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow!("ogiltigt svar från Wolf: {status_line:?}"))?;

        let mut content_length: Option<usize> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse().ok();
                }
            }
        }
        let mut buf = Vec::new();
        match content_length {
            Some(n) => {
                buf.resize(n, 0);
                reader.read_exact(&mut buf)?;
            }
            None => {
                reader.read_to_end(&mut buf)?;
            }
        }
        let text = String::from_utf8_lossy(&buf).to_string();
        let value: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text.clone()))
        };
        if !(200..300).contains(&status) {
            bail!("Wolf svarade {status} på {method} {path}: {text}");
        }
        Ok(value)
    }

    // --- Appar ---------------------------------------------------------------

    pub fn profiles(&self) -> Result<Vec<Value>> {
        Ok(self.get("/api/v1/profiles")?["profiles"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// Apparna i Moonlight-profilen (det Moonlight-klienter ser).
    pub fn moonlight_apps(&self) -> Result<Vec<Value>> {
        Ok(self.get("/api/v1/apps")?["apps"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// Hittar en app på titeln, först i Moonlight-profilen och sedan i övriga profiler.
    pub fn find_app(&self, title: &str) -> Result<Option<Value>> {
        let same = |a: &Value| {
            a["title"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case(title))
        };
        if let Some(a) = self.moonlight_apps()?.into_iter().find(same) {
            return Ok(Some(a));
        }
        for p in self.profiles()? {
            if let Some(a) = p["apps"]
                .as_array()
                .and_then(|apps| apps.iter().find(|a| same(a)).cloned())
            {
                return Ok(Some(a));
            }
        }
        Ok(None)
    }

    pub fn add_app(&self, app: &Value) -> Result<()> {
        self.post("/api/v1/apps/add", app)?;
        Ok(())
    }

    pub fn delete_app(&self, id: &str) -> Result<()> {
        self.post("/api/v1/apps/delete", &json!({ "id": id }))?;
        Ok(())
    }

    /// Ändrar storlek på ett skrivbord som körs. Egen ändring i woof-wolf (`storlek-wolf.patch`);
    /// andra Wolf svarar med fel.
    pub fn resize_lobby(
        &self,
        lobby: &str,
        mode: (u32, u32, u32),
        pin: Option<&[i16]>,
    ) -> Result<()> {
        let mut body = json!({
            "lobby_id": lobby, "width": mode.0, "height": mode.1, "refresh_rate": mode.2,
        });
        if let Some(pin) = pin {
            body["pin"] = json!(pin);
        }
        self.post("/api/v1/lobbies/resize", &body)?;
        Ok(())
    }

    // --- Klienter ------------------------------------------------------------

    /// Lägger till platsens fasta klient medan Wolf kör. Egen ändring i woof-wolf
    /// (`platsklient.patch`); andra Wolf svarar med fel.
    pub fn add_seat_client(&self, seat: &str) -> Result<()> {
        self.post(
            "/api/v1/clients/add",
            &json!({ "client_cert": seat_cert(seat), "app_state_folder": seat_folder(seat) }),
        )?;
        Ok(())
    }

    /// (client_id, app_state_folder) för alla parade klienter.
    pub fn clients(&self) -> Result<Vec<(String, String)>> {
        Ok(self.get("/api/v1/clients")?["clients"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|c| {
                Some((
                    c["client_id"].as_str()?.to_string(),
                    c["app_state_folder"].as_str()?.to_string(),
                ))
            })
            .collect())
    }

    pub fn stop_session(&self, session_id: &str) -> Result<()> {
        self.post(
            "/api/v1/sessions/stop",
            &json!({ "session_id": session_id }),
        )?;
        Ok(())
    }

    pub fn send_input(&self, session_id: &str, packet_hex: &str) -> Result<()> {
        self.post(
            "/api/v1/sessions/input",
            &json!({ "session_id": session_id, "input_packet_hex": packet_hex }),
        )?;
        Ok(())
    }

    // --- Lobbies (platsernas skrivbord, som Moonlight kan hoppa in i) ----------

    pub fn lobbies(&self) -> Result<Vec<Value>> {
        Ok(self.get("/api/v1/lobbies")?["lobbies"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    pub fn create_lobby(&self, req: &Value) -> Result<String> {
        let v = self.post("/api/v1/lobbies/create", req)?;
        v["lobby_id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Wolf returnerade inget lobby_id: {v}"))
    }

    pub fn stop_lobby(&self, lobby_id: &str, pin: Option<&[i16]>) -> Result<()> {
        let mut body = json!({ "lobby_id": lobby_id });
        if let Some(p) = pin {
            body["pin"] = json!(p);
        }
        self.post("/api/v1/lobbies/stop", &body)?;
        Ok(())
    }

    pub fn join_lobby(&self, lobby_id: &str, session_id: &str, pin: Option<&[i16]>) -> Result<()> {
        let mut body = json!({ "lobby_id": lobby_id, "moonlight_session_id": session_id });
        if let Some(p) = pin {
            body["pin"] = json!(p);
        }
        self.post("/api/v1/lobbies/join", &body)?;
        Ok(())
    }

    pub fn leave_lobby(&self, lobby_id: &str, session_id: &str) -> Result<()> {
        self.post(
            "/api/v1/lobbies/leave",
            &json!({ "lobby_id": lobby_id, "moonlight_session_id": session_id }),
        )?;
        Ok(())
    }

    // --- Parning av Moonlight-klienter -----------------------------------------

    /// (pair_secret, klientens IP) för Moonlight-klienter som väntar på PIN.
    pub fn pending_pairings(&self) -> Result<Vec<(String, String)>> {
        Ok(self.get("/api/v1/pair/pending")?["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|r| {
                Some((
                    r["pair_secret"].as_str()?.to_string(),
                    r["client_ip"].as_str()?.to_string(),
                ))
            })
            .collect())
    }

    pub fn pair(&self, pair_secret: &str, pin: &str) -> Result<()> {
        self.post(
            "/api/v1/pair/client",
            &json!({ "pair_secret": pair_secret, "pin": pin }),
        )?;
        Ok(())
    }

    pub fn unpair(&self, client_id: &str) -> Result<()> {
        self.post("/api/v1/unpair/client", &json!({ "client_id": client_id }))?;
        Ok(())
    }

    pub fn sessions(&self) -> Result<Vec<Value>> {
        Ok(self.get("/api/v1/sessions")?["sessions"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
}

/// Wolf ger varje session samma id som klienten. För att flera lokala platser ska kunna
/// köra samtidigt, och för att deras hemkataloger ska sparas, får varje plats en egen fast
/// "klient" i Wolfs config.toml. Här: platserna som saknar en.
pub fn seats_without_client(config_file: &Path, seats: &[String]) -> Result<Vec<String>> {
    Ok(read_clients(config_file, seats)?.1)
}

/// Lägger till platsernas klienter direkt i filen, för en Wolf som saknar `add_seat_client`.
/// Returnerar sant om filen ändrades (Wolf måste startas om).
pub fn ensure_paired_clients(config_file: &Path, seats: &[String]) -> Result<bool> {
    let (mut doc, missing) = read_clients(config_file, seats)?;
    if missing.is_empty() {
        return Ok(false);
    }

    if !matches!(
        doc.get("paired_clients"),
        Some(toml_edit::Item::ArrayOfTables(_))
    ) {
        // Gör om till [[paired_clients]] och behåll befintliga poster.
        let mut aot = toml_edit::ArrayOfTables::new();
        if let Some(toml_edit::Item::Value(toml_edit::Value::Array(a))) = doc.get("paired_clients")
        {
            for v in a.iter() {
                if let Some(t) = v.as_inline_table() {
                    aot.push(t.clone().into_table());
                }
            }
        }
        doc.insert("paired_clients", toml_edit::Item::ArrayOfTables(aot));
    }
    let aot = doc["paired_clients"]
        .as_array_of_tables_mut()
        .expect("array of tables");
    for seat in missing {
        let mut t = toml_edit::Table::new();
        t["client_cert"] = toml_edit::value(seat_cert(&seat));
        t["app_state_folder"] = toml_edit::value(seat_folder(&seat));
        aot.push(t);
    }
    let tmp = config_file.with_extension("toml.woof-tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, config_file)?;
    Ok(true)
}

/// Slår på eller av riktiga tidsstämplar i Moonlight-strömmen, i raden som paketerar bilden i Wolfs
/// config.toml. Returnerar sant om filen ändrades (Wolf måste startas om).
pub fn set_real_timestamps(config_file: &Path, on: bool) -> Result<bool> {
    const ELEMENT: &str = "rtpmoonlightpay_video";
    const OPTION: &str = " real_timestamps=true";
    let text = std::fs::read_to_string(config_file)
        .with_context(|| format!("kan inte läsa {}", config_file.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .context("Wolfs config.toml går inte att tolka")?;
    let Some(sink) = doc
        .get_mut("gstreamer")
        .and_then(|g| g.get_mut("video"))
        .and_then(|v| v.get_mut("default_sink"))
    else {
        anyhow::ensure!(!on, "Wolfs config.toml saknar gstreamer.video.default_sink");
        return Ok(false);
    };
    let old = sink.as_str().unwrap_or_default().to_string();
    let mut new = old.replace(OPTION, "");
    if on {
        anyhow::ensure!(
            new.contains(ELEMENT),
            "hittar inte {ELEMENT} i Wolfs config.toml"
        );
        new = new.replacen(ELEMENT, &format!("{ELEMENT}{OPTION}"), 1);
    }
    if new == old {
        return Ok(false);
    }
    *sink = toml_edit::value(new);
    let tmp = config_file.with_extension("toml.woof-tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, config_file)?;
    Ok(true)
}

fn read_clients(
    config_file: &Path,
    seats: &[String],
) -> Result<(toml_edit::DocumentMut, Vec<String>)> {
    let text = std::fs::read_to_string(config_file).with_context(|| {
        format!(
            "kan inte läsa Wolfs konfiguration {}",
            config_file.display()
        )
    })?;
    let doc: toml_edit::DocumentMut = text
        .parse()
        .context("Wolfs config.toml går inte att tolka")?;

    let mut existing: Vec<String> = Vec::new();
    match doc.get("paired_clients") {
        Some(toml_edit::Item::Value(toml_edit::Value::Array(a))) => {
            for v in a.iter() {
                if let Some(t) = v.as_inline_table() {
                    if let Some(c) = t.get("client_cert").and_then(|c| c.as_str()) {
                        existing.push(c.to_string());
                    }
                }
            }
        }
        Some(toml_edit::Item::ArrayOfTables(aot)) => {
            for t in aot.iter() {
                if let Some(c) = t.get("client_cert").and_then(|c| c.as_str()) {
                    existing.push(c.to_string());
                }
            }
        }
        _ => {}
    }

    let missing = seats
        .iter()
        .filter(|s| !existing.contains(&seat_cert(s)))
        .cloned()
        .collect();
    Ok((doc, missing))
}

/// "1234" -> [1, 2, 3, 4] som Wolf vill ha lobby-PIN.
pub fn pin_digits(pin: &str) -> Option<Vec<i16>> {
    (!pin.is_empty()).then(|| {
        pin.chars()
            .filter_map(|c| c.to_digit(10))
            .map(|d| d as i16)
            .collect()
    })
}

pub fn seat_cert(seat: &str) -> String {
    format!("woof-seat-{seat}")
}

pub fn seat_folder(seat: &str) -> String {
    format!("woof-{seat}")
}

/// Lokalt administrerad MAC-adress som alltid blir samma för en plats.
pub fn seat_mac(seat: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("woof:{seat}").bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let b = h.to_be_bytes();
    format!(
        "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        b[0], b[1], b[2], b[3], b[4]
    )
}

/// Fast app-id för Moonlight. Måste vara ett tal (int): Wolf tolkar det med `stoi` när en
/// klient är ansluten.
pub fn app_id(name: &str) -> String {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    });
    (h % 900_000_000 + 100_000_000).to_string()
}

/// Bildrutorna stannar i grafikkortets minne hela vägen (Nvidia).
pub const BUFFER_CAPS: &str = "video/x-raw(memory:CUDAMemory)";

/// Kommentar i äldre versioners val ("Skrivbord" och "Steam Big Picture").
const SEAT_MARK: &str = "#woof-plats:";

pub fn login_app_id() -> String {
    app_id("woof/logga-in")
}

/// Är appen Woofs val i Moonlight (även från äldre versioner)? Känns igen på innehållet: när Wolf
/// startats om har den fått ett nytt id.
pub fn is_login_app(app: &Value) -> bool {
    app["runner"]["name"] == crate::login::RUNNER
        || app["runner"]["run_cmd"]
            .as_str()
            .is_some_and(|c| c.contains(SEAT_MARK))
}

/// Byter ut språk/tangentbord i en lista med miljövariabler.
pub fn apply_env(env: &mut Vec<Value>, locale_env: &[String]) {
    let keys: Vec<&str> = locale_env
        .iter()
        .filter_map(|e| e.split_once('=').map(|(k, _)| k))
        .collect();
    env.retain(|v| {
        let s = v.as_str().unwrap_or("");
        let k = s.split_once('=').map(|(k, _)| k).unwrap_or(s);
        !(keys.contains(&k) || k == "XKB_DEFAULT_VARIANT")
    });
    env.extend(locale_env.iter().map(|e| Value::String(e.clone())));
}

/// Ger en container tillgång till en av datorns enheter.
pub fn add_device(runner: &mut Value, path: &str) {
    let mut devices = runner["devices"].as_array().cloned().unwrap_or_default();
    let known = devices
        .iter()
        .filter_map(Value::as_str)
        .any(|d| d.split(':').next() == Some(path));
    if !known {
        devices.push(json!(format!("{path}:{path}:mrw")));
        runner["devices"] = Value::Array(devices);
    }
}

/// Sätter nätverket i en runner-definition ("podman" = Podmans vanliga NAT).
pub fn apply_network(runner: &mut Value, network: &str) -> Result<()> {
    let base = runner["base_create_json"]
        .as_str()
        .unwrap_or("{}")
        .trim()
        .trim_end_matches('\\')
        .to_string();
    let mut create: Value =
        serde_json::from_str(&base).context("base_create_json är ingen giltig JSON")?;
    if !create.is_object() {
        create = json!({});
    }
    if let Some(o) = create.as_object_mut() {
        o.remove("NetworkingConfig");
        o.remove("MacAddress");
    }
    if network.is_empty() || network == "podman" || network == "default" {
        if let Some(hc) = create["HostConfig"].as_object_mut() {
            hc.remove("NetworkMode");
        }
    } else {
        if !create["HostConfig"].is_object() {
            create["HostConfig"] = json!({});
        }
        create["HostConfig"]["NetworkMode"] = json!(network);
    }
    runner["base_create_json"] = json!(serde_json::to_string_pretty(&create)?);
    Ok(())
}

pub struct LocalSessionSpec<'a> {
    pub seat: &'a str,
    pub client_id: &'a str,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    /// Bildens socket (sökväg som syns både i Wolf-containern och på värden).
    pub video_socket: &'a str,
    pub video_port: u16,
    pub audio_port: u16,
    /// 16 byte som identifierar sessionens "ping".
    pub secret: [u8; 16],
}

/// Skapar en Wolf-session utan Moonlight-klient: bilden går okodad till en lokal
/// visare via cudaipcsink. Ljudet spelas inte härifrån utan av `sound`. Sessionen
/// ansluts sedan till platsens lobby (där skrivbordet körs) med `join_lobby`.
pub fn start_viewer_session(wolf: &WolfClient, spec: &LocalSessionSpec) -> Result<String> {
    let zero_hex = "00".repeat(16);
    // Wolf läser den första appen i Moonlight-listan även när ingen app anges, och hänger
    // sig om listan är tom. Lägg då dit en tillfällig app medan sessionen skapas.
    let placeholder = if wolf.moonlight_apps()?.is_empty() {
        let mut app = wolf
            .find_app("Desktop (xfce)")?
            .context("hittar ingen app i Wolfs katalog")?;
        app["id"] = json!(app_id("tillfällig"));
        wolf.add_app(&app)?;
        Some(app_id("tillfällig"))
    } else {
        None
    };
    let created = wolf.post(
        "/api/v1/sessions/add",
        &json!({
            "client_ip": "127.0.0.1",
            "aes_key": zero_hex,
            "aes_iv": zero_hex,
            // Får inte vara tom: Moonlight skickar ingen adress, och Wolf skulle då koppla
            // klientens ström till den här sessionen i stället för klientens egen.
            "rtsp_fake_ip": format!("woof-{}", spec.seat),
            // Gäller bara sessionens egen, osynliga compositor (skrivbordet körs i lobbyn).
            // Den kopierar varje bildruta till vanligt minne, så den hålls minimal.
            "video_width": 320,
            "video_height": 180,
            "video_refresh_rate": 10,
            "audio_channel_count": 2,
            "client_id": spec.client_id,
        }),
    );
    if let Some(id) = placeholder {
        wolf.delete_app(&id)?;
    }
    let created = created?;
    let session_id = created["session_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Wolf returnerade inget session_id: {created}"))?;

    // Bilden: lobbyns compositor -> CUDA-minne på grafikkortet -> cudaipcsink.
    let video_pipeline = format!(
        "interpipesrc name=interpipesrc_{{session_id}}_video listen-to=woof_vantar_{{session_id}} \
         is-live=true stream-sync=restart-ts \
         max-bytes=0 max-buffers=1 leaky-type=downstream ! cudaipcsink ipc-mode=mmap sync=false address={}",
        spec.video_socket
    );
    // Namnen behövs för att Wolf ska kunna byta källa till lobbyn när sessionen ansluts.
    // Ljudet tas en annan väg (se sound.rs).
    let audio_pipeline = "interpipesrc name=interpipesrc_{session_id}_audio \
         listen-to={session_id}_audio is-live=true stream-sync=restart-ts max-bytes=0 \
         max-buffers=3 leaky-type=downstream ! fakesink sync=false";

    // rtp_secret_payload är std::array<char,16> i Wolf. Första försöket som talföljd,
    // andra som sträng, ifall Wolfs JSON-läsare tolkar char annorlunda.
    let secret_num: Vec<i8> = spec.secret.iter().map(|b| *b as i8).collect();
    let secret_str: String = spec.secret.iter().map(|b| *b as char).collect();

    let mut last_err = None;
    for secret in [json!(secret_num), json!(secret_str)] {
        let body = json!({
            "session_id": session_id,
            "video_session": {
                "display_mode": { "width": spec.width, "height": spec.height, "refreshRate": spec.refresh },
                "gst_pipeline": video_pipeline,
                "render_node": "",
                "session_id": "0",
                "port": spec.video_port,
                "timeout_ms": 7000,
                "wait_for_ping": false,
                "packet_size": 1024,
                "frames_with_invalid_ref_threshold": 0,
                "fec_percentage": 0,
                "min_required_fec_packets": 0,
                "bitrate_kbps": 20000,
                "slices_per_frame": 1,
                "color_range": "JPEG",
                "color_space": "BT709",
                "client_ip": "127.0.0.1",
                "rtp_secret_payload": secret,
            },
            "audio_session": {
                "gst_pipeline": audio_pipeline,
                "session_id": "0",
                "encrypt_audio": false,
                "aes_key": zero_hex,
                "aes_iv": zero_hex,
                "port": spec.audio_port,
                "wait_for_ping": false,
                "client_ip": "127.0.0.1",
                "rtp_secret_payload": secret,
                "packet_duration": 5,
                "audio_mode": {
                    "channels": 2, "streams": 1, "coupled_streams": 1,
                    "speakers": ["FRONT_LEFT", "FRONT_RIGHT"],
                    "bitrate": 96000, "sample_rate": 48000
                },
            },
        });
        match wolf.post("/api/v1/sessions/start", &body) {
            Ok(_) => {
                last_err = None;
                break;
            }
            Err(e) => {
                log::debug!("sessions/start misslyckades med en variant: {e:#}");
                last_err = Some(e);
            }
        }
    }
    if let Some(e) = last_err {
        let _ = wolf.stop_session(&session_id);
        return Err(e.context("kunde inte starta sessionens bild/ljud"));
    }

    // Wolf startar pipelinen först när den fått ett "ping" från klienten.
    // Vi är klienten, så vi pingar själva.
    send_pings(spec)?;
    Ok(session_id)
}

fn send_pings(spec: &LocalSessionSpec) -> Result<()> {
    let sock = UdpSocket::bind("127.0.0.1:0")?;
    let mut pkt = Vec::with_capacity(20);
    pkt.extend_from_slice(&spec.secret);
    for seq in 1u32..=5 {
        pkt.truncate(16);
        pkt.extend_from_slice(&seq.to_be_bytes());
        sock.send_to(&pkt, ("127.0.0.1", spec.video_port))?;
        sock.send_to(&pkt, ("127.0.0.1", spec.audio_port))?;
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn random_secret() -> [u8; 16] {
    let mut s = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut s);
    }
    // Bara bokstäver och siffror, så att talföljd och sträng blir samma bytes.
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for b in &mut s {
        *b = ALNUM[(*b as usize) % ALNUM.len()];
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_is_stable_and_local() {
        let a = seat_mac("plats1");
        assert_eq!(a, seat_mac("plats1"));
        assert_ne!(a, seat_mac("plats2"));
        assert!(a.starts_with("02:"));
        assert_eq!(a.len(), 17);
    }

    #[test]
    fn login_app_is_recognised() {
        let other =
            json!({"title": "Desktop (xfce)", "runner": {"type": "docker", "name": "WolfXFCE"}});
        let new = json!({"runner": {"type": "docker", "name": crate::login::RUNNER}});
        let old = json!({"runner": {"type": "process", "run_cmd": "bash -c \"x #woof-plats:skrivbord\""}});
        assert!(is_login_app(&new) && is_login_app(&old) && !is_login_app(&other));
        // Wolf kräver att id är ett tal som ryms i en int.
        assert!(login_app_id().parse::<i32>().is_ok());
    }

    #[test]
    fn env_is_replaced() {
        let mut env = vec![
            json!("RUN_SWAY=true"),
            json!("LANG=en_US.UTF-8"),
            json!("XKB_DEFAULT_VARIANT=azerty"),
        ];
        apply_env(
            &mut env,
            &["LANG=sv_SE.UTF-8".into(), "XKB_DEFAULT_LAYOUT=se".into()],
        );
        assert_eq!(
            env,
            vec![
                json!("RUN_SWAY=true"),
                json!("LANG=sv_SE.UTF-8"),
                json!("XKB_DEFAULT_LAYOUT=se")
            ]
        );
    }

    #[test]
    fn network_is_set_and_removed() {
        let mut r = json!({"type": "docker", "base_create_json": "{\n  \"HostConfig\": {\"IpcMode\": \"host\"}\n}\n\\\n"});
        apply_network(&mut r, "ns:/proc/1/ns/net").unwrap();
        let c: Value = serde_json::from_str(r["base_create_json"].as_str().unwrap()).unwrap();
        assert_eq!(c["HostConfig"]["NetworkMode"], "ns:/proc/1/ns/net");
        assert_eq!(c["HostConfig"]["IpcMode"], "host");
        assert!(c.get("NetworkingConfig").is_none());
        apply_network(&mut r, "podman").unwrap();
        let c: Value = serde_json::from_str(r["base_create_json"].as_str().unwrap()).unwrap();
        assert!(c["HostConfig"].get("NetworkMode").is_none());
        assert!(c.get("NetworkingConfig").is_none());
    }

    #[test]
    fn device_is_added_once() {
        let mut r = json!({ "devices": ["/dev/x:/dev/x"] });
        add_device(&mut r, "/dev/fuse");
        add_device(&mut r, "/dev/fuse");
        add_device(&mut r, "/dev/x");
        assert_eq!(
            r["devices"],
            json!(["/dev/x:/dev/x", "/dev/fuse:/dev/fuse:mrw"])
        );
        let mut r = json!({});
        add_device(&mut r, "/dev/fuse");
        assert_eq!(r["devices"], json!(["/dev/fuse:/dev/fuse:mrw"]));
    }

    #[test]
    fn real_timestamps_can_be_turned_on_and_off() {
        let dir = std::env::temp_dir().join(format!("woof-tid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        let before = "# egen kommentar\n[gstreamer.video]\ndefault_sink = \"\"\"queue ! rtpmoonlightpay_video name=moonlight_pay payload_size={payload_size} !\nappsink name=wolf_udp_sink\n\"\"\"\n";
        std::fs::write(&p, before).unwrap();
        let sink = || {
            let v: toml::Value = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            v["gstreamer"]["video"]["default_sink"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let original = sink();
        assert!(!set_real_timestamps(&p, false).unwrap());
        assert!(set_real_timestamps(&p, true).unwrap());
        assert!(!set_real_timestamps(&p, true).unwrap());
        assert!(sink().contains("rtpmoonlightpay_video real_timestamps=true name=moonlight_pay"));
        assert!(set_real_timestamps(&p, false).unwrap());
        assert_eq!(sink(), original);
        assert!(std::fs::read_to_string(&p)
            .unwrap()
            .contains("# egen kommentar"));
        std::fs::write(&p, "config_version = 7\n").unwrap();
        assert!(!set_real_timestamps(&p, false).unwrap());
        assert!(set_real_timestamps(&p, true).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn paired_clients_are_added_once() {
        let dir = std::env::temp_dir().join(format!("woof-wolfcfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        std::fs::write(
            &p,
            "config_version = 7\npaired_clients = []\n\n[[profiles]]\nid = \"x\"\n",
        )
        .unwrap();
        let seats = vec!["plats1".to_string(), "plats2".to_string()];
        assert!(ensure_paired_clients(&p, &seats).unwrap());
        assert!(!ensure_paired_clients(&p, &seats).unwrap());
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("woof-seat-plats2"));
        assert!(text.contains("[[profiles]]"));
        let parsed: toml::Value = toml::from_str(&text).unwrap();
        assert_eq!(parsed["paired_clients"].as_array().unwrap().len(), 2);
        std::fs::remove_dir_all(dir).ok();
    }
}
