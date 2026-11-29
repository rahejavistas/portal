use crate::audit::{AuditEventType, AuditLogEntry};
use crate::db::{ProcessFieldHistoryRow, ProcessReviewHistory};
use crate::state_machine::{build_step_info_map, StepInfo};
use crate::{FieldType, ProcessFieldTemplate, ProcessTemplate};
use chrono::{DateTime, FixedOffset, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const IST_OFFSET_SECONDS: i32 = 5 * 3600 + 30 * 60;

/// IST has no DST, so a fixed offset is exact.
pub fn format_ist(at: DateTime<Utc>) -> String {
    let ist = FixedOffset::east_opt(IST_OFFSET_SECONDS).expect("5h30m is a valid UTC offset");
    at.with_timezone(&ist)
        .format("%d %b %Y, %I:%M %p")
        .to_string()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AuditStamp {
    pub by: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AuditField {
    pub name: String,
    pub value: String,
    pub filled: AuditStamp,
    pub revisions: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AuditReview {
    pub approved: bool,
    pub by: String,
    pub at: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AuditStep {
    pub name: String,
    pub submitted: Option<AuditStamp>,
    pub fields: Vec<AuditField>,
    /// The latest review, unless the step or anything beneath it was submitted again after it.
    pub final_review: Option<AuditReview>,
    pub substeps: Vec<AuditStep>,
}

impl AuditStep {
    pub fn has_activity(&self) -> bool {
        self.submitted.is_some()
            || !self.fields.is_empty()
            || self.final_review.is_some()
            || self.substeps.iter().any(AuditStep::has_activity)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditReport {
    pub process_name: String,
    pub inward_reg_no: String,
    pub flat_label: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub stages: Vec<AuditStep>,
}

pub struct AuditReportInput<'a> {
    pub template: &'a ProcessTemplate,
    pub inward_reg_no: &'a str,
    pub flat_label: Option<&'a str>,
    pub started_at: DateTime<Utc>,
    pub audit_log: &'a [AuditLogEntry],
    pub field_history: &'a [ProcessFieldHistoryRow],
    pub reviews: &'a [ProcessReviewHistory],
    pub is_completed: bool,
    pub document_titles: &'a HashMap<Uuid, String>,
    pub designation_labels: &'a HashMap<String, String>,
    pub owner_emails: &'a HashSet<String>,
    pub tenant_emails: &'a HashSet<String>,
}

pub fn build_audit_report(input: &AuditReportInput) -> AuditReport {
    let info_map = build_step_info_map(input.template);
    let root_id = input.template.step_id;
    let builder = StepBuilder {
        input,
        info_map: &info_map,
    };

    let mut stages = Vec::new();
    if let Some(root) = info_map.get(&root_id) {
        let root_step = builder.build(root);
        if !root_step.fields.is_empty() || root_step.final_review.is_some() {
            stages.push(AuditStep {
                substeps: Vec::new(),
                ..root_step
            });
        }
        stages.extend(
            root.substep_ids
                .iter()
                .filter_map(|id| info_map.get(id).map(|info| builder.build(info))),
        );
    }

    let finished_at = input
        .is_completed
        .then(|| {
            input
                .audit_log
                .iter()
                .filter(|e| {
                    AuditEventType::from_db_str(&e.event_type)
                        == Some(AuditEventType::ProcessClosed)
                })
                .map(|e| e.created_at)
                .max()
        })
        .flatten()
        .map(format_ist);

    AuditReport {
        process_name: input.template.name.clone(),
        inward_reg_no: input.inward_reg_no.to_string(),
        flat_label: input.flat_label.map(str::to_string),
        started_at: format_ist(input.started_at),
        finished_at,
        stages,
    }
}

struct StepBuilder<'a> {
    input: &'a AuditReportInput<'a>,
    info_map: &'a HashMap<i32, StepInfo>,
}

impl StepBuilder<'_> {
    fn build(&self, info: &StepInfo) -> AuditStep {
        let fields: Vec<AuditField> = info
            .fields
            .iter()
            .filter_map(|f| self.build_field(f))
            .collect();

        let last_review = self
            .input
            .reviews
            .iter()
            .filter(|r| r.template_step_id == info.step_id)
            .max_by_key(|r| r.created_at);

        let subtree = self.subtree_ids(info);
        let last_submitted = self
            .input
            .audit_log
            .iter()
            .filter(|e| {
                e.template_step_id.is_some_and(|id| subtree.contains(&id))
                    && AuditEventType::from_db_str(&e.event_type)
                        == Some(AuditEventType::StepCompleted)
            })
            .max_by_key(|e| (e.created_at, e.audit_id));

        let final_review = last_review
            .filter(|r| last_submitted.is_none_or(|e| e.created_at <= r.created_at))
            .map(|r| AuditReview {
                approved: r.is_approved,
                by: self.actor(r.admin_email.as_deref(), r.acted_as_designation.as_deref()),
                at: format_ist(r.created_at),
                comment: r.notes.clone().filter(|n| !n.trim().is_empty()),
            });

        AuditStep {
            name: info.name.clone(),
            submitted: last_submitted.map(|e| AuditStamp {
                by: self.actor(e.actor_email.as_deref(), e.acted_as_designation.as_deref()),
                at: format_ist(e.created_at),
            }),
            fields,
            final_review,
            substeps: info
                .substep_ids
                .iter()
                .filter_map(|id| self.info_map.get(id))
                .map(|sub| self.build(sub))
                .collect(),
        }
    }

    /// Submissions are logged against the step that was saved, so a stage's own
    /// submissions are those of itself and every step beneath it.
    fn subtree_ids(&self, info: &StepInfo) -> Vec<i32> {
        let mut ids = vec![info.step_id];
        for sub in info
            .substep_ids
            .iter()
            .filter_map(|id| self.info_map.get(id))
        {
            ids.extend(self.subtree_ids(sub));
        }
        ids
    }

    /// Latest saved value of the field; `None` if it was never filled.
    fn build_field(&self, field: &ProcessFieldTemplate) -> Option<AuditField> {
        let mut history: Vec<&ProcessFieldHistoryRow> = self
            .input
            .field_history
            .iter()
            .filter(|h| h.template_field_id == field.field_id)
            .collect();
        history.sort_by_key(|h| h.updated_at);
        let latest = history.last()?;
        Some(AuditField {
            name: field.name.clone(),
            value: self.describe_value(field, latest),
            filled: AuditStamp {
                by: self.actor(
                    latest.actor_email.as_deref(),
                    latest.acted_as_designation.as_deref(),
                ),
                at: format_ist(latest.updated_at),
            },
            revisions: history.len(),
        })
    }

    fn describe_value(&self, field: &ProcessFieldTemplate, row: &ProcessFieldHistoryRow) -> String {
        match (row.text_value.as_deref(), row.document_id) {
            (Some(text), _) if field.r#type == FieldType::Declaration => {
                crate::fields::describe_declaration_value(text, field.requirements.as_ref())
            }
            (Some("true"), _) if field.r#type == FieldType::Bool => "Yes".to_string(),
            (Some("false"), _) if field.r#type == FieldType::Bool => "No".to_string(),
            (Some(text), _) => text.to_string(),
            (None, Some(doc_id)) => self
                .input
                .document_titles
                .get(&doc_id)
                .map(|title| format!("Document: {title}"))
                .unwrap_or_else(|| "Document uploaded".to_string()),
            (None, None) => "(cleared)".to_string(),
        }
    }

    fn designation_label(&self, code: &str) -> String {
        self.input
            .designation_labels
            .get(code)
            .cloned()
            .unwrap_or_else(|| code.to_string())
    }

    /// "email (as Role)": the designation acted as, else the flat role (tenant, owner).
    /// Anyone else — an admin acting directly — is just their email.
    fn actor(&self, email: Option<&str>, designation: Option<&str>) -> String {
        let who = email.unwrap_or("System");
        let role = match (designation, email) {
            (Some(code), _) => Some(self.designation_label(code)),
            (None, Some(e)) if self.input.tenant_emails.contains(e) => Some("Tenant".to_string()),
            (None, Some(e)) if self.input.owner_emails.contains(e) => {
                Some("Resident Owner".to_string())
            }
            (None, _) => None,
        };
        match role {
            Some(role) => format!("{who} (as {role})"),
            None => who.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProcessStepTemplate, StepOwner};
    use chrono::TimeZone;

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, day, hour, minute, 0)
            .unwrap()
    }

    fn field(field_id: i32, name: &str, r#type: FieldType) -> ProcessFieldTemplate {
        ProcessFieldTemplate {
            field_id,
            name: name.to_string(),
            description: None,
            r#type,
            is_optional: false,
            requirements: None,
            requires_signature: false,
            required_signs_from_designations: Vec::new(),
            options: None,
            example_document_id: None,
        }
    }

    fn step(
        step_id: i32,
        name: &str,
        filled_by: StepOwner,
        fields: Vec<ProcessFieldTemplate>,
        substeps: Vec<ProcessStepTemplate>,
    ) -> ProcessStepTemplate {
        ProcessStepTemplate {
            step_id,
            name: name.to_string(),
            description: None,
            is_optional: false,
            filled_by,
            fields: (!fields.is_empty()).then_some(fields),
            substeps: (!substeps.is_empty()).then_some(substeps),
        }
    }

    fn template() -> ProcessTemplate {
        ProcessTemplate {
            name: "Passport NOC".to_string(),
            description: None,
            step_id: 1,
            is_optional: false,
            fields: None,
            tat_working_days: None,
            filled_by: StepOwner::User,
            substeps: Some(vec![
                step(
                    2,
                    "Covering Letter",
                    StepOwner::User,
                    Vec::new(),
                    vec![step(
                        3,
                        "Type of NOC",
                        StepOwner::User,
                        vec![field(4, "NOC", FieldType::Text)],
                        Vec::new(),
                    )],
                ),
                step(
                    5,
                    "Verification",
                    StepOwner::Designation {
                        code: "compliance_officer".to_string(),
                    },
                    vec![field(6, "Verified", FieldType::Bool)],
                    Vec::new(),
                ),
            ]),
        }
    }

    fn history(
        field_id: i32,
        text: Option<&str>,
        when: DateTime<Utc>,
        email: &str,
    ) -> ProcessFieldHistoryRow {
        ProcessFieldHistoryRow {
            template_field_id: field_id,
            text_value: text.map(str::to_string),
            document_id: None,
            updated_at: when,
            actor_email: Some(email.to_string()),
            acted_as_designation: None,
        }
    }

    fn review(
        step_id: i32,
        approved: bool,
        when: DateTime<Utc>,
        notes: Option<&str>,
    ) -> ProcessReviewHistory {
        ProcessReviewHistory {
            review_id: Uuid::new_v4(),
            template_step_id: step_id,
            admin_email: Some("admin@vistas.com".to_string()),
            is_approved: approved,
            notes: notes.map(str::to_string),
            created_at: when,
            flagged_step_ids: Vec::new(),
            acted_as_designation: None,
        }
    }

    fn audit(
        step_id: Option<i32>,
        event: AuditEventType,
        when: DateTime<Utc>,
        id: i64,
    ) -> AuditLogEntry {
        AuditLogEntry {
            audit_id: id,
            template_step_id: step_id,
            event_type: match event {
                AuditEventType::StepCompleted => "STEP_COMPLETED",
                AuditEventType::StepApproved => "STEP_APPROVED",
                AuditEventType::StepReturned => "STEP_RETURNED",
                AuditEventType::StepFlagged => "STEP_FLAGGED",
                AuditEventType::ProcessClosed => "PROCESS_CLOSED",
            }
            .to_string(),
            detail: None,
            actor_email: Some("resident@vistas.com".to_string()),
            acted_as_designation: None,
            created_at: when,
        }
    }

    fn build(
        audit_log: &[AuditLogEntry],
        field_history: &[ProcessFieldHistoryRow],
        reviews: &[ProcessReviewHistory],
    ) -> AuditReport {
        let template = template();
        let labels = HashMap::from([(
            "compliance_officer".to_string(),
            "Compliance Officer".to_string(),
        )]);
        let titles = HashMap::new();
        let owners = HashSet::from(["resident@vistas.com".to_string()]);
        let tenants = HashSet::from(["tenant@vistas.com".to_string()]);
        build_audit_report(&AuditReportInput {
            template: &template,
            inward_reg_no: "INW-2026-000036",
            flat_label: Some("A-101"),
            started_at: at(4, 9, 0),
            audit_log,
            field_history,
            reviews,
            is_completed: true,
            document_titles: &titles,
            designation_labels: &labels,
            owner_emails: &owners,
            tenant_emails: &tenants,
        })
    }

    #[test]
    fn times_are_formatted_in_ist() {
        assert_eq!(format_ist(at(4, 9, 0)), "04 Nov 2026, 02:30 PM");
        assert_eq!(format_ist(at(4, 20, 0)), "05 Nov 2026, 01:30 AM");
    }

    #[test]
    fn stages_follow_the_template_with_substeps_nested() {
        let report = build(&[], &[], &[]);
        let names: Vec<&str> = report.stages.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Covering Letter", "Verification"]);
        assert_eq!(report.stages[0].substeps[0].name, "Type of NOC");
        assert_eq!(report.started_at, "04 Nov 2026, 02:30 PM");
        assert_eq!(report.flat_label.as_deref(), Some("A-101"));
        assert_eq!(report.finished_at, None);
    }

    #[test]
    fn untouched_stages_are_not_started_and_list_no_fields() {
        let report = build(&[], &[], &[]);
        assert!(report.stages.iter().all(|s| !s.has_activity()));
        assert!(report
            .stages
            .iter()
            .all(|s| s.fields.is_empty() && s.final_review.is_none()));
    }

    #[test]
    fn field_shows_latest_value_with_who_when_and_revision_count() {
        let rows = [
            history(4, Some("Passport"), at(4, 9, 10), "resident@vistas.com"),
            history(4, Some("Name change"), at(4, 10, 0), "resident@vistas.com"),
        ];
        let report = build(&[], &rows, &[]);
        let noc = &report.stages[0].substeps[0];
        assert!(noc.has_activity());
        let field = &noc.fields[0];
        assert_eq!(field.value, "Name change");
        assert_eq!(field.filled.by, "resident@vistas.com (as Resident Owner)");
        assert_eq!(field.filled.at, "04 Nov 2026, 03:30 PM");
        assert_eq!(field.revisions, 2);
    }

    #[test]
    fn booleans_documents_and_cleared_values_read_naturally() {
        let doc = Uuid::new_v4();
        let rows = [
            history(6, Some("true"), at(4, 11, 0), "officer@vistas.com"),
            ProcessFieldHistoryRow {
                document_id: Some(doc),
                ..history(4, None, at(4, 11, 0), "resident@vistas.com")
            },
        ];
        let template = template();
        let titles = HashMap::from([(doc, "Passport.pdf".to_string())]);
        let labels = HashMap::new();
        let report = build_audit_report(&AuditReportInput {
            template: &template,
            inward_reg_no: "INW-1",
            flat_label: None,
            started_at: at(4, 9, 0),
            audit_log: &[],
            field_history: &rows,
            reviews: &[],
            is_completed: true,
            document_titles: &titles,
            designation_labels: &labels,
            owner_emails: &HashSet::new(),
            tenant_emails: &HashSet::new(),
        });
        assert_eq!(report.stages[1].fields[0].value, "Yes");
        assert_eq!(
            report.stages[0].substeps[0].fields[0].value,
            "Document: Passport.pdf"
        );

        let cleared = [history(4, None, at(4, 12, 0), "resident@vistas.com")];
        let report = build(&[], &cleared, &[]);
        assert_eq!(report.stages[0].substeps[0].fields[0].value, "(cleared)");
    }

    #[test]
    fn only_the_latest_review_is_kept_with_reviewer_comment_and_time() {
        let reviews = [
            review(5, true, at(6, 8, 0), Some("Looks good")),
            review(5, false, at(5, 8, 0), Some("Blurry scan")),
            review(5, false, at(5, 9, 0), Some("   ")),
        ];
        let report = build(&[], &[], &reviews);
        let review = report.stages[1].final_review.as_ref().unwrap();
        assert!(review.approved);
        assert_eq!(review.comment.as_deref(), Some("Looks good"));
        assert_eq!(review.by, "admin@vistas.com");
        assert_eq!(review.at, "06 Nov 2026, 01:30 PM");
    }

    #[test]
    fn a_blank_comment_is_dropped_and_a_denial_is_reported_as_not_approved() {
        let reviews = [review(5, false, at(5, 9, 0), Some("   "))];
        let report = build(&[], &[], &reviews);
        let review = report.stages[1].final_review.as_ref().unwrap();
        assert!(!review.approved);
        assert_eq!(review.comment, None);
    }

    #[test]
    fn a_review_older_than_the_latest_submission_is_not_shown_as_final() {
        let submitted = |when, id| audit(Some(5), AuditEventType::StepCompleted, when, id);
        let denied = [review(5, false, at(4, 10, 0), Some("Fix it"))];

        let report = build(&[submitted(at(4, 9, 0), 1)], &[], &denied);
        assert!(report.stages[1].final_review.is_some());

        let report = build(
            &[submitted(at(4, 9, 0), 1), submitted(at(4, 11, 0), 2)],
            &[],
            &denied,
        );
        assert!(report.stages[1].final_review.is_none());
        assert_eq!(
            report.stages[1].submitted.as_ref().unwrap().at,
            "04 Nov 2026, 04:30 PM"
        );

        let approved = [review(5, true, at(4, 12, 0), None)];
        let report = build(
            &[submitted(at(4, 9, 0), 1), submitted(at(4, 11, 0), 2)],
            &[],
            &approved,
        );
        assert!(report.stages[1].final_review.as_ref().unwrap().approved);
    }

    #[test]
    fn a_stage_review_is_stale_once_any_substep_beneath_it_is_resubmitted() {
        let substep_submitted = |when, id| audit(Some(3), AuditEventType::StepCompleted, when, id);
        let denied = [review(2, false, at(4, 10, 0), Some("Fix the NOC type"))];

        let report = build(&[substep_submitted(at(4, 9, 0), 1)], &[], &denied);
        let stage = &report.stages[0];
        assert!(stage.final_review.is_some());
        assert_eq!(
            stage.submitted.as_ref().unwrap().at,
            "04 Nov 2026, 02:30 PM"
        );

        let report = build(
            &[
                substep_submitted(at(4, 9, 0), 1),
                substep_submitted(at(4, 11, 0), 2),
            ],
            &[],
            &denied,
        );
        let stage = &report.stages[0];
        assert!(stage.final_review.is_none());
        assert_eq!(
            stage.submitted.as_ref().unwrap().at,
            "04 Nov 2026, 04:30 PM"
        );
    }

    #[test]
    fn finish_time_comes_from_the_process_closed_event() {
        let closed = audit(None, AuditEventType::ProcessClosed, at(8, 6, 0), 9);
        let report = build(&[closed], &[], &[]);
        assert_eq!(report.finished_at.as_deref(), Some("08 Nov 2026, 11:30 AM"));
    }

    #[test]
    fn a_process_that_was_reopened_after_closing_has_no_finish_time() {
        let closed = audit(None, AuditEventType::ProcessClosed, at(8, 6, 0), 9);
        let template = template();
        let (labels, titles) = (HashMap::new(), HashMap::new());
        let report = build_audit_report(&AuditReportInput {
            template: &template,
            inward_reg_no: "INW-1",
            flat_label: None,
            started_at: at(4, 9, 0),
            audit_log: &[closed],
            field_history: &[],
            reviews: &[],
            is_completed: false,
            document_titles: &titles,
            designation_labels: &labels,
            owner_emails: &HashSet::new(),
            tenant_emails: &HashSet::new(),
        });
        assert_eq!(report.finished_at, None);
    }

    #[test]
    fn only_bool_fields_turn_true_and_false_into_yes_and_no() {
        let mut template = template();
        let stages = template.substeps.as_mut().unwrap();
        let text_field = stages[0].substeps.as_mut().unwrap()[0]
            .fields
            .as_mut()
            .unwrap();
        text_field[0].r#type = FieldType::Text;
        let rows = [
            history(4, Some("false"), at(4, 9, 10), "resident@vistas.com"),
            history(6, Some("false"), at(4, 9, 20), "officer@vistas.com"),
        ];
        let (labels, titles) = (HashMap::new(), HashMap::new());
        let report = build_audit_report(&AuditReportInput {
            template: &template,
            inward_reg_no: "INW-1",
            flat_label: None,
            started_at: at(4, 9, 0),
            audit_log: &[],
            field_history: &rows,
            reviews: &[],
            is_completed: false,
            document_titles: &titles,
            designation_labels: &labels,
            owner_emails: &HashSet::new(),
            tenant_emails: &HashSet::new(),
        });
        assert_eq!(report.stages[0].substeps[0].fields[0].value, "false");
        assert_eq!(report.stages[1].fields[0].value, "No");
    }

    #[test]
    fn designation_actions_name_the_designation_and_unknown_actors_are_system() {
        let rows = [ProcessFieldHistoryRow {
            acted_as_designation: Some("compliance_officer".to_string()),
            ..history(6, Some("true"), at(4, 11, 0), "officer@vistas.com")
        }];
        let report = build(&[], &rows, &[]);
        assert_eq!(
            report.stages[1].fields[0].filled.by,
            "officer@vistas.com (as Compliance Officer)"
        );

        let anonymous = [ProcessFieldHistoryRow {
            actor_email: None,
            ..history(6, Some("true"), at(4, 11, 0), "x")
        }];
        let report = build(&[], &anonymous, &[]);
        assert_eq!(report.stages[1].fields[0].filled.by, "System");
    }

    #[test]
    fn owners_and_tenants_are_labelled_with_their_flat_role() {
        let rows = [
            history(4, Some("Passport"), at(4, 9, 10), "resident@vistas.com"),
            history(6, Some("true"), at(4, 9, 20), "tenant@vistas.com"),
        ];
        let report = build(&[], &rows, &[]);
        assert_eq!(
            report.stages[0].substeps[0].fields[0].filled.by,
            "resident@vistas.com (as Resident Owner)"
        );
        assert_eq!(
            report.stages[1].fields[0].filled.by,
            "tenant@vistas.com (as Tenant)"
        );
    }

    #[test]
    fn a_designation_wins_over_a_flat_role_and_other_actors_are_plain_emails() {
        let rows = [ProcessFieldHistoryRow {
            acted_as_designation: Some("compliance_officer".to_string()),
            ..history(6, Some("true"), at(4, 9, 20), "resident@vistas.com")
        }];
        let report = build(&[], &rows, &[]);
        assert_eq!(
            report.stages[1].fields[0].filled.by,
            "resident@vistas.com (as Compliance Officer)"
        );

        let review = [review(5, true, at(5, 9, 0), None)];
        let report = build(&[], &[], &review);
        assert_eq!(
            report.stages[1].final_review.as_ref().unwrap().by,
            "admin@vistas.com"
        );
    }
}
