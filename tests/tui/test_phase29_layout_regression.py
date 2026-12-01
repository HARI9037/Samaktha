"""Regression tests for the P2.9-era TUI layout bug.

Two user-facing symptoms were traced to a single root cause: the
``StatusPanel`` widget is composed with ``id="voice-status-panel"`` but the
theme CSS targeted ``#status-panel``, so the panel had no height rule and its
inner ``Horizontal`` (default ``height: 1fr``) expanded it to fill the whole
screen. That crushed the conversation to ~2 rows and pushed it off-screen,
producing a large empty gap and making responses render invisibly.

These tests pin the fix: the CSS must match the widget id and the conversation
must keep its ``1fr`` space so submitted responses are visible.
"""

import asyncio
import inspect

import pytest
from textual.app import App

from app.tui.app import MainScreen
from app.tui.conversation import ConversationPanel, ConversationWelcome
from app.tui.header import SamakthaHeader
from app.core.events import RuntimeEventBus
from app.shell.command_router import CommandResult
from app.tui.status_bar import StatusBar
from app.tui.status_panel import StatusPanel
from app.tui.theme import SAMAKTHA_CSS


class _FakeRuntime:
    """Minimal runtime exposing handle_message as an item stream."""

    def __init__(self, items=None):
        self._items = items or []

    async def _gen(self):
        for item in self._items:
            yield item

    def handle_message(self, session_id, text):
        return self._gen()

    def resume(self, session_id, task_id, updates):
        return self._gen()


class _SessionBusRuntime(_FakeRuntime):
    def __init__(self):
        super().__init__()
        self.buses: dict[str, RuntimeEventBus] = {}

    def get_event_bus(self, session_id: str) -> RuntimeEventBus:
        return self.buses.setdefault(session_id, RuntimeEventBus(session_id))


class _Host(App):
    """Faithful harness: app-level SAMAKTHA_CSS + pushed main screen."""

    CSS = SAMAKTHA_CSS

    def __init__(self, runtime=None, **kwargs) -> None:
        super().__init__(**kwargs)
        self._rt = runtime

    def on_mount(self) -> None:
        main = MainScreen(runtime=self._rt, name="main")
        self.install_screen(main, "main")
        self.push_screen("main")


async def _settle(pilot, n: int = 15, dt: float = 0.02) -> None:
    for _ in range(n):
        await pilot.pause()
        await asyncio.sleep(dt)


# ---------------------------------------------------------------------------
# Source guard: CSS selectors and widget id must stay in sync
# ---------------------------------------------------------------------------


def test_voice_status_panel_css_matches_widget_id():
    assert "#voice-status-panel" in SAMAKTHA_CSS
    assert "#voice-status-panel > Horizontal" in SAMAKTHA_CSS
    src = inspect.getsource(MainScreen.compose)
    assert 'id="voice-status-panel"' in src
    assert 'id="status-panel"' not in src


def test_status_panel_is_a_single_row_strip():
    assert "height: 1;" in SAMAKTHA_CSS.split("#voice-status-panel {", 1)[1]


# ---------------------------------------------------------------------------
# Behavioral: layout must give the conversation its 1fr space
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_main_layout_conversation_keeps_visible_space():
    async with _Host(runtime=None).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen

        conv = screen.query_one("#conversation", ConversationPanel)
        status = screen.query_one("#voice-status-panel", StatusPanel)
        header = screen.query_one(SamakthaHeader)

        # The conversation must own the middle of the screen (not 2 rows).
        assert conv.region.height >= 20
        # The voice status panel is a thin transient strip (was the full 40 rows).
        assert status.region.height == 1
        # The header starts at the top of the screen (was scrolled off at y=-15).
        assert header.region.y == 0
        # Conversation sits above the status strip, never overlapping it.
        assert conv.region.bottom <= status.region.y


