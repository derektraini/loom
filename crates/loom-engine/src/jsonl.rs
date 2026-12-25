//! JSONL framing over a raw byte stream.
//!
//! Records are split on LF (`0x0A`) **only**. A trailing CR is stripped. Splitting happens on
//! bytes, before UTF-8 decoding, so a multi-byte character cut in half by a `read()` boundary is
//! reassembled, and U+2028 / U+2029 (which some line readers treat as newlines) never split a
//! record. A record larger than the limit is dropped and reported instead of growing the buffer.

use std::io::Read;

/// Largest record kept in memory. Anything longer is dropped and reported as [`Record::Oversized`].
pub const MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// One complete record, without its line terminator. Invalid UTF-8 is replaced lossily.
    Line(String),
    /// A record exceeded the size limit and was discarded; `bytes` is its full length.
    Oversized { bytes: usize },
}

#[derive(Debug)]
pub struct Splitter {
    buf: Vec<u8>,
    max: usize,
    /// `Some(n)`: currently discarding an oversized record of which `n` bytes were seen so far.
    dropping: Option<usize>,
}

impl Default for Splitter {
    fn default() -> Self {
        Self::new()
    }
}

impl Splitter {
    pub fn new() -> Self {
        Splitter { buf: Vec::new(), max: MAX_RECORD_BYTES, dropping: None }
    }

    #[cfg(test)]
    fn with_max(max: usize) -> Self {
        Splitter { buf: Vec::new(), max, dropping: None }
    }

    /// Feed a chunk exactly as it came off the pipe; `out` is called once per completed record.
    pub fn feed(&mut self, mut chunk: &[u8], out: &mut dyn FnMut(Record)) {
        while !chunk.is_empty() {
            let nl = chunk.iter().position(|b| *b == b'\n');
            let (part, rest, complete) = match nl {
                Some(i) => (&chunk[..i], &chunk[i + 1..], true),
                None => (chunk, &chunk[chunk.len()..], false),
            };
            chunk = rest;
            match self.dropping {
                Some(seen) => {
                    let total = seen + part.len();
                    if complete {
                        self.dropping = None;
                        out(Record::Oversized { bytes: total });
                    } else {
                        self.dropping = Some(total);
                    }
                }
                None => {
                    if self.buf.len() + part.len() > self.max {
                        let total = self.buf.len() + part.len();
                        self.buf = Vec::new();
                        if complete {
                            out(Record::Oversized { bytes: total });
                        } else {
                            self.dropping = Some(total);
                        }
                    } else {
                        self.buf.extend_from_slice(part);
                        if complete {
                            self.emit(out);
                        }
                    }
                }
            }
        }
    }

    /// End of stream: flush a final record that had no terminating LF.
    pub fn finish(&mut self, out: &mut dyn FnMut(Record)) {
        if let Some(seen) = self.dropping.take() {
            out(Record::Oversized { bytes: seen });
        } else if !self.buf.is_empty() {
            self.emit(out);
        }
    }

    fn emit(&mut self, out: &mut dyn FnMut(Record)) {
        let mut bytes = std::mem::take(&mut self.buf);
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return;
        }
        let line = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
        };
        out(Record::Line(line));
    }
}

/// Read `r` to EOF, calling `out` for every record. Returns the I/O error that ended the stream, if any.
pub fn read_records(mut r: impl Read, out: &mut dyn FnMut(Record)) -> std::io::Result<()> {
    let mut splitter = Splitter::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => splitter.feed(&buf[..n], out),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                splitter.finish(out);
                return Err(e);
            }
        }
    }
    splitter.finish(out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(max: usize, chunks: &[&[u8]]) -> Vec<Record> {
        let mut s = Splitter::with_max(max);
        let mut got = Vec::new();
        for c in chunks {
            s.feed(c, &mut |r| got.push(r));
        }
        s.finish(&mut |r| got.push(r));
        got
    }

    fn lines(recs: Vec<Record>) -> Vec<String> {
        recs.into_iter()
            .map(|r| match r {
                Record::Line(s) => s,
                Record::Oversized { bytes } => format!("<oversized {bytes}>"),
            })
            .collect()
    }

    #[test]
    fn splits_on_lf_and_strips_one_trailing_cr() {
        let got = lines(run(1024, &[b"{\"a\":1}\n{\"b\":2}\r\n\n  \n{\"c\":3}"]));
        assert_eq!(got, vec!["{\"a\":1}", "{\"b\":2}", "{\"c\":3}"]);
    }

    #[test]
    fn a_bare_cr_inside_a_record_is_kept() {
        let got = lines(run(1024, &[b"a\rb\n"]));
        assert_eq!(got, vec!["a\rb"]);
    }

    #[test]
    fn record_split_across_many_reads() {
        let got = lines(run(1024, &[b"{\"te", b"xt\":\"hel", b"lo\"}", b"\n{\"x\"", b":1}\n"]));
        assert_eq!(got, vec!["{\"text\":\"hello\"}", "{\"x\":1}"]);
    }

    #[test]
    fn multibyte_utf8_cut_at_every_byte_boundary() {
        let text = "{\"t\":\"héllo — 日本語 🧵\"}\n";
        let bytes = text.as_bytes();
        for cut in 1..bytes.len() {
            let got = lines(run(1024, &[&bytes[..cut], &bytes[cut..]]));
            assert_eq!(got, vec![text.trim_end().to_string()], "cut at {cut}");
        }
        // One byte at a time.
        let chunks: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(lines(run(1024, &chunks)), vec![text.trim_end().to_string()]);
    }

    #[test]
    fn unicode_line_separators_do_not_split() {
        let text = "{\"t\":\"a\u{2028}b\u{2029}c\u{0085}d\"}";
        let got = lines(run(1024, &[text.as_bytes(), b"\n"]));
        assert_eq!(got.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
        assert_eq!(v["t"], "a\u{2028}b\u{2029}c\u{0085}d");
    }

    #[test]
    fn oversized_record_is_dropped_and_the_stream_recovers() {
        let big = [b'x'; 100];
        let got = run(32, &[b"ok1\n", &big[..40], &big[40..], b"\nok2\n"]);
        assert_eq!(got, vec![Record::Line("ok1".into()), Record::Oversized { bytes: 100 }, Record::Line("ok2".into())]);
    }

    #[test]
    fn oversized_in_a_single_chunk_and_at_eof() {
        let big = vec![b'y'; 50];
        let mut one = big.clone();
        one.push(b'\n');
        one.extend_from_slice(b"fine\n");
        assert_eq!(run(16, &[&one]), vec![Record::Oversized { bytes: 50 }, Record::Line("fine".into())]);
        assert_eq!(run(16, &[&big]), vec![Record::Oversized { bytes: 50 }]);
    }

    #[test]
    fn record_exactly_at_the_limit_is_kept() {
        let exact = vec![b'z'; 16];
        let got = run(16, &[&exact, b"\n"]);
        assert_eq!(got, vec![Record::Line("z".repeat(16))]);
    }

    #[test]
    fn invalid_utf8_is_replaced_not_fatal() {
        let got = lines(run(1024, &[b"ab\xff\xfecd\n"]));
        assert_eq!(got, vec!["ab\u{fffd}\u{fffd}cd"]);
    }

    #[test]
    fn read_records_drains_a_reader() {
        let data = b"one\ntwo\r\nthree".to_vec();
        let mut got = Vec::new();
        read_records(&data[..], &mut |r| got.push(r)).unwrap();
        assert_eq!(lines(got), vec!["one", "two", "three"]);
    }
}
