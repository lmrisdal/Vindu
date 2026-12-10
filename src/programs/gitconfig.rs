//! Reading and in-place editing of git config files (`~/.gitconfig`),
//! following git's syntax: `[section]` and `[section "subsection"]`
//! headers, `#`/`;` comments, quoted values and backslash escapes. Section
//! and key names ignore case; subsections don't. Lines continued with a
//! trailing backslash aren't supported.

/// A section header: name (lowercased) and subsection.
#[derive(Debug, PartialEq)]
struct Header {
    section: String,
    subsection: Option<String>,
}

impl Header {
    fn is(&self, section: &str, subsection: Option<&str>) -> bool {
        self.section.eq_ignore_ascii_case(section) && self.subsection.as_deref() == subsection
    }
}

/// The header on `line`, if it is one.
fn header(line: &str) -> Option<Header> {
    let inner = line.trim_start().strip_prefix('[')?;
    let close = inner.find(']')?;
    // `[section "sub"]`: the subsection is quoted, with `\"` and `\\`.
    if let Some(open) = inner[..close].find('"') {
        let mut sub = String::new();
        let mut chars = inner[open + 1..].chars();
        loop {
            match chars.next()? {
                '\\' => sub.push(chars.next()?),
                '"' => break,
                c => sub.push(c),
            }
        }
        chars.as_str().trim_start().strip_prefix(']')?;
        return Some(Header {
            section: inner[..open].trim().to_ascii_lowercase(),
            subsection: Some(sub),
        });
    }
    let name = inner[..close].trim();
    // Old `[section.subsection]` form: the subsection is lowercased.
    Some(match name.split_once('.') {
        Some((section, sub)) => Header {
            section: section.to_ascii_lowercase(),
            subsection: Some(sub.to_ascii_lowercase()),
        },
        None => Header {
            section: name.trim().to_ascii_lowercase(),
            subsection: None,
        },
    })
}

/// `(name, raw value)` if `line` sets a variable. A name without `=` is
/// `true`.
fn entry(line: &str) -> Option<(&str, Option<&str>)> {
    let line = line.trim_start();
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(line.len());
    if end == 0 || !line.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let (name, rest) = line.split_at(end);
    let rest = rest.trim_start();
    match rest.strip_prefix('=') {
        Some(value) => Some((name, Some(value))),
        None if rest.is_empty() || rest.starts_with(['#', ';']) => Some((name, None)),
        None => None,
    }
}

/// A raw value as git reads it: quotes removed, escapes resolved, comments
/// and surrounding whitespace dropped.
fn unquote(raw: &str) -> String {
    let mut out = String::new();
    // Length of `out` up to its last character that isn't trailing
    // whitespace outside quotes.
    let mut keep = 0;
    let mut quoted = false;
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                keep = out.len();
                continue;
            }
            '\\' => {
                let escaped = match chars.next() {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some('b') => '\u{8}',
                    Some(other) => other,
                    None => break,
                };
                out.push(escaped);
                keep = out.len();
                continue;
            }
            '#' | ';' if !quoted => break,
            c if c.is_whitespace() && !quoted => {
                if !out.is_empty() {
                    out.push(c);
                }
                continue;
            }
            c => out.push(c),
        }
        keep = out.len();
    }
    out.truncate(keep);
    out
}

/// `value` written so git reads it back unchanged.
fn quote(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.starts_with(char::is_whitespace)
        || value.ends_with(char::is_whitespace)
        || value.contains(['#', ';']);
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    if needs_quotes {
        format!("\"{out}\"")
    } else {
        out
    }
}

/// The value of `key` in `[section "subsection"]`; the last one wins.
pub fn get(text: &str, section: &str, subsection: Option<&str>, key: &str) -> Option<String> {
    let mut inside = false;
    let mut found = None;
    for line in text.lines() {
        if let Some(h) = header(line) {
            inside = h.is(section, subsection);
        } else if inside
            && let Some((name, raw)) = entry(line)
            && name.eq_ignore_ascii_case(key)
        {
            found = Some(raw.map_or_else(|| "true".to_string(), unquote));
        }
    }
    found
}

