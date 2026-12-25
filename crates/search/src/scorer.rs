//! Finds and scores documents. The scores are those of Lucene: BM25 with a separate length for each field.
//!
//! Tantivy can't be used for this part. Its scores count all n-grams in the length of a field, while Lucene counts
//! words, and it doesn't support all the kinds of queries.
use crate::index::{Fields, field_key, lengths_path};
use crate::query_parser::{Occur, Query};
use levenshtein_automata::{Distance, LevenshteinAutomatonBuilder};
use std::collections::{BTreeMap, HashMap};
use std::ops::ControlFlow;
use tantivy::columnar::Column;
use tantivy::postings::Postings;
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, Searcher, SegmentReader, TERMINATED};

const K1: f32 = 1.2;
const B: f32 = 0.75;
/// Fuzzy queries only use the closest terms.
const MAX_EXPANSIONS: usize = 50;

/// Documents sorted by id, with their score.
type Hits = Vec<(DocId, f32)>;

/// The length of a field in a document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldLength {
    pub words: u32,
    /// Includes all n-grams.
    pub tokens: u32,
}

impl FieldLength {
    pub fn encode(self) -> i64 {
        i64::from(self.tokens) << 31 | i64::from(self.words & 0x7FFF_FFFF)
    }

    fn decode(value: i64) -> Self {
        FieldLength {
            words: (value & 0x7FFF_FFFF) as u32,
            tokens: (value >> 31) as u32,
        }
    }
}

/// Lucene stores lengths in a single byte, so long ones are rounded down.
fn round_length(length: u32) -> u32 {
    if length < 40 {
        return length;
    }
    let value = length - 24;
    let shift = 28 - value.leading_zeros();
    ((value >> shift) << shift) + 24
}

struct FieldStatistics {
    /// Documents which have this field.
    documents: u64,
    average_length: f32,
}

struct Weight {
    weight: f32,
    average_length: f32,
}

impl Weight {
    fn score(&self, frequency: f32, length: u32) -> f32 {
        let norm = 1.0 / (K1 * ((1.0 - B) + B * round_length(length) as f32 / self.average_length));
        self.weight - self.weight / (1.0 + frequency * norm)
    }
}

/// Searches one type of documents.
pub struct Scorer<'a> {
    searcher: &'a Searcher,
    fields: Fields,
    statistics: HashMap<String, Option<FieldStatistics>>,
}

/// A set of documents of a segment.
struct DocSetBits {
    bits: Vec<u64>,
}

impl DocSetBits {
    fn insert(&mut self, doc: DocId) {
        self.bits[doc as usize / 64] |= 1 << (doc % 64);
    }

    fn contains(&self, doc: DocId) -> bool {
        self.bits[doc as usize / 64] >> (doc % 64) & 1 == 1
    }

    fn iter(&self) -> impl Iterator<Item = DocId> {
        self.bits.iter().enumerate().flat_map(|(i, word)| {
            (0..64)
                .filter(move |bit| word >> bit & 1 == 1)
                .map(move |bit| i as u32 * 64 + bit)
        })
    }
}

struct Segment<'a> {
    reader: &'a SegmentReader,
    /// The documents which can be found.
    candidates: DocSetBits,
}

impl<'a> Scorer<'a> {
    pub fn new(searcher: &'a Searcher, fields: Fields) -> Self {
        Scorer {
            searcher,
            fields,
            statistics: HashMap::new(),
        }
    }

    /// The best documents of a type, as the segment, the document, and the score.
    pub fn search(
        &mut self,
        query: &Query,
        type_name: &str,
        limit: usize,
    ) -> tantivy::Result<Vec<(usize, DocId, f32)>> {
        let query = self.expand(query)?;
        let Some(type_weight) = self.weight("type", &[type_name], 1.0)? else {
            return Ok(vec![]);
        };
        let mut all = vec![];
        for (ord, reader) in self.searcher.segment_readers().iter().enumerate() {
            let mut candidates = DocSetBits {
                bits: vec![0; (reader.max_doc() as usize).div_ceil(64)],
            };
            for_each_doc(reader, self.fields, &field_key("type", type_name), |doc, _| {
                candidates.insert(doc);
            })?;
            let segment = Segment { reader, candidates };
            let type_score = f64::from(type_weight.score(1.0, 1));
            all.extend(
                self.evaluate(&query, 1.0, &segment)?
                    .into_iter()
                    .map(|(doc, score)| (ord, doc, (f64::from(score) + type_score) as f32)),
            );
        }
        all.sort_by(|a, b| b.2.total_cmp(&a.2));
        all.truncate(limit);
        Ok(all)
    }

