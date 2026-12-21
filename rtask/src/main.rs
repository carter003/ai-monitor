use clap::Parser;
use rtask::{
    cli::{Cli, Commands, TuiStartView, run_cli},
    config::Config,
    tui::run_tui,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cfg = Config::resolve(cli.db.clone(), cli.repo.clone());

    let result = match &cli.command {
        None => run_tui(cfg, TuiStartView::Command),
        Some(Commands::Tui { view }) => run_tui(cfg, *view),
        Some(_) => run_cli(cli, &cfg),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("错误: {err}");
            ExitCode::FAILURE
        }
    }
}