@pytest.mark.asyncio
async def test_submitted_response_is_rendered_into_visible_conversation():
    runtime = _FakeRuntime(
        [
            {"type": "provider", "content": "Hello "},
            {"type": "provider", "content": "Samaktha"},
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        conv = screen.query_one("#conversation", ConversationPanel)

        screen._handle_user_input("hi")
        for _ in range(60):
            await pilot.pause()
            await asyncio.sleep(0.01)

        assert any(
            m.role == "assistant" and m.content == "Hello Samaktha"
            for m in conv.messages
        )
        # The response lives inside a conversation large enough to see it.
        assert conv.region.height >= 20
        # Input is restored after the stream ends.
        assert screen.query_one("#user-input").disabled is False


@pytest.mark.asyncio
async def test_short_search_result_stays_near_input():
    runtime = _FakeRuntime(
        [
            {
                "event_type": "SEARCH.FAILED",
                "content": {
                    "event_type": "SEARCH.FAILED",
                    "payload": {
                        "query": "latest Gemini models",
                        "backend": "configured",
                        "error_code": "empty",
                        "error_message": "Search completed but returned no results.",
                        "request_id": "req-search",
                    },
                },
            }
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 65)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._handle_user_input("search latest Gemini models")
        await _settle(pilot, n=60, dt=0.01)

        conv = screen.query_one("#conversation", ConversationPanel)
        from app.tui.renderer import RenderedSearchResultsMessage

        result = conv.query_one(RenderedSearchResultsMessage)
        assert result.region.height < 20
        assert result.region.bottom >= conv.region.bottom - 5


@pytest.mark.asyncio
async def test_assistant_protocol_tokens_are_not_rendered_as_messages():
    runtime = _FakeRuntime(
        [
            {
                "event_type": "ASSISTANT.TOKEN",
                "content": {
                    "event_type": "ASSISTANT.TOKEN",
                    "payload": {"content": "Hello", "sequence_number": 1},
                },
            },
            {"type": "provider", "content": "Hello"},
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._handle_user_input("hi")
        await _settle(pilot, n=60, dt=0.01)

        conv = screen.query_one("#conversation", ConversationPanel)
        from app.tui.renderer import RenderedAssistantEventMessage, RenderedAssistantMessage

        assert len(conv.query(RenderedAssistantMessage)) == 1
        assert not any(
            "Token" in " ".join(str(label.content) for label in message.query("Label"))
            for message in conv.query(RenderedAssistantEventMessage)
        )


@pytest.mark.asyncio
async def test_session_switch_rebinds_status_bar_to_active_bus():
    runtime = _SessionBusRuntime()
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._apply_command_result(
            CommandResult(
                handled=True,
                action="switch_session",
                payload={"session_id": "session-2", "message_count": 0},
            )
        )

        status_bar = screen.query_one("#runtime-status-bar", StatusBar)
        assert status_bar._bus is runtime.get_event_bus("session-2")


@pytest.mark.asyncio
async def test_input_bar_id_is_unique():
    async with _Host(runtime=None).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        assert len(screen.query("#input-bar")) == 1


@pytest.mark.asyncio
async def test_user_message_removes_entire_welcome_widget():
    async with _Host(runtime=None).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        conv = pilot.app.screen.query_one("#conversation", ConversationPanel)
        conv.append_user("hi")
        await pilot.pause()

        assert len(conv.query(ConversationWelcome)) == 0


@pytest.mark.asyncio
async def test_assistant_lifecycle_events_are_not_shown_alongside_reply():
    runtime = _FakeRuntime(
        [
            {
                "event_type": "ASSISTANT.MESSAGE_STARTED",
                "content": {
                    "event_type": "ASSISTANT.MESSAGE_STARTED",
                    "payload": {"model_id": "test-model", "provider_id": "test"},
                },
            },
            {"type": "provider", "content": "Hello."},
            {
                "event_type": "ASSISTANT.MESSAGE_COMPLETED",
                "content": {
                    "event_type": "ASSISTANT.MESSAGE_COMPLETED",
                    "payload": {
                        "content": "Hello.",
                        "finish_reason": "stop",
                    },
                },
            },
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._handle_user_input("hi")
        await _settle(pilot, n=60, dt=0.01)

        conv = screen.query_one("#conversation", ConversationPanel)
        from app.tui.renderer import RenderedAssistantEventMessage, RenderedAssistantMessage

        assert len(conv.query(RenderedAssistantEventMessage)) == 0
        assistant = conv.query_one(RenderedAssistantMessage)
        assert assistant.message.content == "Hello."


@pytest.mark.asyncio
async def test_search_failure_is_rendered_once_without_started_noise():
    message = "Search completed but returned no results."
    runtime = _FakeRuntime(
        [
            {
                "event_type": "SEARCH.STARTED",
                "content": {
                    "event_type": "SEARCH.STARTED",
                    "payload": {"query": "latest Gemini models"},
                },
            },
            {
                "event_type": "SEARCH.FAILED",
                "content": {
                    "event_type": "SEARCH.FAILED",
                    "payload": {
                        "query": "latest Gemini models",
                        "backend": "lite",
                        "error_code": "empty",
                        "error_message": message,
                        "request_id": "req-search",
                    },
                },
            },
            {"type": "error", "content": message},
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._handle_user_input("search latest Gemini models")
        await _settle(pilot, n=60, dt=0.01)

        conv = screen.query_one("#conversation", ConversationPanel)
        from app.tui.renderer import RenderedErrorMessage, RenderedSearchResultsMessage

        results = conv.query(RenderedSearchResultsMessage)
        assert len(results) == 1
        assert results[0].message.content["event_type"] == "SEARCH.FAILED"
        assert len(conv.query(RenderedErrorMessage)) == 0


@pytest.mark.asyncio
async def test_recovered_search_does_not_render_transient_failure():
    runtime = _FakeRuntime(
        [
            {
                "event_type": "SEARCH.STARTED",
                "content": {"event_type": "SEARCH.STARTED", "payload": {}},
            },
            {
                "event_type": "SEARCH.FAILED",
                "content": {
                    "event_type": "SEARCH.FAILED",
                    "payload": {"error_message": "Search completed but returned no results."},
                },
            },
            {"type": "error", "content": "Search completed but returned no results."},
            {
                "event_type": "SEARCH.STARTED",
                "content": {"event_type": "SEARCH.STARTED", "payload": {}},
            },
            {
                "event_type": "SEARCH.COMPLETED",
                "content": {
                    "event_type": "SEARCH.COMPLETED",
                    "payload": {"result_count": 1, "results": []},
                },
            },
        ]
    )
    async with _Host(runtime=runtime).run_test(size=(120, 40)) as pilot:
        await _settle(pilot)
        screen = pilot.app.screen
        screen._handle_user_input("search latest Gemini models")
        await _settle(pilot, n=60, dt=0.01)

        conv = screen.query_one("#conversation", ConversationPanel)
        from app.tui.renderer import RenderedErrorMessage, RenderedSearchResultsMessage

        events = conv.query(RenderedSearchResultsMessage)
        assert len(events) == 1
        assert events[0].message.content["event_type"] == "SEARCH.COMPLETED"
        assert len(conv.query(RenderedErrorMessage)) == 0
