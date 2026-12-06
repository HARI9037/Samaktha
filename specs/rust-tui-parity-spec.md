# Rust TUI Feature Parity with Python TUI — Implementation Spec (Revised)

**Status**: Draft  
**Author**: Sreehari R Nair  
**Date**: 2026-12-06  
**Related**: CLI `--client rust` default (cli.py:278), runner.py:68-84

---

## 1. Problem Statement

The Samaktha CLI defaults to `--client rust` (Python `cli.py:278`), making the Rust TUI the intended primary user experience. However, the Rust TUI (`clients/rust-tui/src/`) currently implements only a basic chat loop:

| Feature | Python TUI (Textual) | Rust TUI (ratatui) |
|---------|---------------------|-------------------|
| Panels | 8+ (Conversation, Memory, Plan, Tools, Timeline, Feedback, Attachments, Sessions) | 1 (Conversation only) |
| Command Palette | Yes (`:`) | No |
| Notifications | In-TUI toast + history | No |
| Keyboard Shortcuts | 12 bindings (Ctrl+M/P/T, F1/F9, etc.) | 8 basic keys (q, h, a, d, arrows, Enter, Esc) |
| Voice Sessions | Push-to-talk (F9), visual indicator | No |
| Session Browser | F1, list + resume | No |
| Bootstrap/Diagnostics | Runs before mount, logs to file | No |
| Runtime Integration | AgentRuntime + event bus | Raw SSE transport only |

**Goal**: Achieve usable chat parity first (Phase 1), then expand incrementally behind proof-gated phases.

---

## 2. Revised Scope (Per User Directives)

### 2.1 Phase 1: Chat Fix Only (Proof-Gated)

**In Scope for Phase 1**:
1. **Enter handling** — Send message on Enter, newline on Shift+Enter (matching `input_bar.py:58-66`)
2. **Event polling per message** — Poll `GET /executions/{id}/events` with cursor after each send (not SSE streaming)
3. **Usable chat height** — Conversation panel fills available vertical space, auto-scrolls to bottom

**Out of Scope for Phase 1** (deferred to later phases):
- All other panels (Memory, Plan, Tools, Timeline, Feedback, Attachments, Sessions)
- Command Palette (`:`)
- Notification system
- Voice (F9 push-to-talk)
- Bootstrap/diagnostics subprocess
- ProductionRuntime / AgentRuntime equivalents
- Markdown rendering (`comrak`) and syntax highlighting (`syntect`)

**Proof Required to Exit Phase 1**:
- `cargo build --release` succeeds
- Screenshot showing: two user messages sent → two assistant replies received → chat height usable (no clipping, scroll works)

### 2.2 Architectural Constraints (Directives 2 & 3)

- **Display-only TUI**: Rust TUI renders UI only. All logic (orchestration, memory, tools, approvals) stays in Python behind HTTP API.
- **No new runtime code**: Remove `ProductionRuntime`, `AgentRuntime`-equivalents, bootstrap subprocess from spec.
- **No voice/audio**: Remove `cpal` crate. Target: Windows i3 / 8GB laptop.
- **No syntect**: Remove syntax highlighting crate. Plain code blocks only in Phase 1.
- **Every new crate must be justified** with one-line rationale.

---

## 3. Backend Endpoint Mapping (Directive 4)

For each panel/feature, the required backend endpoint from `app/api/execute.py`:

| Panel / Feature | Backend Endpoint | Exists? | Status |
|-----------------|------------------|---------|--------|
| Create execution (send message) | `POST /executions` (line 281) | ✅ | Ready |
| Poll events (cursor-based) | `GET /executions/{id}/events?after={cursor}` (line 396) | ✅ | Ready |
| Get execution state | `GET /executions/{id}` (line 328) | ✅ | Ready |
| Submit approval | `POST /executions/{id}/approval` (line 362) | ✅ | Ready |
| Cancel execution | `POST /executions/{id}/cancel` (line 382) | ✅ | Ready |
| Get result | `GET /executions/{id}/result` (line 445) | ✅ | Ready |
| Create session | `POST /sessions` (line 469) | ✅ | Ready |
| Protocol negotiate | `POST /protocol/negotiate` (line 247) | ✅ | Ready |
| SSE stream (fallback) | `POST /execute/stream` (line 611) | ✅ | Exists but not primary |
| Memory panel | `GET /memory/*` | ❌ | **Blocked on backend** |
| Plan panel | `GET /plan/*` | ❌ | **Blocked on backend** |
| Tools panel | `GET /tools/*` | ❌ | **Blocked on backend** |
| Timeline panel | Uses `/executions/{id}/events` | ✅ | Ready (reuse) |
| Feedback panel | `POST /feedback/*` | ❌ | **Blocked on backend** |
| Attachments panel | `GET /attachments/*` | ❌ | **Blocked on backend** |
| Session browser | `GET /sessions/*` (list) | ❌ | **Blocked on backend** |
| Voice endpoint | `POST /voice/*` | ❌ | **Blocked on backend** |

