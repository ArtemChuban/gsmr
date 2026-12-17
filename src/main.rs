mod cli;
mod cmd;
mod error;
mod git;
mod graph;
mod output;
mod state;

use clap::Parser;

use cli::{Cli, Command};

fn main() {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            // exit code 2 is reserved for "stopped, user action needed"
            std::process::exit(if e.use_stderr() { 1 } else { 0 });
        }
    };
    let res = cmd::Ctx::open().and_then(|ctx| match cli.command {
        Command::Track {
            branch,
            parent,
            base,
        } => cmd::track::run(&ctx, branch, parent, base),
        Command::Untrack { branch } => cmd::untrack::run(&ctx, branch),
        Command::Log { all } => cmd::log::run(&ctx, all),
    });
    std::process::exit(output::render(cli.json, res));
}
