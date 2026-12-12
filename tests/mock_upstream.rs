//! Local mock-upstream integration tests.
//!
//! Every test drives the real gateway handlers against an in-process axum
//! mock provider bound to 127.0.0.1 — no real upstream APIs are contacted.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router as AxumRouter};
use serde_json::{json, Value};

use crsllm::config::{Config, ModelGroup, ModelProviderRef, ProviderConfig};
use crsllm::handler;
use crsllm::router::Router;

/// What the mock should emit on a streaming request.
#[derive(Clone)]
enum StreamBehavior {
    /// 200 + SSE body with real content.
    Content(String),
    /// 200 + only an empty role-announcement delta, then close (the upstream lie).
    RoleOnly,
    /// 200 + in-band error event before any content.
    InBandError,
    /// HTTP error status with a JSON error body.
    HttpStatus(u16),
    /// 200 + SSE body, then hold the connection open without closing.
    ContentThenHang(String),
}

#[derive(Clone)]
struct MockState {
    hits: Arc<AtomicUsize>,
    behavior: StreamBehavior,
    /// Captured request bodies (streaming and non-streaming alike).
    bodies: Arc<std::sync::Mutex<Vec<Value>>>,
    /// Non-streaming canned response.
    canned: Value,
}

async fn mock_chat(State(st): State<MockState>, Json(body): Json<Value>) -> axum::response::Response {
    st.hits.fetch_add(1, Ordering::SeqCst);
    st.bodies.lock().unwrap().push(body.clone());
    let wants_stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    if wants_stream {
        let text = match &st.behavior {
            StreamBehavior::Content(s) => s.clone(),
            StreamBehavior::RoleOnly => {
                "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n".to_string()
            }
            StreamBehavior::InBandError => {
                "data: {\"error\":{\"message\":\"Too many requests.\",\"code\":\"rate_limit_exceeded\"}}\n\n".to_string()
            }
            StreamBehavior::HttpStatus(code) => {
                return (
                    StatusCode::from_u16(*code).unwrap(),
                    Json(json!({"error": {"message": "mock upstream error"}})),
                )
                    .into_response();
            }
            StreamBehavior::ContentThenHang(s) => {
                let s = s.clone();
                let body_stream = async_stream::stream! {
                    yield Ok::<_, std::io::Error>(s);
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                };
                let mut resp = axum::response::Response::new(Body::from_stream(body_stream));
                resp.headers_mut().insert(
                    "content-type",
                    axum::http::HeaderValue::from_static("text/event-stream"),
                );
                return resp;
            }
        };
        let mut resp = axum::response::Response::new(Body::from(text));
        resp.headers_mut().insert(
            "content-type",
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        resp
    } else {
        Json(st.canned.clone()).into_response()
    }
}

use axum::response::IntoResponse;

async fn spawn_mock(behavior: StreamBehavior, canned: Value) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<Value>>>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let state = MockState { hits: hits.clone(), behavior, bodies: bodies.clone(), canned };
    let app = AxumRouter::new()
        .route("/v1/chat/completions", post(mock_chat))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{}", addr), hits, bodies)
}

fn provider_config(base_url: &str) -> ProviderConfig {
    ProviderConfig {
        api_key: "mock-key".to_string(),
        base_url: base_url.to_string(),
        ttft_timeout_ms: 1_000,
        generation_timeout_ms: 1_000,
        total_timeout_ms: 5_000,
        ..Default::default()
    }
}

fn gateway_with(providers: Vec<(&str, ProviderConfig)>) -> Arc<Router> {
    let mut config = Config::default();
    let mut refs = Vec::new();
    for (name, pc) in providers {
        config.providers.insert(name.to_string(), pc);
        refs.push(ModelProviderRef { provider: name.to_string(), model_id: Some("mock-model".to_string()) });
    }
    config.models.insert("test-group".to_string(), ModelGroup { providers: refs });
    Arc::new(Router::new(config))
}

