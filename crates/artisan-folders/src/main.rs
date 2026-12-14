use clap::Parser;
use std::path::PathBuf;

#[cfg(unix)]
#[derive(Debug, Parser)]
#[command(about = "Serve a read-only directory tree over standard input and output.")]
struct Arguments {
    #[arg(help = "Only expose directories under this root")]
    root: PathBuf,
}

#[cfg(unix)]
fn main() -> Result<(), artisan_folders::forge::ServeError> {
    artisan_folders::forge::serve(&Arguments::parse().root)
}

#[cfg(windows)]
#[derive(Debug, clap::Args)]
struct Projection {
    #[arg(help = "New local directory to expose in Explorer")]
    root: PathBuf,
    #[arg(last = true, required = true, num_args = 1.., help = "Command that serves the remote directory tree over standard I/O")]
    transport: Vec<std::ffi::OsString>,
}

#[cfg(windows)]
#[derive(Debug, Parser)]
#[command(about)]
enum Action {
    #[command(about = "Open Explorer and serve folders until the disconnect command")]
    Browse(Projection),
    #[command(about = "Disconnect a running Explorer preview")]
    Disconnect { root: PathBuf },
    #[command(about = "Expose the remote folders in Explorer until you press Enter")]
    Mount(Projection),
    #[command(about = "Select a folder and print the path on the remote computer")]
    Pick(Projection),
    #[command(hide = true)]
    Dialog { root: PathBuf },
}

#[cfg(windows)]
fn main() -> Result<(), artisan_folders::explorer::PreviewError> {
    use artisan_folders::explorer;
    match Action::parse() {
        Action::Browse(args) => explorer::browse(&args.root, &args.transport)?,
        Action::Disconnect { root } => explorer::disconnect(&root)?,
        Action::Mount(args) => explorer::mount(&args.root, &args.transport)?,
        Action::Pick(args) => explorer::pick(&args.root, &args.transport)?,
        Action::Dialog { root } => explorer::show_dialog(&root)?,
    }
    Ok(())
}
