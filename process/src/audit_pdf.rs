use pdf_doc::{truncate, SimpleDoc, MARGIN_MM, PAGE_HEIGHT_MM};

const AUDIT_X_STAGE: f32 = MARGIN_MM;
const AUDIT_INDENT_MM: f32 = 6.0;
const AUDIT_STAGE_SIZE: f32 = 10.5;
const AUDIT_VERDICT_WIDTH_MM: f32 = 17.0;
const AUDIT_SUBHEADING_SIZE: f32 = 8.5;
const AUDIT_LINE_CHARS: usize = 105;
const AUDIT_HEADER_RIGHT_X: f32 = 110.0;
const AUDIT_TOP_MARGIN_MM: f32 = 10.0;
const AUDIT_ROW_SIZE: f32 = 7.5;
const AUDIT_ROW_STEP_MM: f32 = 3.8;

/// Wraps `text` inside the page width, one row per `AUDIT_ROW_STEP_MM`.
fn audit_line(doc: &mut SimpleDoc, x: f32, text: &str, max_chars: usize) {
    for row in SimpleDoc::wrap_words(text, max_chars) {
        doc.ensure_space(AUDIT_ROW_SIZE);
        doc.text_at(x, &row, AUDIT_ROW_SIZE, false);
        doc.y -= AUDIT_ROW_STEP_MM;
    }
}

fn audit_by_on(by: &str, at: &str) -> String {
    format!("by {by} on {at}")
}

/// Prints, in order, the submission line, the final review and the filled fields, with
/// one dashed line between whichever of those exist. Returns whether anything was printed.
fn audit_step_body(doc: &mut SimpleDoc, step: &crate::audit_report::AuditStep, x: f32) -> bool {
    let mut printed = false;
    let max_chars = AUDIT_LINE_CHARS.saturating_sub(((x - AUDIT_X_STAGE) / 1.35) as usize);

    let submitted_adds_info = |submitted: &&crate::audit_report::AuditStamp| {
        !step.fields.iter().any(|f| f.filled == **submitted)
    };
    if let Some(submitted) = step.submitted.as_ref().filter(submitted_adds_info) {
        audit_line(
            doc,
            x,
            &format!("Submitted {}", audit_by_on(&submitted.by, &submitted.at)),
            max_chars,
        );
        printed = true;
    }

    if let Some(review) = &step.final_review {
        if printed {
            doc.dashed_rule(x);
        }
        let verdict = if review.approved {
            "Approved"
        } else {
            "Denied"
        };
        let detail = match &review.comment {
            Some(comment) => format!("\"{comment}\" {}", audit_by_on(&review.by, &review.at)),
            None => audit_by_on(&review.by, &review.at),
        };
        let rows = SimpleDoc::wrap_words(
            &detail,
            max_chars.saturating_sub((AUDIT_VERDICT_WIDTH_MM / 1.3) as usize),
        );
        for (i, row) in rows.iter().enumerate() {
            doc.ensure_space(AUDIT_SUBHEADING_SIZE);
            if i == 0 {
                doc.text_at(x, verdict, AUDIT_SUBHEADING_SIZE, true);
            }
            doc.text_at(x + AUDIT_VERDICT_WIDTH_MM, row, AUDIT_ROW_SIZE, false);
            doc.y -= AUDIT_ROW_STEP_MM + 0.4;
        }
        printed = true;
    }

    if !step.fields.is_empty() {
        if printed {
            doc.dashed_rule(x);
        }
        for field in &step.fields {
            let edited = match field.revisions {
                1 => String::new(),
                2 => " (edited once)".to_string(),
                n => format!(" (edited {} times)", n - 1),
            };
            audit_line(
                doc,
                x,
                &format!(
                    "{}: {} - {}{}",
                    field.name,
                    field.value,
                    audit_by_on(&field.filled.by, &field.filled.at),
                    edited
                ),
                max_chars,
            );
        }
        printed = true;
    }
    printed
}

fn audit_step_header(doc: &mut SimpleDoc, x: f32, title: &str, size: f32) {
    doc.ensure_space(16.0);
    doc.text_at(x, &truncate(title, 70), size, true);
    doc.y -= size * 0.4 + 1.6;
}

/// A step's heading and body, then each step beneath it indented one level further,
/// to any depth. Steps with no activity are skipped, except the stage itself.
fn audit_step_block(
    doc: &mut SimpleDoc,
    step: &crate::audit_report::AuditStep,
    depth: usize,
    title: &str,
) {
    let header_x = AUDIT_X_STAGE + AUDIT_INDENT_MM * depth as f32;
    let body_x = header_x + AUDIT_INDENT_MM;
    let size = if depth == 0 {
        AUDIT_STAGE_SIZE
    } else {
        AUDIT_SUBHEADING_SIZE
    };
    audit_step_header(doc, header_x, title, size);
    if !step.has_activity() {
        audit_line(doc, body_x, "Not started", AUDIT_LINE_CHARS);
    }
    let printed = audit_step_body(doc, step, body_x);
    for (i, sub) in step
        .substeps
        .iter()
        .filter(|sub| sub.has_activity())
        .enumerate()
    {
        if i == 0 && printed {
            doc.dashed_rule(body_x);
        } else {
            doc.space(0.5);
        }
        audit_step_block(doc, sub, depth + 1, &sub.name);
    }
}

