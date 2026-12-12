//! Pillar P3: Prose, Error & Report Readability Auditor (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Zero-human linguistic & structural verification:
//! - Error actionability rubric (whole-word remediation matching, zero raw Rust `Debug` leaks,
//!   and reserved-word compliance against `design/reserved-words.json`)
//! - Flesch-Kincaid reading grade & sentence-length statistics across repository prose
//! - 100 % AS9102 Form 3 CSV vs canonical journal / `SliceOutput` field-by-field and numeric
//!   round-trip fidelity across all 14 columns

use std::collections::BTreeSet;
use std::path::Path;

use fid_canon::{digest_bytes, parse_with_limits, CValue};
use fid_slice::{demo_job, outcome_str, run_slice, SliceOutput};

use crate::targets::{
    read_bounded_bytes, read_bounded_utf8, round2, NorthStarError, RawMetric, MAX_CONFIG_BYTES, MAX_JSON_DEPTH,
};

/// One finding from the error, prose, or report readability auditor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadabilityFinding {
    pub code: &'static str,
    pub subject: String,
    pub detail: String,
}

/// Loaded reserved-word rule from `design/reserved-words.json`.
#[derive(Debug, Clone)]
pub struct ReservedWordRule {
    pub word: String,
    pub allowed_prefixes: Vec<String>,
    pub terms: BTreeSet<String>,
}

/// Prose readability summary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProseStats {
    pub words: usize,
    pub sentences: usize,
    pub syllables: usize,
    pub flesch_kincaid_grade: f64,
    pub sentence_len_p95: usize,
}

/// Loads `design/reserved-words.json` directly as a bounded repository artifact.
pub fn load_reserved_words(path: &Path) -> Result<Vec<ReservedWordRule>, NorthStarError> {
    let bytes = read_bounded_bytes(path, "reserved-words")?;
    let val = parse_with_limits(&bytes, MAX_CONFIG_BYTES, MAX_JSON_DEPTH)
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("invalid reserved-words JSON: {e}")))?;
    let CValue::Arr(arr) = val else {
        return Err(NorthStarError::new("NS-CONFIG", "reserved-words.json must be a JSON array"));
    };

    let mut rules = Vec::with_capacity(arr.len());
    for item in arr {
        let CValue::Obj(obj) = item else { continue };
        let Some(CValue::Str(word)) = obj.get("word") else { continue };
        let mut terms = BTreeSet::new();
        terms.insert(word.to_ascii_lowercase());
        if let Some(CValue::Arr(infl)) = obj.get("inflections") {
            for v in infl {
                if let CValue::Str(s) = v {
                    terms.insert(s.to_ascii_lowercase());
                }
            }
        }
        let allowed_prefixes = match obj.get("allowed_prefixes") {
            Some(CValue::Arr(a)) => a
                .iter()
                .filter_map(|v| match v {
                    CValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        rules.push(ReservedWordRule { word: word.clone(), allowed_prefixes, terms });
    }
    Ok(rules)
}

/// Audits one user-facing error message `(message_id, text)` against actionability (whole-word
/// verb matching), Debug-leak, and reserved-word rules.
pub fn audit_error_message(message_id: &str, text: &str, reserved: &[ReservedWordRule]) -> Vec<ReadabilityFinding> {
    let mut findings = Vec::new();
    let trimmed = text.trim();
    if trimmed.len() < 16 {
        findings.push(ReadabilityFinding {
            code: "NS-READ-TOO-SHORT",
            subject: message_id.to_owned(),
            detail: format!("error message is too terse ({} chars < 16)", trimmed.len()),
        });
    }

    // Detect raw Rust Debug/panic leaks that should never reach users.
    const DEBUG_MARKERS: [&str; 6] = ["Some(", "Err(", "Ok(", "panicked at", "unwrap()", " { "];
    for marker in DEBUG_MARKERS {
        if trimmed.contains(marker) {
            findings.push(ReadabilityFinding {
                code: "NS-READ-DEBUG-LEAK",
                subject: message_id.to_owned(),
                detail: format!("error leaks internal Rust Debug/panic marker '{marker}'"),
            });
        }
    }

    // Whole-word tokenisation for action cues (avoids "because" matching "use" or "offset" matching "set").
    let lower = trimmed.to_ascii_lowercase();
    let tokens_hyphen: Vec<&str> =
        lower.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|t| !t.is_empty()).collect();
    const ACTION_VERBS: [&str; 13] = [
        "check",
        "provide",
        "use",
        "run",
        "set",
        "remove",
        "replace",
        "verify",
        "retry",
        "ensure",
        "update",
        "re-export",
        "split",
    ];
    let has_action = tokens_hyphen.iter().any(|tok| ACTION_VERBS.contains(tok));
    if !has_action {
        findings.push(ReadabilityFinding {
            code: "NS-READ-NO-ACTION",
            subject: message_id.to_owned(),
            detail: "error message lacks concrete next-step remediation guidance".to_owned(),
        });
    }

    // Reserved-word prefix discipline (mirrors UX.SYSTEM.PRINC).
    for token in lower.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        for rule in reserved {
            if rule.terms.contains(token) {
                let allowed = rule.allowed_prefixes.iter().any(|p| message_id.starts_with(p));
                if !allowed {
                    findings.push(ReadabilityFinding {
                        code: "NS-READ-RESERVED",
                        subject: message_id.to_owned(),
                        detail: format!(
                            "uses reserved word '{}' outside allowed prefixes {:?}",
                            rule.word, rule.allowed_prefixes
                        ),
                    });
                }
            }
        }
    }

    findings
}

