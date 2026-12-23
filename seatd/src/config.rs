//! Konfigurationen i /etc/woof/seats.toml. Ändras för hand eller via webbgränssnittet.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub wolf: WolfConfig,
    #[serde(default)]
    pub desktop: DesktopConfig,
    #[serde(default)]
    pub web: WebConfig,
    #[serde(default)]
    pub power: PowerConfig,
    #[serde(default)]
    pub updates: UpdateConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default, rename = "seat")]
    pub seats: Vec<SeatConfig>,
    /// De som använder datorn. Var och en har en hemmapp, som följer med mellan platser och Moonlight.
    #[serde(default, rename = "user", skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<UserConfig>,
    /// Moonlight-klienter med namn eller automatisk inloggning.
    #[serde(default, rename = "client", skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<ClientConfig>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// Klientens id i Wolf.
    pub id: String,
    /// Klientens namn i webbgränssnittet (frivilligt).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Användaren (id) som klienten loggas in som automatiskt. Tom = fråga.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Äldre inställning (före användarna), flyttas till användaren av `migrate`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
}

/// Hur en användare loggar in i Moonlight.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LoginKind {
    #[default]
    None,
    Digits,
    Password,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    /// Fast id: hemmappen heter `woof-<id>`. Ändras aldrig, så namnbyte flyttar inga filer.
    pub id: String,
    /// Namnet som visas.
    pub name: String,
    /// Skrivbordet (titel i Wolf). Tom = [wolf].app.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
    #[serde(default)]
    pub login: LoginKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub salt: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

impl UserConfig {
    /// Sätter inloggningen. Tom kod behåller den som finns, om sorten är densamma.
    pub fn set_login(&mut self, kind: LoginKind, secret: &str) -> Result<()> {
        if kind == LoginKind::None {
            (self.login, self.salt, self.hash) = (kind, String::new(), String::new());
            return Ok(());
        }
        if secret.is_empty() && kind == self.login && !self.hash.is_empty() {
            return Ok(());
        }
        if kind == LoginKind::Digits {
            anyhow::ensure!(
                (4..=12).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_digit()),
                "koden ska vara 4–12 siffror"
            );
        } else {
            anyhow::ensure!(
                (6..=64).contains(&secret.chars().count())
                    && secret
                        .chars()
                        .all(|c| c.is_ascii_graphic() || "åäöÅÄÖ".contains(c)),
                "lösenordet ska vara 6–64 tecken, utan mellanslag"
            );
        }
        self.salt = crate::secret::random_salt()?;
        self.hash = crate::secret::hash(&self.salt, secret);
        self.login = kind;
        Ok(())
    }

    pub fn check(&self, secret: &str) -> bool {
        self.login == LoginKind::None || crate::secret::check(&self.salt, &self.hash, secret)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WolfConfig {
    /// Wolfs API-socket på värden.
    #[serde(default = "default_socket")]
    pub socket: String,
    /// Wolfs konfigurationsfil på värden (för platsernas fasta klienter).
    #[serde(default = "default_wolf_config")]
    pub config_file: String,
    /// Appen som startas på en plats om platsen inte anger något annat (titel i Wolf).
    #[serde(default = "default_app")]
    pub app: String,
    /// Katalog (delad med Wolf-containern) där bild- och ljudsocketar skapas.
    #[serde(default = "default_socket_dir")]
    pub socket_dir: String,
    #[serde(default = "default_video_port")]
    pub video_port: u16,
    #[serde(default = "default_audio_port")]
    pub audio_port: u16,
    /// Skicka bildernas riktiga tider till Moonlight. Kräver vår Wolf (`tidsstampel.patch`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub real_timestamps: bool,
}

impl Default for WolfConfig {
    fn default() -> Self {
        Self {
            socket: default_socket(),
            config_file: default_wolf_config(),
            app: default_app(),
            socket_dir: default_socket_dir(),
            video_port: default_video_port(),
            audio_port: default_audio_port(),
            real_timestamps: false,
        }
    }
}

/// Gäller alla skrivbord, både lokala platser och Moonlight.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopConfig {
    /// Tangentbordslayout (xkb), t.ex. "se", "us", "no".
    #[serde(default = "default_keyboard")]
    pub keyboard: String,
    /// Variant (xkb), t.ex. "nodeadkeys". Tomt = standard.
    #[serde(default)]
    pub keyboard_variant: String,
    /// Språk, t.ex. "sv_SE.UTF-8".
    #[serde(default = "default_language")]
    pub language: String,
    /// Tidszon, t.ex. "Europe/Stockholm".
    #[serde(default = "default_timezone")]
    pub timezone: String,
    /// Sätt ljudkort med flera HDMI/DP-utgångar i "pro-audio"-läge, så att flera
    /// skärmar kan spela ljud samtidigt (behövs oftast med flera platser på samma grafikkort).
    #[serde(default)]
    pub hdmi_pro_audio: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            keyboard: default_keyboard(),
            keyboard_variant: String::new(),
            language: default_language(),
            timezone: default_timezone(),
            hdmi_pro_audio: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebConfig {
    /// Adress för webbgränssnittet. Tom sträng stänger av det.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Fil med användarnamn och lösenord (hashat). Saknas den gäller standard.
    #[serde(default = "default_auth_file")]
    pub auth_file: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            auth_file: default_auth_file(),
        }
    }
}

