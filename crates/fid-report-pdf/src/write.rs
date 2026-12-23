//! Writes laid-out pages as a PDF file. Spec node `RPT.OUTPUT.PDF.WRITE`.
//!
//! The same pages, digest and record give the same bytes: the objects have a fixed order, streams are not
//! compressed here (the rows of a picture are in the file as its PNG has them), and there is no time, host or user in the file. The order is the catalog, the page tree, the
//! information dictionary, five objects for each font in the order of their IDs, one for each picture in the order
//! of their digests, and for each page the page and its content.

use crate::draw::{content, Fonts, Names};
use crate::layout::{Item, Layout};
use crate::picture::Png;
use crate::text::pdf::{escape_literal, fmt_milli, milli_points, Doc, MAX_COORD_UM};
use crate::text::{FontSet, ShapedRun, SubsetBuilder, TextError};
use fid_types::Digest;
use std::collections::BTreeMap;

/// Largest file (256 MiB).
pub const MAX_PDF_BYTES: usize = 256 * 1024 * 1024;

/// The PDF of `layout`. `report` is the digest of the resolved report, which gives the file its ID, and
/// `meta` the canonical JSON of its metadata record, which is the entry `ExportMeta` of the information
/// dictionary. The file does not hold [`Layout::warnings`]: the caller has to pass them on.
pub fn write(layout: &Layout, fonts: &FontSet, report: &Digest, meta: &str) -> Result<Vec<u8>, TextError> {
    write_within(MAX_PDF_BYTES, layout, fonts, report, meta)
}

fn write_within(
    most: usize,
    layout: &Layout,
    fonts: &FontSet,
    report: &Digest,
    meta: &str,
) -> Result<Vec<u8>, TextError> {
    let side = |n: &i64| (1..=MAX_COORD_UM).contains(n);
    if layout.pages.is_empty() || !layout.pages.iter().all(|p| side(&p.width) && side(&p.height)) {
        return Err(TextError::Limit { what: "no pages, or a page size outside 1..=MAX_COORD_UM" });
    }
    let mut builders = BTreeMap::new();
    for run in runs(layout) {
        let builder = match builders.entry(&run.font) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(SubsetBuilder::new(fonts, &run.font)?),
        };
        builder.add_run(run)?;
    }
    let mut subsets = Fonts::new();
    for (i, (font, builder)) in builders.into_iter().enumerate() {
        subsets.insert(font.clone(), (format!("F{}", i + 1), builder.finish()?));
    }

    const FONTS: usize = 4;
    let pictures = pictures(layout);
    let images = FONTS + 5 * subsets.len();
    let pages = images + pictures.len();
    let mut doc = Doc::new();
    doc.obj(b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..layout.pages.len()).map(|i| format!("{} 0 R", pages + 2 * i)).collect();
    doc.obj(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), kids.len()).as_bytes());
    doc.obj(format!("<< /ExportMeta {} /Producer (Metrology Maven) >>", text_string(meta)).as_bytes());
    let checked = |len: usize| match len <= most {
        true => Ok(()),
        false => Err(TextError::Limit { what: "PDF larger than MAX_PDF_BYTES" }),
    };
    for (_, subset) in subsets.values() {
        doc.font(subset)?;
        checked(doc.len())?;
    }
    let of_font = |(i, (name, _)): (usize, &(String, _))| format!("/{name} {} 0 R", FONTS + 5 * i);
    let resources: Vec<String> = subsets.values().enumerate().map(of_font).collect();
    let mut resources = format!("/Font << {} >>", resources.join(" "));
    let mut names = Names::new();
    for (i, (digest, png)) in pictures.into_iter().enumerate() {
        let name = format!("P{}", i + 1);
        let start = if i == 0 { " /XObject <<" } else { "" };
        resources.push_str(&format!("{start} /{name} {} 0 R", images + i));
        names.insert(digest, name);
        // Each row of a PNG says which of its filters it has, which any predictor from 10 on allows.
        let of_png = format!(
            " /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 /BitsPerComponent 8 /Columns {w} >>",
            w = png.width,
            h = png.height
        );
        doc.stream(&of_png, png.rows());
        checked(doc.len())?;
    }
    if !names.is_empty() {
        resources.push_str(" >>");
    }
    for page in &layout.pages {
        let [width, height] = [page.width, page.height].map(|n| fmt_milli(milli_points(n)));
        let contents = doc.next() + 1;
        let object = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << {resources} >> /Contents {contents} 0 R >>"
        );
        doc.obj(object.as_bytes());
        doc.stream("", &content(page, &subsets, &names)?);
        checked(doc.len())?;
    }
    let id: String = report.hex().chars().take(32).collect();
    let file = doc.finish(&format!(" /Info 3 0 R /ID [<{id}> <{id}>]"));
    checked(file.len())?;
    Ok(file)
}

fn runs(layout: &Layout) -> impl Iterator<Item = &ShapedRun> {
    let items = layout.pages.iter().flat_map(|p| &p.boxes).flat_map(|b| &b.items);
    items.flat_map(|item| match item {
        Item::Line { runs, .. } => runs.as_slice(),
        Item::Rule(_) | Item::Tone(_) | Item::Picture { .. } => &[],
    })
}

/// Each picture once, however often the pages show it.
fn pictures(layout: &Layout) -> BTreeMap<Digest, &Png> {
    let items = layout.pages.iter().flat_map(|p| &p.boxes).flat_map(|b| &b.items);
    let placed = items.filter_map(|item| match item {
        Item::Picture { png, .. } => Some((png.digest, &png.png)),
        _ => None,
    });
    placed.collect()
}

/// A text as PDF 32000-1 §7.9.2.2 has it: as it is if it is ASCII, else in UTF-16.
fn text_string(s: &str) -> String {
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return escape_literal(s);
    }
    let units: String = s.encode_utf16().map(|u| format!("{u:04X}")).collect();
    format!("<FEFF{units}>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LaidPage;

    /// A file may have as many bytes as the limit, and no more.
    #[test]
    fn a_file_that_is_too_large_is_refused() -> Result<(), TextError> {
        let layout = Layout { pages: vec![LaidPage { width: 1, height: 1, boxes: vec![] }; 3], warnings: vec![] };
        let (fonts, report) = (FontSet::bundled()?, Digest::from_bytes([7; 32]));
        let file = write(&layout, &fonts, &report, "{}")?;
        assert_eq!(write_within(file.len(), &layout, &fonts, &report, "{}")?, file);
        for less in [1, 300, 500, 700] {
            let e = write_within(file.len() - less, &layout, &fonts, &report, "{}");
            assert_eq!(e, Err(TextError::Limit { what: "PDF larger than MAX_PDF_BYTES" }));
        }
        Ok(())
    }
}
