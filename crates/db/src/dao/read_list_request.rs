//! Ports `ReadListRequestDao.kt`.
use crate::connection::{Conn, Result};
use crate::sql::{self, col};
use indexmap::IndexMap;
use komga_core::model::{
    ReadListRequestBook, ReadListRequestBookMatchBook, ReadListRequestBookMatchSeries, ReadListRequestBookMatches,
};
use sea_query::{Condition, Expr, ExprTrait, Func, Query};

type Matches = IndexMap<ReadListRequestBookMatchSeries, Vec<ReadListRequestBookMatchBook>>;

/// Finds the books which match the title of the series and the number, ignoring the case and leading zeros.
pub async fn match_book_requests(
    c: &mut Conn,
    requests: Vec<ReadListRequestBook>,
) -> Result<Vec<ReadListRequestBookMatches>> {
    let mut matches: Vec<Matches> = vec![Matches::new(); requests.len()];
    let rows: Vec<(i32, String, String)> = requests
        .iter()
        .enumerate()
        .flat_map(|(i, r)| r.series.iter().map(move |s| (i as i32, s.clone(), r.number.clone())))
        .collect();
    // both databases have the same default names for the columns of a list of values
    let request = |column| col("request", column);
    let without_zeros = |e: Expr| Expr::from(Func::cust("ltrim").arg(e).arg(Expr::val("0")));
    for rows in rows.chunks(5000) {
        let query = Query::select()
            .column(("request", "column1"))
            .column(("series_metadata", "series_id"))
            .column(("series_metadata", "title"))
            .column(("book_metadata", "book_id"))
            .column(("book_metadata", "number"))
            .column(("book_metadata", "title"))
            .column(("book_metadata_aggregation", "release_date"))
            .from_values(rows.iter().cloned(), "request")
            .inner_join(
                "series_metadata",
                request("column2").eq(sql::no_case(col("series_metadata", "title"), c.dialect())),
            )
            .left_join(
                "book_metadata_aggregation",
                col("series_metadata", "series_id").eq(col("book_metadata_aggregation", "series_id")),
            )
            .inner_join("book", col("series_metadata", "series_id").eq(col("book", "series_id")))
            .inner_join(
                "book_metadata",
                Condition::all()
                    .add(col("book", "id").eq(col("book_metadata", "book_id")))
                    .add(
                        without_zeros(col("book_metadata", "number"))
                            .eq(sql::no_case(without_zeros(request("column3")), c.dialect())),
                    ),
            )
            .take();
        for r in c.fetch_all(&query).await? {
            let series = ReadListRequestBookMatchSeries {
                id: r.at(1)?,
                title: r.at(2)?,
                release_date: r.at(6)?,
            };
            let book = ReadListRequestBookMatchBook {
                id: r.at(3)?,
                number: r.at(4)?,
                title: r.at(5)?,
            };
            if let Some(m) = matches.get_mut(r.at::<i32>(0)? as usize) {
                m.entry(series).or_default().push(book);
            }
        }
    }
    let with_matches = requests.into_iter().zip(matches);
    Ok(with_matches
        .map(|(request, m)| ReadListRequestBookMatches {
            request,
            matches: m.into_iter().collect(),
        })
        .collect())
}
