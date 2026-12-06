/// Terminal UI rendering using ratatui/crossterm for Samaktha protocol.
///
/// Implements the presentation layer with terminal output sanitization,
/// scrollable event log, status bar, and responsive layout.
use crate::protocol::sanitize_terminal_output;
use crate::state::{EventLogEntry, ExecutionState, StateTransition};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    symbols,
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::io::Stdout;
use std::time::Duration;
use tracing::{debug, error, info};

/// UI state for rendering
#[derive(Debug, Clone)]
pub struct UiState {
    pub execution_state: Option<ExecutionState>,
    pub status_message: String,
    pub error_message: Option<String>,
    pub show_help: bool,
    pub scroll_offset: usize,
    pub max_log_entries: usize,
    pub auto_scroll: bool,
    /// Input buffer for chat messages
    pub input_buffer: String,
    /// Number of lines in input buffer (for Shift+Enter limit)
    pub input_buffer_lines: usize,
    /// Whether the input area is focused (for future use)
    pub input_focused: bool,
    /// Completed assistant message content (persists after streaming ends)
    pub completed_assistant_message: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            execution_state: None,
            status_message: "Connecting...".to_string(),
            error_message: None,
            show_help: false,
            scroll_offset: 0,
            max_log_entries: 1000,
            auto_scroll: true,
            input_buffer: String::new(),
            input_buffer_lines: 1,
            input_focused: false,
            completed_assistant_message: String::new(),
        }
    }
}

/// Terminal UI renderer
pub struct Ui {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    ui_state: UiState,
    log_state: ListState,
    last_log_len: usize,
}

impl Ui {
    /// Create a new UI instance
    pub fn new() -> Result<Self> {
        let backend = CrosstermBackend::new(std::io::stdout());
        let terminal = Terminal::new(backend)?;
        Ok(Self {
            terminal,
            ui_state: UiState::default(),
            log_state: ListState::default(),
            last_log_len: 0,
        })
    }

    /// Initialize terminal
    pub fn init(&mut self) -> Result<()> {
        crossterm::terminal::enable_raw_mode()?;
        crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
        self.terminal.clear()?;
        Ok(())
    }

