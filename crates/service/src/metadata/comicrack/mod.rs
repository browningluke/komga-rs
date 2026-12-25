//! Ports `ComicInfoProvider.kt`.
pub mod dto;
pub mod read_list;

use super::not_blank;
use crate::book_analyzer::get_file_content;
use crate::xml;
use chrono::NaiveDate;
use dto::{ComicInfo, Manga};
use komga_core::model::{
    Author, BookMetadataPatch, BookMetadataPatchCapability, BookWithMedia, Library, MetadataPatchTarget, NotableEntity,
    ReadListEntry, ReadingDirection, SeriesMetadataPatch, WebLink,
};
use komga_core::text::{to_float_or_null, to_int_or_null};
use komga_core::{Error, Result, bcp47, isbn, uri};

const COMIC_INFO: &str = "ComicInfo.xml";

pub const CAPABILITIES: &[BookMetadataPatchCapability] = &[
    BookMetadataPatchCapability::Title,
    BookMetadataPatchCapability::Summary,
    BookMetadataPatchCapability::Number,
    BookMetadataPatchCapability::NumberSort,
    BookMetadataPatchCapability::ReleaseDate,
    BookMetadataPatchCapability::Authors,
    BookMetadataPatchCapability::NotableEntities,
    BookMetadataPatchCapability::ReadLists,
    BookMetadataPatchCapability::Links,
];

pub fn should_library_handle_patch(library: &Library, target: MetadataPatchTarget) -> bool {
    match target {
        MetadataPatchTarget::Book => library.import_comicinfo_book,
        MetadataPatchTarget::Series => library.import_comicinfo_series,
        MetadataPatchTarget::ReadList => library.import_comicinfo_readlist,
        MetadataPatchTarget::Collection => library.import_comicinfo_collection,
    }
}

/// Fails if the release date doesn't exist.
pub fn get_book_metadata_from_book(book: &BookWithMedia) -> Result<Option<BookMetadataPatch>> {
    get_comic_info(book).map(book_metadata).transpose()
}

pub fn get_series_metadata_from_book(
    book: &BookWithMedia,
    append_volume_to_title: bool,
) -> Option<SeriesMetadataPatch> {
    get_comic_info(book).map(|comic_info| series_metadata(comic_info, append_volume_to_title))
}

fn get_comic_info(book: &BookWithMedia) -> Option<ComicInfo> {
    if !book.media.files.iter().any(|f| f.file_name == COMIC_INFO) {
        tracing::debug!("Book does not contain any {COMIC_INFO} file: {}", book.book.url);
        return None;
    }
    let content = get_file_content(book, COMIC_INFO, xml::MAX_SIZE as u64).map_err(|e| e.to_string());
    content.and_then(|c| ComicInfo::parse(&c)).unwrap_or_else(|e| {
        tracing::error!(
            "Error while retrieving metadata from {COMIC_INFO} of {}: {e}",
            book.book.url
        );
        None
    })
}

fn book_metadata(comic_info: ComicInfo) -> Result<BookMetadataPatch> {
    let release_date = match comic_info.year {
        Some(year) => Some(date(year, comic_info.month.unwrap_or(1), comic_info.day.unwrap_or(1))?),
        None => None,
    };
    let authors: Vec<_> = [
        (&comic_info.writer, "writer"),
        (&comic_info.penciller, "penciller"),
        (&comic_info.inker, "inker"),
        (&comic_info.colorist, "colorist"),
        (&comic_info.letterer, "letterer"),
        (&comic_info.cover_artist, "cover"),
        (&comic_info.editor, "editor"),
        (&comic_info.translator, "translator"),
    ]
    .into_iter()
    .flat_map(|(names, role)| split(names).map(move |name| Author::new(name, role)))
    .collect();
    let notable_entities: Vec<_> = [
        (&comic_info.locations, "location"),
        (&comic_info.teams, "team"),
        (&comic_info.characters, "character"),
    ]
    .into_iter()
    .flat_map(|(names, kind)| split(names).map(move |name| NotableEntity::new(kind, name)))
    .collect();
    let read_lists = read_lists(&comic_info);
    let links: Vec<_> = comic_info
        .web
        .iter()
        .flat_map(|web| web.split(' '))
        .filter_map(web_link)
        .collect();
    let tags: Vec<_> = split(&comic_info.tags).map(str::to_lowercase).collect();

    Ok(BookMetadataPatch {
        title: not_blank(comic_info.title),
        summary: not_blank(comic_info.summary),
        number_sort: comic_info.number.as_deref().and_then(to_float_or_null),
        number: not_blank(comic_info.number),
        release_date,
        authors: (!authors.is_empty()).then_some(authors),
        notable_entities: (!notable_entities.is_empty()).then_some(notable_entities),
        isbn: comic_info.gtin.as_deref().and_then(isbn::validate),
        links: (!links.is_empty()).then_some(links),
        tags: (!tags.is_empty()).then(|| tags.into_iter().collect()),
        read_lists,
    })
}

