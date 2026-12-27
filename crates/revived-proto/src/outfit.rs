//! SixM v0.4 (protocol 35): outfits scripts put on players (docs/sixm/clothing.md).
//!
//! GTA VI dresses a ped from a list of items, each a `[hash, variant]` pair ([`Item`]); there are no component and
//! drawable numbers. A player's game reports the list its own ped wears (`Event::Outfit`), and the server relays it. A
//! server script's outfit goes to that player's game as `Event::Dress`, under a revision; the game puts it on, again on
//! every new body, and answers once with `Event::Dressed`.

use crate::codec::{Error, Reader, Result, Writer};
use crate::MAX_OUTFIT;

/// An item of clothing and which variant of it.
pub type Item = [u32; 2];

/// The first word of the part a game may add behind the items it reports ("RVO1"): references to outfit assets of its
/// own (docs/protocol.md "Outfit asset references"). It is no item.
pub const EXT: u32 = 0x5256_4F31;
/// The variant most items have when nothing else is said, as the game's own captures show it.
pub const DEFAULT_VARIANT: u32 = 0x44E2_1C90;
/// Longest reason in a [`crate::Event::Dressed`], in bytes.
pub const MAX_WHY: usize = 120;

/// What came of an outfit.
pub mod dressed {
    /// The player wears it, but for the items its game doesn't have.
    pub const WORN: u8 = 0;
    /// This game can't dress a ped, now or later in the session.
    pub const OFF: u8 = 1;
    /// The game tried and it didn't happen.
    pub const FAILED: u8 = 2;
}

/// The items of a reported list, without the part behind them.
pub fn items(list: &[Item]) -> &[Item] {
    &list[..list.iter().position(|[h, _]| *h == EXT).unwrap_or(list.len())]
}

/// An outfit a script may ask for: 1 to [`MAX_OUTFIT`] items, none of them 0 or [`EXT`].
pub fn valid(items: &[Item]) -> bool {
    (1..=MAX_OUTFIT).contains(&items.len()) && items.iter().all(|[h, _]| *h != 0 && *h != EXT)
}

/// `None`: back to what the player wore before.
pub(crate) fn encode(w: &mut Writer, outfit: Option<&[Item]>) {
    let items = outfit.unwrap_or_default();
    let items = &items[..items.len().min(MAX_OUTFIT)];
    w.u8(items.len() as u8);
    for [hash, variant] in items {
        w.u32(*hash);
        w.u32(*variant);
    }
}

pub(crate) fn decode(r: &mut Reader) -> Result<Option<Vec<Item>>> {
    let n = r.u8()? as usize;
    if n == 0 {
        return Ok(None);
    }
    if n > MAX_OUTFIT {
        return Err(Error::BadValue("outfit size"));
    }
    let mut items = Vec::with_capacity(n);
    for _ in 0..n {
        items.push([r.u32()?, r.u32()?]);
    }
    if !valid(&items) {
        return Err(Error::BadValue("outfit item"));
    }
    Ok(Some(items))
}

pub(crate) fn encode_refused(w: &mut Writer, refused: &[u32]) {
    let refused = &refused[..refused.len().min(MAX_OUTFIT)];
    w.u8(refused.len() as u8);
    refused.iter().for_each(|h| w.u32(*h));
}

pub(crate) fn decode_refused(r: &mut Reader) -> Result<Vec<u32>> {
    let n = r.u8()? as usize;
    if n > MAX_OUTFIT {
        return Err(Error::BadValue("refused items"));
    }
    (0..n).map(|_| r.u32()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_list_ends_where_the_asset_references_begin() {
        assert_eq!(items(&[[5, 1], [6, 2], [EXT, 1], [0, 0], [9, 9]]), [[5, 1], [6, 2]]);
        assert_eq!(items(&[[5, 1]]), [[5, 1]]);
        assert!(items(&[]).is_empty());
    }

    #[test]
    fn forged_outfits_are_refused() {
        let read = |bytes: &[u8]| decode(&mut Reader::new(bytes));
        assert_eq!(read(&[0]), Ok(None));
        let mut w = Writer::default();
        encode(&mut w, Some(&[[7, 8]]));
        assert_eq!(read(&w.buf), Ok(Some(vec![[7, 8]])));
        for bad in [vec![[0, 1]], vec![[1, 1], [EXT, 1]]] {
            let mut w = Writer::default();
            encode(&mut w, Some(&bad));
            assert!(read(&w.buf).is_err(), "{bad:?}");
        }
        assert!(read(&[2, 1, 0, 0, 0, 0, 0, 0, 0]).is_err(), "cut short");
        let mut long = vec![65];
        long.extend([1; 65 * 8]);
        assert!(read(&long).is_err() && decode_refused(&mut Reader::new(&long)).is_err());
    }
}
