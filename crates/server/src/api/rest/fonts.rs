//! Ports `FontsController.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JSON, negotiate, produces};
use crate::web::response::{Resource, attachment, resource};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use bytes::Bytes;
use indexmap::IndexMap;
use komga_core::text::equals_ignore_case;
use std::fmt::Write;
use std::fs;
use std::path::{Path as FilePath, PathBuf};
use tokio::fs::File;

const CSS: &[&str] = &["text/css"];
/// For `/css`, which is also the name of a file for clients which only accept JSON.
const JSON_OR_CSS: &[&str] = &["application/json", "text/css"];

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/api/v1/fonts/families", get(get_fonts))
        .route("/api/v1/fonts/resource/{fontFamily}/{fontFile}", get(get_font_file));
    let css = Router::new().route("/api/v1/fonts/resource/{fontFamily}/css", get(get_font_family_as_css));
    produces(JSON, routes).merge(produces(JSON_OR_CSS, css))
}

macro_rules! embedded_fonts {
    ($($family:literal: [$($file:literal),+ $(,)?]),+ $(,)?) => {
        &[$(($family, &[$((
            $file,
            include_bytes!(concat!("../../../assets/embeddedFonts/", $family, "/", $file)) as &[u8],
        )),+])),+]
    };
}

type EmbeddedFamily = (&'static str, &'static [(&'static str, &'static [u8])]);

/// Sorted by name, which is the order in the CSS.
const EMBEDDED: &[EmbeddedFamily] = embedded_fonts! {
    "OpenDyslexic": [
        "OpenDyslexic-Bold-Italic.woff",
        "OpenDyslexic-Bold-Italic.woff2",
        "OpenDyslexic-Bold.woff",
        "OpenDyslexic-Bold.woff2",
        "OpenDyslexic-Italic.woff",
        "OpenDyslexic-Italic.woff2",
        "OpenDyslexic-Regular.woff",
        "OpenDyslexic-Regular.woff2",
    ],
};

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Embedded(&'static [u8]),
    File(PathBuf),
}

#[derive(Clone, Debug)]
struct Font {
    name: String,
    content: Content,
}

/// The fonts which exist when the server starts, by family.
#[derive(Debug)]
pub struct Fonts(IndexMap<String, Vec<Font>>);

impl Fonts {
    /// Additional families have one directory each in the data directory. They replace embedded ones.
    pub fn load(data_directory: &FilePath) -> Self {
        let embedded = EMBEDDED.iter().map(|(family, files)| {
            let fonts = files.iter().map(|(name, content)| Font {
                name: name.to_string(),
                content: Content::Embedded(content),
            });
            (family.to_string(), fonts.collect())
        });
        let mut fonts: IndexMap<String, Vec<Font>> = embedded.collect();
        tracing::info!("Fonts embedded: {:?}", fonts.keys());
        let additional = match data_directory.is_dir() {
            true => load_additional(data_directory).unwrap_or_else(|e| {
                tracing::error!("Could not load additional fonts: {e}");
                IndexMap::new()
            }),
            false => IndexMap::new(),
        };
        tracing::info!("Fonts discovered: {:?}", additional.keys());
        fonts.extend(additional);
        Fonts(fonts)
    }
}

