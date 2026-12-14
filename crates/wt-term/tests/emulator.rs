use wt_term::*;

fn term(rows: usize, cols: usize) -> Terminal {
    Terminal::new(rows, cols, 1000, Theme::default())
}

fn line(t: &Terminal, y: usize) -> String {
    let r = t.view_row(y);
    let s = t.row_text(&r, 0, r.cells.len() - 1);
    s.trim_end().to_string()
}

fn screen(t: &Terminal) -> Vec<String> {
    (0..t.rows).map(|y| line(t, y)).collect()
}

#[test]
fn alt_screen_shrinks_from_bottom_and_preserves_banner() {
    let mut t = term(8, 40);
    t.advance(b"\x1b[?1049h\x1b[HMerry Christmas\r\nfirst line\x1b[8;1Hfooter");
    t.resize(5, 30);
    assert_eq!(line(&t, 0), "Merry Christmas");
    assert_eq!(line(&t, 1), "first line");
    t.resize(9, 42);
    assert_eq!(line(&t, 0), "Merry Christmas");
    assert!(line(&t, 7).is_empty());
}

#[test]
fn transcript_above_pinned_prompt_scrolls_into_history() {
    let mut t = Terminal::new(5, 20, 3, Theme::default());
    t.advance(b"one\r\ntwo\r\nthree\r\nrule\r\nprompt\x1b[1;3r\x1b[3;1H\r\nfour");
    assert_eq!(screen(&t), ["two", "three", "four", "rule", "prompt"]);
    t.scroll_view(1);
    assert_eq!(line(&t, 0), "one");
    t.advance(b"\r\nfive\r\nsix\r\nseven");
    assert_eq!(line(&t, 0), "two");
    t.scroll_to_bottom();
    assert_eq!(screen(&t), ["five", "six", "seven", "rule", "prompt"]);
    t.advance(b"\x1b[?1049h\x1b[1;3r\x1b[3;1H\r\n");
    assert_eq!(t.scrollback_len(), 0);
}

#[test]
fn prints_and_wraps() {
    let mut t = term(3, 5);
    t.advance(b"abcdefgh");
    assert_eq!(screen(&t), ["abcde", "fgh", ""]);
    assert!(t.view_row(0).wrapped);
}

#[test]
fn crlf_and_scroll_into_history() {
    let mut t = term(2, 6);
    t.advance(b"one\r\ntwo\r\nthree");
    assert_eq!(screen(&t), ["two", "three"]);
    assert_eq!(t.scrollback_len(), 1);
    t.scroll_view(1);
    assert_eq!(line(&t, 0), "one");
}

#[test]
fn cursor_motion_and_erase() {
    let mut t = term(3, 10);
    t.advance(b"hello\x1b[1;3H\x1b[K");
    assert_eq!(line(&t, 0), "he");
    t.advance(b"\x1b[2J\x1b[Hx");
    assert_eq!(screen(&t), ["x", "", ""]);
}

#[test]
fn wide_chars_take_two_cells() {
    let mut t = term(2, 6);
    t.advance("a世b".as_bytes());
    let r = t.view_row(0);
    assert!(r.cells[1].style.attrs.has(Attrs::WIDE));
    assert!(r.cells[2].style.attrs.has(Attrs::SPACER));
    assert_eq!(r.cells[3].ch, 'b');
    assert_eq!(t.cx, 4);
    assert_eq!(line(&t, 0), "a世b");
}

#[test]
fn wide_char_wraps_instead_of_splitting() {
    let mut t = term(2, 3);
    t.advance("ab世".as_bytes());
    assert_eq!(line(&t, 0), "ab");
    assert_eq!(line(&t, 1), "世");
    assert!(t.view_row(0).wrapped);
}

#[test]
fn overwriting_half_a_wide_char_clears_both() {
    let mut t = term(1, 6);
    t.advance("世\x1b[1Gx".as_bytes());
    assert_eq!(line(&t, 0), "x");
}

#[test]
fn combining_marks_attach() {
    let mut t = term(1, 6);
    t.advance("e\u{0301}x".as_bytes());
    assert_eq!(t.cx, 2);
    assert_eq!(line(&t, 0), "e\u{0301}x");
}

