//! SixM (protocol 38): the card a server's scripts show a player who isn't let in yet (`deferrals.presentCard`), and the
//! player's answer (docs/protocol.md, "Join cards").
//!
//! Before Welcome there is no reliable lane. So the client asks for the pieces it lacks, and sends its answer again until
//! the server has said that it has all of it.
//!
//! Ported from VI:MP's `proto/src/card.rs` (GPL-3.0-or-later, Copyright (c) the VI:MP contributors, commit `20f8e41`),
//! changed for SixM's packets, times in µs and strict sizes. See LEGAL.md section 10.

use crate::codec::{Error, Reader, Result, Writer};

/// Bytes of a card or an answer in one packet.
pub const PIECE_BYTES: usize = 1000;
/// The largest card (JSON, UTF-8): a logo as a `data:` address fits.
pub const MAX_CARD: usize = 256 * 1024;
/// The largest answer (JSON, UTF-8): 16 pieces.
pub const MAX_ANSWER: usize = 16 * PIECE_BYTES;
/// The most pieces one [`CardMsg::Get`] asks for.
pub const MAX_GET: u8 = 16;
/// How long the client waits for what it asked for before it asks again.
pub const RETRY_US: u64 = 250_000;

/// What a [`crate::Message::Card`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardMsg {
    /// s→c: this card is shown (0: none). `change` counts what was shown before it: an offer that comes late has a lower
    /// number and is ignored.
    Offer { card: u32, size: u32, change: u16 },
    /// s→c: one piece of it. All but the last have [`PIECE_BYTES`].
    Piece { card: u32, index: u16, data: Vec<u8> },
    /// s→c: the pieces of answer `n` the server has (bit = index).
    Got { card: u32, n: u16, have: u16 },
    /// c→s: send these pieces.
    Get { card: u32, from: u16, count: u8 },
    /// c→s: a piece of the player's answer number `n` (from 1) to the card.
    Answer { card: u32, n: u16, piece: u8, pieces: u8, data: Vec<u8> },
}

impl CardMsg {
    pub(crate) fn encode(&self, w: &mut Writer) {
        let data = |w: &mut Writer, d: &[u8]| {
            w.u16(d.len() as u16);
            w.bytes(d);
        };
        match self {
            CardMsg::Offer { card, size, change } => {
                w.u8(0);
                w.u32(*card);
                w.u32(*size);
                w.u16(*change);
            }
            CardMsg::Piece { card, index, data: d } => {
                w.u8(1);
                w.u32(*card);
                w.u16(*index);
                data(w, d);
            }
            CardMsg::Got { card, n, have } => {
                w.u8(2);
                w.u32(*card);
                w.u16(*n);
                w.u16(*have);
            }
            CardMsg::Get { card, from, count } => {
                w.u8(3);
                w.u32(*card);
                w.u16(*from);
                w.u8(*count);
            }
            CardMsg::Answer { card, n, piece, pieces, data: d } => {
                w.u8(4);
                w.u32(*card);
                w.u16(*n);
                w.u8(*piece);
                w.u8(*pieces);
                data(w, d);
            }
        }
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let data = |r: &mut Reader| match usize::from(r.u16()?) {
            n @ 1..=PIECE_BYTES => Ok(r.take(n)?.to_vec()),
            _ => Err(Error::BadValue("card piece size")),
        };
        Ok(match r.u8()? {
            0 => CardMsg::Offer { card: r.u32()?, size: r.u32()?, change: r.u16()? },
            1 => CardMsg::Piece { card: r.u32()?, index: r.u16()?, data: data(r)? },
            2 => CardMsg::Got { card: r.u32()?, n: r.u16()?, have: r.u16()? },
            3 => CardMsg::Get { card: r.u32()?, from: r.u16()?, count: r.u8()? },
            4 => CardMsg::Answer { card: r.u32()?, n: r.u16()?, piece: r.u8()?, pieces: r.u8()?, data: data(r)? },
            _ => return Err(Error::BadValue("card message")),
        })
    }
}

/// The server's side of an answer: its pieces, until they are all here.
#[derive(Clone, Debug, Default)]
pub struct AnswerIn {
    n: u16,
    pieces: Vec<Option<Vec<u8>>>,
    /// The number of the last answer that was whole.
    done: u16,
}