fn canned_chat_response(text: &str) -> Value {
    json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "model": "mock-model",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
    })
}

const GOOD_STREAM: &str = concat!(
    "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\" world\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":11,\"completion_tokens\":7}}\n\n",
    "data: [DONE]\n\n",
);

// ─── /v1/messages: stream:true in body must stream SSE ──────────────────────

#[tokio::test]
async fn messages_body_stream_true_returns_sse() {
    let (url, hits, _bodies) = spawn_mock(StreamBehavior::Content(GOOD_STREAM.to_string()), canned_chat_response("x")).await;
    let router = gateway_with(vec![("p1", provider_config(&url))]);

    let payload = json!({
        "model": "test-group",
        "max_tokens": 64,
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let resp = handler::anthropic_messages(
        axum::extract::State(router),
        HeaderMap::new(),
        Json(payload),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    assert!(
        ct.contains("text/event-stream"),
        "stream:true must yield SSE, got content-type {:?} (non-streaming path returns application/json)",
        ct
    );
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("Hello"), "SSE body must carry upstream content, got: {}", text);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn messages_without_stream_stays_json() {
    let (url, hits, _bodies) = spawn_mock(StreamBehavior::Content(GOOD_STREAM.to_string()), canned_chat_response("plain answer")).await;
    let router = gateway_with(vec![("p1", provider_config(&url))]);

    let payload = json!({
        "model": "test-group",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let resp = handler::anthropic_messages(axum::extract::State(router), HeaderMap::new(), Json(payload)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    assert!(ct.contains("application/json"), "default must stay non-streaming JSON, got {}", ct);
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["content"][0]["text"], "plain answer");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

// ─── SSE framing: CRLF upstreams must not defeat event splitting ────────────

#[tokio::test]
async fn messages_stream_handles_crlf_sse_framing() {
    let crlf_stream = GOOD_STREAM.replace('\n', "\r\n");
    // The mock never closes the connection: events must be framed and
    // forwarded incrementally. A parser that only recognizes LF-LF finds no
    // event boundary, hits the 1s TTFT timeout, and fails over with nothing.
    let (url, hits, _bodies) = spawn_mock(StreamBehavior::ContentThenHang(crlf_stream), canned_chat_response("x")).await;
    let router = gateway_with(vec![("p1", provider_config(&url))]);

    let payload = json!({
        "model": "test-group", "max_tokens": 64, "stream": true,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let resp = handler::anthropic_messages(axum::extract::State(router), HeaderMap::new(), Json(payload)).await;
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&body);
    // With correct framing the stream succeeds on the first provider in ~ms.
    // Broken framing falls through failover and ends with an error item.
    assert!(text.contains("Hello"), "CRLF events must stream through, got: {}", text);
    assert!(!text.contains("All streaming providers failed"), "CRLF stream must not exhaust the chain");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "must succeed on first provider, not retry");
}

// ─── failover: empty 200 stream must move to the next provider ──────────────

#[tokio::test]
async fn empty_stream_fails_over_to_next_provider() {
    let (bad_url, bad_hits, _) = spawn_mock(StreamBehavior::RoleOnly, canned_chat_response("x")).await;
    let (good_url, good_hits, _) = spawn_mock(StreamBehavior::Content(GOOD_STREAM.to_string()), canned_chat_response("x")).await;
    let router = gateway_with(vec![("p1", provider_config(&bad_url)), ("p2", provider_config(&good_url))]);

    let payload = json!({
        "model": "test-group", "max_tokens": 64, "stream": true,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let resp = handler::anthropic_messages(axum::extract::State(router), HeaderMap::new(), Json(payload)).await;
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("Hello"), "must recover content from second provider, got: {}", text);
    assert_eq!(bad_hits.load(Ordering::SeqCst), 1);
    assert_eq!(good_hits.load(Ordering::SeqCst), 1);
}