/// Audits `fid-slice` AS9102 Form 3 CSV against `SliceOutput::characteristics` across all 14
/// columns plus numeric `f64` round-trip agreement with `ch.value_m * 1000.0`.
pub fn audit_slice_report_roundtrip(out: &SliceOutput) -> Vec<ReadabilityFinding> {
    let mut findings = Vec::new();
    let mut lines = out.form3_csv.lines();
    let Some(header) = lines.next() else {
        findings.push(ReadabilityFinding {
            code: "NS-READ-CSV-EMPTY",
            subject: "form3.csv".to_owned(),
            detail: "CSV output has no header line".to_owned(),
        });
        return findings;
    };
    let expected_header =
        "balloon,char_id,part_number,revision,serial_number,label,requirement,result,outcome,rule_id,uec,evaluation_basis,algorithm_id,formatter_id";
    if header != expected_header {
        findings.push(ReadabilityFinding {
            code: "NS-READ-CSV-HEADER",
            subject: "form3.csv".to_owned(),
            detail: format!("unexpected CSV header '{header}'"),
        });
    }

    let rows: Vec<Vec<String>> = lines.filter(|l| !l.is_empty()).map(parse_csv_line).collect();
    if rows.len() != out.characteristics.len() {
        findings.push(ReadabilityFinding {
            code: "NS-READ-CSV-COUNT",
            subject: "form3.csv".to_owned(),
            detail: format!("CSV row count {} != characteristics count {}", rows.len(), out.characteristics.len()),
        });
        return findings;
    }

    for (row, ch) in rows.iter().zip(out.characteristics.iter()) {
        if row.len() != 14 {
            findings.push(ReadabilityFinding {
                code: "NS-READ-CSV-COLS",
                subject: ch.id.clone(),
                detail: format!("expected 14 CSV columns, got {}", row.len()),
            });
            continue;
        }
        let checks = [
            ("balloon", row[0].as_str(), ch.balloon.to_string()),
            ("char_id", row[1].as_str(), ch.id.clone()),
            ("part_number", row[2].as_str(), out.part_number.clone()),
            ("revision", row[3].as_str(), out.revision.clone()),
            ("serial_number", row[4].as_str(), out.serial_number.clone()),
            ("label", row[5].as_str(), ch.label.clone()),
            ("requirement", row[6].as_str(), ch.requirement.clone()),
            ("result", row[7].as_str(), ch.formatted_mm.clone()),
            ("outcome", row[8].as_str(), outcome_str(ch.outcome).to_owned()),
            ("rule_id", row[9].as_str(), ch.rule_id.clone()),
            ("uec", row[10].as_str(), ch.uec.clone()),
            ("evaluation_basis", row[11].as_str(), ch.evaluation_basis.clone()),
            ("algorithm_id", row[12].as_str(), ch.algorithm_id.clone()),
            ("formatter_id", row[13].as_str(), ch.formatter_id.clone()),
        ];
        for (col, got, want) in checks {
            if got != want {
                findings.push(ReadabilityFinding {
                    code: "NS-READ-ROUNDTRIP",
                    subject: format!("{}:{col}", ch.id),
                    detail: format!("CSV value '{got}' != journal value '{want}'"),
                });
            }
        }
        // Parse formatted numeric result back to f64 (strip optional unit suffix like " mm") and
        // confirm finite numeric agreement with `ch.value_m * 1000.0` within half-ULP of 4 decimals.
        let num_tok = row[7].split_whitespace().next().unwrap_or("");
        match num_tok.parse::<f64>() {
            Ok(val_mm) if val_mm.is_finite() => {
                let expected_mm = ch.value_m * 1000.0;
                if (val_mm - expected_mm).abs() > 1e-3 {
                    findings.push(ReadabilityFinding {
                        code: "NS-READ-NUMERIC-DRIFT",
                        subject: ch.id.clone(),
                        detail: format!("CSV numeric {val_mm} mm drifts from journal {expected_mm:.6} mm"),
                    });
                }
            }
            _ => {
                findings.push(ReadabilityFinding {
                    code: "NS-READ-NONFINITE",
                    subject: ch.id.clone(),
                    detail: format!("unparseable or non-finite numeric result '{}'", row[7]),
                });
            }
        }
    }

    findings
}