impl AnswerIn {
    /// A piece came. Returns what to tell the client it has ([`CardMsg::Got`]'s `have`; `None`: the piece makes no sense,
    /// or is of an earlier answer), and the whole answer when this was its last piece.
    pub fn push(&mut self, n: u16, piece: u8, pieces: u8, data: Vec<u8>) -> (Option<u16>, Option<Vec<u8>>) {
        let count = usize::from(pieces);
        if n == 0 || count == 0 || count * PIECE_BYTES > MAX_ANSWER || piece >= pieces || data.is_empty() || data.len() > PIECE_BYTES {
            return (None, None);
        }
        // Every piece but the last is full, so the pieces make one answer only.
        if piece + 1 < pieces && data.len() != PIECE_BYTES {
            return (None, None);
        }
        let all = ((1u32 << count) - 1) as u16;
        if n == self.done {
            return (Some(all), None); // our Got was lost
        }
        if n < self.done || n < self.n {
            return (None, None);
        }
        if n > self.n || self.pieces.len() != count {
            self.n = n;
            self.pieces = vec![None; count];
        }
        self.pieces[usize::from(piece)].get_or_insert(data);
        let have = self.pieces.iter().enumerate().fold(0u16, |m, (i, p)| if p.is_some() { m | 1 << i } else { m });
        if have != all {
            return (Some(have), None);
        }
        self.done = n;
        (Some(all), Some(std::mem::take(&mut self.pieces).into_iter().flatten().flatten().collect()))
    }
}

/// The client's side: the card on its screen, and the answer on its way.
#[derive(Clone, Debug, Default)]
pub struct CardIn {
    /// The change number of the newest offer.
    change: Option<u16>,
    card: u32,
    size: usize,
    pieces: Vec<Option<Vec<u8>>>,
    asked: Option<(u64, u16)>,
    whole: Option<String>,
    n: u16,
    /// The pieces of the answer the server hasn't said it has, and when they last went.
    out: Vec<Option<Vec<u8>>>,
    sent: Option<u64>,
}

impl CardIn {
    /// The card to draw and its number, once it is all here.
    pub fn card(&self) -> Option<(u32, &str)> {
        self.whole.as_deref().map(|c| (self.card, c))
    }

    /// The answer went out and the server doesn't have all of it yet.
    pub fn answering(&self) -> bool {
        self.out.iter().any(Option::is_some)
    }

    pub fn on(&mut self, m: CardMsg) {
        match m {
            CardMsg::Offer { change, .. } if self.change.is_some_and(|c| change.wrapping_sub(c) >= 0x8000) => {}
            CardMsg::Offer { card, size, change } if card != self.card => {
                *self = Self { change: Some(change), ..Self::default() };
                if card != 0 && size > 0 && size as usize <= MAX_CARD {
                    self.card = card;
                    self.size = size as usize;
                    self.pieces = vec![None; self.size.div_ceil(PIECE_BYTES)];
                }
            }
            CardMsg::Piece { card, index, data } if card == self.card && self.whole.is_none() => {
                let at = usize::from(index);
                if at >= self.pieces.len() || data.len() != PIECE_BYTES.min(self.size - at * PIECE_BYTES) {
                    return;
                }
                self.pieces[at] = Some(data);
                if self.pieces.iter().all(Option::is_some) {
                    let all: Vec<u8> = std::mem::take(&mut self.pieces).into_iter().flatten().flatten().collect();
                    self.whole = Some(String::from_utf8_lossy(&all).into_owned());
                }
            }
            CardMsg::Got { card, n, have } if card == self.card && n == self.n => {
                for (i, p) in self.out.iter_mut().enumerate().take(16) {
                    if have & (1 << i) != 0 {
                        *p = None;
                    }
                }
            }
            _ => {}
        }
    }

    /// The player answered card `card`: `json` goes to the server. `false`: that card isn't shown now, or it is too long.
    pub fn answer(&mut self, card: u32, json: &str) -> bool {
        if self.whole.is_none() || self.card != card || json.is_empty() || json.len() > MAX_ANSWER || self.n == u16::MAX {
            return false;
        }
        self.n += 1;
        self.out = json.as_bytes().chunks(PIECE_BYTES).map(|c| Some(c.to_vec())).collect();
        self.sent = None;
        true
    }

    /// What to send now.
    pub fn due(&mut self, now_us: u64) -> Vec<CardMsg> {
        let mut out = Vec::new();
        if let Some(from) = self.pieces.iter().position(Option::is_none) {
            // The next lot as soon as this one is in; the same again when it stays away.
            let next = self.asked.is_none_or(|(at, upto)| from >= usize::from(upto) || now_us.saturating_sub(at) >= RETRY_US);
            if next {
                let upto = self.pieces.len().min(from + usize::from(MAX_GET));
                self.asked = Some((now_us, upto as u16));
                out.push(CardMsg::Get { card: self.card, from: from as u16, count: (upto - from) as u8 });
            }
        }
        if self.answering() && self.sent.is_none_or(|at| now_us.saturating_sub(at) >= RETRY_US) {
            self.sent = Some(now_us);
            let pieces = self.out.len() as u8;
            for (i, p) in self.out.iter().enumerate() {
                if let Some(data) = p {
                    out.push(CardMsg::Answer { card: self.card, n: self.n, piece: i as u8, pieces, data: data.clone() });
                }
            }
        }
        out
    }
}

