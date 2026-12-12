//! Colour schemes (same JSON shape as Windows Terminal's).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColorScheme {
    pub name: String,
    pub foreground: String,
    pub background: String,
    pub cursor_color: Option<String>,
    pub selection_background: Option<String>,
    pub black: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub blue: String,
    pub purple: String,
    pub cyan: String,
    pub white: String,
    pub bright_black: String,
    pub bright_red: String,
    pub bright_green: String,
    pub bright_yellow: String,
    pub bright_blue: String,
    pub bright_purple: String,
    pub bright_cyan: String,
    pub bright_white: String,
}

impl Default for ColorScheme {
    fn default() -> Self {
        ColorScheme::campbell()
    }
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    match s.len() {
        6 => {
            let v = u32::from_str_radix(s, 16).ok()?;
            Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
        }
        3 => {
            let v = u32::from_str_radix(s, 16).ok()?;
            Some([(((v >> 8) & 0xF) * 17) as u8, (((v >> 4) & 0xF) * 17) as u8, ((v & 0xF) * 17) as u8])
        }
        _ => None,
    }
}

impl ColorScheme {
    pub fn rgb(&self, s: &str) -> [u8; 3] {
        parse_hex(s).unwrap_or([255, 0, 255])
    }
    pub fn ansi(&self) -> [[u8; 3]; 16] {
        let v = [
            &self.black,
            &self.red,
            &self.green,
            &self.yellow,
            &self.blue,
            &self.purple,
            &self.cyan,
            &self.white,
            &self.bright_black,
            &self.bright_red,
            &self.bright_green,
            &self.bright_yellow,
            &self.bright_blue,
            &self.bright_purple,
            &self.bright_cyan,
            &self.bright_white,
        ];
        let mut out = [[0u8; 3]; 16];
        for (i, s) in v.iter().enumerate() {
            out[i] = self.rgb(s);
        }
        out
    }
    pub fn fg(&self) -> [u8; 3] {
        self.rgb(&self.foreground)
    }
    pub fn bg(&self) -> [u8; 3] {
        self.rgb(&self.background)
    }
    pub fn cursor(&self) -> [u8; 3] {
        self.cursor_color.as_deref().and_then(parse_hex).unwrap_or_else(|| self.fg())
    }
    pub fn selection(&self) -> [u8; 3] {
        self.selection_background.as_deref().and_then(parse_hex).unwrap_or([0xFF, 0xFF, 0xFF])
    }

    #[allow(clippy::too_many_arguments)]
    fn make(name: &str, fg: &str, bg: &str, cur: &str, sel: &str, c: [&str; 16]) -> ColorScheme {
        ColorScheme {
            name: name.into(),
            foreground: fg.into(),
            background: bg.into(),
            cursor_color: Some(cur.into()),
            selection_background: Some(sel.into()),
            black: c[0].into(),
            red: c[1].into(),
            green: c[2].into(),
            yellow: c[3].into(),
            blue: c[4].into(),
            purple: c[5].into(),
            cyan: c[6].into(),
            white: c[7].into(),
            bright_black: c[8].into(),
            bright_red: c[9].into(),
            bright_green: c[10].into(),
            bright_yellow: c[11].into(),
            bright_blue: c[12].into(),
            bright_purple: c[13].into(),
            bright_cyan: c[14].into(),
            bright_white: c[15].into(),
        }
    }

    pub fn campbell() -> ColorScheme {
        Self::make(
            "Campbell",
            "#CCCCCC",
            "#0C0C0C",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#0C0C0C", "#C50F1F", "#13A10E", "#C19C00", "#0037DA", "#881798", "#3A96DD", "#CCCCCC", "#767676", "#E74856", "#16C60C",
                "#F9F1A5", "#3B78FF", "#B4009E", "#61D6D6", "#F2F2F2",
            ],
        )
    }
}

