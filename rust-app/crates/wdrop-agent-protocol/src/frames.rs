use serde::Serialize;
use std::fmt;
use std::io::{Read, Write};

pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;
const COMPACTION_THRESHOLD: usize = 64 * 1024;
const CHUNK_SIZE: usize = 16 * 1024;

#[derive(Debug)]
pub enum FrameError {
    TooLarge,
    Truncated,
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "frame exceeds {MAX_FRAME_SIZE} bytes"),
            Self::Truncated => write!(f, "incomplete frame"),
            Self::Io(error) => write!(f, "frame I/O error: {error}"),
            Self::Json(error) => write!(f, "frame JSON error: {error}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<std::io::Error> for FrameError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for FrameError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub struct FrameReader<R> {
    reader: R,
    buffer: Vec<u8>,
    read_offset: usize,
    scanned: usize,
}

impl<R: Read> FrameReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
            read_offset: 0,
            scanned: 0,
        }
    }

    pub fn read_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let mut chunk = [0_u8; CHUNK_SIZE];
        loop {
            if let Some(relative) = self.buffer[self.scanned..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                let newline = self.scanned + relative;
                if newline - self.read_offset > MAX_FRAME_SIZE {
                    return Err(FrameError::TooLarge);
                }
                let frame = self.buffer[self.read_offset..newline].to_vec();
                self.read_offset = newline + 1;
                self.scanned = self.read_offset;
                if self.read_offset == self.buffer.len() {
                    self.buffer.clear();
                    self.read_offset = 0;
                    self.scanned = 0;
                } else if self.read_offset >= COMPACTION_THRESHOLD {
                    self.buffer.drain(..self.read_offset);
                    self.read_offset = 0;
                    self.scanned = 0;
                }
                return Ok(Some(frame));
            }
            if self.buffer.len() - self.read_offset > MAX_FRAME_SIZE {
                return Err(FrameError::TooLarge);
            }
            self.scanned = self.buffer.len();
            let count = match self.reader.read(&mut chunk) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count > 0 {
                self.buffer.extend_from_slice(&chunk[..count]);
            } else {
                if self.read_offset == self.buffer.len() {
                    return Ok(None);
                }
                return Err(FrameError::Truncated);
            }
        }
    }
}

pub fn write_json_line<W: Write, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), FrameError> {
    let mut frame = serde_json::to_vec(value)?;
    if frame.len() > MAX_FRAME_SIZE {
        return Err(FrameError::TooLarge);
    }
    frame.push(b'\n');
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::io::{self, Cursor};

    #[test]
    fn multiple_frames_in_one_read_stay_separate() {
        let mut payload = Vec::new();
        write_json_line(&mut payload, &json!({"seq": 1})).unwrap();
        write_json_line(&mut payload, &json!({"seq": 2, "text": "hello"})).unwrap();

        let mut reader = FrameReader::new(Cursor::new(payload));
        let first: Value = serde_json::from_slice(&reader.read_frame().unwrap().unwrap()).unwrap();
        let second: Value = serde_json::from_slice(&reader.read_frame().unwrap().unwrap()).unwrap();
        assert_eq!(first["seq"], 1);
        assert_eq!(second["seq"], 2);
        assert_eq!(second["text"], "hello");
        assert!(reader.read_frame().unwrap().is_none());
    }

    #[test]
    fn retries_interrupted_reads_and_accepts_a_full_size_frame() {
        struct Input {
            interrupted: bool,
            bytes: Cursor<Vec<u8>>,
        }
        impl Read for Input {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                self.bytes.read(buffer)
            }
        }
        let mut bytes = vec![b'x'; MAX_FRAME_SIZE];
        bytes.extend_from_slice(b"\nnext\n");
        let mut reader = FrameReader::new(Input {
            interrupted: false,
            bytes: Cursor::new(bytes),
        });
        assert_eq!(reader.read_frame().unwrap().unwrap().len(), MAX_FRAME_SIZE);
        assert_eq!(reader.read_frame().unwrap().unwrap(), b"next");
    }

    #[test]
    fn stops_before_reading_an_unbounded_frame() {
        struct EndlessA {
            emitted: usize,
        }

        impl Read for EndlessA {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                buf.fill(b'a');
                self.emitted += buf.len();
                Ok(buf.len())
            }
        }

        let source = EndlessA { emitted: 0 };
        let mut reader = FrameReader::new(source);
        let err = reader.read_frame().unwrap_err();
        assert!(matches!(err, FrameError::TooLarge));
        assert!(reader.reader.emitted <= MAX_FRAME_SIZE + CHUNK_SIZE * 2);
    }

    #[test]
    fn detects_truncated_trailing_bytes_and_oversized_writes() {
        let mut reader = FrameReader::new(Cursor::new(b"{\"incomplete\":true".to_vec()));
        assert!(matches!(reader.read_frame(), Err(FrameError::Truncated)));

        let huge = "x".repeat(MAX_FRAME_SIZE + 1);
        let mut sink = Vec::new();
        assert!(matches!(
            write_json_line(&mut sink, &json!({"huge": huge})),
            Err(FrameError::TooLarge)
        ));
        assert!(sink.is_empty());
    }
}
