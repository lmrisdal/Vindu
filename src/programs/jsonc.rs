//! Reading and in-place editing of JSON with comments and trailing commas
//! (JSONC), as apps like Windows Terminal and VS Code use for their
//! settings. Edits replace or insert only the text they need, so comments,
//! formatting and key order stay as they were.

use anyhow::{Result, bail};
use serde_json::Value;

/// A parsed value and where it is in the text.
#[derive(Debug)]
struct Node {
    start: usize,
    end: usize,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    /// Members in order, and the position of the closing `}`.
    Object(Vec<(String, Node)>, usize),
    Array(Vec<Node>),
    Scalar,
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    /// Skips whitespace and comments.
    fn skip(&mut self) -> Result<()> {
        loop {
            let rest = &self.text[self.pos..];
            if rest.starts_with("//") {
                self.pos += rest.find('\n').unwrap_or(rest.len());
            } else if let Some(comment) = rest.strip_prefix("/*") {
                let Some(end) = comment.find("*/") else {
                    bail!("unclosed comment");
                };
                self.pos += end + 4;
            } else if let Some(c) = self.peek()
                && c.is_ascii_whitespace()
            {
                self.pos += 1;
            } else {
                return Ok(());
            }
        }
    }

    fn expect(&mut self, c: u8) -> Result<()> {
        self.skip()?;
        if self.peek() != Some(c) {
            bail!("expected '{}' at byte {}", c as char, self.pos);
        }
        self.pos += 1;
        Ok(())
    }

    fn value(&mut self) -> Result<Node> {
        self.skip()?;
        let start = self.pos;
        let kind = match self.peek() {
            Some(b'{') => self.object()?,
            Some(b'[') => self.array()?,
            Some(b'"') => {
                self.string()?;
                Kind::Scalar
            }
            Some(_) => {
                let len = self.text[self.pos..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
                    .unwrap_or(self.text.len() - self.pos);
                if len == 0 {
                    bail!("unexpected character at byte {}", self.pos);
                }
                self.pos += len;
                Kind::Scalar
            }
            None => bail!("unexpected end of file"),
        };
        Ok(Node {
            start,
            end: self.pos,
            kind,
        })
    }

    /// Skips a string and returns it decoded.
    fn string(&mut self) -> Result<String> {
        let start = self.pos;
        self.pos += 1;
        loop {
            match self.peek() {
                Some(b'\\') => self.pos += 2,
                Some(b'"') => break,
                Some(_) => self.pos += 1,
                None => bail!("unclosed string"),
            }
        }
        self.pos += 1;
        Ok(serde_json::from_str(&self.text[start..self.pos])?)
    }

    fn object(&mut self) -> Result<Kind> {
        self.pos += 1;
        let mut members = Vec::new();
        loop {
            self.skip()?;
            match self.peek() {
                Some(b'}') => break,
                Some(b'"') => {}
                _ => bail!("expected a key at byte {}", self.pos),
            }
            let key = self.string()?;
            self.expect(b':')?;
            members.push((key, self.value()?));
            self.skip()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => break,
                _ => bail!("expected ',' or '}}' at byte {}", self.pos),
            }
        }
        let close = self.pos;
        self.pos += 1;
        Ok(Kind::Object(members, close))
    }

    fn array(&mut self) -> Result<Kind> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip()?;
            if self.peek() == Some(b']') {
                break;
            }
            items.push(self.value()?);
            self.skip()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => break,
                _ => bail!("expected ',' or ']' at byte {}", self.pos),
            }
        }
        self.pos += 1;
        Ok(Kind::Array(items))
    }
}

fn parse(text: &str) -> Result<Node> {
    let mut parser = Parser { text, pos: 0 };
    let node = parser.value()?;
    parser.skip()?;
    if parser.pos != text.len() {
        bail!("unexpected text after the end at byte {}", parser.pos);
    }
    Ok(node)
}

impl Node {
    /// The member `key` of an object; the last one wins.
    fn get(&self, key: &str) -> Option<&Node> {
        match &self.kind {
            Kind::Object(members, _) => members.iter().rev().find(|(k, _)| k == key).map(|m| &m.1),
            _ => None,
        }
    }

    fn to_value(&self, text: &str) -> Result<Value> {
        Ok(match &self.kind {
            Kind::Object(members, _) => {
                let mut map = serde_json::Map::new();
                for (key, node) in members {
                    map.insert(key.clone(), node.to_value(text)?);
                }
                Value::Object(map)
            }
            Kind::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|n| n.to_value(text))
                    .collect::<Result<_>>()?,
            ),
            Kind::Scalar => serde_json::from_str(&text[self.start..self.end])?,
        })
    }
}

/// Strips a UTF-8 byte order mark.
fn body(text: &str) -> (&str, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    }
}

/// The whole document as a JSON value.
pub fn read(text: &str) -> Result<Value> {
    let text = body(text).1;
    parse(text)?.to_value(text)
}

