//! Ports `KoreaderUtils.kt` and `KoreaderProgressConverter.kt`.
use chrono::Local;
use indexmap::IndexSet;
use komga_core::model::{MediaExtensionEpub, MediaProfile, R2Device, R2Location, R2Locator, R2Progression};
use komga_core::text::to_int_or_null;
use komga_core::{Error, Result};
use regex::Regex;
use std::sync::LazyLock;

/// With brackets the index starts at 1, without it is the first one, and in anchors it starts at 0.
static RESOURCE_INDEX: LazyLock<Option<[Regex; 3]>> = LazyLock::new(|| {
    Some([
        Regex::new(r"(?i)DocFragment\[([0-9]+)\]").ok()?,
        Regex::new(r"(?i)DocFragment/").ok()?,
        Regex::new(r"(?i)#_doc_fragment_([0-9]+)_").ok()?,
    ])
});

/// Index of the resource, starting at 0, from the progress sent by KOReader.
pub fn parse_resource_index_from_progress_string(progress: &str) -> Option<i32> {
    let [brackets, no_brackets, anchor] = RESOURCE_INDEX.as_ref()?;
    let index = |regex: &Regex| to_int_or_null(regex.captures(progress)?.get(1)?.as_str());
    if let Some(index) = index(brackets) {
        return Some(index - 1);
    }
    if no_brackets.is_match(progress) {
        return Some(0);
    }
    index(anchor)
}

/// Progress of a document, as sent by KOReader.
#[derive(Clone, Debug, PartialEq)]
pub struct KoreaderProgress<'a> {
    pub progress: &'a str,
    pub percentage: f32,
    pub device: &'a str,
    pub device_id: &'a str,
}

/// `extension` is only needed for EPUB. None if the position can't be found, and an error if it is out of bounds.
pub fn convert_koreader_progress_to_r2(
    koreader: &KoreaderProgress,
    profile: Option<MediaProfile>,
    extension: Option<&MediaExtensionEpub>,
) -> Result<Option<R2Progression>> {
    let progress = koreader.progress;
    let locator = match profile {
        Some(MediaProfile::Divina | MediaProfile::Pdf) => {
            let position = to_int_or_null(progress);
            R2Locator {
                locations: Some(R2Location {
                    position: Some(position.ok_or_else(|| Error::Internal(format!("Invalid page: {progress}")))?),
                    total_progression: Some(koreader.percentage),
                    ..Default::default()
                }),
                ..Default::default()
            }
        }
        Some(MediaProfile::Epub) => {
            let Some(index) = parse_resource_index_from_progress_string(progress) else {
                tracing::error!("Could not get Epub resource index from progress: {progress}");
                return Ok(None);
            };
            let Some(extension) = extension else {
                tracing::error!("Epub extension not found. Book should be re-analyzed.");
                return Ok(None);
            };
            let resources: IndexSet<&str> = extension.positions.iter().map(|p| p.href.as_str()).collect();
            let href = usize::try_from(index).ok().and_then(|i| resources.get_index(i));
            let href = href.ok_or_else(|| Error::Internal(format!("Epub resource does not exist: {index}")))?;
            R2Locator {
                href: (*href).to_owned(),
                // replaced by the real type when it is saved
                media_type: "application/xhtml+xml".to_owned(),
                locations: Some(R2Location {
                    progression: Some(0.0),
                    total_progression: Some(koreader.percentage),
                    ..Default::default()
                }),
                ..Default::default()
            }
        }
        None => {
            tracing::error!("Book has no media profile");
            return Ok(None);
        }
    };
    Ok(Some(R2Progression {
        modified: Local::now().fixed_offset(),
        device: R2Device {
            id: koreader.device_id.to_owned(),
            name: koreader.device.to_owned(),
        },
        locator,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_progress_strings_when_parsing_then_correct_resource_is_returned() {
        for (progress, expected) in [
            ("/body/DocFragment[2]/body/section/p[3]/text().0", Some(1)),
            ("/body/DocFragment/body/section/h2/text().0", Some(0)),
            ("/body/docfragment[10]/body", Some(9)),
            ("#_doc_fragment_44_ c37", Some(44)),
            ("/body/DocFragment[99999999999]/DocFragment/", Some(0)),
            ("/body/body/section/h2/text().0", None),
        ] {
            assert_eq!(
                parse_resource_index_from_progress_string(progress),
                expected,
                "{progress}"
            );
        }
    }

    fn convert(
        progress: &str,
        profile: Option<MediaProfile>,
        extension: Option<&MediaExtensionEpub>,
    ) -> Result<Option<R2Locator>> {
        let progress = KoreaderProgress {
            progress,
            percentage: 0.5,
            device: "name",
            device_id: "id",
        };
        let converted = convert_koreader_progress_to_r2(&progress, profile, extension)?;
        Ok(converted.map(|p| {
            assert_eq!((p.device.id.as_str(), p.device.name.as_str()), ("id", "name"));
            p.locator
        }))
    }

    #[test]
    fn pages() {
        for profile in [MediaProfile::Divina, MediaProfile::Pdf] {
            let location = convert("12", Some(profile), None).unwrap().unwrap().locations.unwrap();
            assert_eq!((location.position, location.total_progression), (Some(12), Some(0.5)));
        }
        assert!(convert("x", Some(MediaProfile::Pdf), None).is_err());
        assert_eq!(convert("1", None, None).unwrap(), None);
    }

    #[test]
    fn epub_resources() {
        let position = |href: &str| R2Locator {
            href: href.to_owned(),
            ..Default::default()
        };
        let extension = MediaExtensionEpub {
            positions: ["a", "a", "b", "c"].map(position).into(),
            ..Default::default()
        };
        let convert = |progress| convert(progress, Some(MediaProfile::Epub), Some(&extension));
        let locator = convert("/body/DocFragment[2]/p").unwrap().unwrap();
        assert_eq!(
            (locator.href.as_str(), locator.media_type.as_str()),
            ("b", "application/xhtml+xml")
        );
        assert_eq!(locator.locations.unwrap().progression, Some(0.0));
        assert_eq!(convert("x").unwrap(), None);
        assert!(convert("#_doc_fragment_3_").is_err());
        assert!(convert("/body/DocFragment[0]").is_err());
        assert_eq!(
            super::tests::convert("DocFragment/", Some(MediaProfile::Epub), None).unwrap(),
            None
        );
    }
}