fn load_additional(data_directory: &FilePath) -> std::io::Result<IndexMap<String, Vec<Font>>> {
    let mut families = IndexMap::new();
    for directory in fs::read_dir(data_directory)? {
        let directory = directory?;
        if !directory.path().is_dir() {
            continue;
        }
        let mut fonts = vec![];
        for file in fs::read_dir(directory.path())? {
            let file = file?;
            let (path, name) = (file.path(), file.file_name().to_string_lossy().into_owned());
            if path.is_file() && is_supported(&name) && fs::File::open(&path).is_ok() {
                let content = Content::File(path);
                fonts.push(Font { name, content });
            }
        }
        families.insert(directory.file_name().to_string_lossy().into_owned(), fonts);
    }
    Ok(families)
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

fn is_supported(name: &str) -> bool {
    ["woff", "woff2", "ttf", "otf"]
        .iter()
        .any(|supported| equals_ignore_case(supported, extension(name)))
}

async fn get_fonts(State(state): State<AppState>) -> Json<Vec<String>> {
    Json(state.fonts.0.keys().cloned().collect())
}

fn headers(content_type: &str, file_name: &str) -> HeaderMap {
    let content_type = HeaderValue::try_from(content_type).ok();
    [
        (header::CONTENT_TYPE, content_type),
        (header::CONTENT_DISPOSITION, attachment(file_name)),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

async fn get_font_file(
    State(state): State<AppState>,
    Path((font_family, font_file)): Path<(String, String)>,
    request: HeaderMap,
) -> Result<Response, ApiError> {
    let fonts = state.fonts.0.get(&font_family);
    let font = fonts.and_then(|fonts| fonts.iter().find(|f| f.name == font_file));
    let font = font.ok_or(StatusCode::NOT_FOUND)?;
    let content = match &font.content {
        Content::Embedded(bytes) => Resource::Bytes(Bytes::from_static(bytes)),
        Content::File(path) => {
            let file = File::open(path).await.map_err(ApiError::internal)?;
            let length = file.metadata().await.map_err(ApiError::internal)?.len();
            Resource::File(file, length)
        }
    };
    let content_type = format!("font/{}", extension(&font.name).to_lowercase());
    Ok(resource(&request, headers(&content_type, &font_file), content).await)
}

/// Used by the reader of EPUB to change fonts.
async fn get_font_family_as_css(
    State(state): State<AppState>,
    Path(font_family): Path<String>,
    request: HeaderMap,
) -> Result<Response, ApiError> {
    if negotiate(&request, CSS).is_none() {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let fonts = state.fonts.0.get(&font_family).ok_or(StatusCode::NOT_FOUND)?;
    let css = Bytes::from(css(&font_family, fonts));
    let headers = headers("text/css", &format!("{font_family}.css"));
    Ok(resource(&request, headers, Resource::Bytes(css)).await)
}

/// One `@font-face` for each style and weight.
fn css(font_family: &str, fonts: &[Font]) -> String {
    let mut groups: IndexMap<(&str, &str), Vec<String>> = IndexMap::new();
    for font in fonts {
        let file_name = uri_name(&font.name);
        let lowercase = file_name.to_lowercase();
        let style = if lowercase.contains("italic") {
            "italic"
        } else {
            "normal"
        };
        let weight = if lowercase.contains("bold") { "bold" } else { "normal" };
        let extension = extension(&font.name).to_lowercase();
        let format = match extension.as_str() {
            "ttf" => "truetype",
            "otf" => "opentype",
            extension => extension,
        };
        let source = format!("url('{file_name}') format('{format}')");
        groups.entry((style, weight)).or_default().push(source);
    }
    let blocks = groups.into_iter().map(|((style, weight), sources)| {
        let sources = sources.join(",");
        format!(
            "@font-face {{\n    font-family: '{font_family}';\n    src: {sources};\n    font-weight: {weight};\n    \
             font-style: {style};\n}}\n"
        )
    });
    blocks.collect::<Vec<_>>().join("\n")
}

/// The name in the URI of a `FileSystemResource`, which only escapes what `java.net.URI` refuses.
fn uri_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for c in name.chars() {
        let is_legal = match c.is_ascii() {
            true => c.is_ascii_alphanumeric() || "_-!.~'()*;/?:@&=+$,[]".contains(c),
            false => !c.is_whitespace() && !c.is_control(),
        };
        if is_legal {
            escaped.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                _ = write!(escaped, "%{byte:02X}");
            }
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_fonts_are_listed() {
        let root = FilePath::new(env!("CARGO_MANIFEST_DIR")).join("assets/embeddedFonts");
        let mut files = vec![];
        for family in fs::read_dir(root).unwrap() {
            let family = family.unwrap();
            for file in fs::read_dir(family.path()).unwrap() {
                let name = file.unwrap().file_name().into_string().unwrap();
                files.push((family.file_name().into_string().unwrap(), name));
            }
        }
        files.sort();
        let listed = EMBEDDED
            .iter()
            .flat_map(|(family, fonts)| fonts.iter().map(|(name, _)| (family.to_string(), name.to_string())));
        assert_eq!(listed.collect::<Vec<_>>(), files);
    }

    /// The result comes from the original server.
    #[test]
    fn css_of_unusual_names() {
        let fonts = ["x#1?.woff2", "a é.otf", "My Font Bold.TTF"].map(|name| Font {
            name: name.into(),
            content: Content::Embedded(b""),
        });
        let expected = "@font-face {\n    font-family: 'Ünï \"q\" 日';\n    src: url('x%231?.woff2') format('woff2'),\
                        url('a%20é.otf') format('opentype');\n    font-weight: normal;\n    font-style: normal;\n}\n\n\
                        @font-face {\n    font-family: 'Ünï \"q\" 日';\n    src: url('My%20Font%20Bold.TTF') \
                        format('truetype');\n    font-weight: bold;\n    font-style: normal;\n}\n";
        assert_eq!(css("Ünï \"q\" 日", &fonts), expected);
        assert_eq!(css("Empty", &[]), "");
    }
}
