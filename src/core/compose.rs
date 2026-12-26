//! Minimal, line-based reader for docker compose files.
//!
//! skap only needs service names and published ports, and must be able to
//! patch a port without touching comments or formatting – something no YAML
//! library offers. So this tracks just enough structure (indentation, block
//! scalars, flow collections, quotes, comments) to know which text really is
//! a host port.
//!
//! Not supported, i.e. silently skipped: services written in flow style
//! (`services: {app: {...}}`), ports pulled in via aliases or `extends`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// Every host port published by a service, sorted and deduplicated. Port
/// ranges are expanded; `${VAR:-3000}` counts as its default.
pub fn host_ports(raw: &str) -> Vec<u16> {
    let ports: BTreeSet<u16> = parse(raw)
        .ports
        .into_iter()
        .flat_map(|p| p.first..=p.last)
        .collect();
    ports.into_iter().collect()
}

/// Replace host ports according to `changes` (old -> new), all at once: a
/// new port that equals another old one is not replaced again. Every other
/// byte stays as it is.
///
/// Returns the new text and the old ports that were replaced. Ports that are
/// part of a range can't be changed individually and are left alone.
pub fn replace_host_ports(raw: &str, changes: &BTreeMap<u16, u16>) -> (String, BTreeSet<u16>) {
    let (singles, ranges): (Vec<_>, Vec<_>) =
        parse(raw).ports.into_iter().partition(|p| !p.is_range);
    let mut out = raw.to_string();
    let mut replaced = BTreeSet::new();
    // Back to front, so that earlier positions stay valid.
    for port in singles.iter().rev() {
        let old = port.first;
        let in_range = ranges.iter().any(|r| (r.first..=r.last).contains(&old));
        if let (Some(new), false) = (changes.get(&old), in_range) {
            out.replace_range(port.span.clone(), &new.to_string());
            replaced.insert(old);
        }
    }
    (out, replaced)
}

/// Names of all services, in file order.
#[allow(dead_code)] // not used by a command yet
pub fn service_names(raw: &str) -> Vec<String> {
    parse(raw).services
}

/// The top-level `name:` (compose project name), if set.
#[allow(dead_code)] // not used by a command yet
pub fn top_level_name(raw: &str) -> Option<String> {
    parse(raw).name
}

#[derive(Default)]
struct Compose {
    name: Option<String>,
    services: Vec<String>,
    /// In file order.
    ports: Vec<HostPort>,
}

struct HostPort {
    first: u16,
    last: u16,
    is_range: bool,
    /// Byte range of the number in the original text.
    span: Range<usize>,
}

/// Where in the document the current line is.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Other,
    Services,
}

