//! The terminal side of the console: what the server needs from whoever owns the screen.

/// Implemented by the terminal. All methods may be called from the server threads.
pub trait ConsoleHost: Send + Sync {
    /// UTF-8 text / VT sequences to feed to the terminal emulator.
    fn output(&self, bytes: &[u8]);
    /// Replies produced by the preceding request, consumed by the server under its input lock.
    fn take_replies(&self) -> Vec<u8> {
        Vec::new()
    }
    /// Window size in cells (columns, rows). The console buffer equals the window.
    fn size(&self) -> (u16, u16);
    /// Cursor position in the visible window, zero based (the raw position: after writing to
    /// the last column it stays there until the next character wraps).
    fn cursor(&self) -> (u16, u16);
    /// True when the cursor sits past the last column waiting to wrap.
    fn cursor_pending_wrap(&self) -> bool {
        false
    }
    /// The character and legacy 16-colour attribute at a cell. Wide characters carry the
    /// COMMON_LVB_LEADING_BYTE / TRAILING_BYTE flags.
    fn read_cell(&self, x: u16, y: u16) -> (u16, u16);
    /// A cell with its exact styling as an SGR sequence (so that saving and restoring a part of the
    /// screen keeps 256-colour and RGB cells intact). Returns (char, legacy attribute, SGR).
    fn read_cell_styled(&self, x: u16, y: u16) -> (u16, u16, String) {
        let (c, a) = self.read_cell(x, y);
        (c, a, crate::server::sgr_for_attr(a))
    }
    /// Same as [`cursor`](Self::cursor) / [`read_cell`](Self::read_cell) but for the primary
    /// screen while an alternate screen buffer is being shown.
    fn cursor_primary(&self) -> (u16, u16) {
        self.cursor()
    }
    fn read_cell_primary(&self, x: u16, y: u16) -> (u16, u16) {
        self.read_cell(x, y)
    }
    fn read_cell_styled_primary(&self, x: u16, y: u16) -> (u16, u16, String) {
        self.read_cell_styled(x, y)
    }
    fn cursor_pending_wrap_primary(&self) -> bool {
        self.cursor_pending_wrap()
    }
    /// Output for the primary screen while an alternate screen buffer is being shown: the
    /// alternate screen keeps what it shows.
    fn output_primary(&self, bytes: &[u8]) {
        self.output(bytes)
    }
    /// A client turned ENABLE_MOUSE_INPUT on or off: ask the terminal to start or stop reporting the
    /// mouse (conhost sends ?1000/?1003/?1006 to its terminal for this).
    fn mouse_input_wanted(&self, _on: bool) {}
    /// True while the terminal shows its alternate screen.
    fn alt_screen_active(&self) -> bool {
        false
    }
    /// The 16-entry colour table in console (BGR-ordered index) order as 0x00BBGGRR.
    fn color_table(&self) -> [u32; 16] {
        [
            0x0C0C0C, 0xDA3700, 0x0EA113, 0xDD963A, 0x1F0FC5, 0x981788, 0x0037C1, 0xCCCCCC, 0x767676, 0xFF783B, 0x0CC616, 0xD6D661,
            0x5648E7, 0x9E00B4, 0xA5F1F9, 0xF2F2F2,
        ]
    }
    fn set_title(&self, _title: &str) {}
    /// Called when the last client has disconnected.
    fn all_clients_gone(&self) {}
}
