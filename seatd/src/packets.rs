//! Moonlight INPUT_DATA-paket, så som Wolfs `sessions/input` vill ha dem.
//! Format: games-on-whales.github.io/wolf/stable/protocols/input-data.html

pub const MOUSE_MOVE_REL: u32 = 0x0000_0007;
pub const MOUSE_BUTTON_DOWN: u32 = 0x0000_0008;
pub const MOUSE_BUTTON_UP: u32 = 0x0000_0009;
pub const KEY_DOWN: u32 = 0x0000_0003;
pub const KEY_UP: u32 = 0x0000_0004;
pub const MOUSE_SCROLL: u32 = 0x0000_000A;
pub const MOUSE_HSCROLL: u32 = 0x5500_0001;
pub const CONTROLLER_MULTI: u32 = 0x0000_000C;
pub const CONTROLLER_ARRIVAL: u32 = 0x5500_0004;

pub const MOD_SHIFT: u8 = 0x01;
pub const MOD_CTRL: u8 = 0x02;
pub const MOD_ALT: u8 = 0x04;
pub const MOD_META: u8 = 0x08;

// Handkontrollens knappar (Moonlight/XInput-bitar)
pub const PAD_DPAD_UP: u32 = 0x0001;
pub const PAD_DPAD_DOWN: u32 = 0x0002;
pub const PAD_DPAD_LEFT: u32 = 0x0004;
pub const PAD_DPAD_RIGHT: u32 = 0x0008;
pub const PAD_START: u32 = 0x0010;
pub const PAD_BACK: u32 = 0x0020;
pub const PAD_LEFT_STICK: u32 = 0x0040;
pub const PAD_RIGHT_STICK: u32 = 0x0080;
pub const PAD_LB: u32 = 0x0100;
pub const PAD_RB: u32 = 0x0200;
pub const PAD_HOME: u32 = 0x0400;
pub const PAD_A: u32 = 0x1000;
pub const PAD_B: u32 = 0x2000;
pub const PAD_X: u32 = 0x4000;
pub const PAD_Y: u32 = 0x8000;
pub const PAD_ALL_BUTTONS: u32 = 0xF7FF;

/// Huvud (typ 0x0206, längd) + storlek (big endian) + inmatningstyp (little endian) + data.
fn packet(input_type: u32, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(12 + data.len());
    v.extend_from_slice(&0x0206u16.to_le_bytes());
    v.extend_from_slice(&((8 + data.len()) as u16).to_le_bytes());
    v.extend_from_slice(&((4 + data.len()) as u32).to_be_bytes());
    v.extend_from_slice(&input_type.to_le_bytes());
    v.extend_from_slice(data);
    v
}

pub fn mouse_move_rel(dx: i16, dy: i16) -> Vec<u8> {
    let mut d = Vec::with_capacity(4);
    d.extend_from_slice(&dx.to_be_bytes());
    d.extend_from_slice(&dy.to_be_bytes());
    packet(MOUSE_MOVE_REL, &d)
}

/// Knapp: 1 vänster, 2 mitten, 3 höger, 4 sida, 5 extra.
pub fn mouse_button(button: u8, pressed: bool) -> Vec<u8> {
    packet(
        if pressed {
            MOUSE_BUTTON_DOWN
        } else {
            MOUSE_BUTTON_UP
        },
        &[button],
    )
}

/// 120 = ett hack på scrollhjulet, positivt uppåt.
pub fn mouse_scroll(amount: i16) -> Vec<u8> {
    let mut d = Vec::with_capacity(6);
    d.extend_from_slice(&amount.to_be_bytes());
    d.extend_from_slice(&amount.to_be_bytes());
    d.extend_from_slice(&[0, 0]);
    packet(MOUSE_SCROLL, &d)
}

pub fn mouse_hscroll(amount: i16) -> Vec<u8> {
    packet(MOUSE_HSCROLL, &amount.to_be_bytes())
}

