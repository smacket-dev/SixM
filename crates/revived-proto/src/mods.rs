//! SixM v0.5 (protocol 19): the client mods a player's game reports when a server asks (docs/sixm/client-mods.md).
//!
//! Only a server with a mod policy asks ([`crate::Message::ModsRequest`]), once the player's identity is proven and
//! before anything else of the join. The game answers with one [`crate::Message::ModsReport`] per
//! [`MAX_MODS_PER_MSG`] mods. Nothing here is proof: a modified game can report whatever it likes.

use crate::codec::{Error, Reader, Result, Writer};

/// Longest mod name (its file name) on the wire, in bytes.
pub const MAX_MOD_NAME: usize = 80;
/// Mods in one report message (each at most 113 bytes, so a full message stays under `MAX_PACKET`).
pub const MAX_MODS_PER_MSG: usize = 8;
/// Most mods a game reports. One with more says so in `total`, and the server refuses it.
pub const MAX_MODS: usize = 128;

/// One mod loaded in a player's game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEntry {
    /// File name, such as `trainer.asi`.
    pub name: String,
    /// SHA-256 of the file; all zeros when the game couldn't read it.
    pub sha256: [u8; 32],
}

/// How many report messages `total` mods take (one even for none, so "no mods" is an answer too).
pub fn report_parts(total: usize) -> usize {
    total.min(MAX_MODS).div_ceil(MAX_MODS_PER_MSG).max(1)
}

/// A name that fits: a longer one loses its middle, so rules for how names start and end (`*.asi`) still match.
fn wire_name(name: &str) -> String {
    const TAIL: usize = 24;
    const CUT: &str = "...";
    if name.len() <= MAX_MOD_NAME {
        return name.into();
    }
    let mut head = MAX_MOD_NAME - TAIL - CUT.len();
    while !name.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = name.len() - TAIL;
    while !name.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}{CUT}{}", &name[..head], &name[tail..])
}

impl ModEntry {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.str(&wire_name(&self.name), MAX_MOD_NAME);
        w.bytes(&self.sha256);
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { name: r.str(MAX_MOD_NAME)?, sha256: r.array()? })
    }
}

/// Checks a report message's counts: `part` exists for `total`, and holds exactly the mods that part should.
pub(crate) fn check_part(total: u16, part: u8, count: usize) -> Result<()> {
    let listed = usize::from(total).min(MAX_MODS);
    let part = usize::from(part);
    if part >= report_parts(listed) || count != (listed - part * MAX_MODS_PER_MSG).min(MAX_MODS_PER_MSG) {
        return Err(Error::BadValue("mod report part"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_keep_their_start_and_extension() {
        for name in ["a".repeat(200) + ".asi", "é".repeat(90) + "x.asi", "日".repeat(60) + ".asi"] {
            let cut = wire_name(&name);
            assert!(cut.len() <= MAX_MOD_NAME && cut.ends_with(".asi") && cut.contains("..."), "{cut}");
            assert_eq!(cut.chars().next(), name.chars().next());
        }
        assert_eq!(wire_name("trainer.asi"), "trainer.asi");
    }
}
