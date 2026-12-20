//! Hitta tangentbord, möss och handkontroller, avgöra vilken plats de hör till, ta över
//! dem exklusivt (EVIOCGRAB) och skicka deras händelser till rätt Wolf-session.

use crate::keymap::linux_to_vk;
use crate::packets::{self, PadState};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

// Händelsetyper och koder från linux/input-event-codes.h
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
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
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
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
    /// Handkontroller: (kontrollnummer, platsens mask över anslutna kontroller).
    pub pad: Option<(u16, Arc<AtomicU16>)>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Väntar på händelser i högst `timeout_ms`. Sant om det finns något att läsa.
fn wait_readable(fd: i32, timeout_ms: i32) -> bool {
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

    let mut pad = ctx.pad.as_ref().map(|_| GamepadTranslator::new(&dev));
    if let (Some((num, mask)), Some(_)) = (&ctx.pad, &pad) {
        let m = mask.fetch_or(1 << num, Ordering::SeqCst) | (1 << num);
        ctx.tx
            .send(Outgoing::Packet(packets::controller_arrival(*num as u8)))?;
        ctx.tx.send(Outgoing::Packet(packets::controller_multi(
            *num,
            m,
            &PadState::default(),
        )))?;
    }

    let result = read_loop(&mut dev, fd, &ctx, pad.as_mut());

    if let Some((num, mask)) = &ctx.pad {
        let m = mask.fetch_and(!(1 << num), Ordering::SeqCst) & !(1 << num);
        let _ = ctx.tx.send(Outgoing::Packet(packets::controller_multi(
            *num,
            m,
            &PadState::default(),
        )));
    }
    let _ = dev.ungrab();
    result
}