**Key Finding**: Only Conversation + Timeline panels have backend support today. All other panels are **blocked on backend**.

---

## 4. Transport Correction (Directive 6)

**Claim in original spec**: "SSE transport" / "SSE streaming"

**Corrected claim**: **Primary transport is polling** (`GET /executions/{id}/events?after={cursor}`), not SSE.

**Evidence**:
- Python TUI (`app/tui/runner.py`): Does not use SSE. Uses `AgentRuntime` event bus directly.
- Rust TUI (`main.rs:186-331`): `stream_events_with_reconnect()` calls `transport.stream_events()` which polls `GET /executions/{id}/events` with cursor (`after_sequence`).
- Backend (`execute.py:396-442`): `execution_events()` endpoint implements cursor-based polling with `after` query param, returns 410 `CURSOR_EXPIRED` if cursor predates retained history.
- SSE endpoint (`execute.py:611-725`): `/execute/stream` exists but is secondary (used by Python CLI `--stream` flag, not TUI).

**Citation for Python TUI claims**:
- `app/tui/conversation.py:158-181` — Streaming methods (`append_assistant_start`, `append_stream_token`, `append_assistant_end`)
- `app/tui/input_bar.py:58-66` — Enter/Shift+Enter handling
- `app/tui/runner.py:68-84` — Bootstrap/diagnostics (Python-side, pre-TUI)

---

## 5. Technical Architecture (Minimal for Phase 1)

### 5.1 High-Level Structure (Phase 1 Only)

```
clients/rust-tui/
├── src/
│   ├── main.rs              # Entry point, CLI args, app lifecycle (KEEP, slim)
│   ├── app.rs               # App struct, main event loop (NEW)
│   ├── state/
│   │   ├── mod.rs           # AppState: conversation messages, execution_id, cursor
│   │   └── execution.rs     # ExecutionStateMachine (existing)
│   ├── panels/
│   │   ├── mod.rs           # Panel trait (minimal)
│   │   └── conversation.rs  # ConversationPanel: render messages, input area
│   ├── ui/
│   │   ├── mod.rs           # UI shell, layout, render orchestration
│   │   ├── layout.rs        # Main layout: header, conversation, input bar
│   │   └── keymap.rs        # Global keys: Enter, Shift+Enter, Esc, Ctrl+C
│   ├── transport/           # Existing (keep)
│   └── protocol/            # Existing (keep)
├── Cargo.toml
```

### 5.2 Panel Trait (Minimal)

```rust
// panels/mod.rs
pub trait Panel: Send + Sync {
    fn id(&self) -> PanelId;
    fn title(&self) -> &str;
    fn render(&mut self, frame: &mut Frame, area: Rect, state: &AppState);
    fn handle_event(&mut self, event: &Event, state: &mut AppState) -> PanelAction;
}
```

### 5.3 Keyboard System (Phase 1 Subset)

```rust
// ui/keymap.rs
pub fn default_keymap() -> HashMap<KeyChord, GlobalAction> {
    let mut m = HashMap::new();
    m.insert(chord(None, KeyCode::Enter), GlobalAction::SendMessage);
    m.insert(chord(SHIFT, KeyCode::Enter), GlobalAction::InsertNewline);
    m.insert(chord(None, KeyCode::Esc), GlobalAction::ClearInput);
    m.insert(chord(CTRL, 'c'), GlobalAction::Quit);
    m
}
```

---

## 6. Dependencies (Cargo.toml) — Phase 1 Only

```toml
[dependencies]
# Existing (verified in current Cargo.toml)
crossterm = "0.28"
ratatui = "0.28"
tokio = { version = "1.38", features = ["full"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
anyhow = "1.0"
tracing = "0.1"
tracing-subscriber = "0.3"
futures = "0.3"
clap = { version = "4.5", features = ["derive", "env"] }
reqwest = { version = "0.12", features = ["json", "stream", "rustls-tls"] }
chrono = { version = "0.4", features = ["serde"] }

# NEW for Phase 1 — each justified
textwrap = "0.16"    # Word-wrap long messages in conversation panel
unicode-width = "0.1" # Correct column width for non-ASCII (CJK, emoji)
```

