mod cloud;
mod console;
mod http;

type Result<T> = std::result::Result<T, String>;

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let shell = match args.as_slice() {
        [] => None,
        [flag] if flag == "--install-cli" => {
            cloud::install_cli()?;
            return cloud::check();
        }
        [flag] if flag == "--check" => return cloud::check(),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("wt-azure [--shell bash|pwsh] | --check | --install-cli\nUses your active Azure CLI account and Cloud Shell preference.\nInstalls Azure CLI for your account if missing and prompts for sign-in. --check only looks for Azure CLI.");
            return Ok(());
        }
        [flag, name] if flag == "--shell" => Some(name.as_str()),
        _ => return Err("Usage: wt-azure [--shell bash|pwsh] | --check | --install-cli".into()),
    };
    let size = console::size().ok_or("Open wt-azure in a terminal pane.")?;
    let (terminal, ws) = cloud::Terminal::connect(shell, size)?;
    console::bridge(terminal, ws, size)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wt-azure: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
