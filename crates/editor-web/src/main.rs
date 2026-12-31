use std::{net::Ipv4Addr, path::PathBuf};

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error("usage: editor-web <asset directory> <port>")]
    Usage,
    #[error("parse the preview port")]
    Port(#[source] std::num::ParseIntError),
    #[error("initialize the Editor preview")]
    Config(#[from] editor_web::ConfigError),
    #[error("find the Editor data folder")]
    Data(#[source] artisan_paths::RootError),
    #[error("find the Forge data folder")]
    ForgeData(#[source] artisan_paths::RootError),
    #[error("read the address the local Forge listens on")]
    ForgeListen(#[source] artisan_paths::ForgeListenError),
    #[error("bind the preview to loopback port {port}")]
    Bind {
        port: u16,
        #[source]
        source: std::io::Error,
    },
    #[error("serve the Editor preview on loopback port {port}")]
    Serve {
        port: u16,
        #[source]
        source: std::io::Error,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), RunError> {
    artisan_api::tls::use_hybrid_key_exchange_by_default();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [assets, port] = args.as_slice() else {
        return Err(RunError::Usage);
    };
    let port = port
        .to_str()
        .ok_or(RunError::Usage)?
        .parse()
        .map_err(RunError::Port)?;
    let directory = artisan_paths::App::Forge
        .data()
        .map_err(RunError::ForgeData)?;
    let forge = editor_web::LocalForge {
        address: artisan_paths::forge_listen(&directory)
            .map_err(RunError::ForgeListen)?
            .expected(),
        enrollment: directory.join("ast_account.json"),
    };
    let router = editor_web::router(
        port,
        PathBuf::from(assets),
        "https://api.artisan.st".into(),
        "https://artisan.st/auth".into(),
        "wss://relay.editor.artisan.st".into(),
        forge,
        artisan_paths::App::Editor
            .data()
            .map_err(RunError::Data)?
            .join("web-sessions.json"),
    )?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|source| RunError::Bind { port, source })?;
    axum::serve(listener, router)
        .await
        .map_err(|source| RunError::Serve { port, source })
}