**Crates explicitly REMOVED from original spec**:
- ❌ `comrak` — Markdown rendering (deferred)
- ❌ `syntect` — Syntax highlighting (deferred, memory heavy)
- ❌ `cpal` — Audio capture (voice removed)
- ❌ `fuzzy-matcher` — Command palette (deferred)
- ❌ `tokio-util` — Not needed for polling
- ❌ `parking_lot` — Std mutex sufficient
- ❌ `indexmap` — Std HashMap sufficient

---

## 7. Proof-Gated Phases (Directive 5)

### Phase 1: Chat Fix (Current)
- [ ] Refactor `main.rs` → `app.rs` with `App` struct, minimal `AppState`
- [ ] Implement `ConversationPanel` with message list + input area
- [ ] Enter = send, Shift+Enter = newline (match `input_bar.py:58-66`)
- [ ] Poll `GET /executions/{id}/events?after={cursor}` after each send
- [ ] Conversation fills vertical space, auto-scroll to bottom
- [ ] **PROOF**: `cargo build --release` + screenshot of 2 messages → 2 replies

### Phase 2: Conversation Polish (Starts ONLY after Phase 1 proof)
- [ ] Streaming token render (chunk-by-chunk via `append_stream_token` pattern)
- [ ] Tool activity indicators (spinner lines from `conversation.py:118-132`)
- [ ] Approval request inline widget (`conversation.py:141-148`)
- [ ] Per-session history (Up/Down in input, `input_bar.py:67-76`)
- [ ] Tab completion for slash commands (`input_bar.py:77-81`)

### Phase 3: Additional Panels (Each blocked on backend)
- [ ] TimelinePanel (reuses `/executions/{id}/events` — ready)
- [ ] MemoryPanel (blocked on backend)
- [ ] PlanPanel (blocked on backend)
- [ ] ToolsPanel (blocked on backend)
- [ ] SessionBrowser (blocked on backend)

### Phase 4: Advanced Features (Deferred)
- [ ] Command Palette (`:`)
- [ ] Notification system
- [ ] Markdown + syntax highlighting
- [ ] Voice (if backend adds endpoint)

---

## 8. Acceptance Criteria (Phase 1)

| Criterion | Verification |
|-----------|--------------|
| `cargo build --release` succeeds | CI / local build |
| Enter sends message, Shift+Enter = newline | Manual test |
| Two messages sent → two replies received | Screenshot proof |
| Chat area uses full height, scrolls to bottom | Visual check |
| Polling works (cursor increments per event) | Log `after_sequence` values |
| No SSE transport in Phase 1 | Code review: no `stream_events` SSE call |

---

## 9. File-Level Changes Summary (Phase 1 Only)

### New Files (~6)
```
src/app.rs
src/state/mod.rs
src/panels/mod.rs
src/panels/conversation.rs
src/ui/mod.rs
src/ui/layout.rs
src/ui/keymap.rs
```

### Modified Files
```
src/main.rs          # Slim to ~50 lines, delegates to App::run()
src/lib.rs           # Re-export new modules
Cargo.toml           # Add textwrap, unicode-width only
```

### Deleted/Replaced (from original spec — NOT doing in Phase 1)
```
src/runtime/         # REMOVED entirely
src/audio/           # REMOVED entirely
src/panels/memory.rs # BLOCKED
src/panels/plan.rs   # BLOCKED
src/panels/tools.rs  # BLOCKED
src/panels/feedback.rs # BLOCKED
src/panels/attachments.rs # BLOCKED
src/panels/sessions.rs # BLOCKED
src/panels/command_palette.rs # DEFERRED
src/panels/notifications.rs # DEFERRED
```

---

## 10. Testing Strategy (Phase 1)

- **Unit**: `ConversationPanel` render snapshot, keymap parsing, cursor increment
- **Integration**: Launch app → send message → poll events → verify reply appears
- **Manual**: `cargo run --release -- -m "hello"` → verify reply → send second → screenshot

---

## 11. Risks & Mitigations (Phase 1)

| Risk | Impact | Mitigation |
|------|--------|------------|
| Polling latency vs SSE | Low | 50ms poll interval acceptable for chat |
| Cursor expiration (410) | Medium | On 410, refetch from `after=0` or re-create execution |
| Ratatui immediate-mode layout | Low | Use `Layout::default().constraints([...])` for conversation + input split |

---

*End of Revised Spec — Phase 1 Only*