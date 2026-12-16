use std::io::{self, IsTerminal};

#[cfg(feature = "tui")]
#[path = "../tui/mod.rs"]
mod tui;

#[cfg(all(not(debug_assertions), not(has_embedded_worker)))]
compile_error!("release host builds must use `cargo xtask bundle` to embed rustaller-worker");

fn main() {
    if let Err(error) = run() {
        eprintln!("rustaller: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    if std::env::args_os().len() != 1 {
        return Err("Rustaller is a TUI-only package. Run `rustaller` without arguments.".into());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "Rustaller requires an interactive terminal. Run `rustaller` without arguments.".into(),
        );
    }
    #[cfg(feature = "tui")]
    return tui::run(
        rustaller::host::workflow::preflight_plan,
        rustaller::host::workflow::run_plan,
        rustaller::host::workflow::inspect_host,
        rustaller::host::workflow::reset_preparation,
    );
    #[cfg(not(feature = "tui"))]
    Err("interactive TUI is not available in this build".into())
}
