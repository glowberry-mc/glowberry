//! The server's half of WebSocket (RFC 6455), as far as the management API
//! needs it: text messages, and the control frames that go with them.

/// The largest message a client can send, in one frame or several.
pub(super) const MAX_MESSAGE: usize = 65_536;
const MAX_CONTROL: usize = 125;

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

#[derive(Debug, PartialEq)]
pub(super) enum Event {
    Text(String),
    Ping(Vec<u8>),
    /// The status code and reason, to send back as they are.
    Close(Vec<u8>),
}

/// Why the connection has to close, as a status code and a reason.
#[derive(Debug, PartialEq)]
pub(super) struct Violation(pub u16, pub &'static str);

/// Turns bytes, however they arrive, into events.
#[derive(Default)]
pub(super) struct Decoder {
    pub buffer: Vec<u8>,
    /// The kind and content of a message whose last frame is still to come.
    message: Option<(u8, Vec<u8>)>,
}

struct Frame {
    last: bool,
    kind: u8,
    content: Vec<u8>,
}

impl Decoder {
    /// Whether the peer still owes the rest of a message.
    pub fn is_partial(&self) -> bool {
        !self.buffer.is_empty() || self.is_fragmented()
    }

    /// Whether the peer is between the first and last frame of a message.
    pub fn is_fragmented(&self) -> bool {
        self.message.is_some()
    }

    /// The next event in what has arrived so far.
    pub fn next(&mut self) -> Result<Option<Event>, Violation> {
        while let Some(frame) = self.frame()? {
            let Frame {
                last,
                kind,
                content,
            } = frame;
            match kind {
                CLOSE => return Ok(Some(Event::Close(content))),
                PING => return Ok(Some(Event::Ping(content))),
                PONG => continue,
                CONTINUATION => {
                    let Some((_, message)) = &mut self.message else {
                        return Err(Violation(1002, "nothing to continue"));
                    };
                    if message.len() + content.len() > MAX_MESSAGE {
                        return Err(Violation(1009, "message too large"));
                    }
                    message.extend_from_slice(&content);
                }
                _ if self.message.is_some() => {
                    return Err(Violation(1002, "message inside a message"));
                }
                _ => self.message = Some((kind, content)),
            }
            // Vanilla ignores binary messages.
            if last && let Some((TEXT, message)) = self.message.take() {
                return match String::from_utf8(message) {
                    Ok(text) => Ok(Some(Event::Text(text))),
                    Err(_) => Err(Violation(1007, "bytes are not UTF-8")),
                };
            }
        }
        Ok(None)
    }

    fn frame(&mut self) -> Result<Option<Frame>, Violation> {
        let [first, second, rest @ ..] = self.buffer.as_slice() else {
            return Ok(None);
        };
        let (last, kind) = (first & 0x80 != 0, first & 0x0f);
        let short = usize::from(second & 0x7f);
        if first & 0x70 != 0 || !matches!(kind, CONTINUATION..=BINARY | CLOSE..=PONG) {
            return Err(Violation(1002, "unknown kind of frame"));
        }
        if second & 0x80 == 0 {
            return Err(Violation(
                1002,
                "received a frame that is not masked as expected",
            ));
        }
        if kind >= CLOSE && (!last || short > MAX_CONTROL) {
            return Err(Violation(1002, "control frame too large"));
        }
        let (length, rest) = match short {
            126 => match rest.split_first_chunk() {
                Some((length, rest)) => (u64::from(u16::from_be_bytes(*length)), rest),
                None => return Ok(None),
            },
            127 => match rest.split_first_chunk() {
                Some((length, rest)) => (u64::from_be_bytes(*length), rest),
                None => return Ok(None),
            },
            _ => (short as u64, rest),
        };
        // Refuse the length itself, before holding any of the content.
        let Some(length) = usize::try_from(length).ok().filter(|n| *n <= MAX_MESSAGE) else {
            return Err(Violation(1009, "message too large"));
        };
        let Some((mask, content)) = rest.split_first_chunk::<4>() else {
            return Ok(None);
        };
        let Some(content) = content.get(..length) else {
            return Ok(None);
        };
        let content = content.iter().zip(mask.iter().cycle());
        let content = content.map(|(byte, mask)| byte ^ mask).collect();
        let used = self.buffer.len() - rest.len() + 4 + length;
        self.buffer.drain(..used);
        Ok(Some(Frame {
            last,
            kind,
            content,
        }))
    }
}

pub(super) fn text(message: &str) -> Vec<u8> {
    frame(TEXT, message.as_bytes())
}

pub(super) fn ping() -> Vec<u8> {
    frame(PING, &[])
}

pub(super) fn pong(content: &[u8]) -> Vec<u8> {
    frame(PONG, content)
}

pub(super) fn close(content: &[u8]) -> Vec<u8> {
    frame(CLOSE, content)
}

impl Violation {
    pub fn close(&self) -> Vec<u8> {
        close(&[&self.0.to_be_bytes(), self.1.as_bytes()].concat())
    }
}

fn frame(kind: u8, content: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x80 | kind];
    match content.len() {
        length @ ..126 => frame.push(length as u8),
        length @ 126..=0xffff => {
            frame.push(126);
            frame.extend_from_slice(&(length as u16).to_be_bytes());
        }
        length => {
            frame.push(127);
            frame.extend_from_slice(&(length as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(content);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's frame, masked.
    fn sent(first: u8, content: &[u8]) -> Vec<u8> {
        let mut bytes = frame(0, content);
        bytes[0] = first;
        bytes[1] |= 0x80;
        let head = bytes.len() - content.len();
        for (at, byte) in bytes[head..].iter_mut().enumerate() {
            *byte ^= [1, 2, 3, 4][at % 4];
        }
        bytes.splice(head..head, [1, 2, 3, 4]);
        bytes
    }

    fn decode(chunks: &[&[u8]]) -> Result<Vec<Event>, Violation> {
        let mut decoder = Decoder::default();
        let mut events = Vec::new();
        for chunk in chunks {
            decoder.buffer.extend_from_slice(chunk);
            while let Some(event) = decoder.next()? {
                events.push(event);
            }
        }
        assert!(!decoder.is_partial());
        Ok(events)
    }

    #[test]
    fn messages_survive_any_split_with_a_ping_between_fragments() {
        let long = "x".repeat(MAX_MESSAGE);
        let bytes = [
            sent(0x01, "caf\u{e9}".as_bytes().split_at(4).0),
            sent(0x89, b"hi"),
            sent(0x80, "caf\u{e9}".as_bytes().split_at(4).1),
            sent(0x82, b"ignored"),
            sent(0x8a, b""),
            sent(0x81, long.as_bytes()),
            sent(0x88, &1000u16.to_be_bytes()),
        ]
        .concat();
        let expected = vec![
            Event::Ping(b"hi".to_vec()),
            Event::Text("caf\u{e9}".into()),
            Event::Text(long),
            Event::Close(vec![3, 232]),
        ];
        assert_eq!(decode(&[&bytes]).unwrap(), expected);
        for at in (0..80).chain(bytes.len() - 20..bytes.len()) {
            assert_eq!(decode(&[&bytes[..at], &bytes[at..]]).unwrap(), expected);
        }
    }

    #[test]
    fn broken_frames_close_with_a_status() {
        let huge = [0x81, 0xff, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        let half = vec![b'x'; MAX_MESSAGE / 2 + 1];
        for (code, bytes) in [
            (1002, frame(TEXT, b"unmasked")),
            (1002, sent(0xc1, b"reserved bit")),
            (1002, sent(0x83, b"reserved kind")),
            (1002, sent(0x80, b"nothing to continue")),
            (1002, [sent(0x01, b"a"), sent(0x81, b"b")].concat()),
            (1002, sent(0x09, b"fragmented ping")),
            (1002, sent(0x89, &[0; 126])),
            (1007, sent(0x81, b"\xff")),
            (1009, huge.to_vec()),
            (1009, sent(0x81, &vec![b'x'; MAX_MESSAGE + 1])),
            (1009, [sent(0x01, &half), sent(0x80, &half)].concat()),
        ] {
            assert_eq!(decode(&[&bytes]).unwrap_err().0, code);
        }
    }
}
