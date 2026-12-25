use indexmap::IndexSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterByEntity {
    Library,
    Collection,
    Series,
    ReadList,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterBy {
    pub entity: FilterByEntity,
    pub ids: IndexSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterTags {
    Series,
    Book,
    Both,
}

/// Only the first filter which is not empty is used.
pub fn unpack_filters(
    library_ids: IndexSet<String>,
    collection_ids: IndexSet<String>,
    series_ids: IndexSet<String>,
    read_list_ids: IndexSet<String>,
) -> Option<FilterBy> {
    [
        (FilterByEntity::Library, library_ids),
        (FilterByEntity::Collection, collection_ids),
        (FilterByEntity::Series, series_ids),
        (FilterByEntity::ReadList, read_list_ids),
    ]
    .into_iter()
    .find(|(_, ids)| !ids.is_empty())
    .map(|(entity, ids)| FilterBy { entity, ids })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_filter_wins() {
        let ids = |s: &str| IndexSet::from([s.to_string()]);
        let none = IndexSet::new;
        let filter = unpack_filters(none(), ids("c"), ids("s"), none()).unwrap();
        assert_eq!((filter.entity, filter.ids), (FilterByEntity::Collection, ids("c")));
        let filter = unpack_filters(none(), none(), none(), ids("r")).unwrap();
        assert_eq!(filter.entity, FilterByEntity::ReadList);
        assert_eq!(unpack_filters(none(), none(), none(), none()), None);
    }
}