    /// Replaces fuzzy queries, which need the terms of all segments.
    fn expand(&self, query: &Query) -> tantivy::Result<Expanded> {
        Ok(match query {
            Query::Boolean(clauses) => Expanded::Boolean(
                clauses
                    .iter()
                    .map(|(occur, q)| Ok((*occur, self.expand(q)?)))
                    .collect::<tantivy::Result<_>>()?,
            ),
            Query::Boost(q, boost) => Expanded::Boost(Box::new(self.expand(q)?), *boost),
            Query::MatchAll => Expanded::MatchAll,
            Query::Term { field, text } => Expanded::Phrase {
                field: field.clone(),
                terms: vec![text.clone()],
                slop: 0,
            },
            Query::Phrase { field, terms, slop } => Expanded::Phrase {
                field: field.clone(),
                terms: terms.clone(),
                slop: *slop,
            },
            Query::Fuzzy { field, text, max_edits } => self.expand_fuzzy(field, text, *max_edits)?,
            Query::Prefix { field, text } => Expanded::Terms {
                field: field.clone(),
                filter: Filter::Prefix(text.clone()),
            },
            Query::Wildcard { field, pattern } => Expanded::Terms {
                field: field.clone(),
                filter: Filter::Wildcard(Glob::parse(pattern)),
            },
            Query::Regexp { field, pattern, .. } => Expanded::Terms {
                field: field.clone(),
                // it was valid when parsing the query
                filter: Filter::Regexp(crate::regexp::RegExp::parse(pattern)),
            },
            Query::Range {
                field,
                from,
                to,
                include_from,
                include_to,
            } => Expanded::Terms {
                field: field.clone(),
                filter: Filter::Range {
                    from: from.clone(),
                    to: to.clone(),
                    include_from: *include_from,
                    include_to: *include_to,
                },
            },
        })
    }

    /// The terms are scored as if they were all as frequent as the most frequent one.
    fn expand_fuzzy(&self, field: &str, text: &str, max_edits: u8) -> tantivy::Result<Expanded> {
        let automaton = LevenshteinAutomatonBuilder::new(max_edits, true).build_dfa(text);
        let length = text.chars().count();
        // the similarity and the number of documents
        let mut found: BTreeMap<String, (f32, u64)> = BTreeMap::new();
        for reader in self.searcher.segment_readers() {
            for_each_term(reader, self.fields, field, "", |term, info| {
                if let Distance::Exact(edits) = automaton.eval(term) {
                    let similarity = if edits == 0 {
                        1.0
                    } else {
                        1.0 - f32::from(edits) / length.min(term.chars().count()) as f32
                    };
                    let entry = found.entry(term.to_string()).or_insert((similarity, 0));
                    entry.1 += u64::from(info.doc_freq);
                }
                ControlFlow::Continue(())
            })?;
        }
        let mut terms: Vec<(String, (f32, u64))> = found.into_iter().collect();
        terms.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
        terms.truncate(MAX_EXPANSIONS);
        let documents = terms.iter().map(|(_, (_, documents))| *documents).max().unwrap_or(0);
        Ok(Expanded::Boolean(
            terms
                .into_iter()
                .map(|(term, (similarity, _))| {
                    let query = Expanded::BlendedTerm {
                        field: field.to_string(),
                        term,
                        documents,
                    };
                    (Occur::Should, Expanded::Boost(Box::new(query), similarity.max(0.0)))
                })
                .collect(),
        ))
    }

