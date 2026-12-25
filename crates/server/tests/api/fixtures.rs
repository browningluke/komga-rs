//! Series, books, and users for the tests of lists. Nothing has a file.
use super::*;
use komga_core::model::*;
use komga_db::dao;
use komga_service::series_lifecycle;

pub const ADMIN: &[UserRole] = &[UserRole::Admin, UserRole::FileDownload];

pub fn admin() -> KomgaUser {
    user(ADMIN)
}

/// Can only see these libraries.
pub fn limited_to(library_ids: &[&str]) -> KomgaUser {
    KomgaUser {
        shared_all_libraries: false,
        shared_libraries_ids: library_ids.iter().map(|id| id.to_string()).collect(),
        ..user(&[])
    }
}

pub fn restricted(age: Option<(i32, AllowExclude)>, allow: &[&str], exclude: &[&str]) -> KomgaUser {
    let age_restriction = age.map(|(age, restriction)| AgeRestriction { age, restriction });
    KomgaUser {
        restrictions: ContentRestrictions::new(age_restriction, allow, exclude),
        ..user(&[])
    }
}

impl Server {
    pub async fn add_library(&self, id: &str, name: &str, root: &str) -> Library {
        let library = Library {
            id: id.to_owned(),
            ..Library::new(name, root)
        };
        let mut c = self.state.db.begin().await.unwrap();
        dao::library::insert(&mut c, &library).await.unwrap();
        c.commit().await.unwrap();
        library
    }

    /// Books are in the order of the names.
    pub async fn add_series(&self, library_id: &str, name: &str, books: &[&str]) -> (Series, Vec<Book>) {
        let date = "2020-01-31T10:00:00".parse().unwrap();
        let series = Series {
            library_id: library_id.to_owned(),
            ..Series::new(name, format!("file:/{name}/"), date)
        };
        let services = &self.state.services;
        let series = series_lifecycle::create_series(services, &series).await.unwrap();
        let to_book = |book: &&str| Book {
            library_id: library_id.to_owned(),
            series_id: series.id.clone(),
            ..Book::new(*book, format!("file:/{name}/{book}.cbz"), date)
        };
        let books: Vec<Book> = books.iter().map(to_book).collect();
        series_lifecycle::add_books(services, &series, books.clone())
            .await
            .unwrap();
        (series, books)
    }

    pub async fn restrict_series(&self, series: &Series, age_rating: Option<i32>, labels: &[&str]) {
        let mut c = self.state.db.begin().await.unwrap();
        let mut metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
        metadata.age_rating = age_rating;
        metadata.sharing_labels = labels.iter().map(|l| l.to_string()).collect();
        dao::series_metadata::update(&mut c, &metadata).await.unwrap();
        c.commit().await.unwrap();
    }

    pub async fn set_release_date(&self, book: &Book, date: &str) {
        let mut c = self.state.db.begin().await.unwrap();
        let mut metadata = dao::book_metadata::find_by_id(&mut c, &book.id).await.unwrap();
        metadata.release_date = Some(date.parse().unwrap());
        dao::book_metadata::update(&mut c, &metadata).await.unwrap();
        c.commit().await.unwrap();
    }

    pub async fn get_as(&self, user: &KomgaUser, path: &str) -> Answer {
        self.send_as(user, Method::GET, path, "").await
    }

    /// Sends a form with one file.
    pub async fn upload_as(&self, user: &KomgaUser, path: &str, file: &[u8]) -> Answer {
        let headers = [("content-type", "multipart/form-data; boundary=b")];
        let mut request = request(Method::POST, path, &headers, "");
        request.extensions_mut().insert(KomgaPrincipal::new(user.clone()));
        let part = "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x\"\r\n\r\n";
        *request.body_mut() = Body::from([part.as_bytes(), file, b"\r\n--b--\r\n"].concat());
        self.send(request).await
    }

    pub async fn tasks(&self) -> Vec<String> {
        let mut c = self.state.services.databases.tasks.read().await.unwrap();
        let tasks = dao::tasks::find_all(&mut c).await.unwrap();
        let mut ids: Vec<String> = tasks
            .iter()
            .map(|t| format!("{} {}", t.priority, t.unique_id()))
            .collect();
        ids.sort();
        ids
    }
}

/// The names of the elements of a page, and whether they are filtered.
pub fn filtered(page: &Value) -> Vec<(String, bool)> {
    let of = |v: &Value| (v["name"].as_str().unwrap().to_owned(), v["filtered"].as_bool().unwrap());
    page["content"].as_array().unwrap().iter().map(of).collect()
}

/// The ids of the elements of a page.
pub fn ids(page: &Value) -> Vec<&str> {
    let content = page["content"].as_array().unwrap();
    content.iter().map(|v| v["id"].as_str().unwrap()).collect()
}

pub fn png() -> Vec<u8> {
    let pgm = [&b"P5 30 40 255\n"[..], &[100; 1200]].concat();
    komga_media::image::converter::convert_image(&pgm, komga_media::image::ImageType::Png).unwrap()
}

impl Server {
    /// Everything in the database can then be searched.
    pub async fn rebuild_index(&self) {
        let services = &self.state.services;
        komga_service::search_index_lifecycle::rebuild_index(services, None)
            .await
            .unwrap();
        services.search_index.commit().unwrap();
    }
}
