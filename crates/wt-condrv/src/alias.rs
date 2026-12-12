//! Console aliases (doskey macros). Stored per executable name, matched case-insensitively,
//! expanded when a cooked read finishes. Semantics follow OpenConsole's alias.cpp.

use std::collections::BTreeMap;

/// Alias table: executable (lower-case) -> source (lower-case) -> target. Sorted maps, because
/// that is the order conhost lists them in.
#[derive(Default, Debug)]
pub struct Aliases {
    exes: BTreeMap<String, BTreeMap<String, String>>,
}

impl Aliases {
    /// AddConsoleAlias: both names are lower-cased on the way in; an empty target removes it.
    pub fn add(&mut self, exe: &str, source: &str, target: &str) -> bool {
        if source.is_empty() {
            return false;
        }
        let exe = exe.to_lowercase();
        let source = source.to_lowercase();
        if target.is_empty() {
            if let Some(m) = self.exes.get_mut(&exe) {
                m.remove(&source);
            }
        } else {
            self.exes.entry(exe).or_default().insert(source, target.to_string());
        }
        true
    }

    /// GetConsoleAlias: the whole names must match, ignoring case (measured against conhost).
    pub fn get_exact(&self, exe: &str, source: &str) -> Option<&str> {
        self.exes.get(&exe.to_lowercase())?.get(&source.to_lowercase()).map(|t| t.as_str()).filter(|t| !t.is_empty())
    }

    /// `source=target` pairs of an executable (the name ignoring case, no wildcards).
    pub fn list_exact(&self, exe: &str) -> Vec<(&str, &str)> {
        match self.exes.get(&exe.to_lowercase()) {
            Some(l) => l.iter().map(|(s, t)| (s.as_str(), t.as_str())).collect(),
            None => Vec::new(),
        }
    }

    /// Every executable that ever had an alias (even if they were all removed again).
    pub fn exe_names(&self) -> Vec<&str> {
        self.exes.keys().map(|e| e.as_str()).collect()
    }

    /// Alt+F10 in cmd.exe.
    pub fn clear_cmd_exe(&mut self) {
        if let Some(l) = self.exes.get_mut("cmd.exe") {
            l.clear();
        }
    }

    /// Expand `line` (no line ending) for `exe`. Returns the expansion (every line terminated by
    /// CR LF) and its line count, or None when no alias applies.
    pub fn expand(&self, line: &[u16], exe: &str) -> Option<(Vec<u16>, usize)> {
        let list = self.exes.get(&exe.to_lowercase())?;
        if list.is_empty() {
            return None;
        }
        // Split into at most ten space separated arguments.
        let mut args: Vec<(usize, usize)> = Vec::new();
        let mut beg = 0usize;
        while beg < line.len() {
            let end = line[beg..].iter().position(|&c| c == b' ' as u16).map(|p| beg + p).unwrap_or(line.len());
            if end == beg {
                break;
            }
            args.push((beg, end));
            if args.len() >= 10 {
                break;
            }
            if end >= line.len() {
                break;
            }
            match line[end..].iter().position(|&c| c != b' ' as u16) {
                Some(p) => beg = end + p,
                None => break,
            }
        }
        let (a0, a1) = *args.first()?;
        let name = String::from_utf16_lossy(&line[a0..a1]).to_lowercase();
        let target: Vec<u16> = list.get(&name)?.encode_utf16().collect();
        if target.is_empty() {
            return None;
        }

        let mut out: Vec<u16> = Vec::new();
        let mut lines = 0usize;
        let mut it = target.iter().copied().peekable();
        while let Some(ch) = it.next() {
            if ch != b'$' as u16 || it.peek().is_none() {
                out.push(ch);
                continue;
            }
            let code = it.next().unwrap();
            let lower = if (b'A' as u16..=b'Z' as u16).contains(&code) { code + 32 } else { code };
            match char::from_u32(lower as u32).unwrap_or('\0') {
                d @ '1'..='9' => {
                    let idx = d as usize - '0' as usize;
                    if idx < args.len() {
                        out.extend_from_slice(&line[args[idx].0..args[idx].1]);
                    }
                }
                '*' => {
                    if args.len() > 1 {
                        out.extend_from_slice(&line[args[1].0..]);
                    }
                }
                'l' => out.push(b'<' as u16),
                'g' => out.push(b'>' as u16),
                'b' => out.push(b'|' as u16),
                't' => {
                    out.extend([13, 10]);
                    lines += 1;
                }
                _ => {
                    out.push(b'$' as u16);
                    out.push(code);
                }
            }
        }
        out.extend([13, 10]);
        lines += 1;
        Some((out, lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    fn s(v: &[u16]) -> String {
        String::from_utf16_lossy(v)
    }

    #[test]
    fn expansion_rules() {
        let mut a = Aliases::default();
        a.add("cmd.exe", "ll", "dir $*");
        a.add("cmd.exe", "two", "echo $1-$2-$3");
        a.add("cmd.exe", "redir", "echo hi $G out.txt $T type out.txt $B more $L x $$");
        let (r, n) = a.expand(&u("ll /w  C:\\"), "CMD.EXE").unwrap();
        assert_eq!((s(&r).as_str(), n), ("dir /w  C:\\\r\n", 1), "$* keeps the original spacing");
        let (r, _) = a.expand(&u("two a b"), "cmd.exe").unwrap();
        assert_eq!(s(&r), "echo a-b-\r\n", "missing args expand to nothing");
        let (r, n) = a.expand(&u("redir"), "cmd.exe").unwrap();
        assert_eq!((s(&r).as_str(), n), ("echo hi > out.txt \r\n type out.txt | more < x $$\r\n", 2));
        assert!(a.expand(&u("other"), "cmd.exe").is_none());
        assert!(a.expand(&u("ll"), "powershell.exe").is_none(), "aliases are per executable");
    }

    #[test]
    fn add_replace_remove_and_listing() {
        let mut a = Aliases::default();
        a.add("a.exe", "X", "one");
        a.add("a.exe", "x", "two");
        assert_eq!(a.get_exact("a.exe", "x"), Some("two"), "names are lower-cased when stored");
        assert_eq!(a.get_exact("A.EXE", "X"), Some("two"), "lookups ignore case (measured on the OS conhost)");
        assert_eq!(a.get_exact("a.exe", "xx"), None, "but the whole name has to match");
        a.add("a.exe", "b", "bee");
        assert_eq!(a.list_exact("a.exe"), vec![("b", "bee"), ("x", "two")], "sorted");
        assert_eq!(a.exe_names(), vec!["a.exe"]);
        a.add("a.exe", "x", "");
        a.add("a.exe", "b", "");
        assert_eq!(a.get_exact("a.exe", "x"), None);
        assert_eq!(a.exe_names(), vec!["a.exe"], "an emptied executable stays listed");
        assert!(!a.add("a.exe", "", "t"));
    }
}
