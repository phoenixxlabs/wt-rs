#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

macro_rules! out {
    ($($a:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($a)*);
    }};
}

macro_rules! eout {
    ($($a:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($a)*);
    }};
}

mod app;
mod bar;
mod claude;
mod clipboard;
mod defterm;
mod events;
mod geom;
mod groups;
mod handoff;
mod input;
mod layout;
mod live;
mod memtrim;
mod menu;
mod pane;
mod recovery;
mod render;
mod selftest;
mod session;
mod sessions_ui;
mod settings_page;
mod shot;
mod tray;
mod ui;
mod update;
mod util;
mod watch;
mod wnd;

fn arg_val(args: &[String], name: &str) -> Option<String> {
    terminal_options(args).find(|(key, _)| *key == name)?.1.cloned()
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let dir = wt_config::Settings::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let bt = std::backtrace::Backtrace::force_capture();
        let text = format!("{info}\n\n{bt}\n");
        let _ = std::fs::write(dir.join("crash.log"), &text);
        // Headless/test modes must never put a dialog on screen.
        if std::env::args().any(|a| a.starts_with("--selftest") || a == "--framebench" || a == "--memtest" || a == "--screenshot") {
            return;
        }
        wnd::msgbox(&format!("wt-rs crashed.\n\n{info}\n\nDetails were written to {}", dir.join("crash.log").display()));
    }));
}

