//! Server-sent events (text/event-stream), as the server writes them: `event:` / `data:` / `id:` lines, an empty line
//! ending each event, `:` comment lines (the server's `: ping`) and `retry:`. The WHATWG parsing rules, line by line.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// `event:` ("message" when absent).
    pub event: String,
    /// The `data:` lines joined with "\n".
    pub data: String,
    /// The last `id:` seen on the stream (also on events without one, as EventSource keeps it).
    pub id: Option<String>,
}

#[derive(Default)]
pub struct Parser {
    event: String,
    data: Vec<String>,
    has_data: bool,
    last_id: Option<String>,
}

impl Parser {
    pub fn new() -> Parser {
        Parser::default()
    }

    /// One line without its line ending; an event when the line ends one.
    pub fn line(&mut self, line: &str) -> Option<Event> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            let event = std::mem::take(&mut self.event);
            let data = std::mem::take(&mut self.data);
            if !std::mem::take(&mut self.has_data) {
                return None;
            }
            return Some(Event { event: if event.is_empty() { "message".into() } else { event }, data: data.join("\n"), id: self.last_id.clone() });
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                self.data.push(value.to_string());
                self.has_data = true;
            }
            "id" if !value.contains('\0') => self.last_id = Some(value.to_string()),
            _ => {}
        }
        None
    }

    /// The `id:` of the stream so far (Last-Event-ID for a reconnect).
    pub fn last_id(&self) -> Option<&str> {
        self.last_id.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Vec<Event> {
        let mut parser = Parser::new();
        text.split('\n').filter_map(|l| parser.line(l)).collect()
    }

    #[test]
    fn parses_the_servers_streams() {
        let got = events(": ping\n\nevent: delta\ndata: {\"text\":\"a\"}\n\ndata: one\ndata: two\n\nid: 7\nevent: segment\ndata:x\n\n");
        assert_eq!(
            got,
            vec![
                Event { event: "delta".into(), data: "{\"text\":\"a\"}".into(), id: None },
                Event { event: "message".into(), data: "one\ntwo".into(), id: None },
                Event { event: "segment".into(), data: "x".into(), id: Some("7".into()) },
            ]
        );
        // CRLF, a field without a colon, unknown fields, an event without data.
        assert_eq!(events("event: x\r\n\r\ndata\r\nfoo: bar\r\n\r\n"), vec![Event { event: "message".into(), data: "".into(), id: None }]);
        let mut parser = Parser::new();
        parser.line("id: 3");
        assert_eq!(parser.last_id(), Some("3"));
    }
}
