//! Application composition and process startup.

use std::{sync::Arc, thread};

use anyhow::Context;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use crate::{
    api,
    application::{render_queue::RenderQueue, single_flight::SingleFlight},
    config::Config,
    infrastructure::{
        redis::RedisCache, s3::S3Storage, scheduler::start_cache_cleanup, vips::VipsProcessor,
    },
};

/// Cheaply cloneable dependencies shared by request handlers.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<AppStateInner>,
}

struct AppStateInner {
    config: Config,
    cache: RedisCache,
    storage: S3Storage,
    single_flight: SingleFlight,
    render_queue: RenderQueue,
    _image_processor: VipsProcessor,
}

impl AppState {
    /// Constructs all infrastructure adapters used by the application.
    pub async fn build(config: Config) -> anyhow::Result<Self> {
        let image_processor = VipsProcessor::new()?;
        let storage = S3Storage::new(&config);
        let cache = RedisCache::connect(&config.redis_url).await?;
        // Honours container CPU quotas, unlike the core count libvips sees.
        let cpus = thread::available_parallelism().map_or(1, usize::from);

        Ok(Self {
            inner: Arc::new(AppStateInner {
                config,
                cache,
                storage,
                single_flight: SingleFlight::default(),
                render_queue: RenderQueue::new(cpus),
                _image_processor: image_processor,
            }),
        })
    }

    /// Returns the loaded runtime configuration.
    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    /// Returns the Redis cache adapter.
    pub fn cache(&self) -> &RedisCache {
        &self.inner.cache
    }

    /// Returns the S3-compatible storage adapter.
    pub fn storage(&self) -> &S3Storage {
        &self.inner.storage
    }

    /// Returns the in-process single-flight coalescer.
    pub fn single_flight(&self) -> &SingleFlight {
        &self.inner.single_flight
    }

    /// Returns the limiter for concurrent builds and renders.
    pub fn render_queue(&self) -> &RenderQueue {
        &self.inner.render_queue
    }
}

/// Builds the application and serves requests until shutdown.
pub async fn run() -> anyhow::Result<()> {
    init_tracing();

    let config = Config::from_env().context("failed to load configuration")?;
    let address = config.address;
    let cron = config.cache_delete_cron.clone();
    let state = AppState::build(config).await?;

    if let Some(cron) = &cron {
        start_cache_cleanup(&state, cron).await?;
    }

    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("failed to bind to {address}"))?;

    tracing::info!("Pixtimize is running at http://{address}");
    axum::serve(listener, api::router(state))
        .await
        .context("server error")
}

fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,pixtimize=debug")),
        )
        .init();
}
