//! SixM v0.4 (protocol 23): the bulk lane's wire format (docs/protocol.md "Bulk lane"). Data that may take many packets
//! ([`is_bulk`]) travels here, so it neither waits for nor holds up the ordinary reliable events.

use crate::codec::{Error, Reader, Result, Writer};
use crate::{Event, HEADER_LEN, MAX_PACKET};

/// Most payload bytes one [`Event::Latent`] or [`Event::ResourceData`] carries: one chunk fills a segment, with room
/// for the first chunk of a resource blob's digest and size.
pub const BULK_CHUNK: usize = 1120;
/// Bytes of events one segment holds.
pub const SEGMENT_BYTES: usize = MAX_PACKET - HEADER_LEN - 4;
/// Bytes of a `BulkAck`'s bitmap. It always goes whole: a relay lets a server send a player only so many bytes for each
/// byte that player sends, and acks of this size earn what they acknowledge.
pub const SACK_BYTES: usize = 64;
/// Segments on their way at once at most: what one ack can name.
pub const MAX_WINDOW: u32 = SACK_BYTES as u32 * 8;

/// Events one segment holds at most, so that a packet of tiny ones isn't worth a hundred.
pub const MAX_SEGMENT_EVENTS: usize = 32;

/// Whether `ev` travels in the bulk lane. A receiver refuses anything else there.
pub fn is_bulk(ev: &Event) -> bool {
    matches!(ev, Event::Latent { .. } | Event::ResourceData { .. })
}

/// Appends `ev` to segment `data` if it still fits. The caller keeps to [`MAX_SEGMENT_EVENTS`].
pub fn pack(data: &mut Vec<u8>, ev: &Event) -> bool {
    let mut w = Writer::default();
    ev.encode(&mut w);
    if data.len() + 2 + w.buf.len() > SEGMENT_BYTES {
        return false;
    }
    data.extend_from_slice(&(w.buf.len() as u16).to_le_bytes());
    data.extend_from_slice(&w.buf);
    true
}

/// The events of one segment, in order: 1 to [`MAX_SEGMENT_EVENTS`].
pub fn unpack(data: &[u8]) -> Result<Vec<Event>> {
    let mut r = Reader::new(data);
    let mut out = Vec::new();
    if data.is_empty() {
        return Err(Error::BadValue("empty bulk segment"));
    }
    while r.remaining() > 0 {
        if out.len() == MAX_SEGMENT_EVENTS {
            return Err(Error::BadValue("too many events in a bulk segment"));
        }
        let len = r.u16()? as usize;
        let mut er = Reader::new(r.take(len)?);
        let ev = Event::decode(&mut er)?;
        if er.remaining() != 0 {
            return Err(Error::Trailing(er.remaining()));
        }
        if !is_bulk(&ev) {
            return Err(Error::BadValue("not a bulk event"));
        }
        out.push(ev);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netevent::{LatentPart, LATENT_FIRST_CHUNK, MAX_EVENT_NAME};
    use crate::resource::DataHead;
    use crate::{Header, Message, Packet};

    #[test]
    fn the_largest_chunks_fit_one_packet() {
        let latent = |part, n| Event::Latent { id: u32::MAX, part, data: vec![7; n] };
        let first = LatentPart::First { name: "n".repeat(MAX_EVENT_NAME), total: 1 << 20 };
        for ev in [
            latent(first, LATENT_FIRST_CHUNK),
            latent(LatentPart::More, BULK_CHUNK),
            Event::ResourceData { head: DataHead::First { digest: [1; 32], size: 1 << 20 }, data: vec![7; BULK_CHUNK] },
            Event::ResourceData { head: DataHead::More, data: vec![7; BULK_CHUNK] },
        ] {
            let mut data = Vec::new();
            assert!(pack(&mut data, &ev));
            let p = Packet { header: Header::default(), events: vec![], msg: Message::Bulk { seq: u32::MAX, data } };
            let bytes = p.encode().unwrap();
            let Message::Bulk { data, .. } = Packet::decode(&bytes).unwrap().msg else { panic!() };
            assert_eq!(unpack(&data).unwrap(), [ev]);
        }
    }

    #[test]
    fn small_events_share_a_segment_and_others_are_refused() {
        let small = Event::Latent { id: 1, part: LatentPart::More, data: vec![1; 100] };
        let mut data = Vec::new();
        let n = (0..100).take_while(|_| pack(&mut data, &small)).count();
        assert_eq!(n, SEGMENT_BYTES / 110);
        assert_eq!(unpack(&data).unwrap().len(), n);
        assert!(unpack(&data[..data.len() - 1]).is_err());
        let mut chat = Vec::new();
        assert!(pack(&mut chat, &Event::Chat { id: 1, text: "hi".into() }));
        assert!(unpack(&chat).is_err());
        assert!(unpack(&[]).is_err());
        let tiny = Event::Latent { id: 1, part: LatentPart::More, data: vec![1] };
        let mut many = Vec::new();
        (0..MAX_SEGMENT_EVENTS).for_each(|_| assert!(pack(&mut many, &tiny)));
        assert_eq!(unpack(&many).unwrap().len(), MAX_SEGMENT_EVENTS);
        assert!(pack(&mut many, &tiny) && unpack(&many).is_err());
    }
}
