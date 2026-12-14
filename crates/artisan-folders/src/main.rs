use clap::Parser;
use std::path::PathBuf;

#[cfg(unix)]
#[derive(Debug, Parser)]
#[command(about = "Serve a read-only directory tree over standard input and output.")]
struct Arguments {
    #[cfg(target_os = "macos")]
    #[arg(
        long,
        value_enum,
        help = "Receive a remote directory tree on standard I/O and mount it in Finder"
    )]
    receive: Option<artisan_folders::finder::Mode>,
    #[arg(help = "Directory to expose or new mount point for a received volume")]
    root: PathBuf,
}

#[cfg(unix)]
fn main() -> Result<(), CommandError> {
    let args = Arguments::parse();
    #[cfg(target_os = "macos")]
    if let Some(mode) = args.receive {
        return Ok(artisan_folders::finder::receive(&args.root, mode)?);
    }
    Ok(artisan_folders::forge::serve(&args.root)?)
}

#[derive(Debug, thiserror::Error)]
enum CommandError {
    #[error(transparent)]
    Serve(#[from] artisan_folders::forge::ServeError),
    #[cfg(target_os = "macos")]
    #[error(transparent)]
    Finder(#[from] artisan_folders::finder::MountError),
    #[cfg(windows)]
    #[error(transparent)]
    Explorer(#[from] artisan_folders::explorer::PreviewError),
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
    #[command(
        about = "Serve Windows folders to a remote client over standard I/O or a child command"
    )]
    Serve {
        root: PathBuf,
        #[arg(last = true)]
        transport: Vec<std::ffi::OsString>,
    },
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
fn main() -> Result<(), CommandError> {
    use artisan_folders::explorer;
    match Action::parse() {
        Action::Serve { root, transport } => artisan_folders::forge::send_to(&root, &transport)?,
        Action::Browse(args) => explorer::browse(&args.root, &args.transport)?,
        Action::Disconnect { root } => explorer::disconnect(&root)?,
        Action::Mount(args) => explorer::mount(&args.root, &args.transport)?,
        Action::Pick(args) => explorer::pick(&args.root, &args.transport)?,
        Action::Dialog { root } => explorer::show_dialog(&root)?,
    }
    Ok(())
}