fn parse(raw: &str) -> Compose {
    let text = blank_comments(raw);
    let mut out = Compose::default();
    let mut section = Section::Other;
    let mut service_indent = None;
    let mut prop_indent = None;
    let mut in_ports = false;
    // Set while inside a block scalar: indentation of its key.
    let mut scalar_indent: Option<usize> = None;
    // End of the last (possibly multi-line) flow collection.
    let mut flow_until = 0;

    let mut next_line = 0;
    for line in text.split_inclusive('\n') {
        let start = next_line;
        next_line += line.len();
        let body = line.trim();
        if body.is_empty() || start < flow_until {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if let Some(parent) = scalar_indent {
            if indent > parent {
                continue;
            }
            scalar_indent = None;
        }

        // Strip list dashes; `pos` ends up at the key or scalar.
        let mut pos = start + indent;
        let end = pos + body.len();
        let is_item = is_dash(&text[pos..end]);
        let mut parent = indent;
        while is_dash(&text[pos..end]) {
            parent = pos - start;
            pos = skip_spaces(&text, pos + 1, end);
        }

        let key = split_key(&text, pos, end);
        let value = match &key {
            Some((_, value_start)) => {
                parent = pos - start;
                strip_anchor(&text, *value_start, end)
            }
            None => strip_anchor(&text, pos, end),
        };
        let value_text = &text[value..end];
        if is_block_scalar(value_text) {
            scalar_indent = Some(parent);
        } else if value_text.starts_with(['[', '{']) {
            flow_until = flow_end(&text, value);
        }
        let key = key.map(|(name, _)| name);

        // Structure: top level > services > service > property.
        if !is_item {
            if indent == 0 {
                service_indent = None;
                prop_indent = None;
                in_ports = false;
                section = Section::Other;
                match key {
                    Some("services") => section = Section::Services,
                    Some("name") => out.name = Some(unquote(value_text).to_string()),
                    _ => {}
                }
                continue;
            }
            if section != Section::Services {
                continue;
            }
            if indent <= *service_indent.get_or_insert(indent) {
                if let Some(name) = key {
                    out.services.push(name.to_string());
                }
                prop_indent = None;
                in_ports = false;
                continue;
            }
            if indent <= *prop_indent.get_or_insert(indent) {
                in_ports = key == Some("ports");
                if in_ports && value_text.starts_with('[') {
                    for item in split_flow(&text, value..flow_until) {
                        read_item(&text, item, &mut out.ports);
                    }
                }
                continue;
            }
        }
        if !in_ports || prop_indent.is_some_and(|p| indent < p) {
            continue;
        }
        // Inside a `ports:` block: a list item, or a further line of a
        // long-syntax item.
        match key {
            Some("published") => out.ports.extend(read_port(&text, value..end)),
            Some(_) => {}
            None if value_text.starts_with('{') => {
                read_item(&text, value..flow_until, &mut out.ports)
            }
            None if is_item => read_item(&text, value..end, &mut out.ports),
            None => {}
        }
    }
    out
}

/// One entry of a `ports` list: `"host:container"` or `{published: ...}`.
fn read_item(text: &str, item: Range<usize>, ports: &mut Vec<HostPort>) {
    if !text[item.clone()].starts_with('{') {
        ports.extend(read_short_syntax(text, item));
        return;
    }
    for pair in split_flow(text, item) {
        // JSON-like maps allow `"published":80` without a space.
        let Some(colon) = text[pair.clone()].find(':') else {
            continue;
        };
        if unquote(text[pair.start..pair.start + colon].trim_end()) == "published" {
            let value = skip_spaces(text, pair.start + colon + 1, pair.end);
            ports.extend(read_port(text, value..pair.end));
        }
    }
}

/// `[ip:]host:container[/protocol]`. Without a host part there is nothing
/// to collide with, so `"80"` and `"127.0.0.1::80"` yield `None`.
fn read_short_syntax(text: &str, item: Range<usize>) -> Option<HostPort> {
    let item = unquoted_range(text, item);
    let mut colons = Vec::new();
    let mut depth = 0;
    for (i, b) in text[item.clone()].bytes().enumerate() {
        match b {
            // `${VAR:-x}` and `[::1]` contain colons of their own.
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b':' if depth == 0 => colons.push(item.start + i),
            _ => {}
        }
    }
    let host_end = *colons.last()?;
    let host_start = match colons.len() {
        1 => item.start,
        n => colons[n - 2] + 1,
    };
    read_port(text, host_start..host_end)
}

/// A port `3000`, range `3000-3005` or variable with such a default.
fn read_port(text: &str, value: Range<usize>) -> Option<HostPort> {
    let value = unquoted_range(text, value);
    let s = &text[value.clone()];
    if let Some(inner) = s.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        let dash = inner.find('-')?;
        return read_port(text, value.start + 2 + dash + 1..value.end - 1);
    }
    let number = |s: &str| {
        let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| s.parse::<u16>().ok()).flatten()
    };
    let (first, last, is_range) = match s.split_once('-') {
        Some((a, b)) => (number(a)?, number(b)?, true),
        None => (number(s)?, number(s)?, false),
    };
    // 0 asks docker for a random port.
    (first != 0 && first <= last).then_some(HostPort {
        first,
        last,
        is_range,
        span: value,
    })
}

// ---------------------------------------------------------------------------
// Lexical helpers. All positions are byte offsets into the whole text.
// ---------------------------------------------------------------------------