    fn field_statistics(&mut self, field: &str) -> tantivy::Result<Option<&FieldStatistics>> {
        if !self.statistics.contains_key(field) {
            let (mut documents, mut tokens) = (0u64, 0u64);
            for reader in self.searcher.segment_readers() {
                if let Some(lengths) = lengths(reader, field)? {
                    for value in lengths.values.iter() {
                        documents += 1;
                        tokens += u64::from(FieldLength::decode(value).tokens);
                    }
                }
            }
            let statistics = (documents > 0).then(|| FieldStatistics {
                documents,
                average_length: (tokens as f64 / documents as f64) as f32,
            });
            self.statistics.insert(field.to_string(), statistics);
        }
        Ok(self.statistics.get(field).and_then(Option::as_ref))
    }

    /// `None` if there are no documents with this field.
    fn weight(&mut self, field: &str, terms: &[&str], boost: f32) -> tantivy::Result<Option<Weight>> {
        let mut frequencies = vec![];
        for term in terms {
            let key = field_key(field, term);
            let mut documents = 0;
            for reader in self.searcher.segment_readers() {
                let index = reader.inverted_index(self.fields.terms)?;
                documents += index.terms().get(&key)?.map_or(0, |info| u64::from(info.doc_freq));
            }
            frequencies.push(documents);
        }
        self.weight_for(field, &frequencies, boost)
    }

    fn weight_for(&mut self, field: &str, frequencies: &[u64], boost: f32) -> tantivy::Result<Option<Weight>> {
        let Some(statistics) = self.field_statistics(field)? else {
            return Ok(None);
        };
        let idf: f64 = frequencies
            .iter()
            .map(|n| {
                let (count, n) = (statistics.documents as f64, *n as f64);
                f64::from((1.0 + (count - n + 0.5) / (n + 0.5)).ln() as f32)
            })
            .sum();
        Ok(Some(Weight {
            weight: boost * idf as f32,
            average_length: statistics.average_length,
        }))
    }

    fn evaluate(&mut self, query: &Expanded, boost: f32, segment: &Segment) -> tantivy::Result<Hits> {
        match query {
            Expanded::MatchAll => Ok(segment.candidates.iter().map(|doc| (doc, boost)).collect()),
            Expanded::Boost(query, factor) => self.evaluate(query, boost * factor, segment),
            Expanded::Boolean(clauses) => self.evaluate_boolean(clauses, boost, segment),
            Expanded::BlendedTerm { field, term, documents } => match self.weight_for(field, &[*documents], boost)? {
                Some(weight) => term_hits(segment, self.fields, field, term, &weight),
                None => Ok(vec![]),
            },
            Expanded::Phrase { field, terms, slop } => {
                let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
                match (self.weight(field, &refs, boost)?, refs.as_slice()) {
                    (None, _) => Ok(vec![]),
                    (Some(weight), [term]) => term_hits(segment, self.fields, field, term, &weight),
                    (Some(weight), terms) => phrase_hits(segment, self.fields, field, terms, *slop, &weight),
                }
            }
            Expanded::Terms { field, filter } => {
                let mut docs = DocSetBits {
                    bits: vec![0; segment.candidates.bits.len()],
                };
                let index = segment.reader.inverted_index(self.fields.terms)?;
                let mut error = None;
                for_each_term(segment.reader, self.fields, field, &filter.prefix(), |term, info| {
                    if filter.is_after(term) {
                        return ControlFlow::Break(());
                    }
                    if filter.matches(term) {
                        match index.read_postings_from_terminfo(info, IndexRecordOption::Basic) {
                            Ok(mut postings) => {
                                while postings.doc() != TERMINATED {
                                    if segment.candidates.contains(postings.doc()) {
                                        docs.insert(postings.doc());
                                    }
                                    postings.advance();
                                }
                            }
                            Err(e) => {
                                error = Some(e);
                                return ControlFlow::Break(());
                            }
                        }
                    }
                    ControlFlow::Continue(())
                })?;
                match error {
                    Some(e) => Err(e.into()),
                    None => Ok(docs.iter().map(|doc| (doc, boost)).collect()),
                }
            }
        }
    }