fn read_loop(
    dev: &mut evdev::Device,
    fd: i32,
    ctx: &DeviceCtx,
    mut pad: Option<&mut GamepadTranslator>,
) -> Result<()> {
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
            if (ty == EV_KEY && value == 1) || ty == EV_REL || (ty == EV_ABS && pad.is_some()) {
                ctx.activity.store(now_ms(), Ordering::Relaxed);
            }

            if let Some(p) = pad.as_deref_mut() {
                if ty == EV_SYN && code == SYN_REPORT {
                    if let Some(state) = p.take_changed() {
                        let (num, mask) = ctx.pad.as_ref().expect("pad");
                        let m = mask.load(Ordering::SeqCst) | (1 << num);
                        ctx.tx
                            .send(Outgoing::Packet(packets::controller_multi(*num, m, &state)))?;
                    }
                } else {
                    p.handle(ty, code, value);
                }
                continue;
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

/// Översätter en Linux-handkontroll (Xbox-layout enligt kärnans gamepad-standard)
/// till Moonlights kontrolläge.
pub struct GamepadTranslator {
    ranges: HashMap<u16, (i32, i32)>,
    state: PadState,
    last: PadState,
    hat_x: i32,
    hat_y: i32,
    analog_lt: bool,
    analog_rt: bool,
}

impl GamepadTranslator {
    pub fn new(dev: &evdev::Device) -> Self {
        let mut ranges = HashMap::new();
        if let Ok(infos) = dev.get_absinfo() {
            for (axis, info) in infos {
                ranges.insert(axis.0, (info.minimum(), info.maximum()));
            }
        }
        Self::with_ranges(ranges)
    }

    pub fn with_ranges(ranges: HashMap<u16, (i32, i32)>) -> Self {
        let has = |a: u16| ranges.contains_key(&a);
        let analog_lt = has(ABS_Z) || has(ABS_BRAKE);
        let analog_rt = has(ABS_RZ) || has(ABS_GAS);
        Self {
            ranges,
            state: PadState::default(),
            last: PadState {
                buttons: u32::MAX,
                ..Default::default()
            },
            hat_x: 0,
            hat_y: 0,
            analog_lt,
            analog_rt,
        }
    }

    fn stick(&self, axis: u16, value: i32, invert: bool) -> i16 {
        let (min, max) = self.ranges.get(&axis).copied().unwrap_or((-32768, 32767));
        if max <= min {
            return 0;
        }
        let norm = ((value - min) as i64 * 65535 / (max - min) as i64 - 32768) as i32;
        let norm = if invert { -norm - 1 } else { norm };
        clamp16(norm)
    }

    fn trigger(&self, axis: u16, value: i32) -> u8 {
        let (min, max) = self.ranges.get(&axis).copied().unwrap_or((0, 255));
        if max <= min {
            return 0;
        }
        (((value - min).max(0) as i64 * 255) / (max - min) as i64).clamp(0, 255) as u8
    }

    pub fn handle(&mut self, ty: u16, code: u16, value: i32) {
        match ty {
            EV_KEY => {
                let bit = match code {
                    BTN_SOUTH => packets::PAD_A,
                    BTN_EAST => packets::PAD_B,
                    BTN_NORTH => packets::PAD_Y,
                    BTN_WEST => packets::PAD_X,
                    BTN_TL => packets::PAD_LB,
                    BTN_TR => packets::PAD_RB,
                    BTN_SELECT => packets::PAD_BACK,
                    BTN_START => packets::PAD_START,
                    BTN_MODE => packets::PAD_HOME,
                    BTN_THUMBL => packets::PAD_LEFT_STICK,
                    BTN_THUMBR => packets::PAD_RIGHT_STICK,
                    BTN_DPAD_UP => packets::PAD_DPAD_UP,
                    BTN_DPAD_DOWN => packets::PAD_DPAD_DOWN,
                    BTN_DPAD_LEFT => packets::PAD_DPAD_LEFT,
                    BTN_DPAD_RIGHT => packets::PAD_DPAD_RIGHT,
                    BTN_TL2 if !self.analog_lt => {
                        self.state.left_trigger = if value != 0 { 255 } else { 0 };
                        return;
                    }
                    BTN_TR2 if !self.analog_rt => {
                        self.state.right_trigger = if value != 0 { 255 } else { 0 };
                        return;
                    }
                    _ => return,
                };
                if value != 0 {
                    self.state.buttons |= bit;
                } else {
                    self.state.buttons &= !bit;
                }
            }
            EV_ABS => match code {
                ABS_X => self.state.lx = self.stick(code, value, false),
                ABS_Y => self.state.ly = self.stick(code, value, true),
                ABS_RX => self.state.rx = self.stick(code, value, false),
                ABS_RY => self.state.ry = self.stick(code, value, true),
                ABS_Z | ABS_BRAKE => self.state.left_trigger = self.trigger(code, value),
                ABS_RZ | ABS_GAS => self.state.right_trigger = self.trigger(code, value),
                ABS_HAT0X => {
                    self.hat_x = value.signum();
                    self.apply_hat();
                }
                ABS_HAT0Y => {
                    self.hat_y = value.signum();
                    self.apply_hat();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn apply_hat(&mut self) {
        let dpad = packets::PAD_DPAD_UP
            | packets::PAD_DPAD_DOWN
            | packets::PAD_DPAD_LEFT
            | packets::PAD_DPAD_RIGHT;
        self.state.buttons &= !dpad;
        if self.hat_x < 0 {
            self.state.buttons |= packets::PAD_DPAD_LEFT;
        }
        if self.hat_x > 0 {
            self.state.buttons |= packets::PAD_DPAD_RIGHT;
        }
        if self.hat_y < 0 {
            self.state.buttons |= packets::PAD_DPAD_UP;
        }
        if self.hat_y > 0 {
            self.state.buttons |= packets::PAD_DPAD_DOWN;
        }
    }

    /// Nytt läge sedan förra gången, eller None om inget ändrats.
    pub fn take_changed(&mut self) -> Option<PadState> {
        if self.state != self.last {
            self.last = self.state;
            Some(self.state)
        } else {
            None
        }
    }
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

    #[test]
    fn gamepad_translation() {
        let mut ranges = HashMap::new();
        ranges.insert(ABS_X, (-32768, 32767));
        ranges.insert(ABS_Y, (-32768, 32767));
        ranges.insert(ABS_Z, (0, 1023));
        let mut g = GamepadTranslator::with_ranges(ranges);
        g.handle(EV_KEY, BTN_SOUTH, 1);
        g.handle(EV_ABS, ABS_Y, -32768); // spaken uppåt
        g.handle(EV_ABS, ABS_Z, 1023);
        g.handle(EV_ABS, ABS_HAT0X, -1);
        let s = g.take_changed().unwrap();
        assert_eq!(s.buttons, packets::PAD_A | packets::PAD_DPAD_LEFT);
        assert_eq!(s.ly, 32767); // uppåt är positivt i Moonlight
        assert_eq!(s.left_trigger, 255);
        assert!(g.take_changed().is_none());
        g.handle(EV_KEY, BTN_SOUTH, 0);
        assert_eq!(g.take_changed().unwrap().buttons, packets::PAD_DPAD_LEFT);
    }
}
