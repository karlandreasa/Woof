//! Hitta tangentbord, möss och handkontroller, avgöra vilken plats de hör till, ta över
//! dem exklusivt (EVIOCGRAB) och skicka deras händelser till rätt Wolf-session.
//! Handkontroller tas inte över utan läggs in i skrivbordet (se `pad.rs`).

use crate::keymap::linux_to_vk;
use crate::packets;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

// Händelsetyper och koder från linux/input-event-codes.h
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
const REL_WHEEL_HI_RES: u16 = 0x0b;
const REL_HWHEEL_HI_RES: u16 = 0x0c;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;
const BTN_SOUTH: u16 = 0x130;
const KEY_A: u16 = 30;
const KEY_DELETE: u16 = 111;
const KEY_F1: u16 = 59;
const KEY_F6: u16 = 64;
const KEY_LEFTCTRL: u16 = 29;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT: u16 = 56;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_LEFTMETA: u16 = 125;
const KEY_RIGHTMETA: u16 = 126;

/// En regel från seats.toml som pekar ut enheter.
#[derive(Debug, Clone)]
pub enum Rule {
    /// Namn i /dev/input/by-id (följer enheten mellan datorer, om den har serienummer).
    ById(String),
    /// Namn i /dev/input/by-path (fysisk USB-port, gäller bara på den här datorn).
    ByPath(String),
    /// usb:VVVV:PPPP[:serienummer]
    Usb {
        vendor: u16,
        product: u16,
        serial: Option<String>,
    },
    /// Enhetens namn, t.ex. "Logitech USB Receiver".
    Name(String),
}

impl Rule {
    pub fn parse(s: &str) -> Result<Rule> {
        let (kind, rest) = s
            .split_once(':')
            .context("regeln saknar typ (by-id:, by-path:, usb: eller name:)")?;
        Ok(match kind {
            "by-id" => Rule::ById(rest.to_string()),
            "by-path" => Rule::ByPath(rest.to_string()),
            "name" => Rule::Name(rest.to_string()),
            "usb" => {
                let mut parts = rest.splitn(3, ':');
                let vendor = u16::from_str_radix(parts.next().unwrap_or(""), 16)
                    .context("ogiltigt tillverkar-id")?;
                let product = u16::from_str_radix(parts.next().unwrap_or(""), 16)
                    .context("ogiltigt produkt-id")?;
                let serial = parts.next().map(str::to_string);
                Rule::Usb {
                    vendor,
                    product,
                    serial,
                }
            }
            other => bail!("okänd regeltyp '{other}'"),
        })
    }

    pub fn matches(&self, d: &DeviceInfo) -> bool {
        match self {
            Rule::ById(p) => d.by_id.iter().any(|n| wildcard(p, n)),
            Rule::ByPath(p) => d.by_path.iter().any(|n| wildcard(p, n)),
            Rule::Name(p) => wildcard(p, &d.name),
            Rule::Usb {
                vendor,
                product,
                serial,
            } => {
                d.vendor == *vendor
                    && d.product == *product
                    && serial.as_ref().is_none_or(|s| wildcard(s, &d.uniq))
            }
        }
    }
}

/// Enkel jokertecken-matchning: * = valfritt antal tecken, ? = ett tecken.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceInfo {
    pub path: PathBuf,
    pub name: String,
    pub by_id: Vec<String>,
    pub by_path: Vec<String>,
    pub vendor: u16,
    pub product: u16,
    pub uniq: String,
    pub keyboard: bool,
    pub mouse: bool,
    pub gamepad: bool,
}