    fn evaluate_boolean(
        &mut self,
        clauses: &[(Occur, Expanded)],
        boost: f32,
        segment: &Segment,
    ) -> tantivy::Result<Hits> {
        let mut required: Option<Vec<(DocId, f64)>> = None;
        let mut optional: BTreeMap<DocId, f64> = BTreeMap::new();
        let mut has_optional = false;
        // required clauses are first, because they can make the others useless
        for (_, query) in clauses.iter().filter(|(occur, _)| *occur == Occur::Must) {
            let hits = self.evaluate(query, boost, segment)?;
            required = Some(match required {
                None => hits.into_iter().map(|(doc, score)| (doc, f64::from(score))).collect(),
                Some(previous) => {
                    let mut hits = hits.into_iter().peekable();
                    previous
                        .into_iter()
                        .filter_map(|(doc, sum)| {
                            while hits.next_if(|(other, _)| *other < doc).is_some() {}
                            hits.next_if(|(other, _)| *other == doc)
                                .map(|(_, score)| (doc, sum + f64::from(score)))
                        })
                        .collect()
                }
            });
            if required.as_ref().is_some_and(Vec::is_empty) {
                return Ok(vec![]);
            }
        }
        for (_, query) in clauses.iter().filter(|(occur, _)| *occur == Occur::Should) {
            has_optional = true;
            for (doc, score) in self.evaluate(query, boost, segment)? {
                *optional.entry(doc).or_default() += f64::from(score);
            }
        }
        let mut hits: Hits = match required {
            Some(required) => required
                .into_iter()
                .map(|(doc, score)| (doc, score as f32 + optional.get(&doc).map_or(0.0, |s| *s as f32)))
                .collect(),
            None if has_optional => optional.into_iter().map(|(doc, score)| (doc, score as f32)).collect(),
            None => vec![],
        };
        for (_, query) in clauses.iter().filter(|(occur, _)| *occur == Occur::MustNot) {
            if hits.is_empty() {
                break;
            }
            let excluded = self.evaluate(query, boost, segment)?;
            hits.retain(|(doc, _)| excluded.binary_search_by_key(doc, |(d, _)| *d).is_err());
        }
        Ok(hits)
    }
}

/// A query where terms are known.
enum Expanded {
    MatchAll,
    /// Or a single term.
    Phrase {
        field: String,
        terms: Vec<String>,
        slop: u32,
    },
    BlendedTerm {
        field: String,
        term: String,
        documents: u64,
    },
    /// All terms which match a filter, with a constant score.
    Terms {
        field: String,
        filter: Filter,
    },
    Boolean(Vec<(Occur, Expanded)>),
    Boost(Box<Expanded>, f32),
}

enum Filter {
    Prefix(String),
    Wildcard(Glob),
    Regexp(Option<crate::regexp::RegExp>),
    Range {
        from: Option<String>,
        to: Option<String>,
        include_from: bool,
        include_to: bool,
    },
}

impl Filter {
    /// All matching terms start with this.
    fn prefix(&self) -> String {
        match self {
            Filter::Prefix(prefix) => prefix.clone(),
            Filter::Wildcard(glob) => glob.prefix(),
            _ => String::new(),
        }
    }

    fn matches(&self, term: &str) -> bool {
        match self {
            Filter::Prefix(prefix) => term.starts_with(prefix),
            Filter::Wildcard(glob) => glob.matches(term),
            Filter::Regexp(regexp) => regexp.as_ref().is_some_and(|r| r.matches(term)),
            Filter::Range { from, include_from, .. } => {
                from.as_deref()
                    .is_none_or(|from| term > from || *include_from && term == from)
                    && !self.is_after(term)
            }
        }
    }

    /// Terms are sorted, so nothing matches after this one.
    fn is_after(&self, term: &str) -> bool {
        match self {
            Filter::Range {
                to: Some(to),
                include_to,
                ..
            } => term > to.as_str() || !include_to && term == to,
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq)]
enum GlobPart {
    Char(char),
    AnyChar,
    Any,
}

struct Glob(Vec<GlobPart>);

impl Glob {
    fn parse(pattern: &str) -> Self {
        let mut parts = vec![];
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            parts.push(match c {
                '*' => GlobPart::Any,
                '?' => GlobPart::AnyChar,
                '\\' => GlobPart::Char(chars.next().unwrap_or('\\')),
                c => GlobPart::Char(c),
            });
        }
        Glob(parts)
    }

    fn prefix(&self) -> String {
        self.0
            .iter()
            .map_while(|part| if let GlobPart::Char(c) = part { Some(*c) } else { None })
            .collect()
    }

    fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.chars().collect();
        let (mut i, mut part) = (0, 0);
        // where to continue when the characters after the last `*` don't match
        let mut retry: Option<(usize, usize)> = None;
        while i < text.len() {
            match self.0.get(part) {
                Some(GlobPart::Any) => {
                    retry = Some((part + 1, i));
                    part += 1;
                    continue;
                }
                Some(GlobPart::AnyChar) => {
                    i += 1;
                    part += 1;
                    continue;
                }
                Some(GlobPart::Char(c)) if *c == text[i] => {
                    i += 1;
                    part += 1;
                    continue;
                }
                _ => {}
            }
            let Some((after, start)) = retry else { return false };
            part = after;
            i = start + 1;
            retry = Some((after, i));
        }
        self.0[part..].iter().all(|p| *p == GlobPart::Any)
    }
}

fn lengths(reader: &SegmentReader, field: &str) -> tantivy::Result<Option<Column<i64>>> {
    reader.fast_fields().column_opt::<i64>(&lengths_path(field))
}

/// Calls `f` for each document which is not deleted, with the frequency of the term.
fn for_each_doc(
    reader: &SegmentReader,
    fields: Fields,
    key: &str,
    mut f: impl FnMut(DocId, u32),
) -> tantivy::Result<()> {
    let index = reader.inverted_index(fields.terms)?;
    let Some(info) = index.terms().get(key)? else {
        return Ok(());
    };
    let mut postings = index.read_postings_from_terminfo(&info, IndexRecordOption::WithFreqs)?;
    while postings.doc() != TERMINATED {
        if reader.alive_bitset().is_none_or(|alive| alive.is_alive(postings.doc())) {
            f(postings.doc(), postings.term_freq());
        }
        postings.advance();
    }
    Ok(())
}

/// Calls `f` for each term of a field which starts with `prefix`, sorted.
fn for_each_term(
    reader: &SegmentReader,
    fields: Fields,
    field: &str,
    prefix: &str,
    mut f: impl FnMut(&str, &tantivy::postings::TermInfo) -> ControlFlow<()>,
) -> tantivy::Result<()> {
    let index = reader.inverted_index(fields.terms)?;
    let start = field_key(field, prefix);
    let field_length = field_key(field, "").len();
    let mut terms = index.terms().range().ge(&start).into_stream()?;
    while let Some((key, info)) = terms.next() {
        if !key.starts_with(start.as_bytes()) {
            break;
        }
        // always valid, because only text is added
        let Ok(term) = std::str::from_utf8(&key[field_length..]) else {
            continue;
        };
        if f(term, info).is_break() {
            break;
        }
    }
    Ok(())
}

fn term_hits(segment: &Segment, fields: Fields, field: &str, term: &str, weight: &Weight) -> tantivy::Result<Hits> {
    let Some(lengths) = lengths(segment.reader, field)? else {
        return Ok(vec![]);
    };
    let mut hits = vec![];
    for_each_doc(segment.reader, fields, &field_key(field, term), |doc, frequency| {
        if segment.candidates.contains(doc) {
            let length = lengths.first(doc).map_or(1, |l| FieldLength::decode(l).words);
            hits.push((doc, weight.score(frequency as f32, length)));
        }
    })?;
    Ok(hits)
}

fn phrase_hits(
    segment: &Segment,
    fields: Fields,
    field: &str,
    terms: &[&str],
    slop: u32,
    weight: &Weight,
) -> tantivy::Result<Hits> {
    let Some(lengths) = lengths(segment.reader, field)? else {
        return Ok(vec![]);
    };
    let index = segment.reader.inverted_index(fields.terms)?;
    let mut postings = vec![];
    for term in terms {
        let Some(info) = index.terms().get(field_key(field, term))? else {
            return Ok(vec![]);
        };
        postings.push(index.read_postings_from_terminfo(&info, IndexRecordOption::WithFreqsAndPositions)?);
    }
    let mut hits = vec![];
    let mut positions = vec![vec![]; terms.len()];
    let mut doc = 0;
    'docs: loop {
        // moves all terms to the same document
        for p in &mut postings {
            let found = if p.doc() < doc { p.seek(doc) } else { p.doc() };
            if found == TERMINATED {
                break 'docs;
            }
            if found > doc {
                doc = found;
                continue 'docs;
            }
        }
        if segment.candidates.contains(doc) {
            for (p, positions) in postings.iter_mut().zip(&mut positions) {
                p.positions(positions);
            }
            let frequency = if slop == 0 {
                exact_frequency(&positions)
            } else {
                sloppy_frequency(terms, &positions, slop)
            };
            if frequency > 0.0 {
                let length = lengths.first(doc).map_or(1, |l| FieldLength::decode(l).words);
                hits.push((doc, weight.score(frequency, length)));
            }
        }
        doc += 1;
    }
    Ok(hits)
}