pub fn builtin() -> Vec<ColorScheme> {
    let m = ColorScheme::make;
    vec![
        ColorScheme::campbell(),
        m(
            "Campbell Powershell",
            "#CCCCCC",
            "#012456",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#0C0C0C", "#C50F1F", "#13A10E", "#C19C00", "#0037DA", "#881798", "#3A96DD", "#CCCCCC", "#767676", "#E74856", "#16C60C",
                "#F9F1A5", "#3B78FF", "#B4009E", "#61D6D6", "#F2F2F2",
            ],
        ),
        m(
            "One Half Dark",
            "#DCDFE4",
            "#282C34",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#282C34", "#E06C75", "#98C379", "#E5C07B", "#61AFEF", "#C678DD", "#56B6C2", "#DCDFE4", "#5A6374", "#E06C75", "#98C379",
                "#E5C07B", "#61AFEF", "#C678DD", "#56B6C2", "#DCDFE4",
            ],
        ),
        m(
            "One Half Light",
            "#383A42",
            "#FAFAFA",
            "#4F525D",
            "#383A42",
            [
                "#383A42", "#E45649", "#50A14F", "#C18301", "#0184BC", "#A626A4", "#0997B3", "#FAFAFA", "#4F525D", "#DF6C75", "#98C379",
                "#E4C07A", "#61AFEF", "#C577DD", "#56B5C1", "#FFFFFF",
            ],
        ),
        m(
            "Solarized Dark",
            "#839496",
            "#002B36",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#002B36", "#DC322F", "#859900", "#B58900", "#268BD2", "#D33682", "#2AA198", "#EEE8D5", "#073642", "#CB4B16", "#586E75",
                "#657B83", "#839496", "#6C71C4", "#93A1A1", "#FDF6E3",
            ],
        ),
        m(
            "Solarized Light",
            "#657B83",
            "#FDF6E3",
            "#002B36",
            "#073642",
            [
                "#002B36", "#DC322F", "#859900", "#B58900", "#268BD2", "#D33682", "#2AA198", "#EEE8D5", "#073642", "#CB4B16", "#586E75",
                "#657B83", "#839496", "#6C71C4", "#93A1A1", "#FDF6E3",
            ],
        ),
        m(
            "Tango Dark",
            "#D3D7CF",
            "#000000",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#000000", "#CC0000", "#4E9A06", "#C4A000", "#3465A4", "#75507B", "#06989A", "#D3D7CF", "#555753", "#EF2929", "#8AE234",
                "#FCE94F", "#729FCF", "#AD7FA8", "#34E2E2", "#EEEEEC",
            ],
        ),
        m(
            "Tango Light",
            "#555753",
            "#FFFFFF",
            "#000000",
            "#555753",
            [
                "#000000", "#CC0000", "#4E9A06", "#C4A000", "#3465A4", "#75507B", "#06989A", "#D3D7CF", "#555753", "#EF2929", "#8AE234",
                "#FCE94F", "#729FCF", "#AD7FA8", "#34E2E2", "#EEEEEC",
            ],
        ),
        m(
            "Vintage",
            "#C0C0C0",
            "#000000",
            "#FFFFFF",
            "#FFFFFF",
            [
                "#000000", "#800000", "#008000", "#808000", "#000080", "#800080", "#008080", "#C0C0C0", "#808080", "#FF0000", "#00FF00",
                "#FFFF00", "#0000FF", "#FF00FF", "#00FFFF", "#FFFFFF",
            ],
        ),
        m(
            "Dracula",
            "#F8F8F2",
            "#282A36",
            "#F8F8F2",
            "#44475A",
            [
                "#21222C", "#FF5555", "#50FA7B", "#F1FA8C", "#BD93F9", "#FF79C6", "#8BE9FD", "#F8F8F2", "#6272A4", "#FF6E6E", "#69FF94",
                "#FFFFA5", "#D6ACFF", "#FF92DF", "#A4FFFF", "#FFFFFF",
            ],
        ),
        m(
            "Tokyo Night",
            "#C0CAF5",
            "#1A1B26",
            "#C0CAF5",
            "#33467C",
            [
                "#15161E", "#F7768E", "#9ECE6A", "#E0AF68", "#7AA2F7", "#BB9AF7", "#7DCFFF", "#A9B1D6", "#414868", "#F7768E", "#9ECE6A",
                "#E0AF68", "#7AA2F7", "#BB9AF7", "#7DCFFF", "#C0CAF5",
            ],
        ),
        m(
            "Catppuccin Mocha",
            "#CDD6F4",
            "#1E1E2E",
            "#F5E0DC",
            "#585B70",
            [
                "#45475A", "#F38BA8", "#A6E3A1", "#F9E2AF", "#89B4FA", "#F5C2E7", "#94E2D5", "#BAC2DE", "#585B70", "#F38BA8", "#A6E3A1",
                "#F9E2AF", "#89B4FA", "#F5C2E7", "#94E2D5", "#A6ADC8",
            ],
        ),
        m(
            "Gruvbox Dark",
            "#EBDBB2",
            "#282828",
            "#EBDBB2",
            "#504945",
            [
                "#282828", "#CC241D", "#98971A", "#D79921", "#458588", "#B16286", "#689D6A", "#A89984", "#928374", "#FB4934", "#B8BB26",
                "#FABD2F", "#83A598", "#D3869B", "#8EC07C", "#EBDBB2",
            ],
        ),
        m(
            "Nord",
            "#D8DEE9",
            "#2E3440",
            "#D8DEE9",
            "#434C5E",
            [
                "#3B4252", "#BF616A", "#A3BE8C", "#EBCB8B", "#81A1C1", "#B48EAD", "#88C0D0", "#E5E9F0", "#4C566A", "#BF616A", "#A3BE8C",
                "#EBCB8B", "#81A1C1", "#B48EAD", "#8FBCBB", "#ECEFF4",
            ],
        ),
        m(
            "Rosé Pine",
            "#E0DEF4",
            "#191724",
            "#524F67",
            "#403D52",
            [
                "#26233A", "#EB6F92", "#31748F", "#F6C177", "#9CCFD8", "#C4A7E7", "#EBBCBA", "#E0DEF4", "#6E6A86", "#EB6F92", "#31748F",
                "#F6C177", "#9CCFD8", "#C4A7E7", "#EBBCBA", "#E0DEF4",
            ],
        ),
        m(
            "Synthwave 84",
            "#F2F2F2",
            "#262335",
            "#FF7EDB",
            "#463465",
            [
                "#262335", "#FE4450", "#72F1B8", "#FEDE5D", "#03EDF9", "#FF7EDB", "#36F9F6", "#F2F2F2", "#614D85", "#FE4450", "#72F1B8",
                "#F97E72", "#03EDF9", "#FF7EDB", "#36F9F6", "#FFFFFF",
            ],
        ),
        m(
            "Monokai Pro",
            "#FCFCFA",
            "#2D2A2E",
            "#FCFCFA",
            "#5B595C",
            [
                "#403E41", "#FF6188", "#A9DC76", "#FFD866", "#FC9867", "#AB9DF2", "#78DCE8", "#FCFCFA", "#727072", "#FF6188", "#A9DC76",
                "#FFD866", "#FC9867", "#AB9DF2", "#78DCE8", "#FCFCFA",
            ],
        ),
        m(
            "Kanagawa",
            "#DCD7BA",
            "#1F1F28",
            "#C8C093",
            "#2D4F67",
            [
                "#16161D", "#C34043", "#76946A", "#C0A36E", "#7E9CD8", "#957FB8", "#6A9589", "#C8C093", "#727169", "#E82424", "#98BB6C",
                "#E6C384", "#7FB4CA", "#938AA9", "#7AA89F", "#DCD7BA",
            ],
        ),
        m(
            "Everforest Dark",
            "#D3C6AA",
            "#2D353B",
            "#D3C6AA",
            "#475258",
            [
                "#343F44", "#E67E80", "#A7C080", "#DBBC7F", "#7FBBB3", "#D699B6", "#83C092", "#D3C6AA", "#475258", "#E67E80", "#A7C080",
                "#DBBC7F", "#7FBBB3", "#D699B6", "#83C092", "#D3C6AA",
            ],
        ),
        m(
            "Ayu Mirage",
            "#CCCAC2",
            "#1F2430",
            "#FFCC66",
            "#34455A",
            [
                "#171B24", "#F28779", "#87D96C", "#FFD173", "#6DCBFA", "#DABAFA", "#90E1C6", "#C7C7C7", "#686868", "#F28779", "#D5FF80",
                "#FFDFB3", "#73D0FF", "#DFBFFF", "#95E6CB", "#FFFFFF",
            ],
        ),
        m(
            "Night Owl",
            "#D6DEEB",
            "#011627",
            "#80A4C2",
            "#1D3B53",
            [
                "#011627", "#EF5350", "#22DA6E", "#C5E478", "#82AAFF", "#C792EA", "#21C7A8", "#FFFFFF", "#575656", "#EF5350", "#22DA6E",
                "#FFEB95", "#82AAFF", "#C792EA", "#7FDBCA", "#FFFFFF",
            ],
        ),
        m(
            "GitHub Dark",
            "#C9D1D9",
            "#0D1117",
            "#58A6FF",
            "#264F78",
            [
                "#484F58", "#FF7B72", "#3FB950", "#D29922", "#58A6FF", "#BC8CFF", "#39C5CF", "#B1BAC4", "#6E7681", "#FFA198", "#56D364",
                "#E3B341", "#79C0FF", "#D2A8FF", "#56D4DD", "#F0F6FC",
            ],
        ),
        m(
            "GitHub Light",
            "#24292F",
            "#FFFFFF",
            "#0969DA",
            "#B6E3FF",
            [
                "#24292F", "#CF222E", "#116329", "#4D2D00", "#0969DA", "#8250DF", "#1B7C83", "#6E7781", "#57606A", "#A40E26", "#1A7F37",
                "#633C01", "#218BFF", "#A475F9", "#3192AA", "#8C959F",
            ],
        ),
        m(
            "Catppuccin Latte",
            "#4C4F69",
            "#EFF1F5",
            "#DC8A78",
            "#ACB0BE",
            [
                "#5C5F77", "#D20F39", "#40A02B", "#DF8E1D", "#1E66F5", "#EA76CB", "#179299", "#ACB0BE", "#6C6F85", "#D20F39", "#40A02B",
                "#DF8E1D", "#1E66F5", "#EA76CB", "#179299", "#BCC0CC",
            ],
        ),
        m(
            "Horizon",
            "#E0E0E0",
            "#1C1E26",
            "#E95678",
            "#2E303E",
            [
                "#16161C", "#E95678", "#29D398", "#FAB795", "#26BBD9", "#EE64AC", "#59E1E3", "#D5D8DA", "#5B5858", "#EC6A88", "#3FDAA4",
                "#FBC3A7", "#3FC4DE", "#F075B5", "#6BE6E6", "#FDF0ED",
            ],
        ),
        m(
            "Oceanic Next",
            "#C0C5CE",
            "#1B2B34",
            "#C0C5CE",
            "#4F5B66",
            [
                "#1B2B34", "#EC5F67", "#99C794", "#FAC863", "#6699CC", "#C594C5", "#5FB3B3", "#C0C5CE", "#65737E", "#EC5F67", "#99C794",
                "#FAC863", "#6699CC", "#C594C5", "#5FB3B3", "#D8DEE9",
            ],
        ),
        m(
            "Neon Noir",
            "#E8E6F0",
            "#0B0B14",
            "#00FFC8",
            "#2A1F4D",
            [
                "#0B0B14", "#FF2E63", "#08F7A1", "#FFE600", "#2D9CFF", "#B44CFF", "#00E5FF", "#C9C6D8", "#4A4668", "#FF5C8A", "#5CFFC0",
                "#FFF066", "#6FBBFF", "#D08CFF", "#6BF2FF", "#FFFFFF",
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_scheme_is_complete_and_uniquely_named() {
        let all = builtin();
        assert!(all.len() >= 27, "{} schemes", all.len());
        let mut names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len(), "duplicate scheme name");
        for s in &all {
            let hex = |h: &str| h.len() == 7 && h.starts_with('#') && h[1..].chars().all(|c| c.is_ascii_hexdigit());
            let mut colours = vec![&s.foreground, &s.background];
            colours.extend([&s.black, &s.red, &s.green, &s.yellow, &s.blue, &s.purple, &s.cyan, &s.white]);
            colours.extend([
                &s.bright_black,
                &s.bright_red,
                &s.bright_green,
                &s.bright_yellow,
                &s.bright_blue,
                &s.bright_purple,
                &s.bright_cyan,
                &s.bright_white,
            ]);
            for c in colours {
                assert!(hex(c), "{}: bad colour {c:?}", s.name);
            }
        }
    }
}