/// Copy of `raw` with every comment replaced by as many spaces, so that
/// offsets stay valid.
fn blank_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.split_inclusive('\n') {
        let mut quotes = Quotes::default();
        let mut prev = b' ';
        let comment = line.bytes().position(|b| {
            let starts = b == b'#' && !quotes.inside() && prev.is_ascii_whitespace();
            quotes.feed(prev, b);
            prev = b;
            starts
        });
        let Some(comment) = comment else {
            out.push_str(line);
            continue;
        };
        let end = line.trim_end_matches(['\n', '\r']).len();
        out.push_str(&line[..comment]);
        out.extend(std::iter::repeat_n(' ', end - comment));
        out.push_str(&line[end..]);
    }
    out
}

/// Tracks whether a scan is inside a quoted scalar.
#[derive(Default)]
struct Quotes {
    open: Option<u8>,
    escaped: bool,
}

impl Quotes {
    fn inside(&self) -> bool {
        self.open.is_some()
    }

    /// `prev` is the byte before `b`: a quote in the middle of a word (as in
    /// `don't`) does not open a quoted scalar.
    fn feed(&mut self, prev: u8, b: u8) {
        match self.open {
            Some(b'"') if self.escaped => self.escaped = false,
            Some(b'"') if b == b'\\' => self.escaped = true,
            Some(q) if b == q => self.open = None,
            Some(_) => {}
            None => {
                let at_start = prev.is_ascii_whitespace() || b"[{,:".contains(&prev);
                if at_start && (b == b'"' || b == b'\'') {
                    self.open = Some(b);
                }
            }
        }
    }
}

fn is_dash(s: &str) -> bool {
    s == "-" || s.starts_with("- ")
}

fn skip_spaces(text: &str, start: usize, end: usize) -> usize {
    let s = &text[start..end];
    end - s.trim_start().len()
}

/// Split `key: value` at the first colon that ends a key. Returns the key
/// and the start of the value (== `end` if there is none).
fn split_key(text: &str, start: usize, end: usize) -> Option<(&str, usize)> {
    let s = &text[start..end];
    if s.starts_with(['[', '{']) {
        return None;
    }
    let mut quotes = Quotes::default();
    let mut prev = b' ';
    for (i, b) in s.bytes().enumerate() {
        let next = s.as_bytes().get(i + 1);
        let ends_key = next.is_none_or(|b| b.is_ascii_whitespace());
        if b == b':' && !quotes.inside() && ends_key {
            let key = unquote(s[..i].trim_end());
            return Some((key, skip_spaces(text, start + i + 1, end)));
        }
        quotes.feed(prev, b);
        prev = b;
    }
    None
}

/// Skip `&anchor` in front of a value.
fn strip_anchor(text: &str, start: usize, end: usize) -> usize {
    let s = &text[start..end];
    if !s.starts_with('&') {
        return start;
    }
    let len = s.find(char::is_whitespace).unwrap_or(s.len());
    skip_spaces(text, start + len, end)
}

/// `|`, `>` and variants like `|-` or `>2+`.
fn is_block_scalar(value: &str) -> bool {
    value.strip_prefix(['|', '>']).is_some_and(|rest| {
        rest.bytes()
            .all(|b| b.is_ascii_digit() || b == b'+' || b == b'-')
    })
}

/// End (exclusive) of the flow collection starting at `start`.
fn flow_end(text: &str, start: usize) -> usize {
    let mut depth = 0;
    let mut quotes = Quotes::default();
    let mut prev = b' ';
    for (i, b) in text[start..].bytes().enumerate() {
        if !quotes.inside() {
            match b {
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return start + i + 1;
            }
        }
        quotes.feed(prev, b);
        prev = b;
    }
    text.len()
}

/// Split a flow collection (brackets included) at its top-level commas.
fn split_flow(text: &str, flow: Range<usize>) -> Vec<Range<usize>> {
    let closed = flow.len() >= 2 && text[flow.clone()].ends_with([']', '}']);
    let inner = flow.start + 1..flow.end - usize::from(closed);
    let mut items = Vec::new();
    let mut depth = 0;
    let mut quotes = Quotes::default();
    let mut prev = b' ';
    let mut item_start = inner.start;
    let mut push = |start: usize, end: usize| {
        let start = skip_spaces(text, start, end);
        let len = text[start..end].trim_end().len();
        if len > 0 {
            items.push(start..start + len);
        }
    };
    for (i, b) in text.bytes().enumerate().take(inner.end).skip(inner.start) {
        if !quotes.inside() {
            match b {
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                b',' if depth == 0 => {
                    push(item_start, i);
                    item_start = i + 1;
                }
                _ => {}
            }
        }
        quotes.feed(prev, b);
        prev = b;
    }
    push(item_start, inner.end);
    items
}

