//! Integration tests for chat parity - two messages → two replies, approval handling

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response, Sse},
    routing::{get, post},
    Json, Router,
};
use futures::{stream, StreamExt};
use rust_tui::protocol::{
    ApprovalDecision, CursorExpiredResponse, EventEnvelope, ExecutionCreateRequest,
    ExecutionCreateResponse, ExecutionStateResponse, EventsCursorRequest,
};
use rust_tui::transport::{SseEvent, Transport, TransportConfig, TransportError};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::timeout;

// =============================================================================
// Mock Backend Server for Integration Tests
// =============================================================================

#[derive(Clone)]
struct MockBackend {
    executions: Arc<Mutex<HashMap<String, ExecutionState>>>,
    sessions: Arc<Mutex<HashMap<String, String>>>, // session_id -> execution_id
    events: Arc<Mutex<HashMap<String, Vec<SseEvent>>>>, // execution_id -> events
    approvals: Arc<Mutex<HashMap<String, ApprovalState>>>,
    event_sender: broadcast::Sender<SseEvent>,
    sequence_counter: Arc<Mutex<u64>>,
}

#[derive(Clone, Debug)]
struct ExecutionState {
    execution_id: String,
    session_id: String,
    status: String, // "created", "running", "waiting_approval", "completed", "failed", "cancelled"
    message: String,
    result: Option<String>,
    pending_approval_id: Option<String>,
}

#[derive(Clone, Debug)]
struct ApprovalState {
    approval_id: String,
    execution_id: String,
    tool_name: String,
    tool_args: Value,
    resolved: bool,
    decision: Option<ApprovalDecision>,
    reason: Option<Vec<String>>,
}

