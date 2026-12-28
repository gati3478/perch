use clap::Parser;
use perch::config;
use perch::glance::{self, Glance};
use perch::render;
use perch::runner::SystemRunner;
use perch::screen::shell;
use perch::source::device::SysfsBattery;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// The exit code of a run that could not start: no config, a bad one, no
/// HOME, or for `--watch` no terminal.
const SETUP_FAILED: u8 = 2;

/// Prints a three-line glance of the seedbox, the paths to it and this
/// device, once, and exits 0 all well, 1 a service is down, 2 cannot tell,
/// 3 the box is well and a path to it from here is not.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// The config file [default: $XDG_CONFIG_HOME/perch/config.toml, else ~/.config/perch/config.toml]
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Stay up as a screen that reads again on its own; ends on Ctrl+C or a
    /// signal, with 0, and on a panic with 101
    #[arg(long)]
    watch: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();

    if args.watch && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        eprintln!("perch: --watch needs a terminal on stdin and stdout");
        return ExitCode::from(SETUP_FAILED);
    }
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("perch: HOME is not set");
        return ExitCode::from(SETUP_FAILED);
    };
    let path = args.config.unwrap_or_else(|| {
        config::default_path(env::var_os("XDG_CONFIG_HOME").map(PathBuf::from), &home)
    });
    let config = match config::load(&path, &home) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("perch: {error}");
            return ExitCode::from(SETUP_FAILED);
        }
    };

    if args.watch {
        return match shell::run(config, home) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("perch: cannot take over the terminal: {error}");
                ExitCode::from(SETUP_FAILED)
            }
        };
    }

    let battery = SysfsBattery::new(config.device.power_supply.clone(), config.device.pack);
    let glance = Glance::gather(
        &SystemRunner,
        &battery,
        &config,
        &home,
        glance::local_midnight_s(),
    );

    let terminal = io::stdout().is_terminal();
    let terminal_width = if terminal {
        crossterm::terminal::size().ok().map(|(columns, _)| columns)
    } else {
        None
    };
    let width = render::width(env::var("COLUMNS").ok().as_deref(), terminal_width);
    let colour = terminal && env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());

    let mut stdout = io::stdout().lock();
    for line in render::render(&glance, width, colour) {
        // A closed stdout changes nothing about the verdict.
        let _ = writeln!(stdout, "{line}");
    }

    ExitCode::from(glance.verdict().code())
}