pub fn render_process_audit_pdf(report: &crate::audit_report::AuditReport) -> Vec<u8> {
    let mut doc = SimpleDoc::new(&format!("Audit Report - {}", report.inward_reg_no));
    doc.top_y = PAGE_HEIGHT_MM - AUDIT_TOP_MARGIN_MM;
    doc.y = doc.top_y;
    doc.centered_line("APPLICATION AUDIT REPORT", 13.0, true);
    doc.y += 2.0;
    doc.centered_line(&report.process_name, 9.5, false);
    doc.y += 1.5;
    doc.rule();
    doc.y -= 2.5;

    let flat = report.flat_label.as_deref().unwrap_or("-");
    let finished = report.finished_at.as_deref().unwrap_or("In progress");
    doc.two_col_line(
        &format!("Application No: {}", report.inward_reg_no),
        &format!("Flat: {}", flat),
        8.5,
        AUDIT_HEADER_RIGHT_X,
        true,
    );
    doc.y += 1.5;
    doc.two_col_line(
        &format!("Started: {}", report.started_at),
        &format!("Finished: {}", finished),
        8.5,
        AUDIT_HEADER_RIGHT_X,
        false,
    );
    doc.y += 1.0;
    doc.rule();

    if report.stages.is_empty() {
        doc.line("No stages recorded.", 9.5);
    }
    for (index, stage) in report.stages.iter().enumerate() {
        doc.space(1.0);
        audit_step_block(
            &mut doc,
            stage,
            0,
            &format!("{}. {}", index + 1, stage.name),
        );
        doc.rule();
    }

    doc.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audit_stamp(by: &str, at: &str) -> crate::audit_report::AuditStamp {
        crate::audit_report::AuditStamp {
            by: by.to_string(),
            at: at.to_string(),
        }
    }

    fn audit_step(name: &str) -> crate::audit_report::AuditStep {
        crate::audit_report::AuditStep {
            name: name.to_string(),
            submitted: Some(audit_stamp("officer@vistas.com", "05 Nov 2026, 10:00 AM")),
            fields: vec![crate::audit_report::AuditField {
                name: "Verified".to_string(),
                value: "Yes".to_string(),
                filled: audit_stamp("officer@vistas.com", "05 Nov 2026, 10:00 AM"),
                revisions: 2,
            }],
            final_review: Some(crate::audit_report::AuditReview {
                approved: false,
                by: "admin@vistas.com".to_string(),
                at: "06 Nov 2026, 09:15 AM".to_string(),
                comment: Some("Scan is blurry".to_string()),
            }),
            substeps: Vec::new(),
        }
    }

    fn audit_report(
        stages: Vec<crate::audit_report::AuditStep>,
    ) -> crate::audit_report::AuditReport {
        crate::audit_report::AuditReport {
            process_name: "Passport / Name change NOC".to_string(),
            inward_reg_no: "INW-2026-000036".to_string(),
            flat_label: Some("A-101".to_string()),
            started_at: "04 Nov 2026, 02:30 PM".to_string(),
            finished_at: Some("08 Nov 2026, 11:30 AM".to_string()),
            stages,
        }
    }

    #[test]
    fn audit_report_pdf_header_and_stage_details_are_present() {
        let mut stage = audit_step("Documents verification");
        stage.substeps.push(audit_step("NOC Format Verified"));
        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&audit_report(vec![stage])));

        for expected in [
            "INW-2026-000036",
            "A-101",
            "04 Nov 2026, 02:30 PM",
            "08 Nov 2026, 11:30 AM",
            "Documents verification",
            "NOC Format Verified",
            "Verified: Yes",
            "officer@vistas.com",
            "Scan is blurry",
            "admin@vistas.com",
            "06 Nov 2026, 09:15 AM",
            "edited once",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in: {text}");
        }
    }

    #[test]
    fn audit_report_pdf_marks_an_unfinished_process_and_handles_no_stages() {
        let mut report = audit_report(Vec::new());
        report.finished_at = None;
        report.flat_label = None;
        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&report));
        assert!(text.contains("In progress"), "{text}");
        assert!(text.contains("No stages recorded"), "{text}");
    }

    #[test]
    fn audit_report_pdf_with_many_stages_and_long_values_paginates_without_losing_rows() {
        let stages: Vec<_> = (0..40)
            .map(|i| {
                let mut stage = audit_step(&format!("Stage number {i}"));
                stage.fields[0].value = "a very long free text answer ".repeat(12);
                stage
            })
            .collect();
        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&audit_report(stages)));
        assert!(text.contains("Stage number 0"));
        assert!(
            text.contains("Stage number 39"),
            "last stage must not be dropped"
        );
    }

    #[test]
    fn audit_report_pdf_renders_steps_nested_deeper_than_a_substep() {
        let mut grandchild = audit_step("Third level step");
        grandchild.fields[0].name = "Deep field".to_string();
        grandchild.final_review = None;
        let mut child = audit_step("Second level step");
        child.substeps.push(grandchild);
        let mut stage = audit_step("First level stage");
        stage.substeps.push(child);

        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&audit_report(vec![stage])));
        assert!(text.contains("Second level step"), "{text}");
        assert!(text.contains("Third level step"), "{text}");
        assert!(text.contains("Deep field: Yes"), "{text}");
    }

    #[test]
    fn audit_report_pdf_shows_the_submission_unless_a_field_line_already_says_it() {
        let mut same = audit_step("Same stamp step");
        same.final_review = None;
        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&audit_report(vec![same])));
        assert!(
            !text.contains("Submitted by"),
            "identical to the field line, so it adds nothing: {text}"
        );

        let mut later = audit_step("Later submit step");
        later.final_review = None;
        later.submitted = Some(audit_stamp("clerk@vistas.com", "07 Nov 2026, 05:00 PM"));
        let text = pdf_doc::extract_all_text(&render_process_audit_pdf(&audit_report(vec![later])));
        assert!(
            text.contains("Submitted by clerk@vistas.com on 07 Nov 2026, 05:00 PM"),
            "{text}"
        );
    }
}
