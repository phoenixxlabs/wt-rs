//! Command history, shared per application name the way conhost keeps it (cmd.exe's Up/F7/F8
//! and `doskey /history` all read this). Semantics follow OpenConsole's history.cpp.

pub type Index = i32;

#[derive(Clone, Debug)]
pub struct CommandHistory {
    /// Lower-cased executable name this list belongs to.
    pub app: String,
    /// The client process that currently owns the list (None = parked for reuse).
    pub process: Option<usize>,
    cmds: Vec<Vec<u16>>,
    max: usize,
    /// Index of the command last shown by Up/Down/F-keys; -1 when none.
    pub last_displayed: Index,
    /// "Next Up shows the most recent command" flag (CLE_RESET).
    pub reset: bool,
}

impl CommandHistory {
    fn new(app: &str, process: usize, max: usize) -> CommandHistory {
        CommandHistory { app: app.to_lowercase(), process: Some(process), cmds: Vec::new(), max, last_displayed: -1, reset: false }
    }

    pub fn len(&self) -> Index {
        self.cmds.len() as Index
    }
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
    pub fn commands(&self) -> &[Vec<u16>] {
        &self.cmds
    }

    pub fn nth(&self, i: Index) -> &[u16] {
        if i >= 0 && (i as usize) < self.cmds.len() {
            &self.cmds[i as usize]
        } else {
            &[]
        }
    }

    fn reset_pos(&mut self) {
        self.last_displayed = self.len() - 1;
        self.reset = true;
    }

    /// Remember a command line. `no_dup` removes an older identical entry first.
    pub fn add(&mut self, cmd: &[u16], no_dup: bool) {
        if self.max == 0 || cmd.is_empty() {
            return;
        }
        if self.cmds.last().map(|c| c.as_slice()) != Some(cmd) {
            let mut reuse: Option<Vec<u16>> = None;
            if no_dup {
                if let Some(i) = self.find_matching(cmd, self.last_displayed, true, false) {
                    reuse = Some(self.remove(i));
                }
            }
            if self.cmds.len() == self.max {
                self.cmds.remove(0);
                self.last_displayed -= 1;
            }
            self.cmds.push(reuse.unwrap_or_else(|| cmd.to_vec()));
            let ld = self.last_displayed;
            if ld == -1 || self.nth(ld) != cmd {
                self.reset_pos();
            }
        }
        self.reset = true;
    }

    /// Up (`previous`) / Down.
    pub fn retrieve(&mut self, previous: bool) -> Vec<u16> {
        if previous {
            if self.reset {
                self.reset = false;
            } else {
                self.last_displayed -= 1;
            }
        } else {
            self.last_displayed += 1;
        }
        self.retrieve_nth(self.last_displayed)
    }

    pub fn retrieve_nth(&mut self, index: Index) -> Vec<u16> {
        if self.cmds.is_empty() {
            self.last_displayed = 0;
            return Vec::new();
        }
        self.last_displayed = index.clamp(0, self.len() - 1);
        self.cmds[self.last_displayed as usize].clone()
    }

    pub fn last_command(&self) -> Vec<u16> {
        self.nth(self.last_displayed).to_vec()
    }

    pub fn empty(&mut self) {
        self.cmds.clear();
        self.last_displayed = -1;
        self.reset = true;
    }

    pub fn at_first(&self) -> bool {
        if self.reset {
            return false;
        }
        let mut i = self.last_displayed - 1;
        if i == -1 {
            i = self.len() - 1;
        }
        i == self.len() - 1
    }

    pub fn at_last(&self) -> bool {
        self.last_displayed == self.len() - 1
    }

    fn prev(&self, ind: &mut Index) {
        if *ind <= 0 {
            *ind = self.len();
        }
        *ind -= 1;
    }