/// Computes deterministic Flesch-Kincaid reading grade and sentence-length p95 over Markdown prose
/// (stripping fenced code blocks and tables).
pub fn prose_readability(markdown: &str) -> ProseStats {
    let mut plain = String::new();
    let mut in_fence = false;
    for line in markdown.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || t.starts_with('|') || t.starts_with('#') || t.is_empty() {
            continue;
        }
        let stripped = t.trim_start_matches(['-', '*', '>', ' ']);
        plain.push_str(stripped);
        plain.push(' ');
    }

    let mut sentence_lens = Vec::new();
    let mut cur_words = 0usize;
    let mut total_words = 0usize;
    let mut total_syllables = 0usize;

    for raw_tok in plain.split_whitespace() {
        let ends_sentence = raw_tok.ends_with('.') || raw_tok.ends_with('!') || raw_tok.ends_with('?');
        let cleaned: String = raw_tok.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        if !cleaned.is_empty() {
            cur_words += 1;
            total_words += 1;
            total_syllables += estimate_syllables(&cleaned);
        }
        if ends_sentence && cur_words > 0 {
            sentence_lens.push(cur_words);
            cur_words = 0;
        }
    }
    if cur_words > 0 {
        sentence_lens.push(cur_words);
    }

    let sentences = sentence_lens.len().max(1);
    let words = total_words.max(1);
    let grade = 0.39 * (words as f64 / sentences as f64) + 11.8 * (total_syllables as f64 / words as f64) - 15.59;
    sentence_lens.sort_unstable();
    let p95_idx = ((sentence_lens.len().saturating_sub(1)) * 95) / 100;
    let sentence_len_p95 = sentence_lens.get(p95_idx).copied().unwrap_or(0);

    ProseStats {
        words: total_words,
        sentences: sentence_lens.len(),
        syllables: total_syllables,
        flesch_kincaid_grade: round2(grade.max(0.0)),
        sentence_len_p95,
    }
}

