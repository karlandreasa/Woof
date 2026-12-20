//! Klient för Wolfs HTTP-API över unix-socket och start av lokala sessioner.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::UdpSocket;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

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

    /// Hittar app-id för en app utifrån titeln. Wolfs API kan bara starta appar i
    /// Moonlight-profilen; finns appen bara i en annan profil (som XFCE i Wolfs
    /// standardkonfiguration) kopieras den dit först.
    pub fn app_id(&self, title: &str) -> Result<String> {
        if let Some(id) = self.find_moonlight_app(title)? {
            return Ok(id);
        }
        let profiles = self.get("/api/v1/profiles")?;
        let mut all_titles = Vec::new();
        for profile in profiles["profiles"].as_array().cloned().unwrap_or_default() {
            for app in profile["apps"].as_array().cloned().unwrap_or_default() {
                let t = app["title"].as_str().unwrap_or("").to_string();
                if t.eq_ignore_ascii_case(title) {
                    log::info!(
                        "kopierar appen '{t}' från profilen '{}' till Moonlight-profilen",
                        profile["id"].as_str().unwrap_or("?")
                    );
                    self.post("/api/v1/apps/add", &app)?;
                    return self
                        .find_moonlight_app(title)?
                        .ok_or_else(|| anyhow!("appen '{title}' syns inte efter kopieringen"));
                }
                all_titles.push(t);
            }
        }
        bail!("hittade ingen Wolf-app med titeln '{title}'. Tillgängliga: {all_titles:?}")
    }

    fn find_moonlight_app(&self, title: &str) -> Result<Option<String>> {
        let resp = self.get("/api/v1/apps")?;
        for app in resp["apps"].as_array().cloned().unwrap_or_default() {
            if app["title"].as_str().map(|t| t.eq_ignore_ascii_case(title)) == Some(true) {
                return Ok(app["id"].as_str().map(str::to_string));
            }
        }
        Ok(None)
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
}

pub struct LocalSessionSpec<'a> {
    pub app_id: &'a str,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    /// unixfdsink-socket (sökväg som syns både i Wolf-containern och på värden).
    pub video_socket: &'a str,
    pub video_port: u16,
    pub audio_port: u16,
    /// 16 byte som identifierar sessionens "ping".
    pub secret: [u8; 16],
}

/// Skapar en Wolf-session utan Moonlight-klient och startar en bildpipeline
/// som skickar okodade bildrutor till en lokal visare via unixfdsink.
pub fn start_local_session(wolf: &WolfClient, spec: &LocalSessionSpec) -> Result<String> {
    let zero_hex = "00".repeat(16);
    let created = wolf.post(
        "/api/v1/sessions/add",
        &json!({
            "client_ip": "127.0.0.1",
            "aes_key": zero_hex,
            "aes_iv": zero_hex,
            "rtsp_fake_ip": "",
            "video_width": spec.width,
            "video_height": spec.height,
            "video_refresh_rate": spec.refresh,
            "audio_channel_count": 2,
            "app_id": spec.app_id,
        }),
    )?;
    let session_id = created["session_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Wolf returnerade inget session_id: {created}"))?;

    // Bilden: Wolfs compositor -> systemminne (WOLF_USE_ZERO_COPY=FALSE) -> BGRx -> unixfdsink.
    let video_pipeline = format!(
        "interpipesrc listen-to={{session_id}}_video is-live=true stream-sync=restart-ts \
         max-bytes=0 max-buffers=1 leaky-type=downstream ! videoconvert ! \
         video/x-raw,format=BGRx ! unixfdsink socket-path={}",
        spec.video_socket
    );
    // Ljudet tas om hand i nästa steg; tills vidare kastas det.
    let audio_pipeline = "interpipesrc listen-to={session_id}_audio is-live=true \
         stream-sync=restart-ts max-bytes=0 max-buffers=3 block=false ! fakesink sync=false"
        .to_string();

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
