//! Moonlight INPUT_DATA-paket, så som Wolfs `sessions/input` vill ha dem.
//! Format: games-on-whales.github.io/wolf/stable/protocols/input-data.html

pub const MOUSE_MOVE_REL: u32 = 0x0000_0007;
pub const MOUSE_BUTTON_DOWN: u32 = 0x0000_0008;
pub const MOUSE_BUTTON_UP: u32 = 0x0000_0009;
pub const KEY_DOWN: u32 = 0x0000_0003;
pub const KEY_UP: u32 = 0x0000_0004;
pub const MOUSE_SCROLL: u32 = 0x0000_000A;
pub const MOUSE_HSCROLL: u32 = 0x5500_0001;

pub const MOD_SHIFT: u8 = 0x01;
pub const MOD_CTRL: u8 = 0x02;
pub const MOD_ALT: u8 = 0x04;
pub const MOD_META: u8 = 0x08;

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
    fn hex() {
        assert_eq!(to_hex(&[0x06, 0x02, 0xAB]), "0602AB");
    }
}