/// `vk` är Windows-tangentkoden. Moonlight sätter alltid den höga biten.
pub fn key(vk: u16, pressed: bool, modifiers: u8) -> Vec<u8> {
    let code = (0x8000u16 | vk).to_le_bytes();
    let d = [0u8, code[0], code[1], modifiers, 0, 0];
    packet(if pressed { KEY_DOWN } else { KEY_UP }, &d)
}

/// En ny handkontroll ansluts (emuleras som Xbox-kontroll med analoga avtryckare).
pub fn controller_arrival(number: u8) -> Vec<u8> {
    let mut d = vec![
        number, 0x01, /* XBOX */
        0x01, /* analoga avtryckare */
    ];
    d.extend_from_slice(&PAD_ALL_BUTTONS.to_le_bytes());
    packet(CONTROLLER_ARRIVAL, &d)
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PadState {
    pub buttons: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

/// Handkontrollens hela läge. `active_mask` har en bit per ansluten kontroll;
/// en kontroll vars bit saknas kopplas bort av Wolf.
pub fn controller_multi(number: u16, active_mask: u16, s: &PadState) -> Vec<u8> {
    let mut d = Vec::with_capacity(26);
    d.extend_from_slice(&0x001Ai16.to_le_bytes()); // header_b
    d.extend_from_slice(&number.to_le_bytes());
    d.extend_from_slice(&active_mask.to_le_bytes());
    d.extend_from_slice(&0x0014i16.to_le_bytes()); // mid_b
    d.extend_from_slice(&((s.buttons & 0xFFFF) as u16).to_le_bytes());
    d.push(s.left_trigger);
    d.push(s.right_trigger);
    d.extend_from_slice(&s.lx.to_le_bytes());
    d.extend_from_slice(&s.ly.to_le_bytes());
    d.extend_from_slice(&s.rx.to_le_bytes());
    d.extend_from_slice(&s.ry.to_le_bytes());
    d.extend_from_slice(&0x009Ci16.to_le_bytes()); // tail_a
    d.extend_from_slice(&((s.buttons >> 16) as u16).to_le_bytes()); // buttonFlags2
    d.extend_from_slice(&0x0055i16.to_le_bytes()); // tailB
    packet(CONTROLLER_MULTI, &d)
}

pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xF) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exemplen nedan är byte för byte från Wolfs protokolldokumentation (input-data.adoc).

    #[test]
    fn rel_move_matches_docs() {
        assert_eq!(
            mouse_move_rel(-1, 0),
            vec![
                0x06, 0x02, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x08, 0x07, 0x00, 0x00, 0x00, 0xFF, 0xFF,
                0x00, 0x00
            ]
        );
    }

    #[test]
    fn button_matches_docs() {
        assert_eq!(
            mouse_button(1, true),
            vec![0x06, 0x02, 0x09, 0x00, 0x00, 0x00, 0x00, 0x05, 0x08, 0x00, 0x00, 0x00, 0x01]
        );
    }

    #[test]
    fn key_matches_docs() {
        // Vänster Alt nedtryckt med ALT-modifierare
        assert_eq!(
            key(0xA4, true, MOD_ALT),
            vec![
                0x06, 0x02, 0x0E, 0x00, 0x00, 0x00, 0x00, 0x0A, 0x03, 0x00, 0x00, 0x00, 0x00, 0xA4,
                0x80, 0x04, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn controller_sizes_match_wolf_structs() {
        // CONTROLLER_ARRIVAL_PACKET: 3 byte + uint32 = 7 byte data
        assert_eq!(controller_arrival(0).len(), 12 + 7);
        // CONTROLLER_MULTI_PACKET: 26 byte data (packad struct i Wolf)
        let p = controller_multi(
            1,
            0b11,
            &PadState {
                buttons: PAD_A | PAD_LB,
                ..Default::default()
            },
        );
        assert_eq!(p.len(), 12 + 26);
        assert_eq!(&p[14..16], &[1, 0]); // controller_number
        assert_eq!(&p[16..18], &[3, 0]); // active mask
        assert_eq!(&p[20..22], &[0x00, 0x11]); // A|LB = 0x1100 little endian
    }

    #[test]
    fn hex() {
        assert_eq!(to_hex(&[0x06, 0x02, 0xAB]), "0602AB");
    }
}
