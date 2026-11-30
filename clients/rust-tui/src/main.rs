use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use crossterm::event::{self, Event};
use futures::StreamExt;
/// Main entry point for the Rust TUI client.
///
/// Implements terminal lifecycle, event loop, and integration with
/// transport layer and state machine for Samaktha protocol v1.0.
use rust_tui::protocol::{
    decode_event_envelope, ApprovalDecision, EventEnvelope, ExecutionCreateRequest,
    ExecutionStateResponse,
};
use rust_tui::state::ExecutionStateMachine;
use rust_tui::transport::{create_transport, SseEvent, Transport, TransportError};
use rust_tui::ui::{Ui, UiAction};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::interval;
use tracing::{error, info, warn};
use tracing_subscriber::{EnvFilter, FmtSubscriber};

/// Client type selection
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum ClientType {
    /// Textual TUI client (default)
    Textual,
    /// Rust ratatui TUI client
    Rust,
}

/// Command line arguments
#[derive(Parser, Debug)]
#[command(name = "rust-tui", version, about = "Samaktha Rust TUI Client")]
struct Args {
    /// Backend base URL
    #[arg(short, long, default_value = "http://127.0.0.1:8000")]
    url: String,

    /// Initial message to send
    #[arg(short, long)]
    message: Option<String>,

    /// Session ID to resume
    #[arg(short, long)]
    session: Option<String>,

    /// Idempotency key for execution creation
    #[arg(long)]
    idempotency_key: Option<String>,

    /// Enable debug logging
    #[arg(short, long)]
    debug: bool,

    /// Disable auto-reconnect
    #[arg(long)]
    no_reconnect: bool,

    /// Client type to use (default: textual)
    #[arg(long, value_enum, default_value = "textual")]
    client: ClientType,
}

/// Application state
struct App {
    transport: Arc<Transport>,
    state_machine: ExecutionStateMachine,
    ui: Ui,
    execution_id: Option<String>,
    session_id: Option<String>,
    initial_message: Option<String>,
    idempotency_key: Option<String>,
    reconnect_enabled: bool,
    shutdown: bool,
}

impl App {
    /// Create a new application instance
    async fn new(args: Args) -> Result<Self> {
        let transport = Arc::new(create_transport(&args.url)?);
        let state_machine = ExecutionStateMachine::new();
        let ui = Ui::new()?;

        Ok(Self {
            transport,
            state_machine,
            ui,
            execution_id: None,
            session_id: args.session,
            initial_message: args.message,
            idempotency_key: args.idempotency_key,
            reconnect_enabled: !args.no_reconnect,
            shutdown: false,
        })
    }

    /// Initialize the application
    async fn initialize(&mut self) -> Result<()> {
        info!("Initializing Rust TUI client");

        // Initialize UI
        self.ui.init()?;

        // Negotiate protocol version
        self.ui
            .set_status("Negotiating protocol version...".to_string());
        self.ui.draw()?;

        let version_response = self
            .transport
            .negotiate_version()
            .await
            .context("Protocol version negotiation failed")?;

        info!("Protocol version: {}", version_response.server_version);
        self.ui
            .set_status(format!("Connected (v{})", version_response.server_version));

        // Create execution if message provided
        if let Some(message) = self.initial_message.take() {
            self.ui.set_status("Creating execution...".to_string());
            self.ui.draw()?;

            let request = ExecutionCreateRequest {
                message,
                session_id: self.session_id.clone(),
                conversation: None,
                idempotency_key: self.idempotency_key.clone(),
            };

            let response = self
                .transport
                .create_execution(request)
                .await
                .context("Failed to create execution")?;

            self.execution_id = Some(response.execution_id.clone());
            self.session_id = Some(response.session_id.clone());

            // Initialize state machine from response
            let state_response = ExecutionStateResponse {
                execution_id: response.execution_id,
                status: response.status,
                principal_id: "".to_string(), // Will be filled from events
                session_id: self.session_id.clone().unwrap_or_default(),
                pending_approval: false,
                result_available: false,
                created_at: chrono::Utc::now(),
                updated_at: None,
                completed_at: None,
                error: None,
            };
            self.state_machine
                .initialize_from_response(state_response)?;

            self.ui
                .set_status("Execution created, streaming events...".to_string());
        }

        Ok(())
    }