/// `text` with `key` set to `value` in `[section "subsection"]`, keeping
/// everything else. Replaces the last line for the key and drops earlier
/// ones, or adds the key at the end of the last matching section, or adds
/// the section at the end. Keeps CRLF line endings if the text uses them.
pub fn set(text: &str, section: &str, subsection: Option<&str>, key: &str, value: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let new_line = format!("\t{key} = {}", quote(value));
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();

    let mut inside = false;
    let mut existing = Vec::new();
    // Index after the last non-blank line of a matching section.
    let mut section_end = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(h) = header(line) {
            inside = h.is(section, subsection);
            if inside {
                section_end = Some(i + 1);
            }
            continue;
        }
        if !inside {
            continue;
        }
        if !line.trim().is_empty() {
            section_end = Some(i + 1);
        }
        if let Some((name, _)) = entry(line)
            && name.eq_ignore_ascii_case(key)
        {
            existing.push(i);
        }
    }

    if let Some((&last, earlier)) = existing.split_last() {
        lines[last] = new_line;
        for &i in earlier.iter().rev() {
            lines.remove(i);
        }
    } else if let Some(end) = section_end {
        lines.insert(end, new_line);
    } else {
        let header = match subsection {
            Some(sub) => format!(
                "[{section} \"{}\"]",
                sub.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            None => format!("[{section}]"),
        };
        lines.push(header);
        lines.push(new_line);
    }

    let mut out = lines.join(newline);
    out.push_str(newline);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# my config
[user] # me
	name = Old Name ; a comment
	email = "me@example.com"
[core]
	editor = "C:\\Program Files\\Editor\\edit.exe" --wait
	autocrlf
[url "git@github.com:"]
	insteadOf = https://github.com/
[Branch.Main]
	rebase = true
"#;

    #[test]
    fn reads_values_like_git() {
        assert_eq!(get(SAMPLE, "user", None, "name").unwrap(), "Old Name");
        assert_eq!(
            get(SAMPLE, "USER", None, "Email").unwrap(),
            "me@example.com"
        );
        assert_eq!(
            get(SAMPLE, "core", None, "editor").unwrap(),
            r"C:\Program Files\Editor\edit.exe --wait"
        );
        assert_eq!(get(SAMPLE, "core", None, "autocrlf").unwrap(), "true");
        assert_eq!(
            get(SAMPLE, "url", Some("git@github.com:"), "insteadOf").unwrap(),
            "https://github.com/"
        );
        assert_eq!(
            get(SAMPLE, "branch", Some("main"), "rebase").unwrap(),
            "true"
        );
        assert_eq!(
            get(SAMPLE, "url", Some("GIT@github.com:"), "insteadOf"),
            None
        );
        assert_eq!(get(SAMPLE, "user", None, "signingkey"), None);
    }

    #[test]
    fn replaces_existing_values() {
        let text = set(SAMPLE, "user", None, "name", "New Name");
        assert!(text.contains("\tname = New Name\n[") || text.contains("\tname = New Name\n"));
        assert_eq!(get(&text, "user", None, "name").unwrap(), "New Name");
        assert!(!text.contains("Old Name"));
        // Everything else is untouched.
        assert_eq!(text.lines().count(), SAMPLE.lines().count());
    }

    #[test]
    fn adds_keys_to_existing_sections() {
        let text = set(SAMPLE, "user", None, "signingkey", "ABC");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[4], "\tsigningkey = ABC");
        assert_eq!(lines[5], "[core]");
    }

    #[test]
    fn adds_new_sections() {
        let text = set("", "init", None, "defaultBranch", "main");
        assert_eq!(text, "[init]\n\tdefaultBranch = main\n");
        let text = set(&text, "url", Some("a\"b"), "insteadOf", "x");
        assert!(
            text.ends_with("[url \"a\\\"b\"]\n\tinsteadOf = x\n"),
            "{text}"
        );
        assert_eq!(get(&text, "url", Some("a\"b"), "insteadOf").unwrap(), "x");
    }

    #[test]
    fn values_round_trip() {
        for value in [
            r"C:\Users\me\notes.txt",
            "say \"hi\"",
            " padded ",
            "a # not a comment",
            "",
            "two\nlines",
        ] {
            let text = set("[a]\n", "a", None, "b", value);
            assert_eq!(get(&text, "a", None, "b").unwrap(), value, "{text}");
        }
    }

    #[test]
    fn duplicates_collapse_and_crlf_is_kept() {
        let text = set("[a]\r\n\tb = 1\r\n\tb = 2\r\n", "a", None, "B", "3");
        assert_eq!(text, "[a]\r\n\tB = 3\r\n");
    }
}
