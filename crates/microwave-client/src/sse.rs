//! Incremental decoder for server-sent events.

/// Maximum number of bytes buffered for a pending line plus event data.
pub const MAX_EVENT_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SseError {
    #[error("server-sent event exceeds the {limit} byte limit")]
    TooLarge { limit: usize },
    #[error("server-sent event is not valid UTF-8")]
    InvalidUtf8,
}

#[derive(Debug, Default)]
pub struct SseDecoder {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    id: Option<String>,
    event: Option<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, SseError> {
        let mut events = Vec::new();
        let mut remaining = chunk;
        while !remaining.is_empty() {
            if let Some(newline) = remaining.iter().position(|&byte| byte == b'\n') {
                self.append_line_bytes(&remaining[..newline])?;
                self.finish_line(&mut events)?;
                remaining = &remaining[newline + 1..];
            } else {
                self.append_line_bytes(remaining)?;
                remaining = &[];
            }
        }
        Ok(events)
    }

    fn append_line_bytes(&mut self, bytes: &[u8]) -> Result<(), SseError> {
        let buffered = self
            .line
            .len()
            .saturating_add(bytes.len())
            .saturating_add(self.data.len());
        if buffered > MAX_EVENT_BYTES {
            return Err(too_large());
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn finish_line(&mut self, events: &mut Vec<SseEvent>) -> Result<(), SseError> {
        let mut line = std::mem::take(&mut self.line);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let text = std::str::from_utf8(&line).map_err(|_| SseError::InvalidUtf8)?;
        if text.is_empty() {
            self.dispatch(events);
            return Ok(());
        }
        if text.starts_with(':') {
            return Ok(());
        }
        let (field, value) = match text.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (text, ""),
        };
        match field {
            "id" => {
                // Keep an explicit empty `id:` as `Some("")` so callers can
                // distinguish it from an absent id and clear the resume cursor.
                self.id = Some(value.to_string());
            }
            "event" => self.event = Some(value.to_string()),
            "data" => self.push_data(value)?,
            _ => {}
        }
        Ok(())
    }

    fn push_data(&mut self, value: &str) -> Result<(), SseError> {
        let separator = usize::from(self.has_data);
        let prospective = self
            .data
            .len()
            .saturating_add(separator)
            .saturating_add(value.len());
        if prospective > MAX_EVENT_BYTES {
            return Err(too_large());
        }
        if self.has_data {
            self.data.push('\n');
        }
        self.data.push_str(value);
        self.has_data = true;
        Ok(())
    }

    fn dispatch(&mut self, events: &mut Vec<SseEvent>) {
        let data = std::mem::take(&mut self.data);
        self.has_data = false;
        let id = self.id.take();
        let event = self.event.take();
        if !data.is_empty() {
            events.push(SseEvent { id, event, data });
        }
    }
}

fn too_large() -> SseError {
    SseError::TooLarge {
        limit: MAX_EVENT_BYTES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_events_across_arbitrary_chunk_splits() {
        let input = "id: boot-1\nevent: log\ndata: {\"a\":\"café\"}\n\nid: boot-2\nevent: run\ndata: {\"status\":\"success\"}\n\n";
        for chunk_size in 1..=input.len() {
            let mut decoder = SseDecoder::new();
            let mut events = Vec::new();
            for chunk in input.as_bytes().chunks(chunk_size) {
                events.extend(decoder.push(chunk).unwrap());
            }
            assert_eq!(events.len(), 2, "chunk_size {chunk_size}");
            assert_eq!(events[0].id.as_deref(), Some("boot-1"));
            assert_eq!(events[0].event.as_deref(), Some("log"));
            assert_eq!(events[0].data, "{\"a\":\"café\"}");
            assert_eq!(events[1].id.as_deref(), Some("boot-2"));
            assert_eq!(events[1].event.as_deref(), Some("run"));
        }
    }

    #[test]
    fn handles_crlf_comments_multiline_data_and_control_events() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b": keepalive\r\n\r\nretry: 1000\r\nid: boot-1\r\nevent: resync\r\ndata: {}\r\n\r\n")
            .unwrap();
        assert_eq!(
            events,
            vec![SseEvent {
                id: Some("boot-1".to_string()),
                event: Some("resync".to_string()),
                data: "{}".to_string(),
            }]
        );

        let events = decoder.push(b"data: one\ndata: two\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, None);
        assert_eq!(events[0].event, None);
        assert_eq!(events[0].data, "one\ntwo");

        assert_eq!(decoder.push(b": only a comment\n\n").unwrap(), Vec::new());
        assert_eq!(decoder.push(b"event: run\n\n").unwrap(), Vec::new());
    }

    #[test]
    fn rejects_oversized_events_and_invalid_utf8() {
        let mut decoder = SseDecoder::new();
        let huge = vec![b'x'; MAX_EVENT_BYTES + 1];
        assert_eq!(
            decoder.push(&huge),
            Err(SseError::TooLarge {
                limit: MAX_EVENT_BYTES
            })
        );
        let mut decoder = SseDecoder::new();
        assert_eq!(decoder.push(b"data: \xff\n\n"), Err(SseError::InvalidUtf8));
    }

    #[test]
    fn rejects_multiline_data_that_accumulates_past_the_limit() {
        let mut decoder = SseDecoder::new();
        let half = MAX_EVENT_BYTES / 2;
        let mut first = b"data: ".to_vec();
        first.extend(std::iter::repeat_n(b'x', half));
        first.push(b'\n');
        assert_eq!(decoder.push(&first).unwrap(), Vec::new());

        let mut second = b"data: ".to_vec();
        second.extend(std::iter::repeat_n(b'y', half + 1));
        assert_eq!(
            decoder.push(&second),
            Err(SseError::TooLarge {
                limit: MAX_EVENT_BYTES
            })
        );
    }

    #[test]
    fn handles_crlf_split_across_chunks_and_unknown_fields() {
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for chunk in b"ignored: value\r\nid: 7\r\ndata: a\r\n\r".chunks(1) {
            events.extend(decoder.push(chunk).unwrap());
        }
        assert_eq!(events, Vec::new());
        events.extend(decoder.push(b"\n").unwrap());
        assert_eq!(
            events,
            vec![SseEvent {
                id: Some("7".to_string()),
                event: None,
                data: "a".to_string(),
            }]
        );
    }
}
