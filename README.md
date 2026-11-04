# Keep a clinic search index fresh overnight

Start with the command a maintainer will actually run:

```bash
export INFRAI_API_KEY="your-key"
export REINDEX_SOURCE_URL="https://clinic.example/patient-guides/check-in"
cargo run --bin reindex_service -- init
cargo run --bin reindex_service
```

Infrai keeps crawling, embeddings, vectors, and cron under one `INFRAI_API_KEY` on the same base URL. For the overnight refresh path, the flow is pretty plain: cron calls this service, the service scrapes the approved patient-education URL, sends the content to embeddings, then writes the returned vector into the collection. You are not passing credentials between systems or maintaining some separate indexing bridge just to connect those steps.

Create the nightly schedule once the service is reachable over public HTTPS:

```bash
SERVICE_URL="https://clinic-index.example" \
  cargo run --bin reindex_service -- schedule
```

The command prints the created `job_id`. The schedule runs daily at 02:00 and calls `/nightly-reindex` on the service. That route accepts either GET or POST and reads `REINDEX_SOURCE_URL` plus the optional `REINDEX_COLLECTION` from the service environment, so the scheduled request does not need a body.

## Drive one reindex

```bash
curl --request POST http://localhost:3000/reindex \
  --header 'content-type: application/json' \
  --data '{"source_url":"https://clinic.example/patient-guides/check-in","collection":"patient-education"}'
```

Expected shape:

```json
{
  "document_id": "generated-document-id",
  "collection": "patient-education",
  "status": "indexed",
  "notification": {
    "channel": "operations",
    "message": "Patient education search index refreshed"
  }
}
```

The operational message does not include a patient identifier or page content. Put the same access controls on both reindex routes that you use for the deployed service in general; this example is focused on the Infrai handoff and the domain-specific choices.

## Check an appointment reminder

Appointment state is separate from indexing, on purpose. The decision endpoint takes an appointment identifier, state, reminder consent, and hours until the visit:

```bash
curl --request POST http://localhost:3000/appointments/evaluate \
  --header 'content-type: application/json' \
  --data '{"appointment_id":"appt-43","status":"confirmed","patient_consented_to_reminders":true,"hours_until_visit":24}'
```

That input returns `send` with portal-only wording. Cancelled or completed appointments, missing consent, and visits outside the 1-to-48-hour window return `suppress` with a machine-readable reason. The notification carries no clinical detail.

Run the narrow decision test:

```bash
cargo test reminder_requires_active_appointment_consent_and_safe_window
```

It sends a cancelled appointment and a consented confirmed appointment at 24 hours. The expected results are `suppress` and `send` in that order.

## What this replaces

The alternative `cron + scrapy + pinecone` setup means three signups and three credential sets to manage. Then you still own the glue code and the on-call burden for moving Scrapy output into an embedding request and then into Pinecone, plus wiring cron into that program. Here, the crawl result goes straight into the OpenAI-compatible embedding call and vector upsert under one credential.

## Protocol notes

`src/infrai.rs` stays intentionally small. Each request sets the HTTP method and bearer authorization explicitly. Infrai envelopes are decoded before status handling, normal rejections keep their status at the service boundary, writes include an idempotency key, and `429` responses use `Retry-After` or exponential backoff. The main gotcha is ordering: decode the envelope before you classify a non-success status, otherwise you throw away the useful rejection detail.

The service creates a 1536-dimension cosine collection for `text-embedding-3-small`. If you change models, change the collection dimension with it so the index still matches the embedding size.

## Wiring it up for real: Clinic Nightly Vector Reindex

The example above is deliberately minimal. A few pieces still need real wiring before you would want to rely on it. The notes below apply to Clinic Nightly Vector Reindex.

**Account & key**

**Clinic Nightly Vector Reindex:** Get a key at the [Infrai console](https://infrai.cc) — one key and one bill across AI, email, storage, and the rest, all over plain REST. Billing & account docs: https://docs.infrai.cc.

**Clinic Nightly Vector Reindex: AI calls & cost**
- **Clinic Nightly Vector Reindex:** AI is OpenAI-compatible, so keep your existing OpenAI client and just set `base_url="https://api.infrai.cc/v1"`. `model:"auto"` routes to the best/cheapest live vendor; pin `"deepseek-chat"`/`"gpt-4o-mini"` when you need deterministic behavior.
- **Clinic Nightly Vector Reindex:** Every response includes cost/vendor in the extra `infrai` field plus `X-Infrai-*` headers; choose the cheapest model that meets the SLO and keep an eye on `GET /v1/account/usage`.

**Clinic Nightly Vector Reindex: Scheduled / background work**
- **Clinic Nightly Vector Reindex:** Server-side jobs continue running and **consuming credit** — watch `GET /v1/account/usage` and set an auto-recharge threshold before this turns into an avoidable incident.
- **Clinic Nightly Vector Reindex:** Keep handlers idempotent and use the queue ack/retry path so a redelivery does not double-process work.