fn main() {
    install_panic_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = args.as_slice();
    if args == ["--resume-live-v1"] {
        std::process::exit(live::resume(None).unwrap_or(1))
    }
    if args.len() == 2 && args[0] == "--resume-existing-host" {
        let Ok(pid) = args[1].parse() else { std::process::exit(1) };
        std::process::exit(live::resume(Some(pid)).unwrap_or(1))
    }
    let has = |flag: &str| terminal_options(args).any(|(key, _)| key == flag);

    if let Some(out) = arg_val(args, "--screenshot") {
        let a = shot::ShotArgs {
            out,
            cols: arg_val(args, "--cols").and_then(|v| v.parse().ok()).unwrap_or(100),
            rows: arg_val(args, "--rows").and_then(|v| v.parse().ok()).unwrap_or(30),
            cmdline: arg_val(args, "--cmd").unwrap_or_else(|| "cmd.exe".into()),
            wait_ms: arg_val(args, "--wait").and_then(|v| v.parse().ok()).unwrap_or(4000),
            scheme: arg_val(args, "--scheme").unwrap_or_else(|| "Campbell".into()),
            ligatures: !has("--no-ligatures"),
            font: arg_val(args, "--font").unwrap_or_else(|| "Cascadia Mono".into()),
            size_pt: arg_val(args, "--size").and_then(|v| v.parse().ok()).unwrap_or(12.0),
            input: arg_val(args, "--input"),
            scroll_up: arg_val(args, "--scroll").and_then(|v| v.parse().ok()).unwrap_or(0),
        };
        if let Err(e) = shot::run(a) {
            eout!("screenshot failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if has("--memtest") {
        let r = selftest::run_mem(arg_val(args, "--flood"), arg_val(args, "--hold").and_then(|v| v.parse().ok()).unwrap_or(0));
        if let Err(e) = r {
            eout!("memtest failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if has("--defterm-roundtrip") {
        // Enable then restore the default-terminal setting and report each step.
        let before = defterm::state();
        out!("before: {before:?}");
        out!("helper installed: {}", defterm::helper_installed());
        out!("enable: {:?}", defterm::enable());
        out!("after enable: {:?}", defterm::state());
        defterm::disable();
        out!("after restore: {:?}", defterm::state());
        return;
    }

    if has("--defterm-enable") || has("--defterm-restore") {
        if has("--defterm-enable") {
            out!("enable: {:?}", defterm::enable());
        } else {
            defterm::disable();
        }
        out!("state: {:?}", defterm::state());
        return;
    }

    if has("--framebench") {
        if let Err(e) = selftest::run_framebench() {
            eout!("framebench failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.first().is_some_and(|s| s == "--selftest-drop") {
        if let Err(e) = selftest::drop_source(args) {
            eout!("drop test: {e}");
            std::process::exit(1);
        }
        return;
    }
    if has("--selftest-window") {
        match selftest::run_window() {
            Ok(report) => {
                out!("{report}");
                return;
            }
            Err(e) => {
                eout!("window selftest failed:\n{e}");
                std::process::exit(1);
            }
        }
    }

    if let Some(out) = arg_val(args, "--selftest") {
        match selftest::run(&out) {
            Ok(report) => {
                out!("{report}");
                return;
            }
            Err(e) => {
                eout!("selftest failed: {e}");
                std::process::exit(1);
            }
        }
    }

    // wt.exe [-p profile] [-d dir] [--cols N] [--rows N] [-- command ...]
    // wt --migrate-wt [--from <settings.json>] [--apply]: what Windows Terminal's set-up comes to
    // here; with --apply it is written into settings.json (the old file is kept beside it).
    if has("--list-sessions") {
        match recovery::list() {
            Ok(list) => {
                for entry in list {
                    out!("{}", entry);
                }
            }
            Err(e) => {
                eout!("Cannot list sessions: {e}");
                std::process::exit(1)
            }
        }
        return;
    }
    if has("--list-profiles") {
        let (settings, _) = wt_config::Settings::load_for_edit();
        for profile in settings.profiles.iter().filter(|p| !p.hidden) {
            out!("{}", profile.name);
        }
        return;
    }
    if has("--migrate-wt") {
        let from = arg_val(args, "--from").map(std::path::PathBuf::from);
        match wt_config::migrate::plan_from(from.as_deref()) {
            Ok((source, plan)) => {
                out!(
                    "{}
{}
",
                    source.label,
                    source.path.display()
                );
                out!("{}", plan.report());
                if has("--apply") {
                    match wt_config::migrate::apply(&plan) {
                        Ok(backup) => out!("Written. The settings as they were: {}", backup.display()),
                        Err(e) => {
                            eout!("{e}");
                            std::process::exit(1);
                        }
                    }
                } else {
                    out!("Nothing was changed. Add --apply to write this into settings.json.");
                }
            }
            Err(e) => {
                eout!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Some(i) =
        args.iter().position(|a| a == "--restore" || a == "--restore-here").filter(|_| has("--restore") || has("--restore-here"))
    {
        if i != 0 || args.len() > 2 || args.get(1).is_some_and(|s| s.starts_with("--")) {
            eout!("Usage: wt.exe --restore [session]");
            std::process::exit(2)
        }
    }
    let cli = wnd::Cli::parse(args);
    // One process holds every window, so that a tab can be dragged from one to another. A start
    // that finds wt-rs already running hands its arguments over and leaves.
    if !cli.embedding && cli.dump.is_none() && wnd::forward(args) {
        return;
    }
    std::process::exit(wnd::run(cli));
}

// A child command may have options with the same spelling as our diagnostic modes.
fn terminal_options(args: &[String]) -> impl Iterator<Item = (&str, Option<&String>)> {
    let mut iter = args.iter();
    std::iter::from_fn(move || {
        let key = iter.next()?.as_str();
        let value = match key {
            "--" => return None,
            "-p"
            | "--profile"
            | "-d"
            | "--startingDirectory"
            | "--cols"
            | "--rows"
            | "--handoff-dump"
            | "--screenshot"
            | "--cmd"
            | "--wait"
            | "--scheme"
            | "--font"
            | "--size"
            | "--input"
            | "--scroll"
            | "--flood"
            | "--hold"
            | "--selftest"
            | "--from" => iter.next(),
            "/Embedding" => None,
            a if a.starts_with('-') => None,
            _ => return None,
        };
        Some((key, value))
    })
    .fuse()
}

#[test]
fn child_flags_stay_with_the_child() {
    let args = ["-p", "Command Prompt", "--", "tool", "--memtest"].map(String::from);
    assert_eq!(terminal_options(&args).collect::<Vec<_>>(), vec![("-p", Some(&args[1]))]);
    assert_eq!(terminal_options(&args[3..]).count(), 0);
    assert_eq!(terminal_options(&["-p".into(), "--memtest".into()]).count(), 1);
    assert_eq!(wnd::Cli::parse(&args).command.as_deref(), Some("tool --memtest"));
}
