use komga_core::config::Config;
use komga_server::state::AppState;
use komga_server::{background, copy_to_postgresql, logging, server};
use komga_service::temp_directory_checker;
use std::time::Duration;

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Gives memory back to the system soon after it was used, instead of keeping it for the next time.
/// Few arenas, because each one keeps its own free memory.
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static MALLOC_CONF: &[u8] = b"narenas:2,background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0";

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .filter_map(|a| a.into_string().ok())
        .collect();
    if let Some(i) = arguments.iter().position(|a| a == copy_to_postgresql::COMMAND) {
        return copy_to_postgresql::run(&arguments[..i], &arguments[i + 1..]);
    }
    temp_directory_checker::check_temp_directory()?;
    let config = Config::load()?;
    logging::init(&config.logging)?;
    // requests spend their time waiting for the database or the disk
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .max_blocking_threads(64)
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let state = AppState::new(config).await?;
        background::on_startup(&state, &arguments).await?;
        background::start(&state);
        state.services.start().await?;
        let result = server::run(state.clone()).await;
        // also stops the background jobs when the server could not start
        state.shutdown.cancel();
        state.services.shutdown().await;
        result
    });
    // a file which is being read must not delay the end
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}
