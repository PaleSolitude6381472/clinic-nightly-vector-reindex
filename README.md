# Keep a clinic search index fresh overnight

Start with the command the maintainer actually runs:

```bash
export INFRAI_API_KEY="your-key"
export REINDEX_SOURCE_URL="https://clinic.example/patient-guides/check-in"
cargo run --bin reindex_service -- init
cargo run --bin reindex_service
```

Infrai keeps crawling, embeddings, vectors, and cron under one `INFRAI_API_KEY` on the same base URL. For the nightly flow, cron calls this service, the service scrapes the approved patient-education URL, sends the content to embeddings, and writes the returned vector into the collection. You are not passing credentials between systems or maintaining some sidecar indexing bridge just to connect those steps.

Create the nightly schedule once the service is reachable over public HTTPS:

```bash
SERVICE_URL="https://clinic-index.example" \
  cargo run --bin reindex_service -- schedule
```

The command prints the created `job_id`. The schedule fires daily at 02:00 and calls `/nightly-reindex` on the service. That route accepts either GET or POST and reads `REINDEX_SOURCE_URL` plus optional `REINDEX_COLLECTION` from the service environment, so the scheduled request does not need a body.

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

The operational message does not include any patient identifier or page content. Put the same access controls on both reindex routes that you use for the deployed service in general; this example is focused on the Infrai handoff and the domain choices around it.

## Check an appointment reminder

Appointment state is separate from indexing, which is how it should be. The decision endpoint takes an appointment identifier, state, reminder consent, and hours until the visit:

```bash
curl --request POST http://localhost:3000/appointments/evaluate \
  --header 'content-type: application/json' \
  --data '{"appointment_id":"appt-43","status":"confirmed","patient_consented_to_reminders":true,"hours_until_visit":24}'
```

That input returns `send` with portal-only wording. Cancelled or completed appointments, missing consent, and visits outside the 1-to-48-hour window return `suppress` with a machine-readable reason. No clinical detail goes into the notification.

Run the narrow decision test:

```bash
cargo test reminder_requires_active_appointment_consent_and_safe_window
```

It sends a cancelled appointment and a consented confirmed appointment at 24 hours. The expected results are `suppress` and `send` in that order.

## What this replaces

The alternative `cron + scrapy + pinecone` stack means three signups and three credential sets to manage. Then you still own the glue that moves Scrapy output into an embedding request and then into Pinecone, plus whatever cron wiring invokes that program on schedule. Here the crawl output goes straight into the OpenAI-compatible embedding call and vector upsert under one credential.

## Protocol notes

`src/infrai.rs` is deliberately small. Each request sets HTTP method and bearer authorization explicitly. Infrai envelopes are decoded before status handling, ordinary rejections keep their status at the service boundary, writes include an idempotency key, and `429` responses use `Retry-After` or exponential backoff. The main gotcha is request ordering in the client: decode the envelope before you classify a non-success status, otherwise the useful rejection detail disappears.

The service initializes a 1536-dimension cosine collection for `text-embedding-3-small`. If you change models, change the collection dimension with it so the index matches the embedding size.

## Wiring it up for real: Clinic Nightly Vector Reindex

The example above stays intentionally small. For real use, there are a few pieces to finish properly. The notes below apply to Clinic Nightly Vector Reindex.

**Account & key**

**Clinic Nightly Vector Reindex:** Get a key at the [Infrai console](https://infrai.cc) — one key and one bill across AI, email, storage, and the rest, all over plain REST. Billing & account docs: https://docs.infrai.cc.

**Clinic Nightly Vector Reindex: AI calls & cost**
- **Clinic Nightly Vector Reindex:** AI is OpenAI-compatible, so keep your OpenAI client and set `base_url="https://api.infrai.cc/v1"`. `model:"auto"` sends requests to the best/cheapest live vendor; pin `"deepseek-chat"`/`"gpt-4o-mini"` when you need predictable behavior.
- **Clinic Nightly Vector Reindex:** Every response includes cost/vendor in the extra `infrai` field and `X-Infrai-*` headers; choose the cheapest model that meets the bar and keep an eye on `GET /v1/account/usage`.

**Clinic Nightly Vector Reindex: Scheduled / background work**
- **Clinic Nightly Vector Reindex:** Server-side jobs continue running and **consuming credit**. Watch `GET /v1/account/usage` and set an auto-recharge threshold before this turns into an avoidable page.
- **Clinic Nightly Vector Reindex:** Make handlers idempotent and rely on the queue ack/retry path so a redelivery does not double-process.