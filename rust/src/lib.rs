use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::Semaphore;

pub mod fmp4_progressive;
pub mod http_server;
pub mod jni_bridge;
pub mod mkv_demux;
pub mod mp4_inspector;
pub mod mpegts_mux;
pub mod saf_io;
pub mod subtitles;
pub mod telemetry_ring;
pub mod types;
pub mod virtual_faststart;
pub mod virtual_hls;

pub use http_server::HttpServerController;
pub use jni_bridge::{
    core_init, core_load_media, core_poll_telemetry_snapshot, core_record_android_event,
    core_start_server, core_stop_server, core_unload_media,
};
pub use saf_io::{ChunkPool, OwnedSafPair, PooledBuffer};
pub use telemetry_ring::TelemetryRing;
pub use types::*;

pub const EMBEDDED_INDEX_HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_index.html"));

pub struct EngineRuntime {
    pub tokio_rt: Runtime,
    pub lifecycle_mu: Mutex<()>,
    pub session: RwLock<Option<ActiveSession>>,
    pub telemetry: Arc<TelemetryRing>,
    pub pool: Arc<ChunkPool>,
    pub media_sem: Arc<Semaphore>,
    pub hls_remux_sem: Arc<Semaphore>,
    pub server_control: OnceLock<Arc<dyn ServerControlPort>>,
}

impl EngineRuntime {
    fn new() -> Result<Self, String> {
        let tokio_rt = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("vid2local-rt")
            .build()
            .map_err(|e| format!("failed to build tokio runtime: {e}"))?;

        let runtime = Self {
            tokio_rt,
            lifecycle_mu: Mutex::new(()),
            session: RwLock::new(None),
            telemetry: Arc::new(TelemetryRing::new()),
            pool: Arc::new(ChunkPool::new()),
            media_sem: Arc::new(Semaphore::new(MAX_MEDIA_CONNS)),
            hls_remux_sem: Arc::new(Semaphore::new(MAX_HLS_REMUX_CONNS)),
            server_control: OnceLock::new(),
        };
        let _ = runtime
            .server_control
            .set(Arc::new(HttpServerController::new()));
        Ok(runtime)
    }

    pub fn current_session_state(&self) -> SessionState {
        self.session
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.state)
            .unwrap_or(SessionState::Empty)
    }

    pub fn current_session_dto(&self) -> SessionDto {
        self.session
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(ActiveSession::to_dto)
            .unwrap_or_else(SessionDto::empty)
    }

    pub fn server_controller(&self) -> Arc<dyn ServerControlPort> {
        self.server_control
            .get_or_init(|| Arc::new(HttpServerController::new()))
            .clone()
    }
}

static ENGINE_RUNTIME: OnceLock<EngineRuntime> = OnceLock::new();

pub fn init_runtime() -> Result<&'static EngineRuntime, String> {
    if let Some(rt) = ENGINE_RUNTIME.get() {
        return Ok(rt);
    }
    let created = EngineRuntime::new()?;
    let _ = ENGINE_RUNTIME.set(created);
    Ok(ENGINE_RUNTIME
        .get()
        .expect("ENGINE_RUNTIME initialized above"))
}

pub fn runtime() -> &'static EngineRuntime {
    init_runtime().expect("failed to initialize EngineRuntime")
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
