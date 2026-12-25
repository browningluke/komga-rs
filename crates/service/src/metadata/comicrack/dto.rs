//! Files of ComicRack. Ports `comicrack/dto`.
use crate::xml::{FromXml, Node, xml_object};

xml_object! {
    /// `ComicInfo.xml`
    ComicInfo {
        title: String = "Title",
        series: String = "Series",
        number: String = "Number",
        count: i32 = "Count",
        volume: i32 = "Volume",
        alternate_series: String = "AlternateSeries",
        alternate_number: String = "AlternateNumber",
        alternate_count: i32 = "AlternateCount",
        summary: String = "Summary",
        notes: String = "Notes",
        year: i32 = "Year",
        month: i32 = "Month",
        day: i32 = "Day",
        writer: String = "Writer",
        penciller: String = "Penciller",
        inker: String = "Inker",
        colorist: String = "Colorist",
        letterer: String = "Letterer",
        cover_artist: String = "CoverArtist",
        editor: String = "Editor",
        translator: String = "Translator",
        publisher: String = "Publisher",
        imprint: String = "Imprint",
        genre: String = "Genre",
        tags: String = "Tags",
        web: String = "Web",
        page_count: i32 = "PageCount",
        language_iso: String = "LanguageISO",
        format: String = "Format",
        black_and_white: YesNo = "BlackAndWhite",
        manga: Manga = "Manga",
        characters: String = "Characters",
        teams: String = "Teams",
        locations: String = "Locations",
        scan_information: String = "ScanInformation",
        story_arc: String = "StoryArc",
        story_arc_number: String = "StoryArcNumber",
        series_group: String = "SeriesGroup",
        age_rating: AgeRating = "AgeRating",
        gtin: String = "GTIN",
    }
}

xml_object! {
    /// `.cbl` files
    ReadingList { name: String = "Name", books: Vec<Book> = "Books" }
}

xml_object! {
    Book {
        series: String = "Series",
        number: String = "Number",
        volume: i32 = "Volume",
        year: i32 = "Year",
        file_name: String = "FileName",
    }
}

impl FromXml for Book {
    fn from_xml(node: Node) -> Result<Option<Self>, String> {
        match node {
            Node::Element(e) if e.is_plain_text() => Err("a book can't be a text".to_owned()),
            Node::Element(e) => Book::from_element(e).map(Some),
            Node::Attribute(_) => Ok(None),
        }
    }
}

/// Unknown values are the same as no value.
macro_rules! xml_enum {
    ($name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl FromXml for $name {
            fn from_xml(node: Node) -> Result<Option<Self>, String> {
                let text = String::from_xml(node)?.unwrap_or_default();
                Ok(match text.as_str() { $($text => Some($name::$variant),)+ _ => None })
            }
        }
    };
}

xml_enum!(YesNo { Unknown = "Unknown", No = "No", Yes = "Yes" });
xml_enum!(Manga { Unknown = "Unknown", No = "No", Yes = "Yes", YesAndRightToLeft = "YesAndRightToLeft" });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgeRating {
    Unknown,
    AdultsOnly18,
    EarlyChildhood,
    Everyone,
    Everyone10,
    G,
    KidsToAdults,
    M,
    Ma15,
    Mature17,
    Pg,
    R18,
    RatingPending,
    Teen,
    X18,
}

impl AgeRating {
    /// Case and spaces don't matter.
    pub fn from_value(value: &str) -> Option<Self> {
        Some(match value.to_lowercase().replace(' ', "").as_str() {
            "unknown" => Self::Unknown,
            "adultsonly18+" => Self::AdultsOnly18,
            "earlychildhood" => Self::EarlyChildhood,
            "everyone" => Self::Everyone,
            "everyone10+" => Self::Everyone10,
            "g" => Self::G,
            "kidstoadults" => Self::KidsToAdults,
            "m" => Self::M,
            "ma15+" => Self::Ma15,
            "mature17+" => Self::Mature17,
            "pg" => Self::Pg,
            "r18+" => Self::R18,
            "ratingpending" => Self::RatingPending,
            "teen" => Self::Teen,
            "x18+" => Self::X18,
            _ => return None,
        })
    }

    pub fn age_rating(self) -> Option<i32> {
        match self {
            Self::Unknown | Self::RatingPending => None,
            Self::Everyone | Self::G => Some(0),
            Self::EarlyChildhood => Some(3),
            Self::KidsToAdults => Some(6),
            Self::Pg => Some(8),
            Self::Everyone10 => Some(10),
            Self::Teen => Some(13),
            Self::Ma15 => Some(15),
            Self::M | Self::Mature17 => Some(17),
            Self::AdultsOnly18 | Self::R18 | Self::X18 => Some(18),
        }
    }
}

impl FromXml for AgeRating {
    fn from_xml(node: Node) -> Result<Option<Self>, String> {
        Ok(String::from_xml(node)?.and_then(|t| Self::from_value(&t)))
    }
}
