//! Ports `PeriodicScannerController.kt`.
use crate::services::Services;
use komga_core::Result;
use komga_core::task::DEFAULT_PRIORITY;
use komga_db::dao;

pub(crate) async fn scan_on_startup(s: &Services) -> Result<()> {
    let libraries = dao::library::find_all(&mut s.read().await?).await?;
    for library in libraries.iter().filter(|l| l.scan_on_startup) {
        tracing::info!("Scan on startup for library: {}", library.name);
        s.task_emitter
            .scan_library(&library.id, false, DEFAULT_PRIORITY)
            .await?;
    }
    Ok(())
}

pub(crate) async fn schedule_scans(s: &Services) -> Result<()> {
    for library in dao::library::find_all(&mut s.read().await?).await? {
        s.library_scan_scheduler.schedule_scan(&library);
    }
    Ok(())
}
