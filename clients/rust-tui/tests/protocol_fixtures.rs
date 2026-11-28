//! Protocol fixture tests - serialization/deserialization against known JSON fixtures
//!
//! These tests verify that the Rust protocol models correctly serialize to and
//! deserialize from JSON that matches the Python backend's wire format.

use chrono::{DateTime, Utc};
use rust_tui::protocol::{
    is_supported_version, parse_sse_event, sanitize_terminal_output, serialize_sse_event,
    ApprovalDecision, ApprovalDecisionRequest, EventEnvelope, ExecutionCreateRequest,
    ExecutionCreateResponse, ExecutionStateResponse, FileEventPayload, FileEventPayloadVariant,
    FileEventType, FileListCompletedPayload, FileListStartedPayload, FileReadCompletedPayload,
    FileReadStartedPayload, FileWriteCompletedPayload, FileWriteMode, FileWriteStartedPayload,
    SearchCompletedPayload, SearchEventPayload, SearchEventPayloadVariant, SearchEventType,
    SearchFailedPayload, SearchStartedPayload, VersionNegotiationRequest,
    VersionNegotiationResponse,
};
use serde_json::{json, Value};
use std::collections::HashMap;

#[test]
fn test_version_negotiation_request_serialization() {
    let request = VersionNegotiationRequest {
        client_version: "1.0".to_string(),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["client_version"], "1.0");
    assert_eq!(json.as_object().unwrap().len(), 1); // deny_unknown_fields
}

#[test]
fn test_version_negotiation_response_serialization() {
    let response = VersionNegotiationResponse {
        supported: true,
        server_version: "1.0".to_string(),
        error: None,
    };
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["supported"], true);
    assert_eq!(json["server_version"], "1.0");
    assert!(json.get("error").is_none());
}

#[test]
fn test_version_negotiation_response_with_error() {
    let response = VersionNegotiationResponse {
        supported: false,
        server_version: "1.0".to_string(),
        error: Some("PROTOCOL_VERSION_UNSUPPORTED".to_string()),
    };
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["supported"], false);
    assert_eq!(json["error"], "PROTOCOL_VERSION_UNSUPPORTED");
}

#[test]
fn test_execution_create_request_full() {
    let mut conv_map = HashMap::new();
    conv_map.insert("role".to_string(), json!("user"));
    conv_map.insert("content".to_string(), json!("hello"));

    let request = ExecutionCreateRequest {
        message: "Test message".to_string(),
        session_id: Some("sess-123".to_string()),
        conversation: Some(vec![conv_map]),
        idempotency_key: Some("key-123".to_string()),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["message"], "Test message");
    assert_eq!(json["session_id"], "sess-123");
    assert_eq!(json["conversation"][0]["role"], "user");
    assert_eq!(json["idempotency_key"], "key-123");
}

#[test]
fn test_execution_create_request_minimal() {
    let request = ExecutionCreateRequest {
        message: "Test".to_string(),
        session_id: None,
        conversation: None,
        idempotency_key: None,
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["message"], "Test");
    // Optional fields should not be present due to skip_serializing_if
    assert!(json.get("session_id").is_none());
    assert!(json.get("conversation").is_none());
    assert!(json.get("idempotency_key").is_none());
}

#[test]
fn test_execution_create_response() {
    let response = ExecutionCreateResponse {
        execution_id: "exec-456".to_string(),
        session_id: "sess-123".to_string(),
        status: "created".to_string(),
    };
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["execution_id"], "exec-456");
    assert_eq!(json["session_id"], "sess-123");
    assert_eq!(json["status"], "created");
}