/// The server's answer to a [`CardMsg::Get`]: the pieces of `card` it asks for.
pub fn pieces(id: u32, card: &str, from: u16, count: u8) -> impl Iterator<Item = CardMsg> + '_ {
    let some = card.as_bytes().chunks(PIECE_BYTES).enumerate().skip(usize::from(from)).take(usize::from(count.min(MAX_GET)));
    some.map(move |(i, c)| CardMsg::Piece { card: id, index: i as u16, data: c.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_and_its_answer_cross_a_line_that_loses_half() {
        let card = format!("{{\"x\":\"{}\"}}", "ñ".repeat(20_000));
        let answer = format!("{{\"y\":\"{}\"}}", "a".repeat(5_300));
        let (mut cl, mut srv) = (CardIn::default(), AnswerIn::default());
        cl.on(CardMsg::Offer { card: 5, size: card.len() as u32, change: 1 });
        let (mut k, mut got) = (0u32, Vec::new());
        let mut lost = || {
            k = k.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (k >> 16) & 1 == 0
        };
        for t in 0..4_000u64 {
            let mut back = Vec::new();
            for m in cl.due(t * 10_000) {
                if lost() {
                    continue;
                }
                match m {
                    CardMsg::Get { card: id, from, count } => back.extend(pieces(id, &card, from, count)),
                    CardMsg::Answer { card: id, n, piece, pieces, data } => {
                        let (have, whole) = srv.push(n, piece, pieces, data);
                        back.extend(have.map(|have| CardMsg::Got { card: id, n, have }));
                        got.extend(whole);
                    }
                    _ => unreachable!(),
                }
            }
            for m in back {
                if !lost() {
                    cl.on(m);
                }
            }
            if cl.card() == Some((5, card.as_str())) && cl.n == 0 {
                assert!(cl.answer(5, &answer));
            }
        }
        assert_eq!(cl.card(), Some((5, card.as_str())));
        assert_eq!(got, vec![answer.into_bytes()], "once, whole");
        assert!(!cl.answering());
    }

    #[test]
    fn nonsense_changes_nothing() {
        let mut a = AnswerIn::default();
        assert_eq!(a.push(1, 0, 0, vec![1]), (None, None));
        assert_eq!(a.push(1, 0, 17, vec![1; PIECE_BYTES]), (None, None));
        assert_eq!(a.push(1, 2, 2, vec![1]), (None, None));
        assert_eq!(a.push(1, 0, 2, vec![1]), (None, None), "a short piece that isn't the last");
        assert_eq!(a.push(2, 0, 1, vec![1]), (Some(1), Some(vec![1])));
        assert_eq!(a.push(2, 0, 1, vec![1]), (Some(1), None), "again: it has it");
        assert_eq!(a.push(1, 0, 1, vec![1]), (None, None), "an older one");
        let mut c = CardIn::default();
        c.on(CardMsg::Offer { card: 1, size: MAX_CARD as u32 + 1, change: 1 });
        assert!(c.due(0).is_empty() && !c.answer(1, "{}"));
        c.on(CardMsg::Offer { card: 2, size: 3, change: 2 });
        c.on(CardMsg::Piece { card: 2, index: 0, data: vec![b'x'; 4] });
        c.on(CardMsg::Piece { card: 2, index: 9, data: vec![b'x'; 3] });
        assert_eq!(c.card(), None);
        c.on(CardMsg::Piece { card: 2, index: 0, data: b"{}\n".to_vec() });
        assert_eq!(c.card(), Some((2, "{}\n")));
        c.on(CardMsg::Offer { card: 1, size: 9, change: 1 });
        assert_eq!(c.card(), Some((2, "{}\n")), "one that came late");
        assert!(!c.answer(1, "{}"), "an answer to a card that is gone");
        c.on(CardMsg::Offer { card: 0, size: 0, change: 3 });
        assert_eq!(c.card(), None);
    }

    #[test]
    fn pieces_have_a_size_and_bytes() {
        let read = |b: &[u8]| CardMsg::decode(&mut Reader::new(b));
        for bad in [&[1, 1, 0, 0, 0, 0, 0, 0, 0][..], &[1, 1, 0, 0, 0, 0, 0, 0xE9, 3], &[9], &[]] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }
}
