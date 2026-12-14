//! Pure window/tab geometry helpers (kept free of Win32 so they can be unit-tested).

/// Widths of the tabs for `tab_width_mode`:
/// * "equal": every tab the same width (shrinks to fit),
/// * "titleLength": each tab as wide as its title needs, then scaled down to fit,
/// * "compact": the active tab keeps room for its title, the others shrink to a small stub.
pub fn tab_widths(mode: &str, active: usize, title_w: &[f32], avail: f32, s: f32) -> Vec<f32> {
    let n = title_w.len();
    if n == 0 {
        return Vec::new();
    }
    let (min_w, max_w) = ((60.0 * s).round(), (220.0 * s).round());
    let pad = 50.0 * s; // icon/close button/margins around the title
    let fit = |want: Vec<f32>| -> Vec<f32> {
        let total: f32 = want.iter().sum();
        let k = if total > avail { avail / total } else { 1.0 };
        want.iter().map(|w| (w * k).floor().max(1.0)).collect()
    };
    match mode {
        "titleLength" => fit(title_w.iter().map(|w| (w + pad).clamp(min_w, max_w)).collect()),
        "compact" => {
            let stub = (44.0 * s).round();
            let others = stub * (n as f32 - 1.0);
            let act = (title_w[active.min(n - 1)] + pad).clamp(min_w, max_w).min((avail - others).max(stub));
            (0..n).map(|i| if i == active.min(n - 1) { act.floor() } else { stub.min(avail / n as f32).floor() }).collect()
        }
        _ => {
            let w = (avail / n as f32).clamp(min_w, max_w).floor();
            vec![w; n]
        }
    }
}

/// Count complete cells using the same padding for process launch and resize.
pub fn grid_size((width, height): (f32, f32), pad: f32, (cw, ch): (f32, f32)) -> (usize, usize) {
    let cols = (((width - 2. * pad) / cw).floor() as usize).max(2);
    let rows = (((height - 2. * pad) / ch).floor() as usize).max(1);
    (rows, cols)
}

/// Snap a proposed window size so the terminal grid is a whole number of cells.
/// `nc` is the non-client size, `fixed` everything inside the client that is not grid (padding, title
/// bar), `cell` the cell size. Returns the window size, rounded to the nearest whole cell count (>= 1).
pub fn snap_size(proposed: (f32, f32), nc: (f32, f32), fixed: (f32, f32), cell: (f32, f32)) -> (f32, f32) {
    let snap = |p: f32, nc: f32, fixed: f32, c: f32| -> f32 {
        if c <= 0.0 {
            return p;
        }
        let grid = (p - nc - fixed).max(c);
        // Window sizes are whole pixels and cells need not be, so round the total UP: the grid then
        // holds exactly n cells with less than one pixel to spare.
        (nc + fixed + (grid / c).round().max(1.0) * c).ceil()
    };
    (snap(proposed.0, nc.0, fixed.0, cell.0), snap(proposed.1, nc.1, fixed.1, cell.1))
}

/// (maximize, fullscreen) for the `launchMode` setting; `saved_max` is the remembered state.
pub fn launch_flags(mode: &str, saved_max: bool) -> (bool, bool) {
    match mode {
        "maximized" | "focus" => (true, false),
        "fullscreen" => (false, true),
        _ => (saved_max, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_tabs_share_the_space_within_limits() {
        assert_eq!(tab_widths("equal", 0, &[10.0; 2], 1000.0, 1.0), vec![220.0, 220.0]);
        assert_eq!(tab_widths("equal", 0, &[10.0; 4], 400.0, 1.0), vec![100.0; 4]);
        assert_eq!(tab_widths("equal", 0, &[10.0; 20], 400.0, 1.0), vec![60.0; 20], "never below the minimum");
    }

    #[test]
    fn title_length_tabs_follow_their_titles_and_shrink_together() {
        let w = tab_widths("titleLength", 0, &[40.0, 150.0], 1000.0, 1.0);
        assert!(w[0] < w[1], "{w:?}");
        let tight = tab_widths("titleLength", 0, &[150.0, 150.0, 150.0], 300.0, 1.0);
        assert!(tight.iter().sum::<f32>() <= 300.0, "{tight:?}");
    }

    #[test]
    fn compact_keeps_the_active_tab_wide_and_the_rest_small() {
        let w = tab_widths("compact", 1, &[80.0, 80.0, 80.0], 600.0, 1.0);
        assert!(w[1] > w[0] && w[0] == w[2], "{w:?}");
        assert!(w.iter().sum::<f32>() <= 600.0);
    }

    #[test]
    fn snapping_lands_on_whole_cells() {
        // 8px padding each side + 32px title bar, 10x20 cells, 16x39 non-client
        let (w, h) = snap_size((1003.0, 700.0), (16.0, 39.0), (16.0, 48.0), (10.0, 20.0));
        assert_eq!((w - 16.0 - 16.0) % 10.0, 0.0, "{w}");
        // fractional cells: n cells fit with under a pixel of slack
        let (w2, _) = snap_size((900.0, 600.0), (16.0, 39.0), (16.0, 48.0), (9.38, 19.0));
        let grid = w2 - 32.0;
        assert!(grid - (grid / 9.38).floor() * 9.38 < 1.0 + 1e-3 && grid >= (grid / 9.38).floor() * 9.38, "{w2}");
        assert_eq!((h - 39.0 - 48.0) % 20.0, 0.0, "{h}");
        assert!((w - 1003.0).abs() <= 5.0 && (h - 700.0).abs() <= 10.0, "snaps to the nearest, not far");
        assert_eq!(snap_size((1.0, 1.0), (0.0, 0.0), (0.0, 0.0), (10.0, 20.0)), (10.0, 20.0), "at least one cell");
    }

    #[test]
    fn launch_modes() {
        assert_eq!(launch_flags("default", true), (true, false));
        assert_eq!(launch_flags("default", false), (false, false));
        assert_eq!(launch_flags("maximized", false), (true, false));
        assert_eq!(launch_flags("fullscreen", true), (false, true));
        assert_eq!(launch_flags("focus", false), (true, false));
    }
}