impl DeviceInfo {
    pub fn kind(&self) -> &'static str {
        match (self.keyboard, self.mouse, self.gamepad) {
            (_, _, true) => "handkontroll",
            (true, true, _) => "tangentbord+mus",
            (true, false, _) => "tangentbord",
            _ => "mus",
        }
    }

    /// Regel som pekar ut just den här enheten (följer med mellan datorer).
    pub fn device_rule(&self) -> String {
        if self.uniq.is_empty() {
            format!("usb:{:04x}:{:04x}", self.vendor, self.product)
        } else {
            format!("usb:{:04x}:{:04x}:{}", self.vendor, self.product, self.uniq)
        }
    }

    /// Regel för USB-porten enheten sitter i (bara den här datorn).
    pub fn port_rule(&self) -> Option<String> {
        // pci-0000:00:14.0-usb-0:2.1:1.0-event-kbd -> pci-0000:00:14.0-usb-0:2.1:*
        let p = self.by_path.first()?;
        let usb = p.find("-usb-")?;
        let rest = &p[usb + 5..];
        let mut parts = rest.splitn(3, ':');
        let (bus, port) = (parts.next()?, parts.next()?);
        Some(format!("by-path:{}-usb-{bus}:{port}:*", &p[..usb]))
    }
}

fn links_to(dir: &str, target: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if let Ok(real) = std::fs::canonicalize(e.path()) {
                if real == target {
                    out.push(e.file_name().to_string_lossy().to_string());
                }
            }
        }
    }
    out.sort();
    out
}

/// Alla tangentbord, möss och handkontroller som finns just nu.
pub fn scan() -> Vec<DeviceInfo> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/dev/input") else {
        return out;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("event"))
        })
        .collect();
    paths.sort();
    for path in paths {
        let Ok(dev) = evdev::Device::open(&path) else {
            continue;
        };
        let keys = dev.supported_keys();
        let gamepad = keys.is_some_and(|k| k.contains(evdev::KeyCode(BTN_SOUTH)));
        let keyboard = !gamepad && keys.is_some_and(|k| k.contains(evdev::KeyCode(KEY_A)));
        let mouse = !gamepad
            && dev
                .supported_relative_axes()
                .is_some_and(|r| r.contains(evdev::RelativeAxisCode(REL_X)));
        if !keyboard && !mouse && !gamepad {
            continue;
        }
        let name = dev.name().unwrap_or("").to_string();
        // Wolfs egna virtuella enheter (och andra virtuella) ska aldrig tas över.
        if dev.input_id().bus_type().0 == 0x06 /* BUS_VIRTUAL */
            || dev.input_id().vendor() == 0xAB00 /* Wolf/inputtino */
            || name.starts_with("Wolf ")
        {
            continue;
        }
        let real = std::fs::canonicalize(&path).unwrap_or(path.clone());
        out.push(DeviceInfo {
            by_id: links_to("/dev/input/by-id", &real),
            by_path: links_to("/dev/input/by-path", &real),
            vendor: dev.input_id().vendor(),
            product: dev.input_id().product(),
            uniq: dev.unique_name().unwrap_or("").to_string(),
            name,
            keyboard,
            mouse,
            gamepad,
            path: real,
        });
    }
    out
}

/// Vilken plats (index) en enhet hör till: först sparade regler, sedan admin-platsen.
pub fn assign(d: &DeviceInfo, seats: &[(Vec<Rule>, bool)]) -> Option<usize> {
    seats
        .iter()
        .position(|(rules, _)| rules.iter().any(|r| r.matches(d)))
        .or_else(|| seats.iter().position(|(_, is_default)| *is_default))
}

/// Ett meddelande till platsens sändartråd.
pub enum Outgoing {
    MouseMove(i32, i32),
    Packet(Vec<u8>),
}

/// Kortkommandon som Woof själv tar hand om i stället för att skicka vidare.
#[derive(Debug, Clone)]
pub enum Hotkey {
    /// Ctrl+Alt+Delete: aktivitetshanteraren (två gånger: starta om platsen).
    CtrlAltDel { seat: String },
    /// Ctrl+Alt+F1..F6: byt till textkonsol.
    SwitchVt(u16),
}

pub struct DeviceCtx {
    pub seat: String,
    pub tx: Sender<Outgoing>,
    pub hotkeys: Sender<Hotkey>,
    pub stop: Arc<AtomicBool>,
    /// Senaste aktivitet (ms sedan epoch), för "identifiera" i webbgränssnittet.
    pub activity: Arc<AtomicU64>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Väntar på händelser i högst `timeout_ms`. Sant om det finns något att läsa.
pub fn wait_readable(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let r = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    r > 0
}

/// Läser en enhet exklusivt och översätter händelserna. Returnerar när enheten
/// försvinner eller `stop` sätts (då släpps enheten).
pub fn forward_device(path: &Path, ctx: DeviceCtx) -> Result<()> {
    let mut dev =
        evdev::Device::open(path).with_context(|| format!("kan inte öppna {}", path.display()))?;
    dev.grab()
        .with_context(|| format!("kan inte ta över {}", path.display()))?;
    let fd = dev.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }

