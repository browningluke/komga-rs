//! Ports `IsbnBarcodeProvider.kt`.
use crate::book_analyzer::get_page_content;
use komga_core::model::{
    BookMetadataPatch, BookMetadataPatchCapability, BookWithMedia, Library, MediaProfile, MediaStatus,
    MetadataPatchTarget,
};
use komga_core::{Result, isbn};
use komga_media::image::{decode_to_luminance, rgb_to_luminance};
use komga_media::mediacontainer::pdf_extractor;
use rxing::common::HybridBinarizer;
use rxing::{BarcodeFormat, BinaryBitmap, DecodeHints, Luma8LuminanceSource, MultiFormatReader, Reader};

const PAGES_LAST: i32 = 3;
const PAGES_FIRST: i32 = 3;

/// Modules, and areas of one colour, in an EAN-13 code with some space on both sides.
const CODE_WIDTH: usize = 95;
const CODE_RUNS: usize = 61;
/// Widths of the areas of each digit.
const DIGITS: [[u32; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];
// from `UPCEANReader`
const MAX_AVG_VARIANCE: f32 = 0.48;
const MAX_INDIVIDUAL_VARIANCE: f32 = 0.7;
const COLUMNS_AT_ONCE: usize = 32;

pub const CAPABILITIES: &[BookMetadataPatchCapability] = &[BookMetadataPatchCapability::Isbn];

pub fn should_library_handle_patch(library: &Library, target: MetadataPatchTarget) -> bool {
    target == MetadataPatchTarget::Book && library.import_barcode_isbn
}

/// Looks for an ISBN on the last pages, then on the first ones.
pub fn get_book_metadata_from_book(book: &BookWithMedia) -> Option<BookMetadataPatch> {
    if book.media.profile() == Some(MediaProfile::Epub) {
        return None;
    }
    let isbn = pages_to_try(book.media.page_count).into_iter().find_map(|page| {
        let isbn = get_page_luminance(book, page).map(find_isbn);
        isbn.unwrap_or_else(|e| {
            tracing::error!("Error while processing page {page} of {}: {e}", book.book.url);
            None
        })
    })?;
    Some(BookMetadataPatch {
        isbn: Some(isbn),
        ..Default::default()
    })
}

fn pages_to_try(count: i32) -> Vec<i32> {
    let mut pages: Vec<i32> = (1.max(count - PAGES_LAST + 1)..=count).rev().collect();
    let first: Vec<_> = (1..=count.min(PAGES_FIRST)).filter(|p| !pages.contains(p)).collect();
    pages.extend(first);
    pages
}

/// The pixels of a page, without making an image file of PDF pages.
fn get_page_luminance(book: &BookWithMedia, page: i32) -> Result<(u32, u32, Vec<u8>)> {
    if book.media.profile() == Some(MediaProfile::Pdf) && book.media.status == MediaStatus::Ready {
        let (width, height, pixels) = pdf_extractor::render_page(&book.book.path(), page)?;
        return Ok((width, height, rgb_to_luminance(&pixels)));
    }
    decode_to_luminance(&get_page_content(book, page)?)
}

/// Reads the same lines as ZXing with `TRY_HARDER`: about 256 rows from the middle outward, then as many columns. The
/// library is only used for the lines which can have a barcode, because it is slow, and most pages have none.
fn find_isbn((width, height, pixels): (u32, u32, Vec<u8>)) -> Option<String> {
    let (width, height) = (width as usize, height as usize);
    let mut scanner = LineScanner::default();
    for y in lines(height) {
        let row = pixels.get(y * width..(y + 1) * width)?;
        if let Some(code) = scanner.read(row) {
            return isbn::validate(&code);
        }
    }
    // the image is rotated: its first row is the last column
    let columns: Vec<usize> = lines(width).map(|x| width - 1 - x).collect();
    for columns in columns.chunks(COLUMNS_AT_ONCE) {
        // rows are read one after the other, which is a lot faster than column by column
        let mut buffer = vec![0; columns.len() * height];
        for (y, row) in pixels.chunks_exact(width).enumerate() {
            for (i, x) in columns.iter().enumerate() {
                buffer[i * height + y] = row[*x];
            }
        }
        for column in buffer.chunks_exact(height) {
            if let Some(code) = scanner.read(column) {
                return isbn::validate(&code);
            }
        }
    }
    None
}

/// Positions of the lines to read, alternating on both sides of the middle until one side is out of the image.
fn lines(count: usize) -> impl Iterator<Item = usize> {
    let step = (count >> 8).max(1);
    let middle = count / 2;
    (0..count).map_while(move |i| {
        let distance = i.div_ceil(2) * step;
        let line = match i % 2 {
            0 => middle.checked_add(distance),
            _ => middle.checked_sub(distance),
        };
        line.filter(|line| *line < count)
    })
}

/// Reads EAN-13 codes in lines of pixels. Keeps its buffers between lines.
#[derive(Default)]
struct LineScanner {
    /// Lengths of areas which are white, black, white, and so on. The first and the last ones are white.
    runs: Vec<u32>,
    is_black: Vec<bool>,
}

impl LineScanner {
    /// The first code found, from left to right and then from right to left.
    fn read(&mut self, line: &[u8]) -> Option<String> {
        if !self.find_runs(line) {
            return None;
        }
        if !starts_like_a_code(&self.runs) {
            self.runs.reverse();
            if !starts_like_a_code(&self.runs) {
                return None;
            }
        }
        let source = Luma8LuminanceSource::new(line.to_vec(), line.len() as u32, 1).ok()?;
        let hints = DecodeHints {
            PossibleFormats: Some([BarcodeFormat::EAN_13].into()),
            ..Default::default()
        };
        let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
        let result = MultiFormatReader::default().decode_with_hints(&mut bitmap, &hints);
        result.ok().map(|r| r.getText().to_owned())
    }

    /// Separates black and white like `GlobalHistogramBinarizer`. False if the line can't have a code.
    fn find_runs(&mut self, line: &[u8]) -> bool {
        if line.len() < CODE_WIDTH {
            return false;
        }
        let Some(threshold) = find_threshold(line) else {
            return false;
        };
        // sharpened: (4 * center - left - right) / 2
        let threshold = 2 * threshold as i16;
        self.is_black.clear();
        self.is_black.extend(
            line.iter()
                .zip(&line[1..])
                .zip(&line[2..])
                .map(|((left, center), right)| {
                    4 * i16::from(*center) - i16::from(*left) - i16::from(*right) < threshold
                }),
        );

        self.runs.clear();
        // the first pixel is always white
        let (mut start, mut was_black) = (0, false);
        for (chunk_index, chunk) in self.is_black.chunks(64).enumerate() {
            let bits = chunk.iter().rev().fold(0, |bits, b| bits << 1 | u64::from(*b));
            // also ends after the last pixel of the line, which is white
            let mut changes = bits ^ (bits << 1 | u64::from(was_black));
            if chunk.len() < 64 {
                changes &= (1 << chunk.len()) - 1;
            }
            while changes != 0 {
                let position = (chunk_index * 64 + 1) as u32 + changes.trailing_zeros();
                self.runs.push(position - start);
                start = position;
                changes &= changes - 1;
            }
            was_black = chunk.last() == Some(&true);
        }
        let len = line.len() as u32;
        if was_black {
            self.runs.push(len - 1 - start);
            start = len - 1;
        }
        self.runs.push(len - start);
        self.runs.len() >= CODE_RUNS
    }
}

/// Between the two most important peaks of the histogram. None without enough contrast.
fn find_threshold(line: &[u8]) -> Option<u32> {
    const BUCKETS: usize = 32;
    let mut histogram = [0u32; BUCKETS];
    // several counters, because consecutive pixels are often in the same bucket
    let mut partial = [[0u32; BUCKETS]; 4];
    let (chunks, rest) = line.as_chunks::<4>();
    for chunk in chunks {
        for (counts, pixel) in partial.iter_mut().zip(chunk) {
            counts[usize::from(pixel >> 3)] += 1;
        }
    }
    rest.iter().for_each(|pixel| partial[0][usize::from(pixel >> 3)] += 1);
    for (i, count) in histogram.iter_mut().enumerate() {
        *count = partial.iter().map(|p| p[i]).sum();
    }

    // the first one in case of a tie
    let highest =
        |score: &dyn Fn(usize) -> u64| (0..BUCKETS).fold(0, |best, i| if score(i) > score(best) { i } else { best });
    let first = highest(&|i| histogram[i].into());
    let second = highest(&|i| u64::from(histogram[i]) * (i.abs_diff(first) as u64).pow(2));
    let (black, white) = (first.min(second), first.max(second));
    if white - black <= BUCKETS / 16 {
        return None;
    }
    // the last one in case of a tie
    let max = i64::from(histogram[first]);
    let score = |i: usize| {
        let (from_black, from_white) = ((i - black) as i64, (white - i) as i64);
        from_black * from_black * from_white * (max - i64::from(histogram[i]))
    };
    let valley = (black + 1..=white).max_by_key(|i| score(*i))?;
    Some((valley as u32) << 3)
}

/// Whether the left half of a code follows the first thing which looks like its start.
fn starts_like_a_code(runs: &[u32]) -> bool {
    let mut position = 1;
    while let Some(guard) = runs.get(position..position + 3) {
        if difference(guard, [1, 1, 1]) >= MAX_AVG_VARIANCE {
            position += 2;
        } else if runs[position - 1] < guard.iter().sum() {
            // there must be some space before
            position += 4;
        } else {
            let digits = runs.get(position + 3..position + 3 + 6 * 4).unwrap_or_default();
            return !digits.is_empty() && digits.as_chunks::<4>().0.iter().all(is_digit);
        }
    }
    false
}

fn is_digit(runs: &[u32; 4]) -> bool {
    // half of them are mirrored on the left side
    DIGITS.iter().any(|[a, b, c, d]| {
        difference(runs, [*a, *b, *c, *d]) < MAX_AVG_VARIANCE || difference(runs, [*d, *c, *b, *a]) < MAX_AVG_VARIANCE
    })
}

/// How far the proportions are from a pattern, computed like `OneDReader.patternMatchVariance`.
fn difference<const N: usize>(runs: &[u32], pattern: [u32; N]) -> f32 {
    let total = runs.iter().sum::<u32>() as f32;
    let modules = pattern.iter().sum::<u32>() as f32;
    if total < modules {
        return f32::INFINITY;
    }
    let module = total / modules;
    let mut sum = 0.0;
    for (run, expected) in runs.iter().zip(pattern) {
        let variance = (*run as f32 - expected as f32 * module).abs();
        if variance > MAX_INDIVIDUAL_VARIANCE * module {
            return f32::INFINITY;
        }
        sum += variance;
    }
    sum / total
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../tests/fixtures/barcode/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    type Image = (u32, u32, Vec<u8>);

    fn find_in_file(data: &[u8]) -> Result<Option<String>> {
        decode_to_luminance(data).map(find_isbn)
    }

    #[test]
    fn given_page_with_barcode_then_isbn_is_returned() {
        assert_eq!(
            find_in_file(&fixture("page_384.jpg")).unwrap().as_deref(),
            Some("9782811632397")
        );
    }

    #[test]
    fn given_page_without_barcode_then_there_is_no_isbn() {
        assert_eq!(find_in_file(&fixture("komga.png")).unwrap(), None);
        assert!(find_in_file(&[]).is_err());
    }

    /// The library alone, on the whole image.
    fn find_with_library((width, height, pixels): Image) -> Option<String> {
        let source = Luma8LuminanceSource::new(pixels, width, height).unwrap();
        let hints = DecodeHints {
            PossibleFormats: Some([BarcodeFormat::EAN_13].into()),
            TryHarder: Some(true),
            ..Default::default()
        };
        let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
        let result = MultiFormatReader::default().decode_with_hints(&mut bitmap, &hints);
        result.ok().and_then(|r| isbn::validate(r.getText()))
    }

    /// Black modules of a code.
    fn encode(code: &str) -> Vec<bool> {
        const MIRRORED: [u8; 10] = [
            0, 0b1011, 0b1101, 0b1110, 0b10011, 0b11001, 0b11100, 0b10101, 0b10110, 0b11010,
        ];
        let digits: Vec<usize> = code.bytes().map(|b| usize::from(b - b'0')).collect();
        let mut runs = vec![1, 1, 1];
        for (i, digit) in digits[1..].iter().enumerate() {
            let mut widths = DIGITS[*digit];
            if i < 6 && MIRRORED[digits[0]] >> (5 - i) & 1 == 1 {
                widths.reverse();
            }
            runs.extend(widths);
            if i == 5 {
                runs.extend([1; 5]);
            }
        }
        runs.extend([1, 1, 1]);
        let areas = runs.into_iter().enumerate();
        areas.flat_map(|(i, len)| vec![i % 2 == 0; len as usize]).collect()
    }

    /// Pages with noise, shapes, and most of the time a code which can be small, turned, blurred, or damaged.
    fn generate_page(random: &mut StdRng) -> Image {
        let (width, height) = (random.random_range(90..700usize), random.random_range(60..700usize));
        let (dark, light) = (random.random_range(0..90), random.random_range(130..=255));
        let noise = [0, 4, 20, 60][random.random_range(0..4)];
        let mut pixels = vec![light; width * height];
        for _ in 0..random.random_range(0..12) {
            let (x, y) = (random.random_range(0..width), random.random_range(0..height));
            let (right, bottom) = (x + random.random_range(1..200), y + random.random_range(1..200));
            let (gray, stripe) = (random.random_range(0..=255), random.random_range(1..12));
            for y in y..bottom.min(height) {
                for x in (x..right.min(width)).filter(|x| x / stripe % 2 == 0) {
                    pixels[y * width + x] = gray;
                }
            }
        }
        if random.random_range(0..5) > 0 {
            let code = ["9782811632397", "9791032305690", "4006381333931", "9782811632398"][random.random_range(0..4)];
            let mut modules = encode(code);
            if random.random_bool(0.3) {
                modules.reverse();
            }
            let is_turned = random.random_bool(0.4);
            let scale = random.random_range(0.9..4.0f32);
            let (x0, y0) = (random.random_range(0..60), random.random_range(0..height.min(width)));
            let len = random.random_range(1..150);
            for across in y0..y0 + len {
                for along in 0..((modules.len() + 24) as f32 * scale) as usize {
                    let module = (along as f32 / scale) as usize;
                    let is_black = module >= 12 && modules.get(module - 12) == Some(&true);
                    let (x, y) = if is_turned {
                        (across, x0 + along)
                    } else {
                        (x0 + along, across)
                    };
                    if x < width && y < height {
                        pixels[y * width + x] = if is_black { dark } else { light };
                    }
                }
            }
        }
        if random.random_bool(0.3) {
            let blurred = pixels
                .windows(3)
                .map(|w| (w.iter().map(|p| u16::from(*p)).sum::<u16>() / 3) as u8);
            pixels = blurred.chain([light, light]).collect();
        }
        for pixel in &mut pixels {
            *pixel = pixel.saturating_add_signed(random.random_range(-noise..=noise) as i8);
        }
        (width as u32, height as u32, pixels)
    }

    #[test]
    fn finds_the_same_as_the_library_alone() {
        let mut random = StdRng::seed_from_u64(13);
        let count = std::env::var("TEST_BARCODE_PAGES").map_or(400, |c| c.parse().unwrap());
        let mut found = 0;
        for i in 0..count {
            let page = generate_page(&mut random);
            let expected = find_with_library(page.clone());
            found += usize::from(expected.is_some());
            assert_eq!(find_isbn(page), expected, "page {i}");
        }
        assert!((count / 10..count * 9 / 10).contains(&found), "{found} codes found");
        for name in ["page_384.jpg", "komga.png"] {
            let page = decode_to_luminance(&fixture(name)).unwrap();
            assert_eq!(find_isbn(page.clone()), find_with_library(page), "{name}");
        }
    }

    #[test]
    fn small_images() {
        for (width, height) in [(1, 1), (2, 2), (94, 1), (95, 1), (1, 200), (2000, 1)] {
            let page = (width, height, vec![7; (width * height) as usize]);
            assert_eq!(find_isbn(page), None);
        }
    }

    #[test]
    fn lines_start_in_the_middle() {
        assert_eq!(lines(5).collect::<Vec<_>>(), [2, 1, 3, 0, 4]);
        assert_eq!(lines(4).collect::<Vec<_>>(), [2, 1, 3, 0]);
        assert_eq!(lines(1024).take(4).collect::<Vec<_>>(), [512, 508, 516, 504]);
        assert_eq!(lines(0).count(), 0);
    }

    #[test]
    fn order_of_pages() {
        assert_eq!(pages_to_try(10), [10, 9, 8, 1, 2, 3]);
        assert_eq!(pages_to_try(4), [4, 3, 2, 1]);
        assert_eq!(pages_to_try(1), [1]);
        assert!(pages_to_try(0).is_empty());
    }
}