#[test]
fn sgr_colours_all_forms() {
    let mut t = term(1, 20);
    t.advance(b"\x1b[1;31mA\x1b[38;5;200mB\x1b[38;2;1;2;3mC\x1b[38:2::9:8:7mD\x1b[0mE");
    let r = t.view_row(0);
    assert!(r.cells[0].style.attrs.has(Attrs::BOLD));
    assert_eq!(r.cells[0].style.fg, Color::Indexed(1));
    assert_eq!(r.cells[1].style.fg, Color::Indexed(200));
    assert_eq!(r.cells[2].style.fg, Color::Rgb(1, 2, 3));
    assert_eq!(r.cells[3].style.fg, Color::Rgb(9, 8, 7));
    assert_eq!(r.cells[4].style, Style::default());
}

#[test]
fn underline_styles() {
    let mut t = term(1, 10);
    t.advance(b"\x1b[4:3mA\x1b[24mB\x1b[21mC");
    let r = t.view_row(0);
    assert!(r.cells[0].style.attrs.has(Attrs::CURLY_UL));
    assert!(!r.cells[1].style.attrs.has(Attrs::ANY_UNDERLINE));
    assert!(r.cells[2].style.attrs.has(Attrs::DOUBLE_UL));
}

#[test]
fn scroll_region_keeps_outside_rows() {
    let mut t = term(5, 4);
    t.advance(b"1\r\n2\r\n3\r\n4\r\n5");
    t.advance(b"\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(screen(&t), ["1", "3", "4", "", "5"]);
    // Region scrolling must not feed scrollback.
    assert_eq!(t.scrollback_len(), 0);
}

#[test]
fn insert_delete_lines_and_chars() {
    let mut t = term(3, 6);
    t.advance(b"abc\r\ndef\r\nghi\x1b[2;1H\x1b[L");
    assert_eq!(screen(&t), ["abc", "", "def"]);
    t.advance(b"\x1b[M");
    assert_eq!(screen(&t), ["abc", "def", ""]);
    t.advance(b"\x1b[1;2H\x1b[P");
    assert_eq!(line(&t, 0), "ac");
    t.advance(b"\x1b[@");
    assert_eq!(line(&t, 0), "a c");
}

#[test]
fn alt_screen_restores_main() {
    let mut t = term(3, 6);
    t.advance(b"main\x1b[?1049h");
    assert!(t.in_alt);
    assert_eq!(screen(&t), ["", "", ""]);
    t.advance(b"alt");
    t.advance(b"\x1b[?1049l");
    assert!(!t.in_alt);
    assert_eq!(line(&t, 0), "main");
    assert_eq!(t.cx, 4);
}

#[test]
fn modes_are_tracked_and_queryable() {
    let mut t = term(2, 10);
    t.advance(b"\x1b[?2004h\x1b[?1h\x1b[?1006h\x1b[?1002h");
    assert!(t.modes.bracketed_paste && t.modes.app_cursor);
    assert_eq!(t.modes.mouse, MouseMode::Drag);
    assert_eq!(t.modes.mouse_enc, MouseEncoding::Sgr);
    t.advance(b"\x1b[?2004$p");
    assert_eq!(t.take_responses(), b"\x1b[?2004;1$y");
}

#[test]
fn device_reports() {
    let mut t = term(5, 10);
    t.advance(b"\x1b[3;4H\x1b[6n");
    assert_eq!(t.take_responses(), b"\x1b[3;4R");
    t.advance(b"\x1b[5n");
    assert_eq!(t.take_responses(), b"\x1b[0n");
    t.advance(b"\x1b]11;?\x07");
    let r = String::from_utf8(t.take_responses()).unwrap();
    assert!(r.starts_with("\x1b]11;rgb:0c0c/0c0c/0c0c"), "{r:?}");
}

#[test]
fn title_osc() {
    let mut t = term(2, 10);
    t.advance(b"\x1b]0;hello world\x07");
    assert_eq!(t.title, "hello world");
    t.advance(b"\x1b]2;a;b\x1b\\");
    assert_eq!(t.title, "a;b");
}

#[test]
fn hyperlinks_osc8() {
    let mut t = term(1, 20);
    t.advance(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ plain");
    let r = t.view_row(0);
    assert_ne!(r.cells[0].link, 0);
    assert_eq!(r.cells[3].link, r.cells[0].link);
    assert_eq!(r.cells[5].link, 0);
    let id = t.view_row_id(0);
    let (s, e, url) = t.url_at(id, 2).unwrap();
    assert_eq!((s, e, url.as_str()), (0, 3, "https://example.com"));
}

#[test]
fn plain_url_detection_trims_punctuation() {
    let mut t = term(1, 60);
    t.advance(b"see (https://example.com/a_(b)). ok");
    let id = t.view_row_id(0);
    let (_, _, url) = t.url_at(id, 10).unwrap();
    assert_eq!(url, "https://example.com/a_(b)");
    assert!(t.url_at(id, 1).is_none());
}

#[test]
fn dec_line_drawing() {
    let mut t = term(1, 10);
    t.advance(b"\x1b(0lqk\x1b(Bq");
    assert_eq!(line(&t, 0), "┌─┐q");
}

#[test]
fn rep_repeats_last_char() {
    let mut t = term(1, 10);
    t.advance(b"x\x1b[3b");
    assert_eq!(line(&t, 0), "xxxx");
}

#[test]
fn tabs() {
    let mut t = term(1, 20);
    t.advance(b"a\tb");
    assert_eq!(t.view_row(0).cells[8].ch, 'b');
}

#[test]
fn bce_erase_uses_background() {
    let mut t = term(1, 5);
    t.advance(b"\x1b[44m\x1b[2K");
    assert_eq!(t.view_row(0).cells[2].style.bg, Color::Indexed(4));
}

#[test]
fn selection_text_joins_wrapped_lines() {
    let mut t = term(3, 5);
    t.advance(b"abcdefgh\r\nxyz");
    let a = Point { row: t.view_row_id(0), col: 0 };
    let b = Point { row: t.view_row_id(2), col: 4 };
    let mut sel = Selection::new(a, SelMode::Cells);
    sel.head = b;
    assert_eq!(t.selection_text(&sel), "abcdefgh\nxyz");
}

#[test]
fn word_selection() {
    let mut t = term(1, 30);
    t.advance(b"foo_bar baz-qux");
    let id = t.view_row_id(0);
    assert_eq!(t.word_bounds(id, 2, ""), (0, 6));
    assert_eq!(t.word_bounds(id, 8, ""), (8, 10));
}

#[test]
fn search_finds_matches() {
    let mut t = term(3, 20);
    t.advance(b"Hello world\r\nhello again");
    let m = t.find_all("hello", false, 100);
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].start, 0);
    assert_eq!(t.find_all("hello", true, 100).len(), 1);
}

