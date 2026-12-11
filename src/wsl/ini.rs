//! Minimal INI reading and in-place editing, for `.wslconfig` and
//! `/etc/wsl.conf`. Section and key names ignore case.

/// `[section]` if `line` is a section header.
fn section(line: &str) -> Option<&str> {
    let line = line.trim();
    line.strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

/// `(key, value)` if `line` is a `key = value` line.
fn entry(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') || line.starts_with(';') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    Some((key.trim(), value))
}

/// The value of `key` in `[section]`; the last one wins.
pub fn get(text: &str, wanted: &str, key: &str) -> Option<String> {
    let mut current = "";
    let mut found = None;
    for line in text.lines() {
        if let Some(name) = section(line) {
            current = name;
        } else if current.eq_ignore_ascii_case(wanted)
            && let Some((k, v)) = entry(line)
            && k.eq_ignore_ascii_case(key)
        {
            found = Some(v.to_string());
        }
    }
    found
}

/// `text` with `key=value` set in `[section]`, keeping everything else.
/// Replaces existing lines for the key, or adds it at the end of the section
/// (adding the section at the end of the file if needed). Keeps CRLF line
/// endings if the text uses them.
pub fn set(text: &str, wanted: &str, key: &str, value: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let new_line = format!("{key}={value}");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();

    let mut current = String::new();
    let mut replaced = false;
    // Index after the last non-blank line of the section, for inserting.
    let mut section_end = None;
    for (i, line) in lines.iter_mut().enumerate() {
        if let Some(name) = section(line) {
            current = name.to_string();
            if current.eq_ignore_ascii_case(wanted) {
                section_end = Some(i + 1);
            }
            continue;
        }
        if !current.eq_ignore_ascii_case(wanted) {
            continue;
        }
        if !line.trim().is_empty() {
            section_end = Some(i + 1);
        }
        if let Some((k, _)) = entry(line)
            && k.eq_ignore_ascii_case(key)
        {
            *line = new_line.clone();
            replaced = true;
        }
    }

    if !replaced {
        match section_end {
            Some(at) => lines.insert(at, new_line),
            None => {
                if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(format!("[{wanted}]"));
                lines.push(new_line);
            }
        }
    }
    let mut out = lines.join(newline);
    out.push_str(newline);
    out
}

/// `text` without the lines for `key` in `[section]`.
pub fn remove(text: &str, wanted: &str, key: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut current = String::new();
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        if let Some(name) = section(line) {
            current = name.to_string();
        } else if current.eq_ignore_ascii_case(wanted)
            && entry(line).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            continue;
        }
        out.push(line);
    }
    if out.is_empty() {
        return String::new();
    }
    let mut out = out.join(newline);
    out.push_str(newline);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_finds_values() {
        let text = "# comment\n[wsl2]\nmemory = 4GB\nKernel=\"C:\\\\k\"\n\n[experimental]\nsparseVhd=true\n";
        assert_eq!(get(text, "wsl2", "memory").as_deref(), Some("4GB"));
        assert_eq!(get(text, "WSL2", "kernel").as_deref(), Some("C:\\\\k"));
        assert_eq!(
            get(text, "experimental", "sparseVhd").as_deref(),
            Some("true")
        );
        assert_eq!(get(text, "wsl2", "sparseVhd"), None);
        assert_eq!(get("", "wsl2", "memory"), None);
    }

    #[test]
    fn set_edits_in_place() {
        let text = "[wsl2]\r\nmemory=4GB\r\n\r\n[experimental]\r\nsparseVhd=true\r\n";
        assert_eq!(
            set(text, "wsl2", "memory", "8GB"),
            "[wsl2]\r\nmemory=8GB\r\n\r\n[experimental]\r\nsparseVhd=true\r\n"
        );
        assert_eq!(
            set(text, "wsl2", "swap", "0"),
            "[wsl2]\r\nmemory=4GB\r\nswap=0\r\n\r\n[experimental]\r\nsparseVhd=true\r\n"
        );
        assert_eq!(set("", "wsl2", "swap", "0"), "[wsl2]\nswap=0\n");
        assert_eq!(
            set("[wsl2]\nmemory=4GB\n", "experimental", "sparseVhd", "true"),
            "[wsl2]\nmemory=4GB\n\n[experimental]\nsparseVhd=true\n"
        );
    }

    #[test]
    fn remove_drops_the_key() {
        let text = "[a]\r\nx=1\r\ny=2\r\n[b]\r\nx=3\r\n";
        assert_eq!(remove(text, "A", "X"), "[a]\r\ny=2\r\n[b]\r\nx=3\r\n");
        assert_eq!(remove(text, "a", "z"), text);
    }
}
