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
    /// Vilken användare varje Moonlight-klient är.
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
    /// Användaren vars skrivbord klienten öppnar. Tom = admin-platsens (annars första platsens).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Skrivbord för en användare som inte har någon fysisk plats. Tom = standard.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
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
    /// Användaren (hemmappen) på platsen. Tom = samma som platsens namn.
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
    /// Wolf-app för just den här platsen (annars [wolf].app).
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
    /// PIN (siffror) som Moonlight-klienter måste ange för att hoppa in i platsen. Tom = ingen.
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
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let header = "# Woof: platser och inställningar. Ändras enklast i webbgränssnittet.\n\
                      # Efter handändringar: sudo systemctl restart woof-seatd\n\n";
        let text = format!("{header}{}", toml::to_string_pretty(self)?);
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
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
                valid_name(s.user()),
                "ogiltigt användarnamn '{}' (bara a-z, 0-9, - och _)",
                s.user
            );
            // Två platser kan inte dela hemmapp: Steam m.m. tål inte att köras från två håll.
            anyhow::ensure!(
                users.insert(s.user()),
                "användaren '{}' är vald på två platser",
                s.user()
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
            anyhow::ensure!(
                s.pin.len() <= 8 && s.pin.chars().all(|c| c.is_ascii_digit()),
                "plats '{}': PIN får bara innehålla siffror (högst 8)",
                s.name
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
                .all(|c| c.user.is_empty() || valid_name(&c.user)),
            "ogiltigt användarnamn för en Moonlight-klient (bara a-z, 0-9, - och _)"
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
        cfg.seats.push(SeatConfig {
            name: "plats2".into(),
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
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rejects_bad_values() {
        let mut cfg = Config::load(Path::new("/finns/inte.toml")).unwrap();
        cfg.desktop.keyboard = "se; rm -rf /".into();
        assert!(cfg.validate().is_err());
    }
}