// ---------------------------------------------------------------- reflow

#[test]
fn reflow_narrower_then_wider_roundtrips() {
    let mut t = term(4, 10);
    t.advance(b"0123456789ABCDE\r\nshort");
    t.resize(4, 5);
    let all: Vec<String> = (0..t.rows).map(|y| line(&t, y)).collect();
    // 15 chars -> 3 rows of 5, plus "short" (5) on its own row; screen is 4 rows tall.
    assert_eq!(all, ["01234", "56789", "ABCDE", "short"]);
    t.resize(4, 20);
    let text: Vec<String> = (0..t.rows).map(|y| line(&t, y)).collect();
    assert_eq!(text[0], "0123456789ABCDE");
    assert_eq!(text[1], "short");
}

#[test]
fn reflow_keeps_cursor_on_same_logical_position() {
    let mut t = term(4, 10);
    t.advance(b"hello world");
    // "hello worl" / "d"; cursor after 'd'
    assert_eq!((t.cx, t.cy), (1, 1));
    t.resize(4, 20);
    assert_eq!(line(&t, 0), "hello world");
    assert_eq!((t.cx, t.cy), (11, 0));
    t.resize(4, 6);
    assert_eq!(line(&t, 0), "hello");
    assert_eq!(line(&t, 1), "world");
    assert_eq!((t.cx, t.cy), (5, 1));
}

#[test]
fn conversation_stays_anchored_during_resize() {
    let mut t = term(5, 30);
    for i in 0..30 {
        t.advance(format!("line{i:02} message content\r\n").as_bytes());
    }
    t.scroll_view(14);
    let before = line(&t, 0);
    for cols in [12, 38, 15, 30] {
        t.resize(5, cols);
        assert!(line(&t, 0).starts_with(&before[..6]));
    }
    assert_eq!(line(&t, 0), before);
}

#[test]
fn pending_wrap_on_wide_character_keeps_input_position() {
    let mut t = term(4, 6);
    t.advance("abcd\u{4e16}".as_bytes());
    t.resize(4, 20);
    t.advance(b"!");
    assert_eq!(line(&t, 0), "abcd\u{4e16}!");
}

#[test]
fn height_only_resize_pulls_history() {
    let mut t = term(2, 6);
    t.advance(b"1\r\n2\r\n3\r\n4");
    assert_eq!(screen(&t), ["3", "4"]);
    t.resize(4, 6);
    assert_eq!(screen(&t), ["1", "2", "3", "4"]);
    assert_eq!(t.cy, 3);
    t.resize(2, 6);
    assert_eq!(screen(&t), ["3", "4"]);
}

