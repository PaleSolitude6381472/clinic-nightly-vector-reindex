use crate::infrai::{InfraiClient, InfraiError};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};
use thiserror::Error;

#[derive(Debug, Deserialize)]
pub struct ReindexRequest {
    pub source_url: String,
    pub collection: String,
}

#[derive(Debug, Serialize)]
pub struct ReindexResult {
    pub document_id: String,
    pub collection: String,
    pub status: &'static str,
    pub notification: OperationalNotification,
}

#[derive(Debug, Serialize)]
pub struct OperationalNotification {
    pub channel: &'static str,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum WorkflowError {
    #[error(transparent)]
    Infrai(#[from] InfraiError),
    #[error("source_url must use https")]
    UnsafeSource,
    #[error("collection must not be empty")]
    EmptyCollection,
}

pub async fn reindex(
    client: &InfraiClient,
    request: ReindexRequest,
) -> Result<ReindexResult, WorkflowError> {
    if !request.source_url.starts_with("https://") {
        return Err(WorkflowError::UnsafeSource);
    }
    if request.collection.trim().is_empty() {
        return Err(WorkflowError::EmptyCollection);
    }

    let page = client.scrape(&request.source_url).await?;
    let embedding = client.embed(&page.content).await?;
    let document_id = source_document_id(&request.source_url);
    client
        .upsert(
            &request.collection,
            &document_id,
            embedding,
            &request.source_url,
        )
        .await?;

    Ok(ReindexResult {
        document_id,
        collection: request.collection,
        status: "indexed",
        notification: OperationalNotification {
            channel: "operations",
            message: "Patient education search index refreshed".to_owned(),
        },
    })
}

fn source_document_id(source_url: &str) -> String {
    let mut hasher = DefaultHasher::new();
    source_url.hash(&mut hasher);
    format!("page-{:016x}", hasher.finish())
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppointmentStatus {
    Scheduled,
    Confirmed,
    Cancelled,
    Completed,
}

#[derive(Debug, Deserialize)]
pub struct AppointmentCheck {
    pub appointment_id: String,
    pub status: AppointmentStatus,
    pub patient_consented_to_reminders: bool,
    pub hours_until_visit: i64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ReminderDecision {
    Send {
        appointment_id: String,
        message: &'static str,
    },
    Suppress {
        appointment_id: String,
        reason: &'static str,
    },
}

pub fn decide_reminder(check: AppointmentCheck) -> ReminderDecision {
    let eligible_status = matches!(
        check.status,
        AppointmentStatus::Scheduled | AppointmentStatus::Confirmed
    );
    if !eligible_status {
        return ReminderDecision::Suppress {
            appointment_id: check.appointment_id,
            reason: "appointment_not_active",
        };
    }
    if !check.patient_consented_to_reminders {
        return ReminderDecision::Suppress {
            appointment_id: check.appointment_id,
            reason: "reminder_consent_missing",
        };
    }
    if !(1..=48).contains(&check.hours_until_visit) {
        return ReminderDecision::Suppress {
            appointment_id: check.appointment_id,
            reason: "outside_reminder_window",
        };
    }
    ReminderDecision::Send {
        appointment_id: check.appointment_id,
        message: "You have an upcoming appointment. Open the patient portal for details.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_requires_active_appointment_consent_and_safe_window() {
        let cancelled = decide_reminder(AppointmentCheck {
            appointment_id: "appt-42".to_owned(),
            status: AppointmentStatus::Cancelled,
            patient_consented_to_reminders: true,
            hours_until_visit: 24,
        });
        assert_eq!(
            cancelled,
            ReminderDecision::Suppress {
                appointment_id: "appt-42".to_owned(),
                reason: "appointment_not_active"
            }
        );

        let confirmed = decide_reminder(AppointmentCheck {
            appointment_id: "appt-43".to_owned(),
            status: AppointmentStatus::Confirmed,
            patient_consented_to_reminders: true,
            hours_until_visit: 24,
        });
        assert_eq!(
            confirmed,
            ReminderDecision::Send {
                appointment_id: "appt-43".to_owned(),
                message: "You have an upcoming appointment. Open the patient portal for details."
            }
        );
    }
}