    let result = read_loop(&mut dev, fd, &ctx);
    let _ = dev.ungrab();
    result
}

fn read_loop(dev: &mut evdev::Device, fd: i32, ctx: &DeviceCtx) -> Result<()> {
    let mut held: HashMap<u16, bool> = HashMap::new();
    let mut swallowed: Vec<u16> = Vec::new();
    let (mut dx, mut dy) = (0i32, 0i32);
    let (mut hires_v, mut hires_h) = (false, false);
    let on = |held: &HashMap<u16, bool>, k: u16| *held.get(&k).unwrap_or(&false);

    while !ctx.stop.load(Ordering::Relaxed) {
        if !wait_readable(fd, 250) {
            continue;
        }
        let events: Vec<evdev::InputEvent> = match dev.fetch_events() {
            Ok(evs) => evs.collect(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e.into()),
        };
        for ev in events {
            let (ty, code, value) = (ev.event_type().0, ev.code(), ev.value());
            if (ty == EV_KEY && value == 1) || ty == EV_REL {
                ctx.activity.store(now_ms(), Ordering::Relaxed);
            }

            match ty {
                EV_REL => match code {
                    REL_X => dx += value,
                    REL_Y => dy += value,
                    REL_WHEEL_HI_RES => {
                        hires_v = true;
                        ctx.tx
                            .send(Outgoing::Packet(packets::mouse_scroll(clamp16(value))))?;
                    }
                    REL_WHEEL if !hires_v => {
                        ctx.tx.send(Outgoing::Packet(packets::mouse_scroll(clamp16(
                            value * 120,
                        ))))?;
                    }
                    REL_HWHEEL_HI_RES => {
                        hires_h = true;
                        ctx.tx
                            .send(Outgoing::Packet(packets::mouse_hscroll(clamp16(value))))?;
                    }
                    REL_HWHEEL if !hires_h => {
                        ctx.tx
                            .send(Outgoing::Packet(packets::mouse_hscroll(clamp16(
                                value * 120,
                            ))))?;
                    }
                    _ => {}
                },
                EV_KEY => {
                    if value == 2 {
                        continue; // autorepetition sköts av skrivbordet i sessionen
                    }
                    let pressed = value == 1;
                    let button = match code {
                        BTN_LEFT => Some(1),
                        BTN_MIDDLE => Some(2),
                        BTN_RIGHT => Some(3),
                        BTN_SIDE => Some(4),
                        BTN_EXTRA => Some(5),
                        _ => None,
                    };
                    if let Some(b) = button {
                        flush_move(&ctx.tx, &mut dx, &mut dy)?;
                        ctx.tx
                            .send(Outgoing::Packet(packets::mouse_button(b, pressed)))?;
                        continue;
                    }

                    // Woofs egna kortkommandon. Tangenten skickas inte vidare (inte heller när den släpps).
                    let ctrl = on(&held, KEY_LEFTCTRL) || on(&held, KEY_RIGHTCTRL);
                    let alt = on(&held, KEY_LEFTALT) || on(&held, KEY_RIGHTALT);
                    if pressed
                        && ctrl
                        && alt
                        && (code == KEY_DELETE || (KEY_F1..=KEY_F6).contains(&code))
                    {
                        let hk = if code == KEY_DELETE {
                            Hotkey::CtrlAltDel {
                                seat: ctx.seat.clone(),
                            }
                        } else {
                            Hotkey::SwitchVt(code - KEY_F1 + 1)
                        };
                        let _ = ctx.hotkeys.send(hk);
                        swallowed.push(code);
                        continue;
                    }
                    if !pressed {
                        if let Some(i) = swallowed.iter().position(|c| *c == code) {
                            swallowed.remove(i);
                            continue;
                        }
                    }

                    if let Some(vk) = linux_to_vk(code) {
                        held.insert(code, pressed);
                        ctx.tx.send(Outgoing::Packet(packets::key(
                            vk,
                            pressed,
                            modifiers(&held),
                        )))?;
                    }
                }
                EV_SYN if code == SYN_REPORT => flush_move(&ctx.tx, &mut dx, &mut dy)?,
                _ => {}
            }
        }
    }
    Ok(())
}