fn date(year: i32, month: i32, day: i32) -> Result<NaiveDate> {
    let (m, d) = (u32::try_from(month).ok(), u32::try_from(day).ok());
    let date = m.zip(d).and_then(|(m, d)| NaiveDate::from_ymd_opt(year, m, d));
    date.ok_or_else(|| Error::Internal(format!("Invalid date: {year}-{month}-{day}")))
}

/// Values separated by commas, without the blank ones.
fn split(values: &Option<String>) -> impl Iterator<Item = &str> {
    let values = values.iter().flat_map(|v| v.split(','));
    values.map(str::trim).filter(|v| !v.is_empty())
}

fn read_lists(comic_info: &ComicInfo) -> Vec<ReadListEntry> {
    let mut read_lists = vec![];
    if let Some(name) = not_blank(comic_info.alternate_series.clone()) {
        let number = comic_info.alternate_number.as_deref().and_then(to_int_or_null);
        read_lists.push(ReadListEntry { name, number });
    }
    let arcs = comic_info
        .story_arc
        .iter()
        .flat_map(|arcs| arcs.split(','))
        .map(str::trim);
    let entry = |name: &str, number| ReadListEntry {
        name: name.to_owned(),
        number,
    };
    match &comic_info.story_arc_number {
        // only the arcs which have a number
        Some(numbers) => {
            let numbers = numbers.split(',').map(|n| to_int_or_null(n.trim()));
            let pairs = arcs
                .zip(numbers)
                .filter(|(arc, number)| !arc.is_empty() && number.is_some());
            read_lists.extend(pairs.map(|(arc, number)| entry(arc, number)));
        }
        None => read_lists.extend(arcs.filter(|arc| !arc.is_empty()).map(|arc| entry(arc, None))),
    }
    read_lists
}

fn web_link(url: &str) -> Option<WebLink> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let host = uri::host(url);
    if host.is_none() {
        tracing::error!("Could not parse Web element as valid URI: {url}");
    }
    Some(WebLink {
        label: host?.to_owned(),
        url: url.to_owned(),
    })
}

fn series_metadata(comic_info: ComicInfo, append_volume_to_title: bool) -> SeriesMetadataPatch {
    let title = if append_volume_to_title {
        compute_series_from_series_and_volume(comic_info.series.as_deref(), comic_info.volume)
    } else {
        comic_info.series
    };
    let genres: Vec<_> = split(&comic_info.genre).map(str::to_owned).collect();
    let language = comic_info.language_iso.filter(|l| bcp47::is_valid(l));
    SeriesMetadataPatch {
        title_sort: title.clone(),
        title,
        status: None,
        summary: None,
        reading_direction: match comic_info.manga {
            Some(Manga::No) => Some(ReadingDirection::LeftToRight),
            Some(Manga::YesAndRightToLeft) => Some(ReadingDirection::RightToLeft),
            _ => None,
        },
        publisher: not_blank(comic_info.publisher),
        age_rating: comic_info.age_rating.and_then(|r| r.age_rating()),
        language: language.map(|l| bcp47::normalize(&l)),
        genres: (!genres.is_empty()).then(|| genres.into_iter().collect()),
        total_book_count: comic_info.count,
        collections: split(&comic_info.series_group).map(str::to_owned).collect(),
    }
}

/// The volume is left out when it is 1.
pub fn compute_series_from_series_and_volume(series: Option<&str>, volume: Option<i32>) -> Option<String> {
    let series = series.filter(|s| !s.trim().is_empty())?;
    Some(match volume {
        Some(volume) if volume != 1 => format!("{series} ({volume})"),
        _ => series.to_owned(),
    })
}

#[cfg(test)]
mod tests;