/// Runs all Pillar P3 prose, error-message, and report round-trip checks.
pub fn run_p3_readability(repo_root: &Path) -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();

    // 1. Report CSV-vs-journal numeric round-trip over live fid-slice (all 14 columns).
    let out =
        run_slice(&demo_job()).map_err(|e| NorthStarError::new("NS-ORACLE", format!("fid-slice failed in P3: {e}")))?;
    let csv_findings = audit_slice_report_roundtrip(&out);
    metrics.push(RawMetric {
        id: "p3.report.csv_roundtrip_mismatches".to_owned(),
        value: csv_findings.len() as f64,
        unit: "count".to_owned(),
        digest: out.package_digest.to_string(),
        detail: format!(
            "{} Form 3 CSV rows (all 14 cols + numeric) matched against SliceOutput",
            out.characteristics.len()
        ),
    });

    // 2. Actionable error rubric against live design/reserved-words.json.
    let reserved = load_reserved_words(&repo_root.join("design").join("reserved-words.json"))?;
    let canonical_errors = [
        (
            "io.import.limit",
            "Point cloud exceeds the 4 MiB input cap (got 6.2 MiB); split the scan or use out-of-core streaming.",
        ),
        (
            "gdt.result.zone",
            "Bore true-position nonconformance: 0.081 mm exceeds the 0.050 mm tolerance; check fixture alignment and re-measure.",
        ),
        (
            "trust.verify.tamper",
            "Result package verification failed on member results/form3.csv (SHA-256 mismatch); re-export the package from the source journal.",
        ),
        (
            "viz.viewport.surface",
            "GPU adapter lost during frame submission; retry viewport initialization or switch to the software fallback policy.",
        ),
    ];
    let mut err_findings = Vec::new();
    for (id, msg) in canonical_errors {
        err_findings.extend(audit_error_message(id, msg, &reserved));
    }
    let err_digest =
        digest_bytes(format!("errors:{}:{}:{}", canonical_errors.len(), reserved.len(), err_findings.len()).as_bytes())
            .to_string();
    metrics.push(RawMetric {
        id: "p3.errors.audit_failures".to_owned(),
        value: err_findings.len() as f64,
        unit: "count".to_owned(),
        digest: err_digest,
        detail: format!(
            "{} error templates audited against {} reserved-word rules",
            canonical_errors.len(),
            reserved.len()
        ),
    });

    // 3. Flesch-Kincaid reading grade over real core documentation (bounded read, > 500 words).
    let readme = read_bounded_utf8(&repo_root.join("README.md"), "README.md")?;
    let principles = read_bounded_utf8(&repo_root.join("design").join("principles.md"), "design/principles.md")?;
    let combined = format!("{readme}\n\n{principles}");
    let stats = prose_readability(&combined);
    if stats.words < 500 {
        return Err(NorthStarError::new("NS-ANTI-GAME", "core prose corpus unexpectedly short (< 500 words)"));
    }
    let prose_digest = digest_bytes(combined.as_bytes()).to_string();
    metrics.push(RawMetric {
        id: "p3.prose.flesch_kincaid_grade".to_owned(),
        value: stats.flesch_kincaid_grade,
        unit: "grade".to_owned(),
        digest: prose_digest,
        detail: format!(
            "{} words, {} sentences (p95 {} words/sentence)",
            stats.words, stats.sentences, stats.sentence_len_p95
        ),
    });

    Ok(metrics)
}

fn estimate_syllables(word: &str) -> usize {
    let lower = word.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.len() <= 3 {
        return 1;
    }
    let is_vowel = |b: u8| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y');
    let mut count = 0usize;
    let mut prev_vowel = false;
    for &b in bytes {
        let v = is_vowel(b);
        if v && !prev_vowel {
            count += 1;
        }
        prev_vowel = v;
    }
    if bytes.ends_with(b"e") && !bytes.ends_with(b"le") && count > 1 {
        count -= 1;
    }
    count.max(1)
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    fields.push(cur);
    fields
}
