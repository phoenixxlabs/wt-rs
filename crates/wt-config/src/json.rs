//! Minimal JSONC support: strips `//` and `/* */` comments and trailing commas.

pub fn strip_jsonc(src: &str) -> String {
    // editors on Windows (Notepad, PowerShell's -Encoding utf8) put a byte-order mark first
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
                i += 1;
            }
            '/' if i + 1 < b.len() && b[i + 1] == '/' => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '/' if i + 1 < b.len() && b[i + 1] == '*' => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                    // Keep newlines so error line numbers stay meaningful.
                    if b[i] == '\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
                i += 2;
            }
            ',' => {
                // Drop the comma if the next significant char closes a container.
                let mut j = i + 1;
                loop {
                    while j < b.len() && b[j].is_whitespace() {
                        j += 1;
                    }
                    if j + 1 < b.len() && b[j] == '/' && b[j + 1] == '/' {
                        while j < b.len() && b[j] != '\n' {
                            j += 1;
                        }
                        continue;
                    }
                    if j + 1 < b.len() && b[j] == '/' && b[j + 1] == '*' {
                        j += 2;
                        while j + 1 < b.len() && !(b[j] == '*' && b[j + 1] == '/') {
                            j += 1;
                        }
                        j += 2;
                        continue;
                    }
                    break;
                }
                if j < b.len() && (b[j] == '}' || b[j] == ']') {
                    // skip the comma
                } else {
                    out.push(',');
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Set (or insert) a top-level key in a JSONC document, leaving every comment and
/// all other text untouched. `raw` is the already-encoded JSON value (e.g. `"mica"`, `true`, `85`).
/// Nested keys of the same name are never touched. Returns None if the text has no top-level object.
pub fn set_top_level(src: &str, key: &str, raw: &str) -> Option<String> {
    let b: Vec<char> = src.chars().collect();
    let n = b.len();
    let mut i = 0;
    let mut depth = 0i32;
    let mut open = None;
    let mut close = None;
    let mut last_value_end: Option<usize> = None; // end (exclusive) of the last top-level value
    let mut found: Option<(usize, usize)> = None;
    let want: Vec<char> = key.chars().collect();
    let mut expect_key = false;
    while i < n {
        let c = b[i];
        match c {
            '/' if i + 1 < n && b[i + 1] == '/' => {
                while i < n && b[i] != '\n' {
                    i += 1;
                }
            }
            '/' if i + 1 < n && b[i + 1] == '*' => {
                i += 2;
                while i + 1 < n && !(b[i] == '*' && b[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
            }
            '"' => {
                let s = i;
                i += 1;
                while i < n && b[i] != '"' {
                    if b[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
                if depth == 1 && expect_key {
                    let name: Vec<char> = b[s + 1..i - 1].to_vec();
                    // find the colon, then the value extent
                    let mut j = i;
                    while j < n && b[j] != ':' {
                        j += 1;
                    }
                    j += 1;
                    while j < n && b[j].is_whitespace() {
                        j += 1;
                    }
                    let vs = j;
                    let ve = value_end(&b, vs);
                    if name == want {
                        found = Some((vs, ve));
                    }
                    last_value_end = Some(ve);
                    expect_key = false;
                    i = ve;
                } else if depth == 1 {
                    // string value at depth 1 not preceded by a key — shouldn't happen
                }
            }
            '{' | '[' => {
                depth += 1;
                if depth == 1 && c == '{' {
                    open = Some(i);
                    expect_key = true;
                }
                i += 1;
            }
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
                i += 1;
            }
            ',' => {
                if depth == 1 {
                    expect_key = true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let (open, close) = (open?, close?);
    let mut out: String;
    if let Some((vs, ve)) = found {
        out = b[..vs].iter().collect();
        out.push_str(raw);
        out.extend(b[ve..].iter());
        return Some(out);
    }
    // Insert a new member after the last value (or right after `{` when empty).
    let enc_key = format!("\"{}\": {}", key, raw);
    match last_value_end {
        Some(ve) => {
            out = b[..ve].iter().collect();
            out.push_str(&format!(",\n    {enc_key}"));
            // keep an existing trailing comma after the last member intact
            out.extend(b[ve..].iter());
        }
        None => {
            out = b[..=open].iter().collect();
            out.push_str(&format!("\n    {enc_key}\n"));
            out.extend(b[close..].iter());
        }
    }
    Some(out)
}

fn value_end(b: &[char], mut j: usize) -> usize {
    let n = b.len();
    if j >= n {
        return n;
    }
    match b[j] {
        '"' => {
            j += 1;
            while j < n && b[j] != '"' {
                if b[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            j + 1
        }
        '{' | '[' => {
            let mut d = 0;
            while j < n {
                match b[j] {
                    '"' => {
                        j = value_end(b, j);
                        continue;
                    }
                    '/' if j + 1 < n && b[j + 1] == '/' => {
                        while j < n && b[j] != '\n' {
                            j += 1;
                        }
                        continue;
                    }
                    '/' if j + 1 < n && b[j + 1] == '*' => {
                        j += 2;
                        while j + 1 < n && !(b[j] == '*' && b[j + 1] == '/') {
                            j += 1;
                        }
                        j += 2;
                        continue;
                    }
                    '{' | '[' => d += 1,
                    '}' | ']' => {
                        d -= 1;
                        if d == 0 {
                            return j + 1;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            n
        }
        _ => {
            while j < n && !matches!(b[j], ',' | '}' | ']' | '\n' | '\r' | '/') && !b[j].is_whitespace() {
                j += 1;
            }
            j
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_top_level_value_and_keeps_comments() {
        let src = "// hi\n{\n  \"theme\": \"dark\", // keep\n  \"font\": { \"theme\": 1 },\n  \"padding\": 8,\n}\n";
        let out = set_top_level(src, "theme", "\"light\"").unwrap();
        assert!(out.contains("\"theme\": \"light\", // keep"));
        assert!(out.contains("{ \"theme\": 1 }"), "nested key untouched");
        assert!(out.starts_with("// hi\n"));
        assert!(crate::Settings::from_str(&out).is_ok());
    }

    #[test]
    fn inserts_a_missing_key() {
        let src = "{\n  \"padding\": 8 // c\n}";
        let out = set_top_level(src, "backdrop", "\"mica\"").unwrap();
        let s = crate::Settings::from_str(&out).unwrap();
        assert_eq!(s.backdrop, "mica");
        assert_eq!(s.padding, 8.0);
        let again = set_top_level("{}", "copyOnSelect", "true").unwrap();
        assert!(crate::Settings::from_str(&again).unwrap().copy_on_select);
    }

    #[test]
    fn replaces_objects_and_survives_trailing_commas() {
        let src = "{\n  \"font\": { \"face\": \"Cascadia Mono\", \"size\": 12 },\n  \"padding\": 8,\n}";
        let out = set_top_level(src, "font", "{ \"face\": \"Consolas\", \"size\": 14 }").unwrap();
        let s = crate::Settings::from_str(&out).unwrap();
        assert_eq!(s.font.face, "Consolas");
        let out2 = set_top_level(&out, "windowOpacity", "90").unwrap();
        assert_eq!(crate::Settings::from_str(&out2).unwrap().window_opacity, 90);
    }
}
