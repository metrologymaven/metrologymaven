fn promote(preview: fid_scan_preview::PreviewField) {
    let _: fid_report::fmt::ValueRecord<'static> = preview.into();
}

fn main() {}