/// Skärmsläckning och viloläge.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PowerConfig {
    /// Släck en plats skärm efter så här många minuter utan inmatning (0 = aldrig).
    #[serde(default = "default_screen_off")]
    pub screen_off_minutes: u32,
    /// Försätt datorn i viloläge när ingen plats eller Moonlight använts på så här
    /// många minuter (0 = aldrig).
    #[serde(default)]
    pub suspend_minutes: u32,
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self {
            screen_off_minutes: default_screen_off(),
            suspend_minutes: 0,
        }
    }
}

/// Automatiska uppdateringar av system, Wolf och skrivbordsavbildningar.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub automatic: bool,
    /// Tidsfönster (lokal tid, "HH:MM") då uppdateringar får göras.
    #[serde(default = "default_window_start")]
    pub window_start: String,
    #[serde(default = "default_window_end")]
    pub window_end: String,
    /// Starta om automatiskt när en ny systemversion hämtats (bara om ingen använder datorn).
    #[serde(default = "default_true")]
    pub reboot: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            automatic: true,
            window_start: default_window_start(),
            window_end: default_window_end(),
            reboot: true,
        }
    }
}

/// Lagring: deduplicering av identiska block på btrfs (bees).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StorageConfig {
    #[serde(default = "default_true")]
    pub dedup: bool,
    /// Minne för bees hashtabell i MB (mer minne = hittar fler dubbletter på stora diskar).
    #[serde(default = "default_dedup_mb")]
    pub dedup_hash_mb: u32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            dedup: true,
            dedup_hash_mb: default_dedup_mb(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SeatConfig {
    /// Platsens namn, t.ex. "plats1". Bara bokstäver, siffror, - och _.
    pub name: String,
    /// Användaren (id) på platsen. Tom = samma som platsens namn.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Skärmens namn i Sway (t.ex. "HDMI-A-1"), eller "*" för första lediga skärm.
    #[serde(default = "default_output")]
    pub output: String,
    /// Skrivbordets upplösning. 0 = automatiskt (skärmens egen).
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    /// Hz. 0 = automatiskt (skärmens högsta för upplösningen).
    #[serde(default = "default_refresh")]
    pub refresh: u32,
    /// Variabel uppdateringsfrekvens: bilden följer spelets takt, upp till `refresh`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vrr: bool,
    /// Får en Moonlight-klient ändra skrivbordets upplösning till sin egen?
    #[serde(default, skip_serializing_if = "MoonlightResize::is_default")]
    pub moonlight_resize: MoonlightResize,
    /// Skrivbordet. Fylls i från användaren; i filen bara i äldre inställningar (`migrate`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Ljudutgång (PipeWire/Pulse-namn). Tom = automatiskt (skärmens HDMI/DP-ljud om möjligt).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audio_sink: String,
    /// Mikrofon (PipeWire/Pulse-namn). Tom = ingen, platsen kan då inte spela in något.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub microphone: String,
    /// Regler för vilka enheter som hör till platsen.
    #[serde(default)]
    pub devices: Vec<String>,
    /// Platsen får alla enheter som ingen regel pekar ut ("admin-skrivbordet").
    #[serde(default)]
    pub default: bool,
    /// Visa platsen på sin skärm när Woof startar (annars bara via Moonlight).
    #[serde(default = "default_true")]
    pub local: bool,
    /// Äldre inställning, ersatt av användarens inloggning (`migrate`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pin: String,
    /// AirPlay 2-mottagare med platsens namn. Kräver appen "Skrivbord". På wifi en plats i taget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub airplay: bool,
    /// Öppna Steam Big Picture ovanpå skrivbordet när det startar.
    #[serde(default)]
    pub big_picture: bool,
}

fn default_socket() -> String {
    "/run/wolf/wolf.sock".into()
}
fn default_wolf_config() -> String {
    "/var/lib/woof/wolf/cfg/config.toml".into()
}
fn default_timezone() -> String {
    "Europe/Stockholm".into()
}
fn default_app() -> String {
    "Skrivbord".into()
}
fn default_socket_dir() -> String {
    "/run/woof".into()
}
fn default_video_port() -> u16 {
    48100
}
fn default_audio_port() -> u16 {
    48200
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoonlightResize {
    /// Bara när platsens skärm inte är ansluten.
    #[default]
    NoScreen,
    Always,
    Never,
}

impl MoonlightResize {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn default_keyboard() -> String {
    "se".into()
}
fn default_language() -> String {
    "sv_SE.UTF-8".into()
}
fn default_listen() -> String {
    "0.0.0.0:8090".into()
}
fn default_auth_file() -> String {
    "/var/lib/woof/web-auth.json".into()
}
fn default_true() -> bool {
    true
}
fn default_screen_off() -> u32 {
    15
}
fn default_window_start() -> String {
    "02:00".into()
}
fn default_window_end() -> String {
    "03:00".into()
}
fn default_dedup_mb() -> u32 {
    512
}

/// Har konfigurationsfilen användare (se `Config::migrate`)?
pub fn has_users(text: &str) -> bool {
    text.lines().any(|l| l.trim() == "[[user]]")
}

/// "HH:MM" -> minuter efter midnatt.
pub fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}
fn default_output() -> String {
    "*".into()
}
fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}
fn default_refresh() -> u32 {
    60
}

/// Platsnamn som börjar så här är Woofs egna: skrivbord för användare utan fysisk plats.
pub const MOONLIGHT_SEAT: &str = "moonlight-";

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl SeatConfig {
    pub fn user(&self) -> &str {
        if self.user.is_empty() {
            &self.name
        } else {
            &self.user
        }
    }

    pub fn new_default(name: &str) -> Self {
        Self {
            name: name.into(),
            user: String::new(),
            output: default_output(),
            width: 0,
            height: 0,
            refresh: 0,
            vrr: false,
            moonlight_resize: MoonlightResize::default(),
            app: None,
            audio_sink: String::new(),
            microphone: String::new(),
            devices: vec![],
            default: true,
            local: true,
            pin: String::new(),
            airplay: false,
            big_picture: false,
        }
    }
}

impl Config {
    /// Läser konfigurationen. Saknas filen används standard: en plats som får allt.
    pub fn load(path: &Path) -> Result<Self> {
        let mut cfg: Config = if path.exists() {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("kunde inte läsa {}", path.display()))?;
            toml::from_str(&text).with_context(|| format!("fel i {}", path.display()))?
        } else {
            Config::default()
        };
        if cfg.seats.is_empty() {
            cfg.seats.push(SeatConfig::new_default("plats1"));
        }
        cfg.migrate();
        cfg.validate()?;
        Ok(cfg)
    }

    /// Äldre inställningar saknar användare: varje hemmapp som används blir en, med samma id.
    /// Platsens app och PIN följer med. Klienter får logga in i stället för att vara någon.
    pub fn migrate(&mut self) -> bool {
        if !self.users.is_empty() {
            return false;
        }
        for s in &mut self.seats {
            let id = s.user().to_string();
            let mut u = UserConfig {
                name: id.clone(),
                id: id.clone(),
                app: s.app.take().unwrap_or_default(),
                ..Default::default()
            };
            let pin = std::mem::take(&mut s.pin);
            if !pin.is_empty() {
                if let Ok(salt) = crate::secret::random_salt() {
                    u.hash = crate::secret::hash(&salt, &pin);
                    (u.salt, u.login) = (salt, LoginKind::Digits);
                }
            }
            s.user = id;
            self.users.push(u);
        }
        for c in &mut self.clients {
            let (id, app) = (std::mem::take(&mut c.user), std::mem::take(&mut c.app));
            if !id.is_empty() && !self.users.iter().any(|u| u.id == id) {
                self.users.push(UserConfig {
                    name: id.clone(),
                    id,
                    app,
                    ..Default::default()
                });
            }
        }
        true
    }

    pub fn user(&self, id: &str) -> Option<&UserConfig> {
        self.users.iter().find(|u| u.id == id)
    }

    /// Användarens namn, eller id om användaren inte finns.
    pub fn user_name(&self, id: &str) -> String {
        self.user(id).map_or(id, |u| &u.name).to_string()
    }

    /// Skrivbordet för en användare. None = standard.
    pub fn user_app(&self, id: &str) -> Option<String> {
        self.user(id)
            .map(|u| u.app.clone())
            .filter(|a| !a.is_empty())
    }

    /// Mappen där Wolf har användarnas hemmappar.
    pub fn homes(&self) -> std::path::PathBuf {
        Path::new(&self.wolf.config_file)
            .ancestors()
            .nth(2)
            .unwrap_or(Path::new("/var/lib/woof/wolf"))
            .to_path_buf()
    }

    /// Ett ledigt id för ett namn: varken använt eller med en kvarlämnad hemmapp.
    pub fn free_user_id(&self, name: &str) -> String {
        let base: String = name
            .to_lowercase()
            .chars()
            .filter_map(|c| match c {
                'å' | 'ä' => Some('a'),
                'ö' => Some('o'),
                'é' => Some('e'),
                ' ' | '-' | '_' => Some('-'),
                c if c.is_ascii_alphanumeric() => Some(c),
                _ => None,
            })
            .take(24)
            .collect();
        let base = base.trim_matches('-');
        let base = if base.is_empty() { "person" } else { base };
        (1..)
            .map(|n| match n {
                1 => base.to_string(),
                n => format!("{base}-{n}"),
            })
            .find(|id| {
                self.user(id).is_none()
                    && std::fs::symlink_metadata(self.homes().join(crate::wolf::seat_folder(id)))
                        .is_err()
            })
            .expect("oändlig följd")
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let header = "# Woof: platser och inställningar. Ändras enklast i webbgränssnittet.\n\
                      # Efter handändringar: sudo systemctl restart woof-seatd\n\n";
        let text = format!("{header}{}", toml::to_string_pretty(self)?);
        let tmp = path.with_extension("toml.tmp");
        // Filen har användarnas hashade koder: bara root ska kunna läsa den.
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::remove_file(&tmp).ok();
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?
            .write_all(text.as_bytes())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        let mut ids = std::collections::HashSet::new();
        let mut shown = std::collections::HashSet::new();
        for u in &self.users {
            anyhow::ensure!(
                valid_name(&u.id) && ids.insert(&u.id),
                "ogiltigt eller dubbelt användar-id '{}'",
                u.id
            );
            anyhow::ensure!(
                !u.name.trim().is_empty()
                    && u.name.trim() == u.name
                    && u.name.chars().count() <= 24
                    && !u.name.chars().any(char::is_control),
                "användarens namn ska vara 1–24 tecken"
            );
            anyhow::ensure!(
                shown.insert(u.name.to_lowercase()),
                "det finns redan en användare som heter '{}'",
                u.name
            );
            anyhow::ensure!(
                u.login == LoginKind::None || !u.hash.is_empty(),
                "'{}' saknar kod eller lösenord",
                u.name
            );
        }
        let mut names = std::collections::HashSet::new();
        let mut users = std::collections::HashSet::new();
        for s in &self.seats {
            anyhow::ensure!(
                valid_name(&s.name) && !s.name.starts_with(MOONLIGHT_SEAT),
                "ogiltigt platsnamn '{}' (bara a-z, 0-9, - och _)",
                s.name
            );
            anyhow::ensure!(
                names.insert(&s.name),
                "platsnamnet '{}' finns två gånger",
                s.name
            );
            anyhow::ensure!(
                self.user(s.user()).is_some(),
                "plats '{}': välj en användare",
                s.name
            );
            // Två platser kan inte dela hemmapp: Steam m.m. tål inte att köras från två håll.
            anyhow::ensure!(
                users.insert(s.user()),
                "användaren '{}' är vald på två platser",
                self.user_name(s.user())
            );
            anyhow::ensure!(
                ((s.width, s.height) == (0, 0)
                    || ((320..=7680).contains(&s.width) && (200..=4320).contains(&s.height)))
                    && (s.refresh == 0 || (24..=240).contains(&s.refresh)),
                "plats '{}': orimlig upplösning {}x{}@{}",
                s.name,
                s.width,
                s.height,
                s.refresh
            );
            for rule in &s.devices {
                crate::input::Rule::parse(rule).with_context(|| {
                    format!("plats '{}': ogiltig enhetsregel '{}'", s.name, rule)
                })?;
            }
        }
        anyhow::ensure!(
            self.seats.iter().filter(|s| s.default).count() <= 1,
            "högst en plats får vara admin-skrivbord (default = true)"
        );
        let ok_token = |s: &str| {
            s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-.@,".contains(c))
        };
        anyhow::ensure!(
            self.clients
                .iter()
                .all(|c| c.user.is_empty() || self.user(&c.user).is_some()),
            "en Moonlight-klient loggas in som en användare som inte finns"
        );
        anyhow::ensure!(
            !self.desktop.timezone.contains("..")
                && !self.desktop.timezone.starts_with('/')
                && self
                    .desktop
                    .timezone
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-+/".contains(c)),
            "ogiltig tidszon"
        );
        anyhow::ensure!(
            ok_token(&self.desktop.keyboard),
            "ogiltig tangentbordslayout"
        );
        anyhow::ensure!(
            ok_token(&self.desktop.keyboard_variant),
            "ogiltig tangentbordsvariant"
        );
        anyhow::ensure!(ok_token(&self.desktop.language), "ogiltigt språk");
        anyhow::ensure!(
            parse_hhmm(&self.updates.window_start).is_some()
                && parse_hhmm(&self.updates.window_end).is_some(),
            "tidsfönstret för uppdateringar ska anges som TT:MM"
        );
        anyhow::ensure!(
            (64..=8192).contains(&self.storage.dedup_hash_mb),
            "dedup-minnet ska vara 64–8192 MB"
        );
        Ok(())
    }

    /// Miljövariabler för språk och tangentbord, till appcontainrar och Wolf.
    pub fn locale_env(&self) -> Vec<String> {
        let d = &self.desktop;
        let mut env = vec![
            format!("XKB_DEFAULT_LAYOUT={}", d.keyboard),
            format!("LANG={}", d.language),
            format!("LC_ALL={}", d.language),
            // Bildladdaren glycin (GTK) kör annars bwrap, som inte fungerar i containern:
            // ikoner saknas och XFCE kraschar. Containern är sandlådan.
            "GLYCIN_DISABLE_SANDBOX=i-know-the-risks".to_string(),
        ];
        if let Some(lang) = d.language.split(['.', '@']).next() {
            env.push(format!("LANGUAGE={lang}"));
        }
        if !d.keyboard_variant.is_empty() {
            env.push(format!("XKB_DEFAULT_VARIANT={}", d.keyboard_variant));
        }
        env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_swedish_with_one_admin_seat() {
        let cfg = Config::load(Path::new("/finns/inte.toml")).unwrap();
        assert_eq!(cfg.desktop.keyboard, "se");
        assert_eq!(cfg.desktop.language, "sv_SE.UTF-8");
        assert_eq!(cfg.seats.len(), 1);
        assert!(cfg.seats[0].default);
        assert!(cfg.locale_env().contains(&"LANGUAGE=sv_SE".to_string()));
        assert!(cfg.seats[0].local);
        assert!(cfg.updates.automatic && cfg.storage.dedup);
        assert_eq!(parse_hhmm("02:30"), Some(150));
        assert_eq!(parse_hhmm("25:00"), None);
    }

    #[test]
    fn roundtrip() {
        let mut cfg = Config::load(Path::new("/finns/inte.toml")).unwrap();
        cfg.users.push(UserConfig {
            id: "anna".into(),
            name: "Anna Ö".into(),
            ..Default::default()
        });
        cfg.users[1].set_login(LoginKind::Digits, "9663").unwrap();
        cfg.seats.push(SeatConfig {
            name: "plats2".into(),
            user: "anna".into(),
            output: "DP-2".into(),
            default: false,
            devices: vec!["usb:046d:c52b".into()],
            ..SeatConfig::new_default("x")
        });
        let dir = std::env::temp_dir().join(format!("woof-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("seats.toml");
        cfg.save(&p).unwrap();
        let back = Config::load(&p).unwrap();
        assert_eq!(back.seats, cfg.seats);
        assert_eq!(back.users, cfg.users);
        assert!(back.users[1].check("9663") && !back.users[1].check("9664"));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn old_settings_become_users() {
        let mut cfg: Config = toml::from_str(
            "[[seat]]\nname='plats1'\napp='Skrivbord KDE'\npin='1234'\n\
             [[seat]]\nname='plats2'\nuser='anna'\n\
             [[client]]\nid='1'\nuser='bo'\napp='Skrivbord'\n[[client]]\nid='2'\nuser='anna'",
        )
        .unwrap();
        assert!(cfg.migrate() && !cfg.migrate());
        cfg.validate().unwrap();
        let ids: Vec<&str> = cfg.users.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(ids, ["plats1", "anna", "bo"]);
        assert_eq!(cfg.user_app("plats1").as_deref(), Some("Skrivbord KDE"));
        assert_eq!(cfg.user_app("anna"), None);
        assert!(cfg.users[0].check("1234") && !cfg.users[0].check(""));
        assert!(cfg.seats[0].app.is_none() && cfg.seats[0].pin.is_empty());
        assert_eq!(cfg.seats[0].user, "plats1");
        assert!(cfg.clients.iter().all(|c| c.user.is_empty()));
        assert_eq!(cfg.homes(), Path::new("/var/lib/woof/wolf"));
        assert_eq!(cfg.free_user_id("Anna"), "anna-2");
        assert_eq!(cfg.free_user_id("Åke Öst!"), "ake-ost");
        assert_eq!(cfg.free_user_id("../"), "person");
    }

    #[test]
    fn login_rules() {
        let mut u = UserConfig::default();
        assert!(u.check("vad som helst"));
        for bad in ["", "123", "12a4", "1234567890123"] {
            assert!(u.set_login(LoginKind::Digits, bad).is_err());
        }
        u.set_login(LoginKind::Digits, "1234").unwrap();
        u.set_login(LoginKind::Digits, "").unwrap();
        assert!(u.check("1234"));
        // Ny sort kräver ny kod.
        assert!(u.set_login(LoginKind::Password, "").is_err());
        assert!(u.set_login(LoginKind::Password, "med mellanslag").is_err());
        u.set_login(LoginKind::Password, "Hemligt1").unwrap();
        assert!(u.check("Hemligt1") && !u.check("1234"));
        u.set_login(LoginKind::None, "").unwrap();
        assert!(u.hash.is_empty());
    }

    #[test]
    fn rejects_bad_values() {
        let mut cfg = Config::load(Path::new("/finns/inte.toml")).unwrap();
        cfg.desktop.keyboard = "se; rm -rf /".into();
        assert!(cfg.validate().is_err());
    }
}
