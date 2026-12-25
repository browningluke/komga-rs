//! Ports `ReadListProvider.kt`.
use super::compute_series_from_series_and_volume;
use super::dto::{Book, ReadingList};
use komga_core::model::{ReadListRequest, ReadListRequestBook};
use komga_core::{Error, Result};

/// Reads a list exported by ComicRack.
pub fn import_from_cbl(cbl: &[u8]) -> Result<ReadListRequest> {
    let reading_list = ReadingList::parse(cbl).and_then(|list| list.ok_or_else(|| "document is nil".to_owned()));
    let reading_list = reading_list.map_err(|e| {
        tracing::error!("Error while trying to parse ComicRack ReadingList: {e}");
        error("Error while trying to parse ComicRack ReadingList", "ERR_1015")
    })?;
    to_request(reading_list)
}

fn to_request(reading_list: ReadingList) -> Result<ReadListRequest> {
    let name = super::not_blank(reading_list.name);
    let name = name.ok_or_else(|| error("ReadingList has no Name element", "ERR_1030"))?;
    let books = reading_list.books.unwrap_or_default();
    if books.is_empty() {
        return Err(error("ReadingList does not contain any Book element", "ERR_1029"));
    }
    let books = books.iter().map(to_request_book).collect::<Result<_>>()?;
    Ok(ReadListRequest { name, books })
}

fn to_request_book(book: &Book) -> Result<ReadListRequestBook> {
    let with_volume = compute_series_from_series_and_volume(book.series.as_deref(), book.volume);
    let (Some(with_volume), Some(series), Some(number)) = (with_volume, &book.series, &book.number) else {
        let message = format!("Book is missing series or number: {book:?}");
        return Err(error(&message, "ERR_1031"));
    };
    Ok(ReadListRequestBook {
        series: [with_volume, series.clone()].into(),
        number: number.trim().to_owned(),
    })
}

fn error(message: &str, code: &str) -> Error {
    Error::ComicRackList {
        message: message.to_owned(),
        code: code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(series: Option<&str>, number: Option<&str>, volume: Option<i32>) -> Book {
        Book {
            series: series.map(str::to_owned),
            number: number.map(str::to_owned),
            volume,
            ..Default::default()
        }
    }

    fn import(name: Option<&str>, books: Vec<Book>) -> Result<ReadListRequest> {
        to_request(ReadingList {
            name: name.map(str::to_owned),
            books: Some(books),
        })
    }

    #[test]
    fn given_cbl_list_with_books_when_getting_request_then_it_is_valid() {
        let books = vec![
            book(Some("series 1"), Some(" 4 "), Some(2005)),
            book(Some("series 2"), Some("1"), None),
        ];
        let request = import(Some("my read list"), books).unwrap();
        assert_eq!(request.name, "my read list");
        assert_eq!(request.books.len(), 2);
        assert_eq!(
            request.books[0].series,
            ["series 1 (2005)".to_owned(), "series 1".to_owned()].into()
        );
        assert_eq!(request.books[0].number, "4");
        assert_eq!(request.books[1].series, ["series 2".to_owned()].into());
        assert_eq!(request.books[1].number, "1");
    }

    #[test]
    fn given_invalid_cbl_lists_when_getting_request_then_it_fails() {
        let valid = || book(Some("series"), Some("1"), None);
        for (name, books, code) in [
            (
                Some("a"),
                vec![valid(), book(Some(" "), Some("4"), Some(2005))],
                "ERR_1031",
            ),
            (Some("a"), vec![book(None, Some("1"), None)], "ERR_1031"),
            (Some("a"), vec![book(Some("s"), None, None)], "ERR_1031"),
            (Some("a"), vec![], "ERR_1029"),
            (None, vec![valid()], "ERR_1030"),
            (Some("  "), vec![valid()], "ERR_1030"),
        ] {
            assert_eq!(import(name, books).unwrap_err().code(), code);
        }
        assert_eq!(import_from_cbl(b"<ReadingList><Name>").unwrap_err().code(), "ERR_1015");
    }

    #[test]
    fn files() {
        let cbl = br#"<?xml version="1.0"?>
            <ReadingList xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
              <Name>A list</Name>
              <Books>
                <Book Series="First" Number="1" Volume="2006" Year="2006">
                  <Id>1b21c8c4-e8d7-44f6-992d-97d24ce8123e</Id>
                  <FileName>First #01</FileName>
                </Book>
                <Book Series="Second" Number="HS" />
              </Books>
              <Matchers><ComicBookMatcher xsi:type="ComicBookSeriesMatcher" /></Matchers>
            </ReadingList>"#;
        let list = ReadingList::parse(cbl).unwrap().unwrap();
        let books = list.books.unwrap();
        assert_eq!(list.name.as_deref(), Some("A list"));
        assert_eq!(books.len(), 2);
        assert_eq!((books[0].volume, books[0].year), (Some(2006), Some(2006)));
        assert_eq!(books[0].file_name.as_deref(), Some("First #01"));
        assert_eq!(books[1], book(Some("Second"), Some("HS"), None));

        let smart = ReadingList::parse(b"<ReadingList><Name>n</Name><Books /><Matchers/></ReadingList>");
        assert_eq!(smart.unwrap().unwrap().books, Some(vec![]));
    }
}
