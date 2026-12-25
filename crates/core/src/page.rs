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
    /// `sorted` is whether the requested sort was applied, `total` is ignored when it does not match the content.
    /// Ports `BuildPage.kt` and the constructor of `PageImpl`.
    pub fn new(content: Vec<T>, pageable: &Pageable, total: u64, sorted: bool) -> Self {
        let (number, size) = pageable.page.unwrap_or((0, total.max(20) as u32));
        let offset = number as u64 * size as u64;
        let is_last = !content.is_empty() && offset + size as u64 > total;
        Page {
            total: if is_last { offset + content.len() as u64 } else { total },
            content,
            pageable: Pageable {
                page: Some((number, size)),
                sort: if sorted { pageable.sort.clone() } else { vec![] },
            },
        }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            content: self.content.into_iter().map(f).collect(),
            pageable: self.pageable,
            total: self.total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_page_impl() {
        let paged = Pageable::paged(1, 2).sorted("name", true);
        let page = Page::new(vec![1], &paged, 10, true);
        assert_eq!((page.total, &page.pageable), (10, &paged));
        assert_eq!(Page::new(vec![1], &paged, 3, false).pageable, Pageable::paged(1, 2));
        // the content wins over the count on the last page
        assert_eq!(Page::new(vec![1, 2], &paged, 3, true).total, 4);
        assert_eq!(Page::<i32>::new(vec![], &paged, 3, true).total, 3);

        assert_eq!(
            Page::new(vec![1], &Pageable::unpaged(), 1, true).pageable,
            Pageable::paged(0, 20)
        );
        assert_eq!(
            Page::new(vec![1; 30], &Pageable::unpaged(), 30, true).pageable,
            Pageable::paged(0, 30)
        );
    }
}