#[test]
fn shrinking_height_with_blank_tail_keeps_content() {
    let mut t = term(6, 8);
    t.advance(b"a\r\nb");
    t.resize(3, 8);
    assert_eq!(screen(&t), ["a", "b", ""]);
    assert_eq!(t.scrollback_len(), 0);
}

#[test]
fn reflow_does_not_split_wide_chars() {
    let mut t = term(3, 6);
    t.advance("ab世cd".as_bytes());
    t.resize(3, 3);
    assert_eq!(line(&t, 0), "ab");
    assert_eq!(line(&t, 1), "世c");
    assert_eq!(line(&t, 2), "d");
}

#[test]
fn scrollback_is_bounded_and_ids_stay_stable() {
    let mut t = Terminal::new(2, 4, 3, Theme::default());
    for i in 0..10 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(t.scrollback_len(), 3);
    let (lo, hi) = t.id_range();
    assert_eq!(hi - lo, 5);
    assert!(lo > 0);
    // The row id of a visible line always resolves.
    let id = t.view_row_id(0);
    assert!(t.row_by_id(id).is_some());
    assert!(t.row_by_id(lo - 1).is_none());
}

#[test]
fn view_stays_anchored_when_scrolled_back() {
    let mut t = term(2, 4);
    for i in 0..6 {
        t.advance(format!("{i}\r\n").as_bytes());
    }
    t.scroll_view(2);
    let top_before = line(&t, 0);
    t.advance(b"new\r\n");
    assert_eq!(line(&t, 0), top_before);
}

#[test]
fn zwj_family_is_one_cell_pair() {
    let mut t = term(1, 10);
    t.advance("👨\u{200d}👩\u{200d}👧x".as_bytes());
    // One wide glyph (2 cells) then 'x'.
    assert_eq!(t.view_row(0).cells[2].ch, 'x');
    assert_eq!(line(&t, 0), "👨\u{200d}👩\u{200d}👧x");
}

#[test]
fn flags_and_skin_tones_combine() {
    let mut t = term(1, 10);
    t.advance("🇬🇧👍🏽x".as_bytes());
    assert_eq!(t.view_row(0).cells[4].ch, 'x');
}

// ---- sixel pictures

fn sixel_term() -> Terminal {
    let mut t = term(10, 20);
    t.cell_px = (10, 20);
    t
}

#[test]
fn sixel_places_a_picture_and_moves_the_cursor_below_it() {
    let mut t = sixel_term();
    t.advance(b"ab");
    // 5 bands of six pixels = 30 px tall = two 20-px cell rows
    t.advance(b"\x1bPq#1;2;100;0;0#1!8~-!8~-!8~-!8~-!8~\x1b\\");
    assert_eq!(t.images.len(), 1);
    let im = &t.images[0];
    assert_eq!((im.image.width, im.image.height), (8, 30));
    assert_eq!(im.col, 2);
    assert_eq!(t.cx, 0);
    assert_eq!(t.cy, 2, "two rows of cells were covered");
    t.advance(b"x");
    assert_eq!(line(&t, 2), "x");
}

#[test]
fn sixel_pictures_scroll_with_the_text_and_leave_with_it() {
    let mut t = sixel_term();
    t.advance(b"\x1bPq#1;2;100;0;0#1!4~\x1b\\");
    let first = t.view_row_id(0);
    assert_eq!(t.images[0].row_id, first);
    for _ in 0..12 {
        t.advance(b"\r\n");
    }
    assert_eq!(t.images.len(), 1, "still in the scrollback");
    assert!(t.images[0].row_id < t.view_row_id(0));
    // push it out of a tiny scrollback
    let mut small = Terminal::new(3, 10, 2, Theme::default());
    small.advance(b"\x1bPq#1!4~\x1b\\");
    for _ in 0..10 {
        small.advance(b"\r\n");
    }
    assert!(small.images.is_empty(), "the scrollback dropped the picture's row");
}

#[test]
fn clearing_the_screen_removes_pictures() {
    let mut t = sixel_term();
    t.advance(b"\x1bPq#1!4~\x1b\\");
    assert_eq!(t.images.len(), 1);
    t.advance(b"\x1b[2J");
    assert!(t.images.is_empty());
    t.advance(b"\x1bPq#1!4~\x1b\\");
    t.advance(b"\x1b[3J");
    assert!(t.images.is_empty());
}