    /// Run the main event loop
    async fn run(&mut self) -> Result<()> {
        let execution_id = match &self.execution_id {
            Some(id) => id.clone(),
            None => {
                // No execution to stream, just run UI
                return self.run_ui_only().await;
            }
        };

        // Create channels for event communication
        let (event_tx, mut event_rx) =
            mpsc::unbounded_channel::<Result<EventEnvelope, TransportError>>();

        // Spawn SSE event stream task
        let transport = self.transport.clone();
        let exec_id = execution_id.clone();
        let reconnect = self.reconnect_enabled;
        // Shared flag to track if execution reached terminal state
        let execution_completed = Arc::new(AtomicBool::new(false));
        let execution_completed_clone = execution_completed.clone();
        tokio::spawn(async move {
            let mut after_sequence = 0;
            let mut reconnect_attempt = 0u32;
            loop {
                // Check early if execution completed - don't even try to reconnect
                if execution_completed_clone.load(Ordering::Acquire) {
                    info!("Execution already completed, stopping SSE stream task");
                    break;
                }

                match Self::stream_events_with_reconnect(
                    transport.clone(),
                    &exec_id,
                    after_sequence,
                    reconnect,
                )
                .await
                {
                    Ok(mut stream) => {
                        let mut _stream_ended_normally = false;
                        while let Some(result) = stream.next().await {
                            // Check if execution completed before processing next event
                            if execution_completed_clone.load(Ordering::Acquire) {
                                info!("Execution completed during stream processing, stopping");
                                break;
                            }

                            match result {
                                Ok(sse_event) => {
                                    // Decode SSE event into EventEnvelope
                                    match decode_event_envelope(
                                        &sse_event.event_type,
                                        sse_event.sequence,
                                        &sse_event.data,
                                    ) {
                                        Ok(envelope) => {
                                            // Check for terminal execution events directly in SSE task
                                            // This avoids race condition where main loop hasn't processed event yet
                                            if matches!(
                                                envelope.event_type.as_str(),
                                                "EXECUTION.COMPLETED"
                                                    | "EXECUTION.FAILED"
                                                    | "EXECUTION.CANCELLED"
                                            ) {
                                                execution_completed_clone
                                                    .store(true, Ordering::Release);
                                                info!(
                                                    "Terminal event received in SSE stream: {}",
                                                    envelope.event_type
                                                );
                                            }
                                            // Update after_sequence for reconnect cursor
                                            after_sequence = envelope.sequence;
                                            if let Err(e) = event_tx.send(Ok(envelope)) {
                                                warn!("Event channel closed: {}", e);
                                                return;
                                            }
                                        }
                                        Err(e) => {
                                            error!("Failed to decode event: {}", e);
                                            if let Err(_) = event_tx
                                                .send(Err(TransportError::SseError(e.to_string())))
                                            {
                                                return;
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    // Check if execution completed before handling error
                                    if execution_completed_clone.load(Ordering::Acquire) {
                                        info!("Execution completed, not sending error to main loop");
                                        break;
                                    }

                                    // Check for rate limiting (429) - if execution completed, don't reconnect
                                    if let TransportError::HttpError { status, .. } = &e {
                                        if *status == 429 && execution_completed_clone.load(Ordering::Acquire) {
                                            info!("Rate limited but execution completed, stopping SSE stream");
                                            break;
                                        }
                                    }

                                    if let Err(_) = event_tx.send(Err(e)) {
                                        return;
                                    }
                                }
                            }
                        }
                        // Stream ended normally (no more events)
                        _stream_ended_normally = true;
                        // If execution completed, don't reconnect
                        if execution_completed_clone.load(Ordering::Acquire) {
                            info!("Execution completed, stopping SSE stream");
                            break;
                        }
                    }
                    Err(e) => {
                        // Check if execution completed before handling error
                        if execution_completed_clone.load(Ordering::Acquire) {
                            info!("Execution completed, stopping SSE stream after error");
                            break;
                        }

                        // Check for rate limiting (429) - if execution completed, don't reconnect
                        if let TransportError::HttpError { status, .. } = &e {
                            if *status == 429 && execution_completed_clone.load(Ordering::Acquire) {
                                info!("Rate limited but execution completed, stopping SSE stream");
                                break;
                            }
                        }

                        if let Err(_) = event_tx.send(Err(e)) {
                            return;
                        }
                        if !reconnect {
                            return;
                        }
                    }
                }

                if !reconnect {
                    break;
                }
                // If execution completed, don't reconnect
                if execution_completed_clone.load(Ordering::Acquire) {
                    info!("Execution completed, stopping reconnect loop");
                    break;
                }

                // Exponential backoff for reconnect attempts (like transport layer)
                reconnect_attempt += 1;
                let base_delay = 500u64; // ms
                let max_delay = 30_000u64; // 30 seconds max
                let delay_ms = (base_delay * 2_u64.pow(reconnect_attempt.saturating_sub(1))).min(max_delay);
                // Add jitter (±20%)
                let jitter = (delay_ms as f64 * 0.2 * (rand::random::<f64>() * 2.0 - 1.0)) as i64;
                let delay_ms = ((delay_ms as i64 + jitter).max(base_delay as i64)).min(max_delay as i64) as u64;

                warn!(
                    "SSE stream disconnected (attempt {}), reconnecting in {}ms",
                    reconnect_attempt, delay_ms
                );
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
        });

        // Main event loop - handles both SSE events and UI input in the same loop
        // to ensure input buffer is shared with the rendering UI
        let mut render_interval = interval(Duration::from_millis(100)); // 10fps render
        let mut pending_approval_id: Option<String> = None;
        let mut input_poll_interval = interval(Duration::from_millis(50)); // 20fps input poll

        loop {
            tokio::select! {
                // Handle SSE events
                Some(result) = event_rx.recv() => {
                    match result {
                        Ok(envelope) => {
                            // Process event through state machine
                            match self.state_machine.process_event(envelope) {
                                Ok(transitions) => {
                                    self.ui.process_transitions(transitions);
                                    self.ui.set_execution_state(self.state_machine.state().cloned());

                                    // Check for approval
                                    if let Some(state) = self.state_machine.state() {
                                        if state.pending_approval {
                                            pending_approval_id = state.pending_approval_id.clone();
                                        } else {
                                            pending_approval_id = None;
                                        }
                                    }
                                }
                                Err(e) => {
                                    error!("Failed to process event: {}", e);
                                    self.ui.set_error(Some(format!("Event processing error: {}", e)));
                                }
                            }
                            // Check if execution reached terminal state after processing event
                            if self.state_machine.is_terminal() {
                                execution_completed.store(true, Ordering::Release);
                                info!("Execution reached terminal state, signaling SSE stream to stop");
                            }
                        }
                        Err(e) => {
                            error!("SSE error: {}", e);
                            self.ui.set_error(Some(format!("Connection error: {}", e)));
                            if !self.reconnect_enabled {
                                break;
                            }
                        }
                    }
                }

                // Handle UI input (poll crossterm events directly in main loop)
                _ = input_poll_interval.tick() => {
                    if event::poll(Duration::from_millis(0)).unwrap_or(false) {
                        if let Ok(Event::Key(key)) = event::read() {
                            let action = self.ui.handle_key(key);
                            match action {
                                UiAction::Quit => {
                                    self.shutdown = true;
                                    break;
                                }
                                UiAction::AllowApproval => {
                                    if let Some(approval_id) = &pending_approval_id {
                                        if let Some(exec_id) = &self.execution_id {
                                            if let Err(e) = self.transport.send_approval_decision(
                                                exec_id,
                                                approval_id,
                                                ApprovalDecision::Allow,
                                                None,
                                            ).await {
                                                error!("Failed to send approval: {}", e);
                                                self.ui.set_error(Some(format!("Approval failed: {}", e)));
                                            }
                                        }
                                    }
                                }
                                UiAction::DenyApproval => {
                                    if let Some(approval_id) = &pending_approval_id {
                                        if let Some(exec_id) = &self.execution_id {
                                            if let Err(e) = self.transport.send_approval_decision(
                                                exec_id,
                                                approval_id,
                                                ApprovalDecision::Deny,
                                                Some(vec!["User denied via TUI".to_string()]),
                                            ).await {
                                                error!("Failed to send denial: {}", e);
                                                self.ui.set_error(Some(format!("Denial failed: {}", e)));
                                            }
                                        }
                                    }
                                }
                                UiAction::Refresh => {
                                    // Refresh execution state
                                    if let Some(exec_id) = &self.execution_id {
                                        match self.transport.get_execution_state(exec_id).await {
                                            Ok(state) => {
                                                self.state_machine.initialize_from_response(state).ok();
                                            }
                                            Err(e) => {
                                                error!("Failed to refresh state: {}", e);
                                            }
                                        }
                                    }
                                }
                                UiAction::SendMessage => {
                                    // Send the message as a new execution (or continue session)
                                    let message = self.ui.take_input_buffer();
                                    if !message.trim().is_empty() {
                                        self.ui.set_status("Creating execution...".to_string());
                                        let request = ExecutionCreateRequest {
                                            message,
                                            session_id: self.session_id.clone(),
                                            conversation: None,
                                            idempotency_key: None,
                                        };
                                        match self.transport.create_execution(request).await {
                                            Ok(response) => {
                                                self.execution_id = Some(response.execution_id.clone());
                                                self.session_id = Some(response.session_id.clone());

                                                // Initialize state machine from response
                                                let state_response = ExecutionStateResponse {
                                                    execution_id: response.execution_id,
                                                    status: response.status,
                                                    principal_id: "".to_string(),
                                                    session_id: self.session_id.clone().unwrap_or_default(),
                                                    pending_approval: false,
                                                    result_available: false,
                                                    created_at: chrono::Utc::now(),
                                                    updated_at: None,
                                                    completed_at: None,
                                                    error: None,
                                                };
                                                self.state_machine.initialize_from_response(state_response).ok();
                                                self.ui.set_status("Execution created, streaming events...".to_string());
                                            }
                                            Err(e) => {
                                                error!("Failed to create execution: {}", e);
                                                self.ui.set_error(Some(format!("Failed to send message: {}", e)));
                                            }
                                        }
                                    }
                                }
                                UiAction::None => {}
                            }
                        }
                    }
                }

                // Periodic render
                _ = render_interval.tick() => {
                    if let Err(e) = self.ui.draw() {
                        error!("Render error: {}", e);
                    }
                }
            }

            // Check for terminal state - stop SSE polling but keep UI open
            // The UI will stay open until user presses Ctrl+C or Esc (SRE-25)
            if self.state_machine.is_terminal() {
                execution_completed.store(true, Ordering::Release);
            }

            // Check if we should break after handling Quit
            if self.shutdown {
                break;
            }
        }

        Ok(())
    }

    /// Stream events with reconnect logic
    async fn stream_events_with_reconnect(
        transport: Arc<Transport>,
        execution_id: &str,
        mut after_sequence: u64,
        _reconnect: bool,
    ) -> Result<impl futures::Stream<Item = Result<SseEvent, TransportError>>, TransportError> {
        transport.stream_events(execution_id, after_sequence).await
    }

    /// Run UI only (no SSE streaming)
    async fn run_ui_only(&mut self) -> Result<()> {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<UiAction>();

        // Spawn UI input handler
        let mut ui_clone = self.ui.clone_for_input();
        tokio::spawn(async move {
            loop {
                if event::poll(Duration::from_millis(50)).unwrap_or(false) {
                    if let Ok(Event::Key(key)) = event::read() {
                        let action = ui_clone.handle_key(key);
                        if ui_tx.send(action).is_err() {
                            break;
                        }
                        if action == UiAction::Quit {
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(16)).await;
            }
        });

        let mut render_interval = interval(Duration::from_millis(100));

        loop {
            tokio::select! {
                Some(action) = ui_rx.recv() => {
                    if action == UiAction::Quit {
                        break;
                    }
                }
                _ = render_interval.tick() => {
                    if let Err(e) = self.ui.draw() {
                        error!("Render error: {}", e);
                    }
                }
            }
        }

        Ok(())
    }

    /// Shutdown and cleanup
    async fn shutdown(&mut self) -> Result<()> {
        info!("Shutting down...");
        self.ui.restore()?;
        Ok(())
    }
}

// Add a helper trait to clone UI for input handling
trait UiClone {
    fn clone_for_input(&self) -> Ui;
}

impl UiClone for Ui {
    fn clone_for_input(&self) -> Ui {
        // Create a minimal UI for input handling
        Ui::new().expect("Failed to create UI for input")
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    // Initialize tracing
    let filter = if args.debug {
        EnvFilter::new("debug,rust_tui=debug,transport=debug,state=debug,ui=debug")
    } else {
        EnvFilter::new("info,rust_tui=info,transport=warn,state=warn,ui=warn")
    };

    FmtSubscriber::builder()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    info!(
        "Starting Samaktha Rust TUI client v{}",
        env!("CARGO_PKG_VERSION")
    );
    info!("Client type: Rust");

    // --client flag is for test harness compatibility only.
    // This binary always runs the Rust TUI (ratatui). The Textual client is a separate deployment.
    match args.client {
        ClientType::Textual => {
            info!("Client type 'textual' selected - running Rust TUI (this binary; textual is separate deployment)");
        }
        ClientType::Rust => {
            info!("Client type 'rust' selected - running Rust TUI");
        }
    }

    let mut app = App::new(args).await?;

    // Initialize
    if let Err(e) = app.initialize().await {
        error!("Initialization failed: {}", e);
        app.ui.set_error(Some(format!("Init failed: {}", e)));
        app.ui.draw()?;
        tokio::time::sleep(Duration::from_secs(2)).await;
        app.shutdown().await?;
        return Err(e);
    }

    // Run main loop
    if let Err(e) = app.run().await {
        error!("Runtime error: {}", e);
        app.ui.set_error(Some(format!("Runtime error: {}", e)));
        app.ui.draw()?;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    // Shutdown
    app.shutdown().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_tui::protocol::ExecutionCreateRequest;

    #[test]
    fn test_args_parsing() {
        let args = Args::try_parse_from(["rust-tui", "-u", "http://localhost:8000", "-m", "test"])
            .unwrap();
        assert_eq!(args.url, "http://localhost:8000");
        assert_eq!(args.message, Some("test".to_string()));
    }

    #[test]
    fn test_args_default_url() {
        let args = Args::try_parse_from(["rust-tui"]).unwrap();
        assert_eq!(args.url, "http://127.0.0.1:8000");
    }

    #[test]
    fn test_execution_create_request() {
        let request = ExecutionCreateRequest {
            message: "test".to_string(),
            session_id: Some("sess-123".to_string()),
            conversation: None,
            idempotency_key: Some("key-123".to_string()),
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["message"], "test");
        assert_eq!(json["session_id"], "sess-123");
        assert_eq!(json["idempotency_key"], "key-123");
    }
}