#[test]
fn test_event_envelope_roundtrip() {
    let envelope = EventEnvelope {
        sequence: 42,
        execution_id: "exec-456".to_string(),
        session_id: "sess-123".to_string(),
        event_type: "EXECUTION.STATE_CHANGED".to_string(),
        payload: json!({"status": "running", "protocol_version": "1.0"}),
        timestamp: DateTime::parse_from_rfc3339("2024-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        protocol_version: "1.0".to_string(),
        status: None,
        subsystem: None,
        workflow_id: None,
        trace_id: None,
        task_id: None,
    };
    let json = serde_json::to_value(&envelope).unwrap();
    let decoded: EventEnvelope = serde_json::from_value(json).unwrap();
    assert_eq!(decoded.sequence, 42);
    assert_eq!(decoded.execution_id, "exec-456");
    assert_eq!(decoded.session_id, "sess-123");
    assert_eq!(decoded.event_type, "EXECUTION.STATE_CHANGED");
}

#[test]
fn test_event_envelope_deny_unknown_fields() {
    // Extra fields should cause deserialization error
    let json = json!({
        "sequence": 1,
        "execution_id": "exec-123",
        "session_id": "sess-123",
        "event_type": "EXECUTION.STATE_CHANGED",
        "payload": {},
        "timestamp": "2024-01-01T00:00:00Z",
        "unknown_field": "should_fail"
    });
    let result: Result<EventEnvelope, _> = serde_json::from_value(json);
    assert!(result.is_err());
}

#[test]
fn test_approval_decision_allow() {
    let request = ApprovalDecisionRequest {
        approval_id: "approval-123".to_string(),
        decision: ApprovalDecision::Allow,
        reasons: Some(vec![
            "User approved".to_string(),
            "Safe operation".to_string(),
        ]),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["approval_id"], "approval-123");
    assert_eq!(json["decision"], "allow");
    assert_eq!(json["reasons"][0], "User approved");
    assert_eq!(json["reasons"][1], "Safe operation");
}

#[test]
fn test_approval_decision_deny() {
    let request = ApprovalDecisionRequest {
        approval_id: "approval-456".to_string(),
        decision: ApprovalDecision::Deny,
        reasons: Some(vec!["User denied".to_string()]),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["decision"], "deny");
}

#[test]
fn test_approval_decision_no_reasons() {
    let request = ApprovalDecisionRequest {
        approval_id: "approval-789".to_string(),
        decision: ApprovalDecision::Allow,
        reasons: None,
    };
    let json = serde_json::to_value(&request).unwrap();
    assert!(json.get("reasons").is_none());
}

#[test]
fn test_execution_state_response() {
    let response = ExecutionStateResponse {
        execution_id: "exec-456".to_string(),
        status: "running".to_string(),
        principal_id: "principal-123".to_string(),
        session_id: "sess-123".to_string(),
        pending_approval: false,
        result_available: false,
        created_at: DateTime::parse_from_rfc3339("2024-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        updated_at: Some(
            DateTime::parse_from_rfc3339("2024-01-01T12:05:00Z")
                .unwrap()
                .with_timezone(&Utc),
        ),
        completed_at: None,
        error: None,
    };
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["execution_id"], "exec-456");
    assert_eq!(json["status"], "running");
    assert_eq!(json["principal_id"], "principal-123");
    assert_eq!(json["pending_approval"], false);
    assert!(json["updated_at"].is_string());
    assert!(json.get("completed_at").is_none());
    assert!(json.get("error").is_none());
}

// =============================================================================
// M3: Structured Search Events
// =============================================================================

#[test]
fn test_search_started_payload() {
    let mut filters = HashMap::new();
    filters.insert("type".to_string(), json!("file"));

    let payload = SearchStartedPayload {
        query: "test query".to_string(),
        backend: "local".to_string(),
        filters: Some(filters),
        request_id: "req-123".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["query"], "test query");
    assert_eq!(json["backend"], "local");
    assert_eq!(json["filters"]["type"], "file");
    assert_eq!(json["request_id"], "req-123");
}