/// `value` without its surrounding quotes, if any.
fn unquoted_range(text: &str, value: Range<usize>) -> Range<usize> {
    let s = &text[value.clone()];
    let quoted = s.len() >= 2 && (s.starts_with('"') || s.starts_with('\''));
    if quoted && s.as_bytes()[0] == s.as_bytes()[s.len() - 1] {
        value.start + 1..value.end - 1
    } else {
        value
    }
}

fn unquote(s: &str) -> &str {
    &s[unquoted_range(s, 0..s.len())]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wrap `ports` lines into a service definition.
    fn service(ports: &str) -> String {
        format!("services:\n  app:\n    image: x\n    ports:\n{ports}")
    }

    fn replace(raw: &str, changes: &[(u16, u16)]) -> (String, Vec<u16>) {
        let (out, replaced) = replace_host_ports(raw, &changes.iter().copied().collect());
        (out, replaced.into_iter().collect())
    }

    #[test]
    fn short_syntax_variants() {
        for (item, expected) in [
            (r#""3000:80""#, vec![3000]),
            ("'3000:80'", vec![3000]),
            ("3000:80", vec![3000]),
            (r#""3000:80/udp""#, vec![3000]),
            (r#""127.0.0.1:3000:80""#, vec![3000]),
            (r#""[::1]:3000:80""#, vec![3000]),
            (r#""::1:3000:80""#, vec![3000]),
            (r#""3000-3002:80-82""#, vec![3000, 3001, 3002]),
            (r#""${PORT:-3000}:80""#, vec![3000]),
            (r#""${PORT-3000}:80""#, vec![3000]),
            (r#""${IP:-127.0.0.1}:${PORT:-3000}:${C:-80}""#, vec![3000]),
            (r#""${A:-${B:-3000}}:80""#, vec![3000]),
            ("${PORT:-3000}:80 # why", vec![3000]),
            (r#"&web "3000:80""#, vec![3000]),
            // No fixed host port.
            (r#""80""#, vec![]),
            ("80", vec![]),
            ("80/tcp", vec![]),
            (r#""127.0.0.1::80""#, vec![]),
            (r#""0:80""#, vec![]),
            (r#""${PORT}:80""#, vec![]),
            (r#""$PORT:80""#, vec![]),
            (r#""${PORT:?missing}:80""#, vec![]),
            // Nonsense must not panic.
            (r#""99999:80""#, vec![]),
            (r#""3005-3000:80""#, vec![]),
            (r#"":80""#, vec![]),
            (r#"":""#, vec![]),
            ("\"", vec![]),
            ("", vec![]),
            ("*alias", vec![]),
        ] {
            let raw = service(&format!("      - {item}\n"));
            assert_eq!(host_ports(&raw), expected, "{item}");
        }
    }

    #[test]
    fn long_and_flow_syntax() {
        let raw = service(
            "      - target: 80\n        published: 3000\n        mode: host\n      \
             - published: \"3001\"\n        target: 81\n      \
             -\n        target: 82\n        published: '3002-3003'\n      \
             - {target: 83, published: 3004}\n      \
             - {\"published\":\"${P:-3005}\",\"target\":84}\n      \
             - target: 85\n",
        );
        assert_eq!(host_ports(&raw), [3000, 3001, 3002, 3003, 3004, 3005]);

        let flow = "services:\n  a:\n    ports: [\"3000:80\", 3001:81, '82', {published: 3002}]\n  \
                    b:\n    ports: [\n      \"3003:80\", # \"9999:1\"\n      \"3004:80\",\n    ]\n    \
                    command: [\n  \"x\",\n\"ports: 1:2\"]\n  c:\n    ports: []\n";
        assert_eq!(host_ports(flow), [3000, 3001, 3002, 3003, 3004]);
        assert_eq!(service_names(flow), ["a", "b", "c"]);
    }

    #[test]
    fn list_may_be_indented_like_its_key() {
        let raw = "services:\n  a:\n    ports:\n    - 3000:80\n    - '3001:81'\n    environment:\n    - 4000:1\n";
        assert_eq!(host_ports(raw), [3000, 3001]);
    }

    const TRICKY: &str = r#"# ports: ["1:1"]
name: "my-shop"   # project
x-common: &common
  ports:
    - "1111:1"
services:

  web:   # frontend
    <<: *common
    build:
      context: .
      ports:
        - "2222:2"
    command: |
      services:
        fake:
          ports:
            - "3333:3"

      - "3333:3"
    environment:
      - "URL=http://db:5432/x"
      - PORTS=8080:80
      - "MSG=it's # fine"
    extra_hosts: ["h2:1.2.3.4"]
    volumes:
      - ./3000:/data   # "3000:80"
    ports: &web
      # - "4444:80"
      - "3000:80"      # host port 3000

      - '3001:3000'
    healthcheck:
      test: ["CMD", "curl", "localhost:3000"]
  "db":
    image: postgres
    ports: *web
    entrypoint:
      - sh
      - -c
      - >-
        ports:
          - "5555:5"
    expose:
      - "5432"
volumes:
  data:
    ports:
      - "6666:6"
"#;

    #[test]
    fn only_real_port_mappings_count() {
        assert_eq!(host_ports(TRICKY), [3000, 3001]);
        assert_eq!(service_names(TRICKY), ["web", "db"]);
        assert_eq!(top_level_name(TRICKY).as_deref(), Some("my-shop"));
        assert_eq!(top_level_name("services: {}\n"), None);
    }

    #[test]
    fn replace_changes_nothing_but_host_ports() {
        let (out, replaced) = replace(TRICKY, &[(3000, 3001), (3001, 3000), (5432, 1), (80, 1)]);
        let expected = TRICKY
            .replace("\"3000:80\"      #", "\"3001:80\"      #")
            .replace("'3001:3000'", "'3000:3000'");
        assert_eq!(out, expected);
        assert_eq!(replaced, [3000, 3001]);
        assert_eq!(replace(TRICKY, &[]).0, TRICKY);
    }

    #[test]
    fn replace_handles_every_syntax_and_crlf() {
        let raw = service(
            "      - \"127.0.0.1:3000:3000/udp\"\r\n      - ${P:-3001}:80\r\n      \
             - target: 3002\r\n        published: '3002'\r\n      - {published: 3003}\r\n",
        );
        let changes = [(3000, 40000), (3001, 41), (3002, 42), (3003, 43)];
        let (out, replaced) = replace(&raw, &changes);
        let expected = service(
            "      - \"127.0.0.1:40000:3000/udp\"\r\n      - ${P:-41}:80\r\n      \
             - target: 3002\r\n        published: '42'\r\n      - {published: 43}\r\n",
        );
        assert_eq!(out, expected);
        assert_eq!(replaced, [3000, 3001, 3002, 3003]);
    }

    #[test]
    fn ports_in_ranges_are_not_replaced() {
        let raw = service("      - \"3000-3002:80-82\"\n      - 3001:80\n      - 3005:80\n");
        let (out, replaced) = replace(&raw, &[(3001, 1), (3005, 4)]);
        assert_eq!(out, raw.replace("3005", "4"));
        assert_eq!(replaced, [3005]);
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for raw in [
            "",
            "services:",
            "services:\n  a:\n    ports: [",
            "services:\n  a:\n    ports: [{",
            "services:\n  a:\n    ports: [\"",
            "services:\n  a:\n    ports:\n      - {",
            "services:\n  a:\n    ports:\n      - {published: \"ü",
            "services:\n\ta:\n",
            "services: [ports: [\"1:2\"",
            "- - - x\n  ü: 'ä\n",
            ":\n -\n:",
        ] {
            host_ports(raw);
            replace(raw, &[(1, 2)]);
        }
        // Cut a real file at every position.
        for (i, _) in TRICKY.char_indices() {
            host_ports(&TRICKY[..i]);
        }
    }
}
