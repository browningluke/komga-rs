//! Entities. Dates are UTC without timezone, except `file_last_modified`, `deleted_date`, `unavailable_date`, and the
//! timestamp of historical events, which are in the timezone of the server, like in the database.
mod book;
mod collection;
mod filter_by;
mod history;
mod library;
mod media;
mod metadata;
mod progress;
mod series;
mod sync;
mod thumbnail;
mod user;

pub use book::*;
pub use collection::*;
pub use filter_by::*;
pub use history::*;
pub use library::*;
pub use media::*;
pub use metadata::*;
pub use progress::*;
pub use series::*;
pub use sync::*;
pub use thumbnail::*;
pub use user::*;

pub fn now() -> chrono::NaiveDateTime {
    chrono::Utc::now().naive_utc()
}

/// The current time in the timezone of the server.
pub fn local_now() -> chrono::NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// Declares an enum stored and serialized with the names used by Komga.
#[macro_export]
macro_rules! named_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
        pub enum $name { $($(#[$vm])* #[serde(rename = $text)] $variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s { $($text => Ok($name::$variant),)+ _ => Err(format!("unknown {}: {s}", stringify!($name))) }
            }
        }
    };
}