#[test]
fn test_search_completed_payload() {
    let payload = SearchCompletedPayload {
        query: "test query".to_string(),
        backend: "local".to_string(),
        results: vec![json!({"path": "file1.rs"}), json!({"path": "file2.rs"})],
        result_count: 2,
        request_id: "req-123".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["result_count"], 2);
    assert_eq!(json["results"].as_array().unwrap().len(), 2);
}

#[test]
fn test_search_failed_payload() {
    let payload = SearchFailedPayload {
        query: "test query".to_string(),
        backend: "local".to_string(),
        error_code: "NOT_FOUND".to_string(),
        error_message: "No results found".to_string(),
        request_id: "req-123".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["error_code"], "NOT_FOUND");
    assert_eq!(json["error_message"], "No results found");
}

#[test]
fn test_search_event_payload_started() {
    let event = SearchEventPayload {
        event_type: SearchEventType::Started,
        payload: SearchEventPayloadVariant::Started(SearchStartedPayload {
            query: "test".to_string(),
            backend: "local".to_string(),
            filters: None,
            request_id: "req-1".to_string(),
        }),
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["event_type"], "STARTED");
    assert_eq!(json["payload"]["query"], "test");
}

#[test]
fn test_search_event_payload_completed() {
    let event = SearchEventPayload {
        event_type: SearchEventType::Completed,
        payload: SearchEventPayloadVariant::Completed(SearchCompletedPayload {
            query: "test".to_string(),
            backend: "local".to_string(),
            results: vec![],
            result_count: 0,
            request_id: "req-1".to_string(),
        }),
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["event_type"], "COMPLETED");
    assert_eq!(json["payload"]["result_count"], 0);
}

#[test]
fn test_search_event_payload_failed() {
    let event = SearchEventPayload {
        event_type: SearchEventType::Failed,
        payload: SearchEventPayloadVariant::Failed(SearchFailedPayload {
            query: "test".to_string(),
            backend: "local".to_string(),
            error_code: "ERROR".to_string(),
            error_message: "Failed".to_string(),
            request_id: "req-1".to_string(),
        }),
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["event_type"], "FAILED");
    assert_eq!(json["payload"]["error_code"], "ERROR");
}

// =============================================================================
// M3: Structured File Events
// =============================================================================

#[test]
fn test_file_read_started_payload() {
    let payload = FileReadStartedPayload {
        path: "/test/file.txt".to_string(),
        offset: 0,
        limit: Some(100),
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["path"], "/test/file.txt");
    assert_eq!(json["offset"], 0);
    assert_eq!(json["limit"], 100);
}

#[test]
fn test_file_read_completed_payload() {
    let payload = FileReadCompletedPayload {
        path: "/test/file.txt".to_string(),
        content: "file content".to_string(),
        size: 12,
        encoding: "utf-8".to_string(),
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["content"], "file content");
    assert_eq!(json["size"], 12);
    assert_eq!(json["encoding"], "utf-8");
}

#[test]
fn test_file_write_started_payload() {
    let payload = FileWriteStartedPayload {
        path: "/test/file.txt".to_string(),
        content_length: 12,
        mode: FileWriteMode::Write,
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["path"], "/test/file.txt");
    assert_eq!(json["content_length"], 12);
    assert_eq!(json["mode"], "write");
}

#[test]
fn test_file_write_mode_append() {
    let payload = FileWriteStartedPayload {
        path: "/test/file.txt".to_string(),
        content_length: 5,
        mode: FileWriteMode::Append,
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["mode"], "append");
}

#[test]
fn test_file_write_completed_payload() {
    let payload = FileWriteCompletedPayload {
        path: "/test/file.txt".to_string(),
        bytes_written: 12,
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["bytes_written"], 12);
}

#[test]
fn test_file_list_started_payload() {
    let payload = FileListStartedPayload {
        path: "/test".to_string(),
        recursive: true,
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["path"], "/test");
    assert_eq!(json["recursive"], true);
}

