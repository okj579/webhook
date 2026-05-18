mod config;
mod error;
mod handler;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::{extract::DefaultBodyLimit, routing::post, Router};
use clap::Parser;
use config::HookConfig;
use tower_http::trace::TraceLayer;

const DEFAULT_BIND: &str = "0.0.0.0";
const DEFAULT_PORT: u16 = 9000;
const DEFAULT_CONFIG_DIR: &str = "./hooks";
const DEFAULT_LOG_LEVEL: &str = "info";
const DEFAULT_SCRIPT_TIMEOUT_SECS: u64 = 30;
const DEFAULT_MAX_BODY_SIZE: usize = 2 * 1024 * 1024;

#[derive(Parser)]
#[command(about = "GitHub webhook server")]
struct Cli {
    /// Path to ini config file
    #[arg(long)]
    config: Option<PathBuf>,

    /// Address to bind to
    #[arg(long)]
    bind: Option<String>,

    /// Port to listen on
    #[arg(long)]
    port: Option<u16>,

    /// Directory containing hook config files (*.yaml)
    #[arg(long)]
    config_dir: Option<PathBuf>,

    /// Log level (error, warn, info, debug, trace)
    #[arg(long)]
    log_level: Option<String>,

    /// Script execution timeout in seconds
    #[arg(long)]
    script_timeout: Option<u64>,

    /// Maximum request body size in bytes
    #[arg(long)]
    max_body_size: Option<usize>,
}

struct ServerConfig {
    bind: String,
    port: u16,
    config_dir: PathBuf,
    log_level: String,
    script_timeout: u64,
    max_body_size: usize,
}

#[derive(Clone)]
pub struct AppState {
    pub hooks: Arc<HashMap<String, HookConfig>>,
    pub script_timeout: u64,
}

fn load_server_config(cli: Cli) -> anyhow::Result<ServerConfig> {
    // Load ini file if provided
    let ini = cli
        .config
        .as_deref()
        .map(|path| {
            ini::Ini::load_from_file(path)
                .map_err(|e| anyhow::anyhow!("cannot read config file {:?}: {}", path, e))
        })
        .transpose()?;

    let ini_get = |section: &str, key: &str| -> Option<String> {
        ini.as_ref()?
            .section(Some(section))?
            .get(key)
            .map(|s| s.to_string())
    };

    let parse_ini = |section: &str, key: &str| -> anyhow::Result<Option<String>> {
        Ok(ini_get(section, key))
    };

    macro_rules! resolve {
        ($cli_val:expr, $section:expr, $key:expr, $default:expr) => {{
            if let Some(v) = $cli_val {
                v
            } else if let Some(s) = parse_ini($section, $key)? {
                s.parse().map_err(|_| {
                    anyhow::anyhow!("invalid value for [{}.{}] in config file", $section, $key)
                })?
            } else {
                $default
            }
        }};
    }

    Ok(ServerConfig {
        bind: resolve!(cli.bind, "server", "bind", DEFAULT_BIND.to_string()),
        port: resolve!(cli.port, "server", "port", DEFAULT_PORT),
        config_dir: resolve!(
            cli.config_dir,
            "hooks",
            "config_dir",
            PathBuf::from(DEFAULT_CONFIG_DIR)
        ),
        log_level: resolve!(
            cli.log_level,
            "logging",
            "log_level",
            DEFAULT_LOG_LEVEL.to_string()
        ),
        script_timeout: resolve!(
            cli.script_timeout,
            "hooks",
            "script_timeout",
            DEFAULT_SCRIPT_TIMEOUT_SECS
        ),
        max_body_size: resolve!(
            cli.max_body_size,
            "limits",
            "max_body_size",
            DEFAULT_MAX_BODY_SIZE
        ),
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = load_server_config(Cli::parse())?;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                format!("webhook={0},tower_http={0}", cfg.log_level).into()
            }),
        )
        .init();

    let hooks = config::load_hooks(&cfg.config_dir)?;
    tracing::info!("loaded {} hook(s)", hooks.len());

    let state = AppState {
        hooks,
        script_timeout: cfg.script_timeout,
    };

    let app = Router::new()
        .route("/hooks/{hook_id}", post(handler::handle_webhook))
        .with_state(state)
        .layer(DefaultBodyLimit::max(cfg.max_body_size))
        .layer(TraceLayer::new_for_http());

    let addr = format!("{}:{}", cfg.bind, cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        bind = %cfg.bind,
        port = cfg.port,
        script_timeout = cfg.script_timeout,
        max_body_size = cfg.max_body_size,
        "listening"
    );

    axum::serve(listener, app).await?;
    Ok(())
}