/// The value at `path` (object keys), if there is one.
pub fn get(text: &str, path: &[&str]) -> Result<Option<Value>> {
    let text = body(text).1;
    let mut node = &parse(text)?;
    for key in path {
        match node.get(key) {
            Some(next) => node = next,
            None => return Ok(None),
        }
    }
    Ok(Some(node.to_value(text)?))
}

/// The indentation of the line `pos` is on.
fn indent_at(text: &str, pos: usize) -> &str {
    let line_start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[line_start..];
    &line[..line.len() - line.trim_start().len()]
}

/// `value` as JSON, with lines after the first indented by `indent`.
fn format(value: &Value, indent: &str, newline: &str) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(value, &mut ser).expect("JSON values serialize");
    String::from_utf8(out)
        .expect("JSON is UTF-8")
        .replace('\n', &format!("{newline}{indent}"))
}

/// `text` with the value at `path` set to `value`, creating objects on the
/// way as needed. Everything else is kept as it was.
pub fn set(text: &str, path: &[&str], value: &Value) -> Result<String> {
    let (bom, text) = body(text);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let root = parse(text)?;
    let mut node = &root;
    for (depth, key) in path.iter().enumerate() {
        let Kind::Object(members, close) = &node.kind else {
            bail!("{} is not an object", path[..depth].join("."));
        };
        if let Some(next) = node.get(key) {
            node = next;
            continue;
        }

        // Insert `"key": value` (wrapped in objects for the rest of the
        // path) at the end of this object.
        let mut new = value.clone();
        for key in path[depth + 1..].iter().rev() {
            new = Value::Object([(key.to_string(), new)].into_iter().collect());
        }
        let key_json = Value::String(key.to_string()).to_string();
        let (at, prefix, suffix, indent) = match members.last() {
            Some((_, last)) => {
                let indent = indent_at(text, last.start).to_string();
                // A trailing comma after the last member is allowed in JSONC.
                let mut parser = Parser {
                    text,
                    pos: last.end,
                };
                parser.skip()?;
                if parser.peek() == Some(b',') {
                    (parser.pos + 1, newline.to_string(), String::new(), indent)
                } else {
                    (last.end, format!(",{newline}"), String::new(), indent)
                }
            }
            None => {
                let outer = indent_at(text, node.start).to_string();
                let indent = format!("{outer}    ");
                // Replace whatever is between the braces (whitespace or
                // comments are dropped only if the object is empty).
                (
                    node.start + 1,
                    newline.to_string(),
                    format!("{newline}{outer}"),
                    indent,
                )
            }
        };
        let member = format!("{indent}{key_json}: {}", format(&new, &indent, newline));
        let end = if members.is_empty() { *close } else { at };
        let mut out = String::from(bom);
        out.push_str(&text[..at]);
        out.push_str(&prefix);
        out.push_str(&member);
        out.push_str(&suffix);
        out.push_str(&text[end..]);
        return Ok(out);
    }

    let indent = indent_at(text, node.start);
    Ok(format!(
        "{bom}{}{}{}",
        &text[..node.start],
        format(value, indent, newline),
        &text[node.end..]
    ))
}

/// Where the key of member `index` of the object `node` starts.
fn key_start(text: &str, node: &Node, members: &[(String, Node)], index: usize) -> Result<usize> {
    let mut parser = Parser { text, pos: 0 };
    if index == 0 {
        parser.pos = node.start + 1;
    } else {
        parser.pos = members[index - 1].1.end;
        parser.expect(b',')?;
    }
    parser.skip()?;
    Ok(parser.pos)
}

