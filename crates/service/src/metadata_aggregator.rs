//! Ports `MetadataAggregator.kt`.
use indexmap::IndexSet;
use komga_core::model::{BookMetadata, BookMetadataAggregation, now};
use std::hash::Hash;

/// Metadata of a series made from its books. The caller sets `series_id`.
pub fn aggregate(metadatas: &[BookMetadata]) -> BookMetadataAggregation {
    let first_summary = metadatas
        .iter()
        .filter(|m| !m.summary.trim().is_empty())
        .min_by(|a, b| a.number_sort.total_cmp(&b.number_sort));
    let now = now();
    BookMetadataAggregation {
        series_id: String::new(),
        authors: distinct(metadatas.iter().flat_map(|m| &m.authors)),
        notable_entities: distinct(metadatas.iter().flat_map(|m| &m.notable_entities)),
        tags: metadatas.iter().flat_map(|m| &m.tags).cloned().collect(),
        release_date: metadatas.iter().filter_map(|m| m.release_date).min(),
        summary: first_summary.map(|m| m.summary.clone()).unwrap_or_default(),
        summary_number: first_summary.map(|m| m.number.clone()).unwrap_or_default(),
        created_date: now,
        last_modified_date: now,
    }
}

/// Keeps the order.
fn distinct<'a, T: Hash + Eq + Clone + 'a>(values: impl Iterator<Item = &'a T>) -> Vec<T> {
    values.collect::<IndexSet<_>>().into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use komga_core::model::Author;

    fn metadata(number: i16, summary: &str, year: i32, authors: &[(&str, &str)], tags: &[&str]) -> BookMetadata {
        BookMetadata {
            summary: summary.to_owned(),
            release_date: NaiveDate::from_ymd_opt(year, 1, 1),
            authors: authors.iter().map(|(name, role)| Author::new(name, role)).collect(),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            ..BookMetadata::new("ignored", &number.to_string(), number.into())
        }
    }

    #[test]
    fn given_metadatas_when_aggregating_then_aggregation_is_relevant() {
        let aggregation = aggregate(&[
            metadata(
                2,
                "summary 2",
                2021,
                &[("author3", "role3"), ("author2", "role3")],
                &["tag2"],
            ),
            metadata(
                1,
                "summary 1",
                2020,
                &[("author1", "role1"), ("author2", "role2")],
                &["tag1"],
            ),
        ]);
        assert_eq!(aggregation.authors.len(), 4);
        assert_eq!(aggregation.tags.len(), 2);
        assert_eq!(aggregation.release_date, NaiveDate::from_ymd_opt(2020, 1, 1));
        assert_eq!(aggregation.summary, "summary 1");
        assert_eq!(aggregation.summary_number, "1");
    }

    #[test]
    fn given_summary_only_on_second_book_when_aggregating_then_it_is_used() {
        let aggregation = aggregate(&[
            metadata(1, " ", 2020, &[], &[]),
            metadata(2, "summary 2", 2019, &[], &[]),
        ]);
        assert_eq!(aggregation.summary, "summary 2");
        assert_eq!(aggregation.summary_number, "2");
        assert_eq!(aggregation.release_date, NaiveDate::from_ymd_opt(2019, 1, 1));
    }

    #[test]
    fn given_duplicate_authors_or_tags_when_aggregating_then_aggregation_has_no_duplicates() {
        let authors = [("author1", "role1"), ("author2", "role2")];
        let aggregation = aggregate(&[
            metadata(1, "", 2020, &authors, &["tag1", "tag2"]),
            metadata(2, "", 2020, &authors, &["tag1"]),
        ]);
        assert_eq!(aggregation.authors.len(), 2);
        assert_eq!(aggregation.tags.len(), 2);
        assert_eq!(aggregate(&[]).summary, "");
    }
}