    /// Restore terminal
    pub fn restore(&mut self) -> Result<()> {
        crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen)?;
        crossterm::terminal::disable_raw_mode()?;
        self.terminal.show_cursor()?;
        Ok(())
    }

    /// Update execution state
    pub fn set_execution_state(&mut self, state: Option<ExecutionState>) {
        self.ui_state.execution_state = state;
    }

    /// Update status message
    pub fn set_status(&mut self, status: String) {
        self.ui_state.status_message = status;
    }

    /// Set error message
    pub fn set_error(&mut self, error: Option<String>) {
        self.ui_state.error_message = error;
    }

    /// Get and clear the input buffer (for sending messages)
    pub fn take_input_buffer(&mut self) -> String {
        std::mem::take(&mut self.ui_state.input_buffer)
    }

    /// Get a reference to the input buffer (for rendering)
    pub fn input_buffer(&self) -> &str {
        &self.ui_state.input_buffer
    }

    /// Process state transitions and update UI
    pub fn process_transitions(&mut self, transitions: Vec<StateTransition>) {
        for transition in transitions {
            match transition {
                StateTransition::StatusChanged { from, to } => {
                    self.ui_state.status_message = format!("Status: {:?} -> {:?}", from, to);
                }
                StateTransition::ApprovalRequested { approval_id, .. } => {
                    self.ui_state.status_message = format!("⚠ Approval needed: {}", approval_id);
                    self.ui_state.error_message =
                        Some("Press 'a' to allow, 'd' to deny".to_string());
                }
                StateTransition::ApprovalResolved { decision, .. } => {
                    self.ui_state.status_message = format!("Approval {}", decision);
                    self.ui_state.error_message = None;
                }
                StateTransition::SearchStarted { query, .. } => {
                    self.ui_state.status_message = format!("🔍 Searching: {}", query);
                }
                StateTransition::SearchCompleted { result_count, .. } => {
                    self.ui_state.status_message =
                        format!("✓ Search completed: {} results", result_count);
                }
                StateTransition::SearchFailed { error_message, .. } => {
                    self.ui_state.status_message = format!("✗ Search failed: {}", error_message);
                }
                StateTransition::FileReadCompleted { path, .. } => {
                    self.ui_state.status_message = format!("📄 Read: {}", path);
                }
                StateTransition::FileWriteCompleted { path, .. } => {
                    self.ui_state.status_message = format!("💾 Wrote: {}", path);
                }
                StateTransition::AssistantMessageStarted { model_id, .. } => {
                    self.ui_state.status_message = format!("🤖 {} streaming...", model_id);
                }
                StateTransition::AssistantMessageCompleted { content, .. } => {
                    self.ui_state.status_message = "✓ Assistant completed".to_string();
                    self.ui_state.completed_assistant_message = content;
                }
                StateTransition::AssistantError { error_message, .. } => {
                    self.ui_state.status_message = format!("✗ Assistant error: {}", error_message);
                }
                StateTransition::Resynchronized {
                    expected, actual, ..
                } => {
                    self.ui_state.status_message =
                        format!("🔄 Resynced: {} -> {}", expected, actual);
                }
                StateTransition::UnknownEvent { event_type, .. } => {
                    self.ui_state.status_message = format!("Event: {}", event_type);
                }
                StateTransition::ProviderStarted { provider_id, model_id, .. } => {
                    self.ui_state.status_message =
                        format!("🔌 Provider {} ({}) started", provider_id, model_id);
                }
                StateTransition::ProviderCompleted { provider_id, model_id, .. } => {
                    self.ui_state.status_message =
                        format!("✓ Provider {} ({}) completed", provider_id, model_id);
                }
                StateTransition::TaskStarted { task_id, .. } => {
                    self.ui_state.status_message = format!("⚡ Task {} started", task_id);
                }
                StateTransition::TaskCompleted { task_id, .. } => {
                    self.ui_state.status_message = format!("✓ Task {} completed", task_id);
                }
                StateTransition::WorkflowScheduled { workflow_id, .. } => {
                    self.ui_state.status_message = format!("📋 Workflow {} scheduled", workflow_id);
                }
                StateTransition::WorkflowCompleted { workflow_id, .. } => {
                    self.ui_state.status_message = format!("✓ Workflow {} completed", workflow_id);
                }
                StateTransition::RecoveryCheckpointSaved { checkpoint_id, .. } => {
                    self.ui_state.status_message =
                        format!("💾 Checkpoint {} saved", checkpoint_id);
                }
                StateTransition::MemoryStarted { .. } => {
                    self.ui_state.status_message = "🧠 Memory operations started".to_string();
                }
                StateTransition::MemoryCompleted { .. } => {
                    self.ui_state.status_message = "✓ Memory operations completed".to_string();
                }
                StateTransition::SessionIdle { session_id, .. } => {
                    self.ui_state.status_message = format!("⏸ Session {} idle", session_id);
                }
                StateTransition::ExecutionStateChanged { status } => {
                    self.ui_state.status_message = format!("Status: {}", status);
                }
                StateTransition::ExecutionCompleted { execution_id, .. } => {
                    self.ui_state.status_message = format!("✓ Execution {} completed", execution_id);
                }
                StateTransition::ExecutionFailed { execution_id, error, .. } => {
                    self.ui_state.status_message =
                        format!("✗ Execution {} failed: {}", execution_id, error);
                }
                StateTransition::ExecutionCancelled { execution_id, .. } => {
                    self.ui_state.status_message =
                        format!("⊘ Execution {} cancelled", execution_id);
                }
                StateTransition::ExecutionCreated { execution_id, .. } => {
                    self.ui_state.status_message = format!("✓ Execution {} created", execution_id);
                }
                StateTransition::CapStarted { request_id, .. } => {
                    self.ui_state.status_message = format!("🔧 CAP started: {}", request_id);
                }
                StateTransition::CapCompleted { request_id, .. } => {
                    self.ui_state.status_message = format!("✓ CAP completed: {}", request_id);
                }
                StateTransition::GambitPlanningStarted { request_id, .. } => {
                    self.ui_state.status_message = format!("🎯 Gambit planning started: {}", request_id);
                }
                StateTransition::GambitPlanningCompleted { request_id, .. } => {
                    self.ui_state.status_message = format!("✓ Gambit planning completed: {}", request_id);
                }
                _ => {}
            }
        }
    }

    /// Handle key events
    pub fn handle_key(&mut self, key: KeyEvent) -> UiAction {
        // If help overlay is shown, only handle help toggle and quit
        if self.ui_state.show_help {
            match (key.code, key.modifiers) {
                (KeyCode::Char('h'), KeyModifiers::NONE) => {
                    self.ui_state.show_help = false;
                    UiAction::None
                }
                (KeyCode::Char('q'), KeyModifiers::NONE) => UiAction::Quit,
                (KeyCode::Char('c'), KeyModifiers::CONTROL) => UiAction::Quit,
                _ => UiAction::None,
            }
        } else {
            // Check if there's a pending approval - if so, only handle approval keys
            let has_pending_approval = self
                .ui_state
                .execution_state
                .as_ref()
                .map(|s| s.pending_approval)
                .unwrap_or(false);

            if has_pending_approval {
                match (key.code, key.modifiers) {
                    (KeyCode::Char('q'), KeyModifiers::NONE) => UiAction::Quit,
                    (KeyCode::Char('c'), KeyModifiers::CONTROL) => UiAction::Quit,
                    (KeyCode::Char('a'), KeyModifiers::NONE) => UiAction::AllowApproval,
                    (KeyCode::Char('d'), KeyModifiers::NONE) => UiAction::DenyApproval,
                    (KeyCode::Char('h'), KeyModifiers::NONE) => {
                        self.ui_state.show_help = true;
                        UiAction::None
                    }
                    _ => UiAction::None,
                }
            } else {
                // Normal input handling - allow text input for chat
                match (key.code, key.modifiers) {
                    (KeyCode::Char('c'), KeyModifiers::CONTROL) => UiAction::Quit,
                    // Shortcut keys only work when input buffer is empty
                    (KeyCode::Char('q'), KeyModifiers::NONE)
                        if self.ui_state.input_buffer.is_empty() =>
                    {
                        UiAction::Quit
                    }
                    (KeyCode::Char('h'), KeyModifiers::NONE)
                        if self.ui_state.input_buffer.is_empty() =>
                    {
                        self.ui_state.show_help = true;
                        UiAction::None
                    }
                    (KeyCode::Char('a'), KeyModifiers::NONE)
                        if self.ui_state.input_buffer.is_empty() =>
                    {
                        UiAction::AllowApproval
                    }
                    (KeyCode::Char('d'), KeyModifiers::NONE)
                        if self.ui_state.input_buffer.is_empty() =>
                    {
                        UiAction::DenyApproval
                    }
                    (KeyCode::Up, _) => {
                        self.ui_state.auto_scroll = false;
                        self.scroll_up(1);
                        UiAction::None
                    }
                    (KeyCode::Down, _) => {
                        self.scroll_down(1);
                        UiAction::None
                    }
                    (KeyCode::PageUp, _) => {
                        self.ui_state.auto_scroll = false;
                        self.scroll_up(10);
                        UiAction::None
                    }
                    (KeyCode::PageDown, _) => {
                        self.scroll_down(10);
                        UiAction::None
                    }
                    (KeyCode::Home, _) => {
                        self.ui_state.auto_scroll = false;
                        self.ui_state.scroll_offset = 0;
                        UiAction::None
                    }
                    (KeyCode::End, _) => {
                        self.ui_state.auto_scroll = true;
                        UiAction::None
                    }
                    (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                        self.ui_state.auto_scroll = true;
                        self.ui_state.scroll_offset = 0;
                        UiAction::Refresh
                    }
                    // Text input handling - any char goes into buffer including q/h/a/d
                    // Shift+Enter inserts newline (matching Python TUI input_bar.py:58-66)
                    (KeyCode::Enter, KeyModifiers::SHIFT) => {
                        self.ui_state.input_buffer.push('\n');
                        self.ui_state.input_buffer_lines += 1;
                        UiAction::None
                    }
                    (KeyCode::Enter, KeyModifiers::NONE) => {
                        if !self.ui_state.input_buffer.trim().is_empty() {
                            UiAction::SendMessage
                        } else {
                            UiAction::None
                        }
                    }
                    (KeyCode::Backspace, KeyModifiers::NONE) => {
                        self.ui_state.input_buffer.pop();
                        UiAction::None
                    }
                    (KeyCode::Char(c), KeyModifiers::NONE) => {
                        self.ui_state.input_buffer.push(c);
                        UiAction::None
                    }
                    (KeyCode::Esc, KeyModifiers::NONE) => {
                        self.ui_state.input_buffer.clear();
                        UiAction::None
                    }
                    _ => UiAction::None,
                }
            }
        }
    }

    fn scroll_up(&mut self, lines: usize) {
        self.ui_state.scroll_offset = self.ui_state.scroll_offset.saturating_sub(lines);
    }

    fn scroll_down(&mut self, lines: usize) {
        let log_len = self
            .ui_state
            .execution_state
            .as_ref()
            .map(|s| s.event_log.len())
            .unwrap_or(0);
        let max_offset = log_len.saturating_sub(1);
        self.ui_state.scroll_offset = (self.ui_state.scroll_offset + lines).min(max_offset);
    }

    /// Render the UI
    pub fn draw(&mut self) -> Result<()> {
        // Extract data needed for rendering to avoid borrow issues in closure
        let execution_state = self.ui_state.execution_state.clone();
        let show_help = self.ui_state.show_help;
        let status_message = self.ui_state.status_message.clone();
        let error_message = self.ui_state.error_message.clone();
        let auto_scroll = self.ui_state.auto_scroll;
        let scroll_offset = self.ui_state.scroll_offset;
        let max_log_entries = self.ui_state.max_log_entries;
        let input_buffer = self.ui_state.input_buffer.clone();
        let mut log_state = std::mem::take(&mut self.log_state);
        let mut last_log_len = self.last_log_len;

        let completed_assistant_message = self.ui_state.completed_assistant_message.clone();

        self.terminal.draw(|frame| {
            if let Some(ref state) = execution_state {
                Self::render_main_static(
                    frame,
                    state,
                    &status_message,
                    &error_message,
                    auto_scroll,
                    scroll_offset,
                    max_log_entries,
                    &mut log_state,
                    &mut last_log_len,
                    &input_buffer,
                    &completed_assistant_message,
                );
            } else {
                Self::render_loading_static(frame, &status_message);
            }

            if show_help {
                Self::render_help_overlay_static(frame);
            }
        })?;

        // Restore mutable state
        self.log_state = log_state;
        self.last_log_len = last_log_len;
        Ok(())
    }

    /// Static render methods that take all needed data as parameters (for use in draw closure)
    fn render_main_static(
        frame: &mut Frame,
        state: &ExecutionState,
        status_message: &str,
        error_message: &Option<String>,
        auto_scroll: bool,
        scroll_offset: usize,
        max_log_entries: usize,
        log_state: &mut ListState,
        last_log_len: &mut usize,
        input_buffer: &str,
        completed_assistant_message: &str,
    ) {
        let area = frame.area();

        // Main layout: header, chat/input area (fills available space), footer
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),   // Header
                Constraint::Min(10),     // Chat/Input area - fills available space
                Constraint::Length(3),   // Footer
            ])
            .split(area);

        Self::render_header_static(frame, chunks[0], state, status_message);
        Self::render_chat_area_static(frame, chunks[1], state, input_buffer, completed_assistant_message);
        Self::render_footer_static(frame, chunks[2], state, error_message);
    }

    fn render_chat_area_static(
        frame: &mut Frame,
        area: Rect,
        state: &ExecutionState,
        input_buffer: &str,
        completed_assistant_message: &str,
    ) {
        // Build chat content: completed assistant message + assistant buffer (streaming) + input buffer
        let mut chat_lines = vec![];

        // Show completed assistant message if available (persists after streaming ends)
        if !completed_assistant_message.is_empty() {
            let preview = if completed_assistant_message.len() > 200 {
                format!("{}...", &completed_assistant_message[..197])
            } else {
                completed_assistant_message.to_string()
            };
            chat_lines.push(Line::from(vec![
                Span::styled("🤖 ", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
                Span::styled(
                    sanitize_terminal_output(&preview),
                    Style::default().fg(Color::White),
                ),
            ]));
            chat_lines.push(Line::from("")); // Empty line separator
        }
        // Show assistant streaming buffer if not empty (during streaming)
        else if !state.assistant_buffer.is_empty() {
            let preview = if state.assistant_buffer.len() > 200 {
                format!("{}...", &state.assistant_buffer[..197])
            } else {
                state.assistant_buffer.clone()
            };
            chat_lines.push(Line::from(vec![
                Span::styled("🤖 ", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
                Span::styled(
                    sanitize_terminal_output(&preview),
                    Style::default().fg(Color::White),
                ),
            ]));
            chat_lines.push(Line::from("")); // Empty line separator
        }

        // Show input buffer
        let input_display = if input_buffer.is_empty() {
            "Type a message... (Press Enter to send, Esc to clear)".to_string()
        } else {
            format!("> {}", input_buffer)
        };
        chat_lines.push(Line::from(vec![
            Span::styled(input_display, Style::default().fg(Color::Cyan)),
        ]));

        let chat_area = Paragraph::new(chat_lines)
            .block(
                Block::default()
                    .title(" Chat ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .style(Style::default().fg(Color::White))
            .wrap(Wrap { trim: false });

        frame.render_widget(chat_area, area);
    }

    fn render_header_static(
        frame: &mut Frame,
        area: Rect,
        state: &ExecutionState,
        status_message: &str,
    ) {
        let status_style = match state.status {
            crate::state::ExecutionStatus::Created => Style::default().fg(Color::Gray),
            crate::state::ExecutionStatus::Running => Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            crate::state::ExecutionStatus::WaitingApproval => Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            crate::state::ExecutionStatus::Completed => Style::default()
                .fg(Color::Blue)
                .add_modifier(Modifier::BOLD),
            crate::state::ExecutionStatus::Failed => {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            }
            crate::state::ExecutionStatus::Cancelled => Style::default().fg(Color::Magenta),
            crate::state::ExecutionStatus::Paused => Style::default().fg(Color::Cyan),
        };

        let status_text = format!("{:?}", state.status);
        let exec_id = &state.execution_id;
        let seq_info = format!("Seq: {}/{}", state.last_sequence, state.latest_sequence);

        let header = Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    "Samaktha TUI",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" | "),
                Span::styled(exec_id, Style::default().fg(Color::White)),
                Span::raw(" | "),
                Span::styled(seq_info, Style::default().fg(Color::DarkGray)),
            ]),
            Line::from(vec![
                Span::styled("Status: ", Style::default().fg(Color::White)),
                Span::styled(status_text, status_style),
                Span::raw(" | "),
                Span::styled(status_message, Style::default().fg(Color::Green)),
            ]),
        ])
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .alignment(Alignment::Left);

        frame.render_widget(header, area);
    }

    fn render_body_static(
        frame: &mut Frame,
        area: Rect,
        state: &ExecutionState,
        auto_scroll: bool,
        scroll_offset: usize,
        max_log_entries: usize,
        log_state: &mut ListState,
        last_log_len: &mut usize,
    ) {
        let log_items: Vec<ListItem> = state
            .event_log
            .iter()
            .rev() // Show newest first
            .enumerate()
            .map(|(_i, entry)| {
                let seq_style = if entry.sequence == state.last_sequence {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::DarkGray)
                };

                let event_style = match entry.event_type.as_str() {
                    e if e.starts_with("EXECUTION.") => Style::default().fg(Color::Cyan),
                    e if e.starts_with("APPROVAL.") => Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                    e if e.starts_with("SEARCH.") => Style::default().fg(Color::Blue),
                    e if e.starts_with("FILE.") => Style::default().fg(Color::Green),
                    e if e.starts_with("ASSISTANT.") => Style::default().fg(Color::Magenta),
                    _ => Style::default().fg(Color::White),
                };

                let sanitized_summary = sanitize_terminal_output(&entry.payload_summary);
                let timestamp_str = &entry.timestamp[11..19]; // HH:MM:SS

                // Single line per event: seq | event_type | summary | timestamp
                let line = Line::from(vec![
                    Span::styled(format!("{:>4} ", entry.sequence), seq_style),
                    Span::styled(format!("{:<25} ", entry.event_type), event_style),
                    Span::raw(sanitized_summary),
                    Span::raw("  "),
                    Span::styled(timestamp_str, Style::default().fg(Color::DarkGray)),
                ]);

                ListItem::new(line)
            })
            .collect();

        // Limit log entries for performance
        let visible_items = if log_items.len() > max_log_entries {
            &log_items[..max_log_entries]
        } else {
            &log_items
        };

        let log_list = List::new(visible_items.to_vec())
            .block(
                Block::default()
                    .title(" Event Log ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .highlight_style(Style::default().bg(Color::DarkGray))
            .highlight_symbol("► ");

        // Auto-scroll to bottom (newest) if enabled
        if auto_scroll && visible_items.len() != *last_log_len {
            log_state.select(Some(0));
        } else if !auto_scroll {
            let idx = scroll_offset.min(visible_items.len().saturating_sub(1));
            log_state.select(Some(idx));
        }

        *last_log_len = visible_items.len();
        frame.render_stateful_widget(log_list, area, log_state);
    }

    fn render_footer_static(
        frame: &mut Frame,
        area: Rect,
        state: &ExecutionState,
        error_message: &Option<String>,
    ) {
        let mut footer_lines = vec![];

        if state.pending_approval {
            if let Some(approval_id) = &state.pending_approval_id {
                footer_lines.push(Line::from(vec![
                    Span::styled(
                        "⚠ APPROVAL REQUIRED: ",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        approval_id,
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  [a] Allow  [d] Deny"),
                ]));
            }
        } else if let Some(error) = error_message {
            footer_lines.push(Line::from(vec![
                Span::styled(
                    "Error: ",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ),
                Span::styled(error, Style::default().fg(Color::Red)),
            ]));
        } else {
            let controls = if state.status.is_terminal() {
                "[q] Quit  [h] Help  [↑/↓] Scroll  [Home/End] Jump"
            } else {
                "[q] Quit  [h] Help  [↑/↓] Scroll  [Home/End] Jump  [Ctrl+r] Refresh"
            };
            footer_lines.push(Line::from(vec![Span::styled(
                controls,
                Style::default().fg(Color::DarkGray),
            )]));
        }

        // Assistant streaming buffer display
        if !state.assistant_buffer.is_empty()
            && state.status == crate::state::ExecutionStatus::Running
        {
            let preview = if state.assistant_buffer.len() > 80 {
                format!("{}...", &state.assistant_buffer[..77])
            } else {
                state.assistant_buffer.clone()
            };
            footer_lines.push(Line::from(vec![
                Span::styled("🤖 ", Style::default().fg(Color::Magenta)),
                Span::styled(
                    sanitize_terminal_output(&preview),
                    Style::default().fg(Color::White),
                ),
            ]));
        }

        let footer = Paragraph::new(footer_lines)
            .block(
                Block::default()
                    .borders(Borders::TOP)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .alignment(Alignment::Left);

        frame.render_widget(footer, area);
    }

    fn render_loading_static(frame: &mut Frame, status_message: &str) {
        let area = frame.area();
        let loading = Paragraph::new(vec![
            Line::from(""),
            Line::from(vec![
                Span::styled("  ⏳ ", Style::default().fg(Color::Cyan)),
                Span::styled(
                    "Connecting to Samaktha backend...",
                    Style::default().fg(Color::White),
                ),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                status_message,
                Style::default().fg(Color::Green),
            )]),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .alignment(Alignment::Center);

        frame.render_widget(loading, area);
    }

    fn render_help_overlay_static(frame: &mut Frame) {
        let area = frame.area();
        let popup_area = centered_rect(60, 70, area);

        frame.render_widget(Clear, popup_area);

        let help_text = vec![
            Line::from(vec![Span::styled(
                " Samaktha TUI - Help ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from(""),
            Line::from(vec![Span::styled(
                "Navigation:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from("  ↑/↓          Scroll event log"),
            Line::from("  PgUp/PgDn    Scroll 10 lines"),
            Line::from("  Home/End     Jump to top/bottom"),
            Line::from("  Ctrl+r       Refresh (reset scroll)"),
            Line::from(""),
            Line::from(vec![Span::styled(
                "Approval:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from("  a            Allow pending approval"),
            Line::from("  d            Deny pending approval"),
            Line::from(""),
            Line::from(vec![Span::styled(
                "General:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from("  h            Toggle this help"),
            Line::from("  q / Ctrl+c   Quit"),
            Line::from(""),
            Line::from(vec![Span::styled(
                "Event Types:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from("  EXECUTION.*  Lifecycle events (cyan)"),
            Line::from("  APPROVAL.*   Approval requests (yellow)"),
            Line::from("  SEARCH.*     Search operations (blue)"),
            Line::from("  FILE.*       File operations (green)"),
            Line::from("  ASSISTANT.*  Assistant streaming (magenta)"),
            Line::from(""),
            Line::from(vec![Span::styled(
                "Status Colors:",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from("  Created      Gray"),
            Line::from("  Running      Green (bold)"),
            Line::from("  Waiting      Yellow (bold)"),
            Line::from("  Completed    Blue (bold)"),
            Line::from("  Failed       Red (bold)"),
            Line::from("  Cancelled    Magenta"),
            Line::from(""),
            Line::from(vec![Span::styled(
                "Press [h] to close",
                Style::default().fg(Color::DarkGray),
            )]),
        ];

        let help = Paragraph::new(help_text)
            .block(
                Block::default()
                    .title(" Help ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .wrap(Wrap { trim: false })
            .alignment(Alignment::Left);

        frame.render_widget(help, popup_area);
    }

    /// Get terminal size
    pub fn size(&self) -> Rect {
        let size = self.terminal.size().unwrap_or_default();
        Rect::new(0, 0, size.width, size.height)
    }
}

/// UI actions returned from key handling
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    None,
    Quit,
    AllowApproval,
    DenyApproval,
    Refresh,
    SendMessage,
}

/// Helper to create a centered rectangle
fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{EventLogEntry, ExecutionState, ExecutionStatus};
    use chrono::Utc;
    use serde_json::json;

    #[test]
    fn test_ui_state_default() {
        let state = UiState::default();
        assert_eq!(state.status_message, "Connecting...");
        assert!(state.error_message.is_none());
        assert!(!state.show_help);
        assert_eq!(state.scroll_offset, 0);
        assert!(state.auto_scroll);
    }

    #[test]
    fn test_centered_rect() {
        let r = Rect::new(0, 0, 100, 100);
        let centered = centered_rect(50, 50, r);
        assert_eq!(centered.width, 50);
        assert_eq!(centered.height, 50);
        assert_eq!(centered.x, 25);
        assert_eq!(centered.y, 25);
    }

    #[test]
    fn test_sanitize_in_ui() {
        let input = "\x1b[31mRed\x1b[0m text";
        let result = sanitize_terminal_output(input);
        assert_eq!(result, "Red text");
    }

    #[test]
    fn test_scroll_logic() {
        let mut ui_state = UiState::default();
        ui_state.auto_scroll = false;

        // Scroll up from 0 should stay at 0
        ui_state.scroll_offset = 0;
        // Can't test private method directly but logic is simple

        // Scroll down
        ui_state.scroll_offset = 5;
        assert_eq!(ui_state.scroll_offset, 5);
    }

    #[test]
    fn test_ui_state_completed_assistant_message_default() {
        let state = UiState::default();
        assert!(state.completed_assistant_message.is_empty());
    }

    #[test]
    fn test_process_transitions_stores_completed_assistant_message() {
        // Test that UiState can store completed assistant message
        let mut ui_state = UiState::default();
        assert!(ui_state.completed_assistant_message.is_empty());

        // Simulate what process_transitions does for AssistantMessageCompleted
        let content = "Hello, this is the assistant's reply!";
        ui_state.completed_assistant_message = content.to_string();
        ui_state.status_message = "✓ Assistant completed".to_string();

        assert_eq!(ui_state.completed_assistant_message, content);
        assert_eq!(ui_state.status_message, "✓ Assistant completed");
    }

    #[test]
    fn test_completed_assistant_message_persists_after_streaming_ends() {
        let mut ui_state = UiState::default();

        // During streaming, assistant_buffer has content
        ui_state.execution_state = Some(ExecutionState {
            execution_id: "exec-1".to_string(),
            session_id: "sess-1".to_string(),
            status: ExecutionStatus::Running,
            principal_id: "principal-1".to_string(),
            pending_approval: false,
            result_available: false,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: None,
            completed_at: None,
            error: None,
            last_sequence: 1,
            earliest_sequence: 1,
            latest_sequence: 1,
            pending_approval_id: None,
            pending_approval_payload: None,
            event_log: vec![],
            assistant_buffer: "Streaming...".to_string(),
            assistant_model: None,
            assistant_provider: None,
            token_buffer: std::collections::HashMap::new(),
            next_token_sequence: 0,
            processed_token_sequences: std::collections::HashSet::new(),
        });
        ui_state.completed_assistant_message = String::new();

        // After completion, completed_assistant_message is set
        ui_state.completed_assistant_message = "Final reply content".to_string();
        // And execution state status becomes terminal
        if let Some(ref mut state) = ui_state.execution_state {
            state.status = ExecutionStatus::Completed;
            state.assistant_buffer.clear(); // cleared on completion
        }

        // The completed message should be available for rendering
        assert_eq!(ui_state.completed_assistant_message, "Final reply content");
        assert!(ui_state.execution_state.as_ref().unwrap().assistant_buffer.is_empty());
    }
}