    /// Search backwards from `start` for a command beginning with `given` (F8, and no-dup).
    pub fn find_matching(&mut self, given: &[u16], start: Index, exact: bool, just_looking: bool) -> Option<Index> {
        let mut found = start;
        if self.cmds.is_empty() {
            return None;
        }
        if !just_looking && self.reset {
            self.reset = false;
        } else {
            self.prev(&mut found);
        }
        if given.is_empty() {
            return Some(found);
        }
        for _ in 0..self.cmds.len() {
            let stored = &self.cmds[found as usize];
            let size_ok = if exact { given.len() == stored.len() } else { given.len() <= stored.len() };
            if size_ok && stored.starts_with(given) {
                return Some(found);
            }
            self.prev(&mut found);
        }
        None
    }

    pub fn remove(&mut self, i: Index) -> Vec<u16> {
        if i < 0 || i >= self.len() {
            return Vec::new();
        }
        let s = self.cmds.remove(i as usize);
        if self.last_displayed == i {
            self.last_displayed = -1;
        } else if self.last_displayed > i {
            // conhost decrements modulo the buffer capacity
            if self.last_displayed <= 0 {
                self.last_displayed = self.max as Index;
            }
            self.last_displayed -= 1;
        }
        s
    }

    pub fn swap(&mut self, a: Index, b: Index) {
        let n = self.len();
        if a != b && a >= 0 && a < n && b >= 0 && b < n {
            self.cmds.swap(a as usize, b as usize);
        }
    }

    fn realloc(&mut self, max: usize) {
        if self.max == max {
            return;
        }
        self.cmds.truncate(max);
        self.reset = true;
        self.last_displayed = self.len() - 1;
        self.max = max;
    }
}

/// All the per-application lists plus the console-wide history settings.
#[derive(Debug)]
pub struct History {
    /// Most recently used first.
    lists: Vec<CommandHistory>,
    pub buffer_size: usize,
    pub num_buffers: usize,
    pub no_dup: bool,
}

impl Default for History {
    fn default() -> Self {
        History { lists: Vec::new(), buffer_size: 50, num_buffers: 4, no_dup: false }
    }
}

impl History {
    /// Index of the list owned by a client process.
    pub fn find(&self, process: usize) -> Option<usize> {
        self.lists.iter().position(|l| l.process == Some(process))
    }

    pub fn find_by_exe(&self, app: &str) -> Option<usize> {
        self.lists.iter().position(|l| l.process.is_some() && l.app.eq_ignore_ascii_case(app))
    }

    /// Lists visible to the history APIs (conhost only answers for allocated ones).
    pub fn by_exe(&self, app: &str) -> Option<&CommandHistory> {
        self.find_by_exe(app).map(|i| &self.lists[i])
    }

    pub fn get(&mut self, idx: usize) -> &mut CommandHistory {
        &mut self.lists[idx]
    }

    /// The list for a process, allocating (or recycling the least useful) one on first use.
    pub fn for_process(&mut self, process: usize, app: &str) -> Option<usize> {
        if let Some(i) = self.find(process) {
            return Some(i);
        }
        self.allocate(app, process)
    }

