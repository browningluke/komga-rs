//! Ports `OneShotSeriesProvider.kt`.
use komga_core::model::{BookMetadata, Library, MetadataPatchTarget, Series, SeriesMetadataPatch, SeriesStatus};

pub fn should_library_handle_patch(_library: &Library, target: MetadataPatchTarget) -> bool {
    target == MetadataPatchTarget::Series
}

/// Copies the metadata of the only book. None if the series is not a one-shot.
pub fn get_series_metadata(series: &Series, book_metadata: &BookMetadata) -> Option<SeriesMetadataPatch> {
    series.oneshot.then(|| SeriesMetadataPatch {
        title: Some(book_metadata.title.clone()),
        title_sort: Some(book_metadata.title.clone()),
        status: Some(SeriesStatus::Ended),
        summary: Some(book_metadata.summary.clone()),
        total_book_count: Some(1),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_for_oneshots() {
        let mut series = Series::new("s", "file:/s", Default::default());
        let mut book = BookMetadata::new("title", "1", 1.0);
        book.summary = "summary".to_owned();
        assert_eq!(get_series_metadata(&series, &book), None);
        series.oneshot = true;
        let patch = get_series_metadata(&series, &book).unwrap();
        assert_eq!(patch.title.as_deref(), Some("title"));
        assert_eq!(patch.title_sort.as_deref(), Some("title"));
        assert_eq!(patch.summary.as_deref(), Some("summary"));
        assert_eq!(patch.status, Some(SeriesStatus::Ended));
        assert_eq!(patch.total_book_count, Some(1));
    }
}
