//! Template copies must go through the same provider and schema checks as report edits.

use super::*;
use fid_report::doc::{ReportError, TemplateRef};
use fid_report::tmpl::format::{parse_template, serialise};

const COLUMN_SLOT: &str = r#"{
    "kind":"characteristics","spec":{"untrusted":true,"value":{
        "rule":{"characteristics":"all"},"sort":null,
        "repeat":{"kind":"column","max_columns_per_group":"8","repeat_columns":null}
    }}
}"#;

fn run(doc: &Document, version: u32, slot: &str, providers: SeriesProviders) -> Result<ResolvedReport, GenError> {
    let report = doc.backend.load(&doc.report)?.unwrap().open(&doc.report, &doc.kinds)?;
    let payload = to_canonical_bytes(report.block(&doc.block).unwrap().payload().value()).unwrap();
    let json = r#"{
        "media_type":"application/vnd.fid.report-template+json","schema_version":"1",
        "template_id":"019a9ec0-6400-7000-8000-000000000001","title":{"untrusted":true,"text":"Trend"},
        "locked":false,"clearance":null,"pages":[{"id":"019a9ec0-6401-7000-8000-000000000002","blocks":[{
            "id":"$BLOCK","kind":"chart","kind_version":"$VERSION","repeat_header_rows":"0",
            "continuation_block":null,"slot":$SLOT,"payload":{"untrusted":true,"value":$PAYLOAD}
        }]}]
    }"#
    .replace("$BLOCK", &doc.block.to_string())
    .replace("$VERSION", &version.to_string())
    .replace("$SLOT", slot)
    .replace("$PAYLOAD", std::str::from_utf8(&payload).unwrap());
    let template = parse_template(json.as_bytes()).unwrap();
    let template_ref = TemplateRef {
        id: template.template_id().uuid(),
        version: 1,
        builtin: false,
        digest: Digest::from_bytes(digest_bytes(&serialise(&template).unwrap().into_vec()).0),
    };
    doc.generate_source(GenSource::Template { template: &template, template_ref }, providers, "en")
}

#[test]
fn template_copy_requires_its_provider_and_preserves_the_series() {
    let doc = Document::new();
    let err = run(&doc, 1, "null", SeriesProviders::new()).unwrap_err();
    assert!(matches!(err, GenError::Bind(BindError::SeriesUnavailable { block }) if block.uuid() == doc.block));
    let mut providers = SeriesProviders::new();
    providers.register(ChartType::Trend, Box::new(Provider(SERIES))).unwrap();
    let report = run(&doc, 1, "null", providers).unwrap();
    let block = &report.pages[0].blocks[0];
    assert_eq!(block.id, doc.block);
    assert_eq!(to_canonical_bytes(field(&block.payload, "series")).unwrap(), SERIES);
}

#[test]
fn template_rejects_unknown_chart_versions_and_column_groups_before_provider_lookup() {
    let doc = Document::new();
    let err = run(&doc, 2, "null", SeriesProviders::new()).unwrap_err();
    assert!(matches!(err, GenError::Report(ReportError::UnknownBlockKind(Some(k))) if k.as_str() == CHART_KIND_ID));
    let err = run(&doc, 1, COLUMN_SLOT, SeriesProviders::new()).unwrap_err();
    assert!(matches!(err, GenError::BadParams("chart_slot_requires_copy")));
}