impl MockBackend {
    fn new() -> Self {
        let (tx, _rx) = broadcast::channel(100);
        Self {
            executions: Arc::new(Mutex::new(HashMap::new())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            events: Arc::new(Mutex::new(HashMap::new())),
            approvals: Arc::new(Mutex::new(HashMap::new())),
            event_sender: tx,
            sequence_counter: Arc::new(Mutex::new(0)),
        }
    }

    fn next_sequence(&self) -> u64 {
        let mut counter = self.sequence_counter.lock().unwrap();
        *counter += 1;
        *counter
    }

    fn add_event(&self, execution_id: &str, event: SseEvent) {
        let mut events = self.events.lock().unwrap();
        events.entry(execution_id.to_string()).or_default().push(event);
    }

    fn create_execution(&self, request: ExecutionCreateRequest) -> ExecutionCreateResponse {
        let execution_id = format!("exec-{}", self.next_sequence());
        let session_id = request.session_id.unwrap_or_else(|| format!("sess-{}", self.next_sequence()));
        let message = request.message.clone(); // Clone before moving

        let state = ExecutionState {
            execution_id: execution_id.clone(),
            session_id: session_id.clone(),
            status: "created".to_string(),
            message: request.message,
            result: None,
            pending_approval_id: None,
        };

        self.executions.lock().unwrap().insert(execution_id.clone(), state);
        self.sessions.lock().unwrap().insert(session_id.clone(), execution_id.clone());

        // Add initial events
        self.add_event(&execution_id, SseEvent {
            event_type: "EXECUTION.CREATED".to_string(),
            sequence: Some(self.next_sequence()),
            data: json!({
                "execution_id": execution_id,
                "session_id": session_id,
                "status": "created"
            }),
        });

        self.add_event(&execution_id, SseEvent {
            event_type: "EXECUTION.STATE_CHANGED".to_string(),
            sequence: Some(self.next_sequence()),
            data: json!({
                "status": "running",
                "protocol_version": "1.0"
            }),
        });

        // Simulate assistant response for normal chat (no tool approval needed)
        self.simulate_assistant_response(&execution_id, &message);

        ExecutionCreateResponse {
            execution_id,
            session_id,
            status: "running".to_string(),
        }
    }

    fn simulate_assistant_response(&self, execution_id: &str, user_message: &str) {
        // Check if this message should trigger an approval request
        if user_message.to_lowercase().contains("approval") || user_message.to_lowercase().contains("tool") {
            // Request approval for a tool
            self.request_approval(execution_id, "example_tool", json!({"action": "test"}));
            return;
        }

        // Simulate a simple assistant response for normal chat
        let full_response = format!("I received your message: {}", user_message);

        // Add assistant tokens
        self.add_event(execution_id, SseEvent {
            event_type: "ASSISTANT.TOKEN".to_string(),
            sequence: Some(self.next_sequence()),
            data: json!({
                "token": full_response,
                "sequence_number": self.next_sequence()
            }),
        });

        // Mark as completed
        if let Some(state) = self.executions.lock().unwrap().get_mut(execution_id) {
            state.status = "completed".to_string();
            state.result = Some(full_response.clone());
        }

        self.add_event(execution_id, SseEvent {
            event_type: "EXECUTION.STATE_CHANGED".to_string(),
            sequence: Some(self.next_sequence()),
            data: json!({
                "status": "completed",
                "protocol_version": "1.0"
            }),
        });
    }

    fn get_execution_state(&self, execution_id: &str) -> Option<ExecutionStateResponse> {
        let executions = self.executions.lock().unwrap();
        executions.get(execution_id).map(|state| ExecutionStateResponse {
            execution_id: state.execution_id.clone(),
            status: state.status.clone(),
            principal_id: "user-123".to_string(),
            session_id: state.session_id.clone(),
            pending_approval: state.pending_approval_id.is_some(),
            result_available: state.status == "completed",
            created_at: chrono::Utc::now(),
            updated_at: Some(chrono::Utc::now()),
            completed_at: if state.status == "completed" { Some(chrono::Utc::now()) } else { None },
            error: None,
        })
    }

    fn request_approval(&self, execution_id: &str, tool_name: &str, tool_args: Value) -> String {
        let approval_id = format!("approval-{}", self.next_sequence());

        // Update execution state
        if let Some(state) = self.executions.lock().unwrap().get_mut(execution_id) {
            state.status = "waiting_approval".to_string();
            state.pending_approval_id = Some(approval_id.clone());
        }

        // Add approval event
        self.add_event(execution_id, SseEvent {
            event_type: "APPROVAL.REQUESTED".to_string(),
            sequence: Some(self.next_sequence()),
            data: json!({
                "approval_id": approval_id,
                "tool_name": tool_name,
                "tool_args": tool_args,
                "timeout_seconds": 300
            }),
        });

        // Store approval state
        self.approvals.lock().unwrap().insert(approval_id.clone(), ApprovalState {
            approval_id: approval_id.clone(),
            execution_id: execution_id.to_string(),
            tool_name: tool_name.to_string(),
            tool_args,
            resolved: false,
            decision: None,
            reason: None,
        });

        approval_id
    }

    fn resolve_approval(&self, approval_id: &str, decision: ApprovalDecision, reason: Option<Vec<String>>) {
        if let Some(approval) = self.approvals.lock().unwrap().get_mut(approval_id) {
            approval.resolved = true;
            approval.decision = Some(decision.clone());
            approval.reason = reason;

            // Update execution state
            if let Some(state) = self.executions.lock().unwrap().get_mut(&approval.execution_id) {
                state.pending_approval_id = None;
                match decision {
                    ApprovalDecision::Allow => {
                        state.status = "running".to_string();
                        // Simulate tool execution and completion
                        self.add_event(&approval.execution_id, SseEvent {
                            event_type: "TOOL.COMPLETED".to_string(),
                            sequence: Some(self.next_sequence()),
                            data: json!({
                                "tool_name": approval.tool_name,
                                "result": "Tool executed successfully"
                            }),
                        });

                        self.add_event(&approval.execution_id, SseEvent {
                            event_type: "ASSISTANT.TOKEN".to_string(),
                            sequence: Some(self.next_sequence()),
                            data: json!({
                                "token": "The tool completed successfully. ",
                                "sequence_number": self.next_sequence()
                            }),
                        });

                        self.add_event(&approval.execution_id, SseEvent {
                            event_type: "ASSISTANT.TOKEN".to_string(),
                            sequence: Some(self.next_sequence()),
                            data: json!({
                                "token": "Is there anything else I can help with?",
                                "sequence_number": self.next_sequence()
                            }),
                        });

                        state.status = "completed".to_string();
                        state.result = Some("Task completed".to_string());

                        self.add_event(&approval.execution_id, SseEvent {
                            event_type: "EXECUTION.STATE_CHANGED".to_string(),
                            sequence: Some(self.next_sequence()),
                            data: json!({
                                "status": "completed",
                                "protocol_version": "1.0"
                            }),
                        });
                    }
                    ApprovalDecision::Deny => {
                        state.status = "cancelled".to_string();
                        self.add_event(&approval.execution_id, SseEvent {
                            event_type: "EXECUTION.STATE_CHANGED".to_string(),
                            sequence: Some(self.next_sequence()),
                            data: json!({
                                "status": "cancelled",
                                "protocol_version": "1.0"
                            }),
                        });
                    }
                }
            }
        }
    }

    fn get_events(&self, execution_id: &str, after: u64) -> Vec<SseEvent> {
        let events = self.events.lock().unwrap();
        events.get(execution_id)
            .map(|evs| evs.iter()
                .filter(|e| e.sequence.map_or(false, |s| s > after))
                .cloned()
                .collect())
            .unwrap_or_default()
    }
}

async fn create_execution_handler(
    State(backend): State<MockBackend>,
    Json(request): Json<ExecutionCreateRequest>,
) -> Response {
    let response = backend.create_execution(request);
    Json(response).into_response()
}

async fn get_execution_state_handler(
    State(backend): State<MockBackend>,
    Path(execution_id): Path<String>,
) -> Response {
    if let Some(state) = backend.get_execution_state(&execution_id) {
        Json(state).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn get_events_handler(
    State(backend): State<MockBackend>,
    Path(execution_id): Path<String>,
    Query(query): Query<EventsCursorRequest>,
) -> Response {
    let after = query.after;
    let events = backend.get_events(&execution_id, after);

    // Check for cursor expiry
    let all_events = backend.events.lock().unwrap();
    if let Some(evs) = all_events.get(&execution_id) {
        let earliest = evs.first().and_then(|e| e.sequence).unwrap_or(0);
        if after > 0 && after < earliest {
            let response = CursorExpiredResponse {
                error: "CURSOR_EXPIRED".to_string(),
                message: "Cursor expired, please reconnect with valid cursor".to_string(),
                earliest_sequence: earliest,
                latest_sequence: evs.last().and_then(|e| e.sequence).unwrap_or(earliest),
            };
            return (StatusCode::GONE, Json(response)).into_response();
        }
    }

    // Return JSON format with events array (expected by connect_json_poll_once)
    // The transport expects each event to have: { "sequence": N, "data": { "event_type": "...", ... } }
    // So we need to include event_type inside the data object
    let events_json: Vec<Value> = events.into_iter().map(|event| {
        let mut data = event.data;
        // Ensure event_type is inside data (required by transport's connect_json_poll_once)
        if let Value::Object(ref mut map) = data {
            map.insert("event_type".to_string(), Value::String(event.event_type));
        }
        json!({
            "sequence": event.sequence,
            "data": data
        })
    }).collect();

    Json(json!({
        "events": events_json
    })).into_response()
}

async fn approval_handler(
    State(backend): State<MockBackend>,
    Path((execution_id, approval_id)): Path<(String, String)>,
    Json(payload): Json<Value>,
) -> Response {
    let decision_str = payload["decision"].as_str().unwrap_or("");
    let reason = payload["reason"].as_array().map(|arr| {
        arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()
    });

    let decision = match decision_str {
        "allow" => ApprovalDecision::Allow,
        "deny" => ApprovalDecision::Deny,
        _ => ApprovalDecision::Deny,
    };

    backend.resolve_approval(&approval_id, decision, reason);
    StatusCode::OK.into_response()
}

async fn protocol_negotiate_handler() -> Response {
    Json(json!({
        "supported": true,
        "server_version": "1.0"
    })).into_response()
}

fn create_test_app(backend: MockBackend) -> Router {
    Router::new()
        .route("/protocol/negotiate", post(protocol_negotiate_handler))
        .route("/executions", post(create_execution_handler))
        .route("/executions/:id", get(get_execution_state_handler))
        .route("/executions/:id/events", get(get_events_handler))
        .route("/executions/:id/approval/:approval_id", post(approval_handler))
        .with_state(backend)
}

// =============================================================================
// Integration Tests
// =============================================================================

#[tokio::test]
async fn test_two_messages_two_replies() {
    // Start mock backend server
    let backend = MockBackend::new();
    let app = create_test_app(backend.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Give server time to start
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Create transport
    let config = TransportConfig {
        base_url: base_url.clone(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        ..Default::default()
    };
    let transport = Transport::new(config).unwrap();

    // Negotiate protocol
    let version = transport.negotiate_version().await.unwrap();
    assert_eq!(version.server_version, "1.0");

    // Create first execution (first message)
    let request1 = ExecutionCreateRequest {
        message: "Hello, first message".to_string(),
        session_id: None,
        conversation: None,
        idempotency_key: None,
    };
    let response1 = transport.create_execution(request1).await.unwrap();
    let exec_id1 = response1.execution_id.clone();
    let session_id = response1.session_id.clone();

    // Poll for events for first execution
    let events1 = poll_until_completed(&transport, &base_url, &exec_id1, 10).await;
    assert!(!events1.is_empty(), "Should have received events for first message");

    // Verify we got assistant tokens
    let assistant_tokens: Vec<_> = events1.iter()
        .filter_map(|e| e.as_ref().ok())
        .filter(|e| e.event_type == "ASSISTANT.TOKEN")
        .collect();
    assert!(!assistant_tokens.is_empty(), "Should have received assistant tokens for first message");

    // Create second execution (second message, same session)
    let request2 = ExecutionCreateRequest {
        message: "Hello, second message".to_string(),
        session_id: Some(session_id.clone()),
        conversation: None,
        idempotency_key: None,
    };
    let response2 = transport.create_execution(request2).await.unwrap();
    let exec_id2 = response2.execution_id.clone();

    // Poll for events for second execution
    let events2 = poll_until_completed(&transport, &base_url, &exec_id2, 10).await;
    assert!(!events2.is_empty(), "Should have received events for second message");

    // Verify we got assistant tokens for second message
    let assistant_tokens2: Vec<_> = events2.iter()
        .filter_map(|e| e.as_ref().ok())
        .filter(|e| e.event_type == "ASSISTANT.TOKEN")
        .collect();
    assert!(!assistant_tokens2.is_empty(), "Should have received assistant tokens for second message");

    // Verify both executions completed
    let state1 = transport.get_execution_state(&exec_id1).await.unwrap();
    assert_eq!(state1.status, "completed");

    let state2 = transport.get_execution_state(&exec_id2).await.unwrap();
    assert_eq!(state2.status, "completed");
}

#[tokio::test]
async fn test_approval_requested_and_resolved() {
    // Start mock backend server
    let backend = MockBackend::new();
    let app = create_test_app(backend.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    tokio::time::sleep(Duration::from_millis(100)).await;

    // Create transport
    let config = TransportConfig {
        base_url: base_url.clone(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        ..Default::default()
    };
    let transport = Transport::new(config).unwrap();

    // Negotiate protocol
    let version = transport.negotiate_version().await.unwrap();
    assert_eq!(version.server_version, "1.0");

    // Create execution that will request approval
    let request = ExecutionCreateRequest {
        message: "Please run a tool that needs approval".to_string(),
        session_id: None,
        conversation: None,
        idempotency_key: None,
    };
    let response = transport.create_execution(request).await.unwrap();
    let exec_id = response.execution_id.clone();

    // Poll for events - should get approval request
    let events = poll_until_approval(&transport, &base_url, &exec_id, 10).await;

    // Verify we got an approval request event
    let approval_events: Vec<_> = events.iter()
        .filter_map(|e| e.as_ref().ok())
        .filter(|e| e.event_type == "APPROVAL.REQUESTED")
        .collect();
    assert!(!approval_events.is_empty(), "Should have received approval request");

    // Extract approval_id from the event
    let approval_id = approval_events[0].data["approval_id"].as_str().unwrap().to_string();

    // Send approval decision (allow)
    transport.send_approval_decision(&exec_id, &approval_id, ApprovalDecision::Allow, None).await.unwrap();

    // Continue polling until completed
    let more_events = poll_until_completed(&transport, &base_url, &exec_id, 10).await;

    // Verify execution completed after approval
    let state = transport.get_execution_state(&exec_id).await.unwrap();
    assert_eq!(state.status, "completed");

    // Verify we got assistant tokens after approval
    let all_events: Vec<_> = events.into_iter().chain(more_events).collect();
    let assistant_tokens: Vec<_> = all_events.iter()
        .filter_map(|e| e.as_ref().ok())
        .filter(|e| e.event_type == "ASSISTANT.TOKEN")
        .collect();
    assert!(!assistant_tokens.is_empty(), "Should have received assistant tokens after approval");
}

#[tokio::test]
async fn test_approval_denied() {
    let backend = MockBackend::new();
    let app = create_test_app(backend.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{}", port);

    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    tokio::time::sleep(Duration::from_millis(100)).await;

    let config = TransportConfig {
        base_url: base_url.clone(),
        connect_timeout: Duration::from_secs(5),
        request_timeout: Duration::from_secs(30),
        ..Default::default()
    };
    let transport = Transport::new(config).unwrap();

    let version = transport.negotiate_version().await.unwrap();
    assert_eq!(version.server_version, "1.0");

    let request = ExecutionCreateRequest {
        message: "Please run a tool that needs approval".to_string(),
        session_id: None,
        conversation: None,
        idempotency_key: None,
    };
    let response = transport.create_execution(request).await.unwrap();
    let exec_id = response.execution_id.clone();

    // Poll for approval request
    let events = poll_until_approval(&transport, &base_url, &exec_id, 10).await;

    let approval_events: Vec<_> = events.iter()
        .filter_map(|e| e.as_ref().ok())
        .filter(|e| e.event_type == "APPROVAL.REQUESTED")
        .collect();
    assert!(!approval_events.is_empty());

    let approval_id = approval_events[0].data["approval_id"].as_str().unwrap().to_string();

    // Send denial
    transport.send_approval_decision(&exec_id, &approval_id, ApprovalDecision::Deny, Some(vec!["User denied".to_string()])).await.unwrap();

    // Poll a bit more
    let more_events = poll_until_completed(&transport, &base_url, &exec_id, 5).await;

    // Verify execution was cancelled
    let state = transport.get_execution_state(&exec_id).await.unwrap();
    assert_eq!(state.status, "cancelled");
}

// =============================================================================
// Helper Functions
// =============================================================================

async fn poll_until_completed(
    transport: &Transport,
    base_url: &str,
    execution_id: &str,
    max_polls: usize,
) -> Vec<Result<SseEvent, TransportError>> {
    let mut after_sequence = 0u64;
    let mut all_events = Vec::new();
    let poll_interval = Duration::from_millis(100);

    for _ in 0..max_polls {
        match transport
            .connect_json_poll_once(&format!("{}/executions/{}/events", base_url, execution_id), after_sequence)
            .await
        {
            Ok(mut stream) => {
                let mut events = Vec::new();
                let mut events_received = false;

                while let Some(result) = stream.next().await {
                    events_received = true;
                    events.push(result);
                }

                if !events.is_empty() {
                    // Update cursor
                    for event in &events {
                        if let Ok(e) = event {
                            after_sequence = after_sequence.max(e.sequence.unwrap_or(0));
                        }
                    }
                    all_events.extend(events);

                    // Check if completed
                    let completed = all_events.iter()
                        .filter_map(|e| e.as_ref().ok())
                        .any(|e| e.event_type == "EXECUTION.STATE_CHANGED"
                            && e.data.get("status").and_then(|s| s.as_str()) == Some("completed"));

                    if completed {
                        break;
                    }
                }

                if !events_received {
                    tokio::time::sleep(poll_interval).await;
                }
            }
            Err(e) => {
                all_events.push(Err(e));
                tokio::time::sleep(poll_interval).await;
            }
        }
    }

    all_events
}

async fn poll_until_approval(
    transport: &Transport,
    base_url: &str,
    execution_id: &str,
    max_polls: usize,
) -> Vec<Result<SseEvent, TransportError>> {
    let mut after_sequence = 0u64;
    let mut all_events = Vec::new();
    let poll_interval = Duration::from_millis(100);

    for _ in 0..max_polls {
        match transport
            .connect_json_poll_once(&format!("{}/executions/{}/events", base_url, execution_id), after_sequence)
            .await
        {
            Ok(mut stream) => {
                let mut events = Vec::new();
                let mut events_received = false;

                while let Some(result) = stream.next().await {
                    events_received = true;
                    events.push(result);
                }

                if !events.is_empty() {
                    for event in &events {
                        if let Ok(e) = event {
                            after_sequence = after_sequence.max(e.sequence.unwrap_or(0));
                        }
                    }
                    all_events.extend(events);

                    // Check if approval requested
                    let has_approval = all_events.iter()
                        .filter_map(|e| e.as_ref().ok())
                        .any(|e| e.event_type == "APPROVAL.REQUESTED");

                    if has_approval {
                        break;
                    }
                }

                if !events_received {
                    tokio::time::sleep(poll_interval).await;
                }
            }
            Err(e) => {
                all_events.push(Err(e));
                tokio::time::sleep(poll_interval).await;
            }
        }
    }

    all_events
}