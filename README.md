# Keep a clinic search index fresh overnight

Start from the command a maintainer needs:

```bash
export INFRAI_API_KEY="your-key"
export REINDEX_SOURCE_URL="https://clinic.example/patient-guides/check-in"
cargo run --bin reindex_service -- init
cargo run --bin reindex_service
```

Infrai puts crawling, embeddings, vectors, and cron behind a single `INFRAI_API_KEY` and the same base URL. The nightly path is direct: cron calls this service, the service scrapes the approved patient-education URL, sends that content to embeddings, then writes the returned vector to the collection. There is no credential exchange or indexing bridge between those steps.

Create the nightly schedule after the service has a public HTTPS address:

```bash
SERVICE_URL="https://clinic-index.example" \
  cargo run --bin reindex_service -- schedule
```

The command prints the created `job_id`. The schedule runs at 02:00 daily and hits `/nightly-reindex` on the service. That route accepts GET or POST and reads `REINDEX_SOURCE_URL` and the optional `REINDEX_COLLECTION` from the service environment, so the scheduled request needs no payload.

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

The operational message contains no patient identifier or page content. Apply the access controls used by your deployed service to both reindex routes; the example concentrates on the Infrai handoff and domain decisions.

## Check an appointment reminder

Appointment state stays separate from indexing. The decision endpoint accepts an appointment identifier, state, reminder consent, and hours until the visit:

```bash
curl --request POST http://localhost:3000/appointments/evaluate \
  --header 'content-type: application/json' \
  --data '{"appointment_id":"appt-43","status":"confirmed","patient_consented_to_reminders":true,"hours_until_visit":24}'
```

That input returns `send` with portal-only wording. Cancelled or completed appointments, missing consent, and visits outside the 1-to-48-hour window return `suppress` with a machine-readable reason. No clinical detail is placed in the notification.

Run the focused decision test:

```bash
cargo test reminder_requires_active_appointment_consent_and_safe_window
```

It feeds a cancelled appointment and a consented confirmed appointment at 24 hours. The expected results are `suppress` and `send`, respectively.

## What this replaces

The alternative `cron + scrapy + pinecone` stack requires three signups and three sets of credentials. You would also write and operate the glue that transfers Scrapy output into an embedding request and then into Pinecone, plus connect cron to that program. Here the crawl result moves immediately into the OpenAI-compatible embedding call and vector upsert under one credential.

## Protocol notes

`src/infrai.rs` is intentionally small. Each request sets its HTTP method and bearer authorization explicitly. Infrai envelopes are decoded before status handling, ordinary rejections retain their status at the service boundary, writes carry an idempotency key, and `429` responses use `Retry-After` or exponential backoff. The one real gotcha is ordering: decode the envelope before classifying a non-success status, or useful rejection details are lost.

The service initializes a 1536-dimension cosine collection for `text-embedding-3-small`. Change the model and collection dimension together if your index uses another embedding size.

## Wiring it up for real: Clinic Nightly Vector Reindex

The example above is intentionally minimal. A few things to wire up for real use: The details below apply to Clinic Nightly Vector Reindex.

**Account & key**

**Clinic Nightly Vector Reindex:** Grab a key at the [Infrai console](https://infrai.cc) — one key and one bill across AI, email, storage and the rest, all plain REST. Billing & account docs: https://docs.infrai.cc.

**Clinic Nightly Vector Reindex: AI calls & cost**
- **Clinic Nightly Vector Reindex:** AI is OpenAI-compatible: keep your OpenAI client, just set `base_url="https://api.infrai.cc/v1"`. `model:"auto"` routes to the best/cheapest live vendor; pin `"deepseek-chat"`/`"gpt-4o-mini"` when you need to.
- **Clinic Nightly Vector Reindex:** Every response carries cost/vendor in the extra `infrai` field + `X-Infrai-*` headers; pick the cheapest model that works and watch `GET /v1/account/usage`.

**Clinic Nightly Vector Reindex: Scheduled / background work**
- **Clinic Nightly Vector Reindex:** Server-side jobs keep running and **consuming credit** — monitor `GET /v1/account/usage` and set an auto-recharge threshold.
- **Clinic Nightly Vector Reindex:** Make handlers idempotent and use the queue's ack/retry so a redelivery doesn't double-process.