/// How many times the terms follow each other.
fn exact_frequency(positions: &[Vec<u32>]) -> f32 {
    positions[0]
        .iter()
        .filter(|start| {
            positions
                .iter()
                .enumerate()
                .all(|(i, list)| list.binary_search(&(*start + i as u32)).is_ok())
        })
        .count() as f32
}

/// Matches where terms are moved by `slop` positions at most in total. The closest ones count more.
fn sloppy_frequency(terms: &[&str], positions: &[Vec<u32>], slop: u32) -> f32 {
    // where the phrase would start according to each term
    let start = |term: usize, index: usize| positions[term].get(index).map(|p| i64::from(*p) - term as i64);
    let mut current = vec![0; terms.len()];
    // the same word can't be used twice, so repeated terms start at different ones
    for term in 1..terms.len() {
        current[term] = terms[..term].iter().filter(|t| **t == terms[term]).count();
        if current[term] >= positions[term].len() {
            return 0.0;
        }
    }
    let Some(mut end) = (0..terms.len()).filter_map(|t| start(t, current[t])).max() else {
        return 0.0;
    };
    let mut frequency = 0.0;
    loop {
        // moves the first term forward, until it is no longer the first one
        let order = |t: usize| (start(t, current[t]).unwrap_or(i64::MAX), t);
        let Some(first) = (0..terms.len()).min_by_key(|t| order(*t)) else {
            return frequency;
        };
        let next = (0..terms.len())
            .filter(|t| *t != first)
            .map(|t| order(t).0)
            .min()
            .unwrap_or(i64::MAX);
        let mut length = end - order(first).0;
        let mut moving = first;
        let finished = loop {
            current[moving] += 1;
            // skips words which are already used by the same term
            while let Some(position) = positions[moving].get(current[moving]) {
                let used = (0..terms.len()).find(|t| {
                    *t != moving && terms[*t] == terms[moving] && positions[*t].get(current[*t]) == Some(position)
                });
                let Some(other) = used else { break };
                // the last one of the phrase moves
                moving = moving.max(other);
                current[moving] += 1;
            }
            let Some(position) = start(moving, current[moving]) else {
                break true;
            };
            end = end.max(position);
            if position > next || moving != first {
                break false;
            }
            length = length.min(end - position);
        };
        if length <= i64::from(slop) {
            frequency += 1.0 / (1.0 + length as f32);
        }
        if finished {
            return frequency;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        for (pattern, yes, no) in [
            ("a*", "abc", "ba"),
            ("a*c", "abcbc", "abcb"),
            ("a?c", "a漢c", "ac"),
            ("a**?", "ab", "a"),
            (r"a\*b*", "a*bc", "axb"),
            ("a*b*c", "a1b2b3c", "a1c2b"),
        ] {
            let glob = Glob::parse(pattern);
            assert!(glob.matches(yes), "{pattern} {yes}");
            assert!(!glob.matches(no), "{pattern} {no}");
        }
        assert_eq!(Glob::parse(r"a\*b*c").prefix(), "a*b");
    }

    #[test]
    fn length_rounding() {
        // values of SmallFloat.byte4ToInt(SmallFloat.intToByte4(n))
        for (length, expected) in [
            (0, 0),
            (39, 39),
            (40, 40),
            (41, 40),
            (42, 42),
            (55, 54),
            (56, 56),
            (59, 56),
            (100, 96),
        ] {
            assert_eq!(round_length(length), expected, "{length}");
        }
    }

    #[test]
    fn encoded_lengths() {
        let length = FieldLength { words: 12, tokens: 345 };
        assert_eq!(FieldLength::decode(length.encode()), length);
    }
}