    pub fn allocate(&mut self, app: &str, process: usize) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut same_app = false;
        for (i, l) in self.lists.iter().enumerate() {
            if l.process.is_none() && l.app.eq_ignore_ascii_case(app) {
                best = Some(i);
                same_app = true;
                break;
            }
        }
        if !same_app && self.lists.len() < self.num_buffers {
            self.lists.insert(0, CommandHistory::new(app, process, self.buffer_size));
            return Some(0);
        }
        if best.is_none() {
            for (i, l) in self.lists.iter().enumerate() {
                if l.process.is_none() && (l.cmds.is_empty() || best.is_none() || !self.lists[best.unwrap()].cmds.is_empty()) {
                    best = Some(i);
                }
            }
        }
        let i = best?;
        let mut l = self.lists.remove(i);
        if !same_app {
            l.cmds.clear();
            l.last_displayed = -1;
            l.app = app.to_lowercase();
        }
        l.process = Some(process);
        self.lists.insert(0, l);
        Some(0)
    }

    /// A client went away: park its list so the next instance of the same app inherits it.
    pub fn free(&mut self, process: usize) {
        if let Some(i) = self.find(process) {
            self.lists[i].process = None;
        }
    }

    pub fn resize_all(&mut self, n: usize) {
        self.buffer_size = n;
        for l in &mut self.lists {
            l.realloc(n);
        }
    }

    pub fn set_commands_for_exe(&mut self, app: &str, n: usize) {
        if let Some(i) = self.find_by_exe(app) {
            self.lists[i].realloc(n);
            let l = self.lists.remove(i);
            self.lists.insert(0, l);
        }
    }

    pub fn expunge_exe(&mut self, app: &str) {
        if let Some(i) = self.find_by_exe(app) {
            self.lists[i].empty();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn up_walks_back_and_down_forward() {
        let mut h = History::default();
        let i = h.for_process(1, "cmd.exe").unwrap();
        let l = h.get(i);
        for c in ["one", "two", "three"] {
            l.add(&u(c), false);
        }
        assert_eq!(l.retrieve(true), u("three"));
        assert_eq!(l.retrieve(true), u("two"));
        assert_eq!(l.retrieve(true), u("one"));
        assert_eq!(l.retrieve(true), u("one"), "clamped at the oldest");
        assert_eq!(l.retrieve(false), u("two"));
    }

    #[test]
    fn adjacent_duplicates_never_stored_and_nodup_moves_old_entry() {
        let mut h = History::default();
        let i = h.for_process(1, "cmd.exe").unwrap();
        let l = h.get(i);
        l.add(&u("a"), false);
        l.add(&u("a"), false);
        assert_eq!(l.len(), 1);
        l.add(&u("b"), true);
        l.add(&u("a"), true);
        assert_eq!(l.commands().iter().map(|c| String::from_utf16_lossy(c)).collect::<Vec<_>>(), ["b", "a"]);
    }

    #[test]
    fn capacity_drops_the_oldest() {
        let mut h = History { buffer_size: 3, ..Default::default() };
        let i = h.for_process(1, "cmd.exe").unwrap();
        let l = h.get(i);
        for c in ["1", "2", "3", "4"] {
            l.add(&u(c), false);
        }
        assert_eq!(l.commands().iter().map(|c| String::from_utf16_lossy(c)).collect::<Vec<_>>(), ["2", "3", "4"]);
    }

    #[test]
    fn f8_prefix_search_goes_backwards() {
        let mut h = History::default();
        let i = h.for_process(1, "cmd.exe").unwrap();
        let l = h.get(i);
        for c in ["echo a", "dir", "echo b"] {
            l.add(&u(c), false);
        }
        let ld = l.last_displayed;
        let found = l.find_matching(&u("ec"), ld, false, false).unwrap();
        assert_eq!(l.nth(found), &u("echo b")[..]);
        let found = l.find_matching(&u("ec"), found, false, false).unwrap();
        assert_eq!(l.nth(found), &u("echo a")[..]);
    }

    #[test]
    fn history_follows_the_application_not_the_process() {
        let mut h = History::default();
        let i = h.for_process(10, "cmd.exe").unwrap();
        h.get(i).add(&u("remember me"), false);
        h.free(10);
        let j = h.for_process(11, "CMD.EXE").unwrap();
        assert_eq!(h.get(j).nth(0), &u("remember me")[..]);
        // a different app gets its own list
        let k = h.for_process(12, "python.exe").unwrap();
        assert!(h.get(k).is_empty());
    }

    #[test]
    fn buffer_limit_recycles_parked_lists() {
        let mut h = History { num_buffers: 2, ..Default::default() };
        for (pid, app) in [(1, "a.exe"), (2, "b.exe")] {
            let i = h.for_process(pid, app).unwrap();
            h.get(i).add(&u("x"), false);
        }
        assert!(h.for_process(3, "c.exe").is_none(), "no free slot while both are owned");
        h.free(1);
        let i = h.for_process(3, "c.exe").unwrap();
        assert!(h.get(i).is_empty(), "recycled list starts clean");
    }
}