/// `text` with the member at `path` removed, along with its comma and, if
/// it was alone on its lines, its line. Unchanged if there is no such
/// member.
pub fn remove(text: &str, path: &[&str]) -> Result<String> {
    let (bom, text) = body(text);
    let Some((last, parents)) = path.split_last() else {
        bail!("no key to remove");
    };
    let root = parse(text)?;
    let mut node = &root;
    for key in parents {
        match node.get(key) {
            Some(next) => node = next,
            None => return Ok(format!("{bom}{text}")),
        }
    }
    let Kind::Object(members, _) = &node.kind else {
        return Ok(format!("{bom}{text}"));
    };
    let Some(index) = members.iter().rposition(|(k, _)| k == last) else {
        return Ok(format!("{bom}{text}"));
    };
    let start = key_start(text, node, members, index)?;
    let value_end = members[index].1.end;
    let mut parser = Parser {
        text,
        pos: value_end,
    };
    parser.skip()?;
    let (mut from, mut to) = if parser.peek() == Some(b',') {
        (start, parser.pos + 1)
    } else if index > 0 {
        // The last member without a trailing comma: drop the comma before it.
        let prev_end = members[index - 1].1.end;
        (prev_end, value_end)
    } else {
        (start, value_end)
    };
    // Take the whole line when nothing else is on it.
    let line_start = text[..from].rfind('\n').map_or(0, |i| i + 1);
    let rest = &text[to..];
    let trailing = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if from == start && text[line_start..from].trim().is_empty() {
        let after = &rest[trailing..];
        if after.starts_with("\r\n") || after.starts_with('\n') {
            from = line_start;
            to += trailing + if after.starts_with("\r\n") { 2 } else { 1 };
        }
    } else if from == start && text[from..to].ends_with(',') {
        // On a line with other members: drop the space after the comma.
        to += trailing;
    }
    Ok(format!("{bom}{}{}", &text[..from], &text[to..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE: &str = r#"{
    // My settings
    "$schema": "https://aka.ms/terminal-profiles-schema",
    "defaultProfile": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", /* PowerShell */
    "profiles":
    {
        "defaults": {},
        "list":
        [
            { "name": "Windows PowerShell", "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", },
        ],
    },
}
"#;

    #[test]
    fn reads_jsonc() {
        let value = read(SAMPLE).unwrap();
        assert_eq!(value["profiles"]["list"][0]["name"], "Windows PowerShell");
        assert_eq!(
            get(SAMPLE, &["defaultProfile"]).unwrap().unwrap(),
            "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}"
        );
        assert_eq!(
            get(SAMPLE, &["profiles", "defaults", "font"]).unwrap(),
            None
        );
    }

    #[test]
    fn replaces_values_in_place() {
        let text = set(SAMPLE, &["defaultProfile"], &json!("{x}")).unwrap();
        assert_eq!(
            text,
            SAMPLE.replace("{61c54bbd-c2c6-5271-96e7-009a87ff44bf}\", /*", "{x}\", /*")
        );
    }

    #[test]
    fn inserts_after_the_last_member() {
        let text = set(SAMPLE, &["copyOnSelect"], &json!(true)).unwrap();
        assert!(
            text.ends_with("    },\n    \"copyOnSelect\": true\n}\n"),
            "{text}"
        );
        assert_eq!(read(&text).unwrap()["copyOnSelect"], true);
    }

    #[test]
    fn inserts_into_empty_objects_with_nesting() {
        let text = set(
            SAMPLE,
            &["profiles", "defaults", "font", "size"],
            &json!(11),
        )
        .unwrap();
        assert!(
            text.contains(
                "\"defaults\": {\n            \"font\": {\n                \"size\": 11\n            }\n        },"
            ),
            "{text}"
        );
        let text = set(
            &text,
            &["profiles", "defaults", "font", "face"],
            &json!("Cascadia Mono"),
        )
        .unwrap();
        let font = get(&text, &["profiles", "defaults", "font"])
            .unwrap()
            .unwrap();
        assert_eq!(font, json!({ "size": 11, "face": "Cascadia Mono" }));
    }

    #[test]
    fn keeps_crlf_and_bom() {
        let text = "\u{feff}{\r\n    \"a\": 1\r\n}\r\n";
        let out = set(text, &["b"], &json!({ "c": 2 })).unwrap();
        assert_eq!(
            out,
            "\u{feff}{\r\n    \"a\": 1,\r\n    \"b\": {\r\n        \"c\": 2\r\n    }\r\n}\r\n"
        );
    }

    #[test]
    fn rejects_non_objects_on_the_path() {
        assert!(set(SAMPLE, &["defaultProfile", "x"], &json!(1)).is_err());
        assert!(read("{ \"a\": }").is_err());
    }

    #[test]
    fn remove_drops_members_and_their_lines() {
        let text =
            "{\n    \"a\": 1,\n    // keep\n    \"b\": {\"c\": 2, \"d\": 3},\n    \"e\": 4\n}\n";
        assert_eq!(
            remove(text, &["a"]).unwrap(),
            "{\n    // keep\n    \"b\": {\"c\": 2, \"d\": 3},\n    \"e\": 4\n}\n"
        );
        assert_eq!(
            remove(text, &["e"]).unwrap(),
            "{\n    \"a\": 1,\n    // keep\n    \"b\": {\"c\": 2, \"d\": 3}\n}\n"
        );
        assert_eq!(
            remove(text, &["b", "c"]).unwrap(),
            "{\n    \"a\": 1,\n    // keep\n    \"b\": {\"d\": 3},\n    \"e\": 4\n}\n"
        );
        assert_eq!(remove(text, &["x"]).unwrap(), text);
        assert_eq!(remove(text, &["x", "y"]).unwrap(), text);
        assert_eq!(remove("{\"a\": 1}", &["a"]).unwrap(), "{}");
        let removed = remove(SAMPLE, &["defaultProfile"]).unwrap();
        assert_eq!(get(&removed, &["defaultProfile"]).unwrap(), None);
        assert!(read(&removed).is_ok());
    }
}
