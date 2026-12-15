//! Byte framing: Chrome native messaging frames (stdio of the host) and bounded JSON
//! lines (the Unix socket between the host and the app).
//!
//! Chrome frames are a 4-byte length in **native** byte order followed by that many bytes
//! of UTF-8 JSON. Chrome refuses host → browser messages above 1 MiB.

use std::io::{self, BufRead, Read, Write};

/// Largest message Chrome accepts from a host.
pub const MAX_TO_BROWSER: usize = 1024 * 1024;
/// Largest message the host accepts from the extension (anything bigger is discarded).
pub const MAX_FROM_BROWSER: usize = 64 * 1024;

/// Why a frame could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// Clean end of input at a frame boundary.
    Eof,
    /// Input ended inside the length prefix or the body.
    Truncated,
    /// The frame was longer than allowed; its bytes were discarded, the stream is still
    /// in sync.
    TooLarge(usize),
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Eof => write!(f, "end of input"),
            FrameError::Truncated => write!(f, "truncated frame"),
            FrameError::TooLarge(n) => write!(f, "frame of {n} bytes is too large"),
            FrameError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Reads one Chrome frame of at most `max` bytes.
pub fn read_frame<R: Read>(reader: &mut R, max: usize) -> Result<Vec<u8>, FrameError> {
    let mut prefix = [0u8; 4];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Err(FrameError::Eof),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    let len = u32::from_ne_bytes(prefix) as usize;
    if len > max {
        let skipped =
            io::copy(&mut reader.take(len as u64), &mut io::sink()).map_err(FrameError::Io)?;
        if skipped < len as u64 {
            return Err(FrameError::Truncated);
        }
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0u8; len];
    match reader.read_exact(&mut body) {
        Ok(()) => Ok(body),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(FrameError::Truncated),
        Err(e) => Err(FrameError::Io(e)),
    }
}

/// Writes one Chrome frame and flushes. Payloads above [`MAX_TO_BROWSER`] are refused
/// (Chrome would drop the connection).
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_TO_BROWSER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("message of {} bytes exceeds the 1 MiB limit", payload.len()),
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message too large"))?;
    writer.write_all(&len.to_ne_bytes())?;
    writer.write_all(payload)?;
    writer.flush()
}

/// What [`LineReader::next_line`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    /// The peer closed the stream (a partial last line is dropped).
    Eof,
}

/// Newline-delimited reader with a size bound. Bytes read before a timeout are kept, so
/// it can be used on sockets with a read timeout.
pub struct LineReader<R> {
    inner: R,
    buf: Vec<u8>,
    max: usize,
}

impl<R: BufRead> LineReader<R> {
    pub fn new(inner: R, max: usize) -> Self {
        LineReader {
            inner,
            buf: Vec::new(),
            max,
        }
    }

    /// The next line without its `\n`. A line longer than `max` is an `InvalidData`
    /// error (the caller should drop the connection). Timeouts are returned as errors
    /// and the partial line is kept for the next call.
    pub fn next_line(&mut self) -> io::Result<Line> {
        loop {
            let available = match self.inner.fill_buf() {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if available.is_empty() {
                self.buf.clear();
                return Ok(Line::Eof);
            }
            let (take, done) = match available.iter().position(|b| *b == b'\n') {
                Some(pos) => (pos, true),
                None => (available.len(), false),
            };
            if self.buf.len() + take > self.max {
                self.buf.clear();
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            self.buf.extend_from_slice(&available[..take]);
            self.inner.consume(if done { take + 1 } else { take });
            if done {
                return Ok(Line::Text(std::mem::take(&mut self.buf)));
            }
        }
    }

    pub fn get_ref(&self) -> &R {
        &self.inner
    }
}

/// Writes `json` and a newline, refusing lines above `max` bytes.
pub fn write_line<W: Write>(writer: &mut W, json: &str, max: usize) -> io::Result<()> {
    if json.len() > max || json.contains('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid line"));
    }
    writer.write_all(json.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_frame(&mut out, payload).expect("write");
        out
    }

    #[test]
    fn frames_use_a_native_endian_prefix() {
        let bytes = frame(b"{\"a\":1}");
        assert_eq!(&bytes[..4], &7u32.to_ne_bytes());
        assert_eq!(&bytes[4..], b"{\"a\":1}");
    }

    #[test]
    fn frames_roundtrip_back_to_back() {
        let mut bytes = frame(b"one");
        bytes.extend(frame(b""));
        bytes.extend(frame(b"three"));
        let mut cursor = Cursor::new(bytes);
        assert_eq!(read_frame(&mut cursor, 100).expect("1"), b"one");
        assert_eq!(read_frame(&mut cursor, 100).expect("2"), b"");
        assert_eq!(read_frame(&mut cursor, 100).expect("3"), b"three");
        assert!(matches!(read_frame(&mut cursor, 100), Err(FrameError::Eof)));
    }

    #[test]
    fn oversized_inbound_frames_are_discarded_and_the_stream_stays_in_sync() {
        let mut bytes = frame(&[b'x'; 50]);
        bytes.extend(frame(b"next"));
        let mut cursor = Cursor::new(bytes);
        assert!(matches!(
            read_frame(&mut cursor, 10),
            Err(FrameError::TooLarge(50))
        ));
        assert_eq!(read_frame(&mut cursor, 10).expect("next"), b"next");
    }

    #[test]
    fn truncated_prefix_and_body_are_reported() {
        let mut cursor = Cursor::new(vec![1u8, 0]);
        assert!(matches!(
            read_frame(&mut cursor, 100),
            Err(FrameError::Truncated)
        ));
        let mut body = frame(b"hello");
        body.truncate(6);
        assert!(matches!(
            read_frame(&mut Cursor::new(body), 100),
            Err(FrameError::Truncated)
        ));
        let mut huge = frame(&[b'x'; 50]);
        huge.truncate(20);
        assert!(matches!(
            read_frame(&mut Cursor::new(huge), 10),
            Err(FrameError::Truncated)
        ));
    }

    #[test]
    fn outbound_frames_above_one_mib_are_refused() {
        let mut out = Vec::new();
        assert!(write_frame(&mut out, &vec![b' '; MAX_TO_BROWSER]).is_ok());
        let mut out = Vec::new();
        let err = write_frame(&mut out, &vec![b' '; MAX_TO_BROWSER + 1]).expect_err("too big");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(out.is_empty(), "nothing is written for a refused frame");
    }

    #[test]
    fn lines_are_bounded() {
        let mut reader = LineReader::new(Cursor::new(b"ab\ncdef\ngh".to_vec()), 3);
        assert_eq!(reader.next_line().expect("1"), Line::Text(b"ab".to_vec()));
        let err = reader.next_line().expect_err("too long");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let mut reader = LineReader::new(Cursor::new(b"ok\npartial".to_vec()), 100);
        assert_eq!(reader.next_line().expect("1"), Line::Text(b"ok".to_vec()));
        assert_eq!(reader.next_line().expect("eof"), Line::Eof);
    }

    #[test]
    fn write_line_refuses_newlines_and_oversize() {
        let mut out = Vec::new();
        write_line(&mut out, "{}", 10).expect("ok");
        assert_eq!(out, b"{}\n");
        assert!(write_line(&mut out, "a\nb", 10).is_err());
        assert!(write_line(&mut out, "0123456789A", 10).is_err());
    }
}
