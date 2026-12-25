//! Pagination, with the semantics of Spring Data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortOrder {
    pub property: String,
    pub ascending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pageable {
    /// Page number from 0, and size. `None` when unpaged.
    pub page: Option<(u32, u32)>,
    pub sort: Vec<SortOrder>,
}

impl Pageable {
    pub fn paged(number: u32, size: u32) -> Self {
        Pageable {
            page: Some((number, size)),
            sort: vec![],
        }
    }

    pub fn unpaged() -> Self {
        Self::default()
    }

    pub fn sorted(mut self, property: &str, ascending: bool) -> Self {
        self.sort.push(SortOrder {
            property: property.to_string(),
            ascending,
        });
        self
    }

    /// Limit and offset.
    pub fn limit_offset(&self) -> Option<(u64, u64)> {
        self.page
            .map(|(number, size)| (size as u64, number as u64 * size as u64))
    }
}

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub content: Vec<T>,
    pub pageable: Pageable,
    pub total: u64,
}

impl<T> Page<T> {
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            content: self.content.into_iter().map(f).collect(),
            pageable: self.pageable,
            total: self.total,
        }
    }
}