fn modifiers(held: &HashMap<u16, bool>) -> u8 {
    let on = |k: u16| *held.get(&k).unwrap_or(&false);
    let mut m = 0;
    if on(KEY_LEFTSHIFT) || on(KEY_RIGHTSHIFT) {
        m |= packets::MOD_SHIFT;
    }
    if on(KEY_LEFTCTRL) || on(KEY_RIGHTCTRL) {
        m |= packets::MOD_CTRL;
    }
    if on(KEY_LEFTALT) || on(KEY_RIGHTALT) {
        m |= packets::MOD_ALT;
    }
    if on(KEY_LEFTMETA) || on(KEY_RIGHTMETA) {
        m |= packets::MOD_META;
    }
    m
}

fn flush_move(tx: &Sender<Outgoing>, dx: &mut i32, dy: &mut i32) -> Result<()> {
    if *dx != 0 || *dy != 0 {
        tx.send(Outgoing::MouseMove(*dx, *dy))?;
        *dx = 0;
        *dy = 0;
    }
    Ok(())
}

pub fn clamp16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev() -> DeviceInfo {
        DeviceInfo {
            path: "/dev/input/event5".into(),
            name: "Logitech USB Receiver".into(),
            by_id: vec!["usb-Logitech_USB_Receiver-event-mouse".into()],
            by_path: vec!["pci-0000:00:14.0-usb-0:2.1:1.0-event-mouse".into()],
            vendor: 0x046d,
            product: 0xc52b,
            uniq: "".into(),
            keyboard: false,
            mouse: true,
            gamepad: false,
        }
    }

    #[test]
    fn wildcard_works() {
        assert!(wildcard(
            "usb-Logitech*-event-kbd",
            "usb-Logitech_USB_Receiver-event-kbd"
        ));
        assert!(wildcard("*", "vad som helst"));
        assert!(wildcard(
            "pci-0000:00:14.0-usb-0:2.?:1.0-event-*",
            "pci-0000:00:14.0-usb-0:2.1:1.0-event-mouse"
        ));
        assert!(!wildcard(
            "usb-Dell*",
            "usb-Logitech_USB_Receiver-event-kbd"
        ));
    }

    #[test]
    fn rules_parse_and_match() {
        let d = dev();
        assert!(Rule::parse("usb:046d:c52b").unwrap().matches(&d));
        assert!(!Rule::parse("usb:046d:c52b:ABC").unwrap().matches(&d));
        assert!(Rule::parse("by-path:pci-0000:00:14.0-usb-0:2.1:*")
            .unwrap()
            .matches(&d));
        assert!(Rule::parse("by-id:usb-Logitech*").unwrap().matches(&d));
        assert!(Rule::parse("name:Logitech*").unwrap().matches(&d));
        assert!(Rule::parse("bogus:x").is_err());

        let seats = vec![
            (vec![Rule::parse("usb:1234:5678").unwrap()], false),
            (vec![], true),
            (vec![Rule::parse("usb:046d:c52b").unwrap()], false),
        ];
        assert_eq!(assign(&d, &seats), Some(2)); // regel går före admin-platsen
        let other = DeviceInfo {
            vendor: 0x1111,
            ..d.clone()
        };
        assert_eq!(assign(&other, &seats), Some(1)); // admin-platsen
        assert_eq!(assign(&other, &seats[..1]), None); // ingen admin-plats
    }

    #[test]
    fn generated_rules_match_their_device() {
        let d = dev();
        assert_eq!(d.device_rule(), "usb:046d:c52b");
        let port = d.port_rule().unwrap();
        assert_eq!(port, "by-path:pci-0000:00:14.0-usb-0:2.1:*");
        assert!(Rule::parse(&port).unwrap().matches(&d));
        assert!(Rule::parse(&d.device_rule()).unwrap().matches(&d));
    }
}