#[test]
fn sixel_on_the_alternate_screen_stays_there() {
    let mut t = sixel_term();
    t.advance(b"\x1b[?1049h\x1bPq#1!4~\x1b\\");
    assert!(t.images.iter().all(|i| i.alt));
    t.advance(b"\x1b[?1049l");
    assert!(t.images.is_empty());
}

#[test]
fn garbage_dcs_is_ignored() {
    let mut t = sixel_term();
    t.advance(b"\x1bPq\x1b\\");
    t.advance(b"\x1bP1$rm\x1b\\");
    assert!(t.images.is_empty());
    t.advance(b"ok");
    assert_eq!(line(&t, 0), "ok");
}

// ---- kitty graphics

fn kitty_term() -> Terminal {
    let mut t = term(10, 40);
    t.cell_px = (10, 20);
    t
}

fn take_reply(t: &mut Terminal) -> String {
    String::from_utf8_lossy(&t.take_responses()).to_string()
}

#[test]
fn kitty_transmit_and_display_places_at_the_cursor() {
    let mut t = kitty_term();
    t.advance(b"hi");
    // 2x1 RGB pixels: red, green. base64 of FF0000 00FF00 = /wAA AP8A
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=5;/wAAAP8A\x1b\\");
    assert_eq!(t.images.len(), 1);
    let im = &t.images[0];
    assert_eq!((im.kid, im.col, im.image.width, im.image.height), (5, 2, 2, 1));
    assert_eq!(&im.image.rgba[..4], &[255, 0, 0, 255]);
    assert_eq!(take_reply(&mut t), "\x1b_Gi=5;OK\x1b\\");
}

#[test]
fn kitty_quiet_mode_and_anonymous_images_do_not_answer() {
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=5,q=1;/wAAAP8A\x1b\\");
    assert_eq!(take_reply(&mut t), "");
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1;/wAAAP8A\x1b\\");
    assert_eq!(take_reply(&mut t), "");
    assert_eq!(t.images.len(), 2);
}

#[test]
fn kitty_chunks_are_joined_and_errors_are_reported() {
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=9,m=1;/wAA\x1b\\");
    assert!(t.images.is_empty(), "nothing until the last chunk");
    t.advance(b"\x1b_Gm=0;AP8A\x1b\\");
    assert_eq!(t.images.len(), 1);
    assert_eq!(take_reply(&mut t), "\x1b_Gi=9;OK\x1b\\");
    t.advance(b"\x1b_Ga=T,f=24,s=9,v=9,i=10;/wAA\x1b\\");
    assert!(take_reply(&mut t).starts_with("\x1b_Gi=10;EINVAL"));
    t.advance(b"\x1b_Ga=p,i=77\x1b\\");
    assert!(take_reply(&mut t).starts_with("\x1b_Gi=77;ENOENT"));
}

#[test]
fn kitty_store_then_place_twice_then_delete() {
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=t,f=24,s=2,v=1,i=3;/wAAAP8A\x1b\\");
    assert!(t.images.is_empty(), "a=t only stores");
    t.advance(b"\x1b_Ga=p,i=3,p=1\x1b\\r\n\x1b_Ga=p,i=3,p=2\x1b\\");
    assert_eq!(t.images.len(), 2);
    t.advance(b"\x1b_Ga=d,d=p,i=3,p=1\x1b\\");
    assert_eq!(t.images.len(), 1);
    assert_eq!(t.images[0].pid, 2);
    t.advance(b"\x1b_Ga=d,d=I,i=3\x1b\\");
    assert!(t.images.is_empty());
    t.advance(b"\x1b_Ga=p,i=3\x1b\\");
    assert!(t.images.is_empty(), "the stored data was freed too");
}

#[test]
fn kitty_cell_size_and_cursor_movement() {
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,c=5,r=3;/wAAAP8A\x1b\\");
    assert_eq!(t.images[0].cells, Some((5, 3)));
    assert_eq!((t.cx, t.cy), (5, 2), "cursor lands on the last row, right of the picture");
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=1,c=5,r=3,C=1;/wAAAP8A\x1b\\");
    assert_eq!((t.cx, t.cy), (0, 0), "C=1 leaves the cursor alone");
}

#[test]
fn kitty_delete_all_clears_visible_pictures() {
    let mut t = kitty_term();
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=1;/wAAAP8A\x1b\\r\n\x1b_Ga=T,f=24,s=2,v=1,i=2;/wAAAP8A\x1b\\");
    assert_eq!(t.images.len(), 2);
    t.advance(b"\x1b_Ga=d\x1b\\");
    assert!(t.images.is_empty());
}