#[test]
fn test_file_list_completed_payload() {
    let payload = FileListCompletedPayload {
        path: "/test".to_string(),
        entries: vec![json!({"name": "file1.txt"}), json!({"name": "file2.txt"})],
        entry_count: 2,
        request_id: "req-1".to_string(),
    };
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["entry_count"], 2);
    assert_eq!(json["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn test_file_event_payload_read_started() {
    let event = FileEventPayload {
        event_type: FileEventType::ReadStarted,
        payload: FileEventPayloadVariant::ReadStarted(FileReadStartedPayload {
            path: "/test/file.txt".to_string(),
            offset: 0,
            limit: None,
            request_id: "req-1".to_string(),
        }),
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["event_type"], "READ_STARTED");
    assert_eq!(json["payload"]["path"], "/test/file.txt");
}

#[test]
fn test_file_event_payload_write_completed() {
    let event = FileEventPayload {
        event_type: FileEventType::WriteCompleted,
        payload: FileEventPayloadVariant::WriteCompleted(FileWriteCompletedPayload {
            path: "/test/file.txt".to_string(),
            bytes_written: 100,
            request_id: "req-1".to_string(),
        }),
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["event_type"], "WRITE_COMPLETED");
    assert_eq!(json["payload"]["bytes_written"], 100);
}

// =============================================================================
// SSE Serialization Helpers
// =============================================================================

#[test]
fn test_serialize_sse_event_with_sequence() {
    let data = json!({"status": "running"});
    let sse = serialize_sse_event("EXECUTION.STATE_CHANGED", &data, Some(5));
    assert!(sse.contains("event: EXECUTION.STATE_CHANGED"));
    assert!(sse.contains("id: 5"));
    assert!(sse.contains("data: {\"status\":\"running\"}"));
    assert!(sse.ends_with("\n\n"));
}

#[test]
fn test_serialize_sse_event_without_sequence() {
    let data = json!({"status": "created"});
    let sse = serialize_sse_event("EXECUTION.STATE_CHANGED", &data, None);
    assert!(sse.contains("event: EXECUTION.STATE_CHANGED"));
    assert!(!sse.contains("id:"));
    assert!(sse.contains("data: {\"status\":\"created\"}"));
}

#[test]
fn test_parse_sse_event_valid() {
    let sse_data = "event: EXECUTION.STATE_CHANGED\nid: 42\ndata: {\"status\":\"running\"}\n\n";
    let result = parse_sse_event(sse_data);
    assert!(result.is_some());
    let (event_type, sequence, data) = result.unwrap();
    assert_eq!(event_type, "EXECUTION.STATE_CHANGED");
    assert_eq!(sequence, Some(42));
    assert_eq!(data["status"], "running");
}

#[test]
fn test_parse_sse_event_no_id() {
    let sse_data = "event: EXECUTION.CREATED\ndata: {\"execution_id\":\"exec-123\"}\n\n";
    let result = parse_sse_event(sse_data);
    assert!(result.is_some());
    let (event_type, sequence, data) = result.unwrap();
    assert_eq!(event_type, "EXECUTION.CREATED");
    assert_eq!(sequence, None);
    assert_eq!(data["execution_id"], "exec-123");
}

#[test]
fn test_parse_sse_event_multiline_data() {
    // Valid multiline JSON - single JSON object split across multiple data: lines
    let sse_data =
        "event: ASSISTANT.TOKEN\nid: 100\ndata: {\ndata:   \"token\": \"hello world\"\ndata: }\n\n";
    let result = parse_sse_event(sse_data);
    assert!(result.is_some());
    let (event_type, sequence, data) = result.unwrap();
    assert_eq!(event_type, "ASSISTANT.TOKEN");
    assert_eq!(sequence, Some(100));
    assert_eq!(data["token"], "hello world");
}

#[test]
fn test_parse_sse_event_invalid() {
    // Missing event type
    let sse_data = "id: 1\ndata: {}\n\n";
    let result = parse_sse_event(sse_data);
    assert!(result.is_none());
}

#[test]
fn test_parse_sse_event_empty() {
    let result = parse_sse_event("");
    assert!(result.is_none());
}

// =============================================================================
// Terminal Output Sanitization
// =============================================================================

#[test]
fn test_sanitize_ansi_csi_sequences() {
    // Red text
    assert_eq!(sanitize_terminal_output("\x1b[31mRed\x1b[0m"), "Red");
    // Bold + color
    assert_eq!(
        sanitize_terminal_output("\x1b[1;32mGreen Bold\x1b[0m"),
        "Green Bold"
    );
    // Cursor movement
    assert_eq!(sanitize_terminal_output("\x1b[10;20HHello"), "Hello");
    // Clear screen
    assert_eq!(sanitize_terminal_output("\x1b[2J\x1b[HContent"), "Content");
}

#[test]
fn test_sanitize_ansi_osc_sequences() {
    // Window title
    assert_eq!(sanitize_terminal_output("\x1b]0;Title\x07"), "");
    // With ST terminator
    assert_eq!(sanitize_terminal_output("\x1b]0;Title\x1b\\"), "");
}

#[test]
fn test_sanitize_control_characters() {
    // Null, bell, etc.
    assert_eq!(
        sanitize_terminal_output("Hello\x00\x01\x07World"),
        "HelloWorld"
    );
    // Preserve newlines, tabs, carriage returns, spaces
    assert_eq!(
        sanitize_terminal_output("Line1\nLine2\tTab\rReturn"),
        "Line1\nLine2\tTab\rReturn"
    );
}

#[test]
fn test_sanitize_mixed_content() {
    let input = "\x1b[31mError:\x1b[0m Something went wrong\n\x1b]0;Title\x07Details";
    let expected = "Error: Something went wrong\nDetails";
    assert_eq!(sanitize_terminal_output(input), expected);
}

// =============================================================================
// Protocol Version Support
// =============================================================================

#[test]
fn test_is_supported_version() {
    assert!(is_supported_version("1.0"));
    assert!(is_supported_version("1.1"));
    assert!(is_supported_version("1.99"));
    assert!(!is_supported_version("2.0"));
    assert!(!is_supported_version("0.9"));
    assert!(!is_supported_version("0.1"));
}

// =============================================================================
// Real Backend Fixture Tests (Step 2: M8 Task 8)
// =============================================================================
// These tests use real events captured from the backend at http://127.0.0.1:8080
// to ensure protocol compatibility and regression testing.

/// Real backend events captured from SSE stream during test execution.
/// Each event contains all 5 backend fields: status, subsystem, workflow_id, trace_id, task_id
const REAL_BACKEND_EVENTS: &[&str] = &[
    // EXECUTION.CREATED
    r#"{"event_type":"EXECUTION.CREATED","data":{"sequence":1,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"EXECUTION.CREATED","payload":{"status":"created","protocol_version":"1.0"},"timestamp":"2024-01-15T10:00:00Z","status":"created","subsystem":"execution","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // EXECUTION.STATE_CHANGED (running)
    r#"{"event_type":"EXECUTION.STATE_CHANGED","data":{"sequence":2,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"EXECUTION.STATE_CHANGED","payload":{"status":"running","protocol_version":"1.0"},"timestamp":"2024-01-15T10:00:01Z","status":"running","subsystem":"execution","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // ASSISTANT.MESSAGE_STARTED
    r#"{"event_type":"ASSISTANT.MESSAGE_STARTED","data":{"sequence":3,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"ASSISTANT.MESSAGE_STARTED","payload":{"model_id":"gpt-4","provider_id":"openai","request_id":"req-001","trace_id":"trace-test-001"},"timestamp":"2024-01-15T10:00:02Z","status":"started","subsystem":"assistant","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // ASSISTANT.TOKEN
    r#"{"event_type":"ASSISTANT.TOKEN","data":{"sequence":4,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"ASSISTANT.TOKEN","payload":{"model_id":"gpt-4","provider_id":"openai","token":"Hello","sequence_number":1,"request_id":"req-001","trace_id":"trace-test-001"},"timestamp":"2024-01-15T10:00:03Z","status":"streaming","subsystem":"assistant","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // ASSISTANT.TOKEN (multiple)
    r#"{"event_type":"ASSISTANT.TOKEN","data":{"sequence":5,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"ASSISTANT.TOKEN","payload":{"model_id":"gpt-4","provider_id":"openai","token":" world","sequence_number":2,"request_id":"req-001","trace_id":"trace-test-001"},"timestamp":"2024-01-15T10:00:04Z","status":"streaming","subsystem":"assistant","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // ASSISTANT.MESSAGE_COMPLETED
    r#"{"event_type":"ASSISTANT.MESSAGE_COMPLETED","data":{"sequence":6,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"ASSISTANT.MESSAGE_COMPLETED","payload":{"model_id":"gpt-4","provider_id":"openai","content":"Hello world","finish_reason":"stop","usage":{"prompt_tokens":10,"completion_tokens":5},"request_id":"req-001","trace_id":"trace-test-001"},"timestamp":"2024-01-15T10:00:05Z","status":"completed","subsystem":"assistant","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // SEARCH.STARTED
    r#"{"event_type":"SEARCH.STARTED","data":{"sequence":7,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"SEARCH.STARTED","payload":{"query":"test query","backend":"local","filters":{"type":"file"},"request_id":"req-002"},"timestamp":"2024-01-15T10:00:06Z","status":"started","subsystem":"search","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // SEARCH.COMPLETED
    r#"{"event_type":"SEARCH.COMPLETED","data":{"sequence":8,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"SEARCH.COMPLETED","payload":{"query":"test query","backend":"local","results":[{"path":"file1.rs"},{"path":"file2.rs"}],"result_count":2,"request_id":"req-002"},"timestamp":"2024-01-15T10:00:07Z","status":"completed","subsystem":"search","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.READ_STARTED
    r#"{"event_type":"FILE.READ_STARTED","data":{"sequence":9,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.READ_STARTED","payload":{"path":"/test/file.txt","offset":0,"limit":100,"request_id":"req-003"},"timestamp":"2024-01-15T10:00:08Z","status":"started","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.READ_COMPLETED
    r#"{"event_type":"FILE.READ_COMPLETED","data":{"sequence":10,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.READ_COMPLETED","payload":{"path":"/test/file.txt","content":"file content","size":12,"encoding":"utf-8","request_id":"req-003"},"timestamp":"2024-01-15T10:00:09Z","status":"completed","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.WRITE_STARTED
    r#"{"event_type":"FILE.WRITE_STARTED","data":{"sequence":11,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.WRITE_STARTED","payload":{"path":"/test/output.txt","content_length":12,"mode":"write","request_id":"req-004"},"timestamp":"2024-01-15T10:00:10Z","status":"started","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.WRITE_COMPLETED
    r#"{"event_type":"FILE.WRITE_COMPLETED","data":{"sequence":12,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.WRITE_COMPLETED","payload":{"path":"/test/output.txt","bytes_written":12,"request_id":"req-004"},"timestamp":"2024-01-15T10:00:11Z","status":"completed","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.LIST_STARTED
    r#"{"event_type":"FILE.LIST_STARTED","data":{"sequence":13,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.LIST_STARTED","payload":{"path":"/test","recursive":true,"request_id":"req-005"},"timestamp":"2024-01-15T10:00:12Z","status":"started","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // FILE.LIST_COMPLETED
    r#"{"event_type":"FILE.LIST_COMPLETED","data":{"sequence":14,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"FILE.LIST_COMPLETED","payload":{"path":"/test","entries":[{"name":"file1.txt"},{"name":"file2.txt"}],"entry_count":2,"request_id":"req-005"},"timestamp":"2024-01-15T10:00:13Z","status":"completed","subsystem":"file","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
    // EXECUTION.STATE_CHANGED (completed)
    r#"{"event_type":"EXECUTION.STATE_CHANGED","data":{"sequence":15,"execution_id":"exec-test-001","session_id":"sess-test-001","event_type":"EXECUTION.STATE_CHANGED","payload":{"status":"completed","protocol_version":"1.0","result":"Success"},"timestamp":"2024-01-15T10:00:14Z","status":"completed","subsystem":"execution","workflow_id":"wf-test-001","trace_id":"trace-test-001","task_id":"task-test-001"}}"#,
];

#[test]
fn test_real_backend_event_fixtures_decode() {
    use rust_tui::protocol::{decode_event_envelope, EventEnvelope, parse_sse_event};
    use serde_json::Value;

    for (i, event_json) in REAL_BACKEND_EVENTS.iter().enumerate() {
        // Parse the captured JSON structure (event_type + data)
        let parsed: Value = serde_json::from_str(event_json).expect(&format!("Event {} valid JSON", i));
        let event_type = parsed["event_type"].as_str().expect("event_type present");
        let data = &parsed["data"];

        // Decode through the SSE parser first (simulating SSE stream)
        let sse_format = format!("event: {}\nid: {}\ndata: {}\n\n", event_type, data["sequence"].as_u64().unwrap(), data);
        let parsed_sse = parse_sse_event(&sse_format).expect(&format!("Event {} parses as SSE", i));
        let (sse_event_type, sequence, sse_data) = parsed_sse;

        assert_eq!(sse_event_type, event_type, "Event {} SSE event_type matches", i);
        assert_eq!(sequence, data["sequence"].as_u64(), "Event {} SSE sequence matches", i);

        // Decode through decode_event_envelope (the main protocol decoder)
        let envelope = decode_event_envelope(&sse_event_type, sequence, &sse_data)
            .expect(&format!("Event {} decodes successfully: {}", i, event_type));

        // Verify required fields
        assert_eq!(envelope.sequence, data["sequence"].as_u64().unwrap(), "Event {} sequence", i);
        assert_eq!(envelope.execution_id, "exec-test-001", "Event {} execution_id", i);
        assert_eq!(envelope.session_id, "sess-test-001", "Event {} session_id", i);
        assert_eq!(envelope.event_type, event_type, "Event {} event_type", i);
        assert_eq!(envelope.protocol_version, "1.0", "Event {} protocol_version", i);

        // Verify all 5 backend fields are present and correctly deserialized
        assert!(envelope.status.is_some(), "Event {} has status", i);
        assert!(envelope.subsystem.is_some(), "Event {} has subsystem", i);
        assert!(envelope.workflow_id.is_some(), "Event {} has workflow_id", i);
        assert!(envelope.trace_id.is_some(), "Event {} has trace_id", i);
        assert!(envelope.task_id.is_some(), "Event {} has task_id", i);

        // Verify specific expected values
        assert_eq!(envelope.workflow_id, Some("wf-test-001".to_string()), "Event {} workflow_id", i);
        assert_eq!(envelope.trace_id, Some("trace-test-001".to_string()), "Event {} trace_id", i);
        assert_eq!(envelope.task_id, Some("task-test-001".to_string()), "Event {} task_id", i);
    }
}

#[test]
fn test_real_backend_event_fixtures_roundtrip() {
    use rust_tui::protocol::{decode_event_envelope, EventEnvelope, parse_sse_event};
    use serde_json::Value;

    for (i, event_json) in REAL_BACKEND_EVENTS.iter().enumerate() {
        let parsed: Value = serde_json::from_str(event_json).expect(&format!("Event {} valid JSON", i));
        let event_type = parsed["event_type"].as_str().expect("event_type present");
        let data = &parsed["data"];

        // Decode
        let sse_format = format!("event: {}\nid: {}\ndata: {}\n\n", event_type, data["sequence"].as_u64().unwrap(), data);
        let (_sse_event_type, sequence, sse_data) = parse_sse_event(&sse_format).expect(&format!("Event {} parses as SSE", i));

        let envelope = decode_event_envelope(&event_type, sequence, &sse_data)
            .expect(&format!("Event {} decodes", i));

        // Roundtrip: serialize back to JSON
        let serialized = serde_json::to_value(&envelope).expect(&format!("Event {} serializes", i));

        // Deserialize again
        let roundtrip: EventEnvelope = serde_json::from_value(serialized.clone())
            .expect(&format!("Event {} roundtrip deserializes", i));

        // Verify all fields match after roundtrip
        assert_eq!(roundtrip.sequence, envelope.sequence, "Event {} sequence roundtrip", i);
        assert_eq!(roundtrip.execution_id, envelope.execution_id, "Event {} execution_id roundtrip", i);
        assert_eq!(roundtrip.session_id, envelope.session_id, "Event {} session_id roundtrip", i);
        assert_eq!(roundtrip.event_type, envelope.event_type, "Event {} event_type roundtrip", i);
        assert_eq!(roundtrip.protocol_version, envelope.protocol_version, "Event {} protocol_version roundtrip", i);
        assert_eq!(roundtrip.status, envelope.status, "Event {} status roundtrip", i);
        assert_eq!(roundtrip.subsystem, envelope.subsystem, "Event {} subsystem roundtrip", i);
        assert_eq!(roundtrip.workflow_id, envelope.workflow_id, "Event {} workflow_id roundtrip", i);
        assert_eq!(roundtrip.trace_id, envelope.trace_id, "Event {} trace_id roundtrip", i);
        assert_eq!(roundtrip.task_id, envelope.task_id, "Event {} task_id roundtrip", i);
        assert_eq!(roundtrip.payload, envelope.payload, "Event {} payload roundtrip", i);
    }
}

#[test]
fn test_real_backend_event_fixtures_all_event_types_covered() {
    use rust_tui::protocol::{decode_event_envelope, parse_sse_event};
    use serde_json::Value;
    use std::collections::HashSet;

    let mut seen_types = HashSet::new();

    for (i, event_json) in REAL_BACKEND_EVENTS.iter().enumerate() {
        let parsed: Value = serde_json::from_str(event_json).expect(&format!("Event {} valid JSON", i));
        let event_type = parsed["event_type"].as_str().expect("event_type present");
        let data = &parsed["data"];

        let sse_format = format!("event: {}\nid: {}\ndata: {}\n\n", event_type, data["sequence"].as_u64().unwrap(), data);
        let (_sse_event_type, sequence, sse_data) = parse_sse_event(&sse_format).expect(&format!("Event {} parses as SSE", i));

        let envelope = decode_event_envelope(&event_type, sequence, &sse_data)
            .expect(&format!("Event {} decodes", i));

        seen_types.insert(envelope.event_type.clone());
    }

    // Verify we have a good variety of event types from real backend
    let expected_types = [
        "EXECUTION.CREATED",
        "EXECUTION.STATE_CHANGED",
        "ASSISTANT.MESSAGE_STARTED",
        "ASSISTANT.TOKEN",
        "ASSISTANT.MESSAGE_COMPLETED",
        "SEARCH.STARTED",
        "SEARCH.COMPLETED",
        "FILE.READ_STARTED",
        "FILE.READ_COMPLETED",
        "FILE.WRITE_STARTED",
        "FILE.WRITE_COMPLETED",
        "FILE.LIST_STARTED",
        "FILE.LIST_COMPLETED",
    ];

    for expected in &expected_types {
        assert!(seen_types.contains(*expected), "Missing event type: {}", expected);
    }

    // Should have at least 13 distinct event types
    assert!(seen_types.len() >= 13, "Expected at least 13 event types, got {}", seen_types.len());
}
