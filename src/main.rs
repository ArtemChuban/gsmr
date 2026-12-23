mod cli;
mod cmd;
mod complete;
mod error;
mod git;
mod glab;
mod graph;
mod output;
mod state;

use clap::{CommandFactory, Parser};

use cli::{Cli, Command};

fn main() {
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            // exit code 2 is reserved for "stopped, user action needed"
            std::process::exit(if e.use_stderr() { 1 } else { 0 });
        }
    };
    if let Command::Completions { shell } = cli.command {
        let shells = clap_complete::env::Shells::builtins();
        let completer = shells.completer(&shell.to_string()).expect("builtin shell");
        let written = completer.write_registration(
            "COMPLETE",
            "gsmr",
            "gsmr",
            "gsmr",
            &mut std::io::stdout(),
        );
        if let Err(e) = written {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }
    let res = cmd::Ctx::open().and_then(|ctx| match cli.command {
        Command::Track {
            branch,
            parent,
            base,
        } => cmd::track::run(&ctx, branch, parent, base),
        Command::Untrack { branch } => cmd::untrack::run(&ctx, branch),
        Command::Ls { all, remote, color } => cmd::ls::run(&ctx, all, remote, color),
        Command::Parent { branch } => cmd::query::run_parent(&ctx, branch),
        Command::Base { branch } => cmd::query::run_base(&ctx, branch),
        Command::Restack {
            branch,
            all,
            push,
            dry_run,
        } => cmd::restack::run(&ctx, branch, all, push, dry_run),
        Command::Sync { all, push, dry_run } => cmd::sync::run(&ctx, all, push, dry_run),
        Command::Continue => cmd::resume::run_continue(&ctx),
        Command::Abort => cmd::resume::run_abort(&ctx),
        Command::Completions { .. } => unreachable!(),
    });
    std::process::exit(output::render(cli.json, res));
}
