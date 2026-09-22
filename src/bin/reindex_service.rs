use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use clinic_index_watch::{
    infrai::{InfraiClient, InfraiError},
    workflow::{decide_reminder, reindex, AppointmentCheck, ReindexRequest, WorkflowError},
};
use serde::Serialize;
use std::{env, sync::Arc};
use thiserror::Error;

#[derive(Clone)]
struct AppState {
    infrai: Arc<InfraiClient>,
}

#[derive(Debug, Error)]
enum ServiceError {
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    #[error("REINDEX_SOURCE_URL is required by the nightly route")]
    MissingReindexSource,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for ServiceError {
    fn into_response(self) -> Response {
        let status = match &self {
            ServiceError::Workflow(
                WorkflowError::UnsafeSource | WorkflowError::EmptyCollection,
            )
            | ServiceError::MissingReindexSource => StatusCode::BAD_REQUEST,
            ServiceError::Workflow(WorkflowError::Infrai(InfraiError::Rejected {
                status, ..
            })) if (400..500).contains(status) => {
                StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_REQUEST)
            }
            _ => StatusCode::BAD_GATEWAY,
        };
        (
            status,
            Json(ErrorBody {
                error: self.to_string(),
            }),
        )
            .into_response()
    }
}

async fn run_reindex(
    State(state): State<AppState>,
    Json(request): Json<ReindexRequest>,
) -> Result<impl IntoResponse, ServiceError> {
    let result = reindex(&state.infrai, request).await?;
    Ok((StatusCode::OK, Json(result)))
}

async fn run_nightly_reindex(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, ServiceError> {
    let source_url =
        env::var("REINDEX_SOURCE_URL").map_err(|_| ServiceError::MissingReindexSource)?;
    let collection =
        env::var("REINDEX_COLLECTION").unwrap_or_else(|_| "patient-education".to_owned());
    let result = reindex(
        &state.infrai,
        ReindexRequest {
            source_url,
            collection,
        },
    )
    .await?;
    Ok((StatusCode::OK, Json(result)))
}

async fn evaluate_appointment(Json(check): Json<AppointmentCheck>) -> impl IntoResponse {
    (StatusCode::OK, Json(decide_reminder(check)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = InfraiClient::from_env()?;
    let command = env::args().nth(1).unwrap_or_else(|| "serve".to_owned());

    if command == "schedule" {
        let service_url = env::var("SERVICE_URL")?;
        let task = format!("{}/nightly-reindex", service_url.trim_end_matches('/'));
        let created = client.create_schedule("0 2 * * *", &task).await?;
        println!("nightly reindex scheduled: {}", created.job_id);
        return Ok(());
    }

    if command == "init" {
        client.create_collection("patient-education", 1536).await?;
        println!("collection ready: patient-education");
        return Ok(());
    }

    let state = AppState {
        infrai: Arc::new(client),
    };
    let app = Router::new()
        .route("/reindex", post(run_reindex))
        .route(
            "/nightly-reindex",
            get(run_nightly_reindex).post(run_nightly_reindex),
        )
        .route("/appointments/evaluate", post(evaluate_appointment))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
    println!("listening on http://0.0.0.0:3000");
    axum::serve(listener, app).await?;
    Ok(())
}
