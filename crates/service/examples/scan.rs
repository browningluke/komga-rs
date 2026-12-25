//! Scans all libraries without the web server, to compare the databases, the time, and the memory with the original.
//!
//! `scan [deep] [empty-trash]`, with the same environment variables and arguments as the server.
use komga_core::Result;
use komga_core::config::Config;
use komga_core::task::HIGHEST_PRIORITY;
use komga_db::dao;
use komga_service::services::Services;
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Same as the server.
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static MALLOC_CONF: &[u8] =
    b"narenas:1,tcache_max:4096,background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0";

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    if std::env::var_os("SCAN_LOG").is_some() {
        tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).init();
    } else {
        tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).init();
    }
    let has = |name: &str| std::env::args().any(|a| a == name);
    let s = Services::open(Config::load()?).await?;
    s.start().await?;
    wait_until_idle(&s).await?;
    let start = Instant::now();
    let libraries = dao::library::find_all(&mut s.read().await?).await?;
    for library in &libraries {
        s.task_emitter
            .scan_library(&library.id, has("deep"), HIGHEST_PRIORITY)
            .await?;
        wait_until_idle(&s).await?;
        if has("empty-trash") {
            s.task_emitter.empty_trash(&library.id, HIGHEST_PRIORITY).await?;
            wait_until_idle(&s).await?;
        }
    }
    println!("{} libraries in {:.1?}", libraries.len(), start.elapsed());
    for (kind, m) in s.task_metrics.get() {
        println!("{kind}: {} in {:.1?}, {} failed", m.count, m.total_time, m.failures);
    }
    let status = std::fs::read_to_string("/proc/self/status")?;
    for line in status
        .lines()
        .filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS"))
    {
        println!("{line}");
    }
    s.shutdown().await;
    Ok(())
}

async fn wait_until_idle(s: &Services) -> Result<()> {
    while dao::tasks::count(&mut s.databases.tasks.read().await?).await? > 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}
