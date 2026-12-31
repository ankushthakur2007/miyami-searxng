//! `searxng-rs` — a Rust rewrite of the SearXNG metasearch server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use sxn_core::settings::Settings;
use sxn_engines::EngineRegistry;
use sxn_web::{build_templates, AppState, SearchService};

#[derive(Parser, Debug)]
#[command(
    name = "searxng-rs",
    version,
    about = "SearXNG metasearch server, rewritten in Rust"
)]
struct Args {
    /// Path of the settings file (YAML).
    #[arg(short, long, env = "SEARXNG_SETTINGS_PATH")]
    settings: Option<PathBuf>,

    /// Address to bind to (overrides the settings).
    #[arg(long, env = "SEARXNG_BIND_ADDRESS")]
    bind_address: Option<String>,

    /// Port to listen on (overrides the settings).
    #[arg(long, env = "SEARXNG_PORT")]
    port: Option<u16>,

    /// Log level (error, warn, info, debug, trace).
    #[arg(long, env = "SEARXNG_LOG_LEVEL", default_value = "info")]
    log_level: String,

    /// Check the configuration, print a summary and exit (1 on an error).
    #[arg(long)]
    check: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // the html parser is very chatty on debug level, filter it out
    let default_filter = format!("{},html5ever=off,scraper=off,selectors=off", args.log_level);
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter)),
        )
        .with_target(false)
        .init();

    // ------------------------------------------------------------------
    // settings
    // ------------------------------------------------------------------
    let settings = match Settings::locate(args.settings.as_deref())? {
        Some(path) => Settings::from_file(&path)
            .with_context(|| format!("cannot load settings from {}", path.display()))?,
        None => Settings::from_yaml("use_default_settings: true")
            .context("cannot load default settings")?,
    };
    let mut settings = settings;
    if let Some(address) = &args.bind_address {
        settings.server.bind_address = address.clone();
    }
    if let Some(port) = args.port {
        settings.server.port = port;
    }

    let settings = Arc::new(settings);
    // off the start-up path: a search that comes first waits for it
    std::thread::spawn(sxn_core::util::warm_up);

    // ------------------------------------------------------------------
    // engines
    // ------------------------------------------------------------------
    let registry = Arc::new(EngineRegistry::from_settings(&settings));
    tracing::info!(
        "registered {} engines in {} categories",
        registry.len(),
        registry.categories().len()
    );

    // ------------------------------------------------------------------
    // search service + state
    // ------------------------------------------------------------------
    let search = Arc::new(SearchService::new(settings.clone(), registry.clone())?);
    let templates = build_templates()?;
    let version = env!("CARGO_PKG_VERSION").to_string();
    let engine_count = registry.len();
    let category_count = registry.categories().len();
    let state = Arc::new(AppState::new(
        settings.clone(),
        registry.clone(),
        search,
        templates,
        version,
    ));

    let bind = format!("{}:{}", settings.server.bind_address, settings.server.port);
    let address: SocketAddr = bind
        .parse()
        .with_context(|| format!("invalid bind address {bind}"))?;

    // everything is built (an error has ended the program with exit code 1)
    if args.check {
        let server = &settings.server;
        println!("settings OK: {}", settings.general.instance_name);
        println!("  listen:  http://{address}");
        let enabled = registry
            .names()
            .iter()
            .filter(|name| registry.enabled_by_default(name))
            .count();
        println!("  engines: {engine_count} ({enabled} enabled) in {category_count} categories");
        let missing = registry.not_implemented();
        if !missing.is_empty() {
            println!(
                "  info: not implemented yet: {} upstream engines ({})",
                missing.len(),
                missing.join(", ")
            );
        }
        // the engines that are configured but broken (the log tells why)
        let broken: Vec<&str> = settings
            .engines
            .iter()
            .map(|engine| engine.name.as_str())
            .filter(|name| registry.get(name).is_none() && !missing.iter().any(|m| m == name))
            .collect();
        if !broken.is_empty() {
            println!(
                "  not loaded: {} engines: {}",
                broken.len(),
                broken.join(", ")
            );
        }
        if !settings.unknown_keys.is_empty() {
            println!("  unknown settings: {}", settings.unknown_keys.join(", "));
        }
        for key in &settings.ignored_keys {
            let reason = sxn_core::settings::IGNORED_SETTINGS
                .iter()
                .find(|(path, _)| path == key)
                .map_or("", |(_, reason)| reason);
            println!("  ignored: {key} ({reason})");
        }
        println!(
            "  limiter: {} ({} requests per minute, {} trusted proxies, {} passed, {} blocked)",
            if server.limiter { "on" } else { "off" },
            server.rate_limit,
            server.trusted_proxies.len(),
            server.pass_ip.len(),
            server.block_ip.len()
        );
        if !server.secret_key_is_set() {
            println!(
                "  warning: server.secret_key is a placeholder, set a random one (SEARXNG_SECRET)"
            );
        }
        return Ok(());
    }

    // forget the addresses that are idle, the limiter would grow forever
    if let Some(limiter) = state.limiter.clone() {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                interval.tick().await;
                limiter.cleanup();
            }
        });
    }

    let app = sxn_web::router(state);

    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("cannot bind to {address}"))?;

    tracing::info!(
        "{} listening on http://{} ({} engines)",
        settings.general.instance_name,
        address,
        engine_count
    );

    // the connect info gives the limiter the address of the client
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;

    tracing::info!("shutdown complete");
    Ok(())
}

/// Wait for SIGINT / SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