#[test]
fn kitty_animation_frames_compose_and_play() {
    let mut t = kitty_term();
    // frame 1: 2x1 red/green; frame 2 (a=f) overwrites the right pixel with blue (0000FF = AAD/)
    t.advance(b"\x1b_Ga=T,f=24,s=2,v=1,i=4,q=2;/wAAAP8A\x1b\\");
    t.advance(b"\x1b_Ga=f,i=4,f=24,s=1,v=1,x=1,y=0,c=1,z=50,q=2;AAD/\x1b\\");
    let a = &t.anims[&4];
    assert_eq!(a.frames.len(), 2);
    assert_eq!(&a.frames[1].0.rgba[..8], &[255, 0, 0, 255, 0, 0, 255, 255], "composed onto frame 1");
    assert_eq!(a.frames[1].1, 50);
    assert!(!t.animating());
    t.advance(b"\x1b_Ga=a,i=4,s=3,q=2\x1b\\");
    assert!(t.animating());
    let shown = t.frame_image(&t.images[0]);
    assert!(shown.width == 2);
    t.advance(b"\x1b_Ga=a,i=4,s=1,c=2,q=2\x1b\\");
    assert!(!t.animating());
    assert_eq!(&t.frame_image(&t.images[0]).rgba[4..8], &[0, 0, 255, 255], "stopped on frame 2");
    t.advance(b"\x1b_Ga=a,i=99,s=3\x1b\\");
    assert!(take_reply(&mut t).contains("ENOENT"));
}

#[test]
fn alternate_screen_is_lazy_and_preserves_primary_writes() {
    let mut t = Terminal::new(20, 80, 100, Theme::default());
    assert_eq!(t.alt.rows, 0);
    t.resize(32, 120);
    assert_eq!(t.alt.rows, 0);
    t.advance(b"main\x1b[?1049h\x1b[Halt");
    t.advance_primary(b"!");
    assert_eq!(t.view_row(0).cells[0].ch, 'a');
    t.advance(b"\x1b[?1049l");
    assert_eq!(t.view_row(0).cells[0].ch, 'm');
    assert_eq!(t.view_row(0).cells[4].ch, '!');
    t.advance(b"\x1b[?47h");
    assert!(t.view_row(0).is_blank());
}

#[test]
fn deleted_kitty_frames_follow_last_placement_and_replacement() {
    let mut t = kitty_term();
    let base = b"\x1b_Ga=T,f=24,s=2,v=1,i=4,p=1,q=2;/wAAAP8A\x1b\\";
    let frame = b"\x1b_Ga=f,i=4,f=24,s=1,v=1,q=2;AAD/\x1b\\";
    t.advance(base);
    t.advance(frame);
    t.advance(b"\x1b_Ga=p,i=4,p=2,q=2\x1b\\");
    t.advance(b"\x1b_Ga=d,d=I,i=4,p=1\x1b\\");
    assert_eq!(t.anims[&4].frames.len(), 2);
    t.advance(b"\x1b_Ga=d,d=I,i=4,p=2\x1b\\");
    assert!(t.anims.is_empty());
    t.advance(base);
    t.advance(frame);
    t.advance(base);
    assert!(t.anims.is_empty());
}

#[test]
fn table_collection_keeps_saved_primary_and_current_link() {
    let mut t = term(3, 40);
    t.advance(b"\x1b]8;;https://example.org/original\x1b\\e\xcc\x81\x1b]8;;\x1b\\\r\nsecond\r\nthird\r\n\x1b[?1049h");
    for i in 0..9000 {
        t.advance(format!("\x1b]8;;https://example.org/{i}\x1b\\x\x1b]8;;\x1b\\\r\n").as_bytes());
    }
    assert!(t.links.len() < 5000);
    t.advance(b"\x1b[?1049l");
    let row = t.row_by_id(t.id_range().0).unwrap();
    assert_eq!(t.link_of(&row.cells[0]).unwrap().uri, "https://example.org/original");
    assert_eq!(t.grapheme(&row.cells[0]), Some("e\u{301}"));
    drop(row);
    t.advance(b"\x1b]8;;https://example.org/current\x1b\\\x1b[3Jz");
    assert_eq!(t.link_of(&t.grid().row(t.cy).cells[0]).unwrap().uri, "https://example.org/current");
}
