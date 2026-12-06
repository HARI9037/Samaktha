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
    // Channel for polling events from background task
    poll_tx: Option<mpsc::UnboundedSender<PollEvent>>,
    poll_rx: Option<mpsc::UnboundedReceiver<PollEvent>>,
}

#[derive(Debug)]
enum PollEvent {
    Events(Vec<Result<SseEvent, TransportError>>),
    Error(TransportError),
    Terminal,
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
            poll_tx: None,
            poll_rx: None,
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
                .set_status("Execution created, polling events...".to_string());

            // Spawn background polling task
            self.spawn_polling_task().await?;
        }

        Ok(())
    }

    /// Spawn background task to poll execution events
    async fn spawn_polling_task(&mut self) -> Result<()> {
        let execution_id = match &self.execution_id {
            Some(id) => id.clone(),
            None => return Ok(()),
        };

        let transport = self.transport.clone();
        let base_url = transport.base_url().to_string();
        let reconnect_enabled = self.reconnect_enabled;

        // Create channel for polling events
        let (tx, rx) = mpsc::unbounded_channel::<PollEvent>();
        self.poll_tx = Some(tx.clone());

        info!("Starting event polling for execution: {}", execution_id);

        // Spawn polling task
        tokio::spawn(async move {
            let mut after_sequence = 0u64;
            let poll_interval = Duration::from_millis(500);

            loop {
                // Check if execution is already terminal (we'll get events to confirm)
                match transport
                    .connect_json_poll_once(
                        &format!("{}/executions/{}/events", base_url, execution_id),
                        after_sequence,
                    )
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
                            if tx.send(PollEvent::Events(events)).is_err() {
                                break; // Receiver dropped
                            }
                        }

                        // If no events received and not terminal, wait before next poll
                        if !events_received {
                            tokio::time::sleep(poll_interval).await;
                        }
                    }
                    Err(e) => {
                        error!("Failed to connect to event polling endpoint: {}", e);

                        // Check if it's a cursor expired error
                        if let TransportError::CursorExpired { earliest, .. } = &e {
                            warn!("Cursor expired on connect, resyncing from sequence {}", earliest);
                            after_sequence = *earliest;
                            tokio::time::sleep(poll_interval).await;
                            continue;
                        }

                        if !reconnect_enabled {
                            let _ = tx.send(PollEvent::Error(e));
                            break;
                        }
                        let _ = tx.send(PollEvent::Error(e));
                        tokio::time::sleep(poll_interval).await;
                    }
                }

                // Terminal state check will be done in main loop after processing events
            }

            info!("Event polling stopped for execution: {}", execution_id);
            let _ = tx.send(PollEvent::Terminal);
        });

        // Store receiver for main loop
        self.poll_rx = Some(rx);
        Ok(())
    }

    /// Run the main event loop
    async fn run(&mut self) -> Result<()> {
        let mut render_interval = interval(Duration::from_millis(100)); // 10fps render
        let mut pending_approval_id: Option<String> = None;
        let mut input_poll_interval = interval(Duration::from_millis(50)); // 20fps input poll

        loop {
            tokio::select! {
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
                                                self.ui.set_status("Execution created, polling events...".to_string());

                                                // Spawn new polling task for this execution
                                                if let Err(e) = self.spawn_polling_task().await {
                                                    error!("Event polling failed: {}", e);
                                                    self.ui.set_error(Some(format!("Event polling failed: {}", e)));
                                                }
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

                // Handle polling events from background task
                poll_event = async {
                    if let Some(rx) = &mut self.poll_rx {
                        rx.recv().await
                    } else {
                        std::future::pending().await
                    }
                } => {
                    if let Some(event) = poll_event {
                        match event {
                            PollEvent::Events(events) => {
                                for result in events {
                                    match result {
                                        Ok(sse_event) => {
                                            // Decode SSE event into EventEnvelope
                                            match decode_event_envelope(
                                                &sse_event.event_type,
                                                sse_event.sequence,
                                                &sse_event.data,
                                            ) {
                                                Ok(envelope) => {
                                                    // Process event through state machine
                                                    match self.state_machine.process_event(envelope) {
                                                        Ok(transitions) => {
                                                            // Track pending approval ID
                                                            for transition in &transitions {
                                                                if let rust_tui::state::StateTransition::ApprovalRequested { approval_id, .. } = transition {
                                                                    pending_approval_id = Some(approval_id.clone());
                                                                }
                                                            }
                                                            self.ui.process_transitions(transitions);
                                                            self.ui.set_execution_state(self.state_machine.state().cloned());

                                                            // Check for terminal state
                                                            if self.state_machine.is_terminal() {
                                                                info!("Execution reached terminal state");
                                                                self.ui.set_status("Execution completed".to_string());
                                                                pending_approval_id = None;
                                                            }
                                                        }
                                                        Err(e) => {
                                                            error!("Failed to process event: {}", e);
                                                            self.ui.set_error(Some(format!("Event processing error: {}", e)));
                                                        }
                                                    }
                                                }
                                                Err(e) => {
                                                    error!("Failed to decode event: {}", e);
                                                    self.ui.set_error(Some(format!("Event decode error: {}", e)));
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            error!("Poll error: {}", e);
                                            self.ui.set_error(Some(format!("Poll error: {}", e)));

                                            // Check if it's a cursor expired error
                                            if let TransportError::CursorExpired { earliest, .. } = &e {
                                                warn!("Cursor expired, resyncing from sequence {}", earliest);
                                                // Note: The background task handles cursor reset
                                            }
                                        }
                                    }
                                }
                            }
                            PollEvent::Error(e) => {
                                error!("Polling error: {}", e);
                                self.ui.set_error(Some(format!("Polling error: {}", e)));
                            }
                            PollEvent::Terminal => {
                                info!("Polling task ended");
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

            // Check if we should break after handling Quit
            if self.shutdown {
                break;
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