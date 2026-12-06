# Capabilities Comparison Table - Audit Results

## Summary
| Claim | Source Quote (samaktha_identity.md) | Code Evidence (File:Line) | Status | Notes |
|-------|-------------------------------------|---------------------------|--------|-------|
| **Plan and execute multi-step tasks with governance approval** | Line 16: "Plan and execute multi-step tasks with governance approval" | `engine.py:44-45`, `response_formatter.py:91-92`, `capability_registry.py:210` (filesystem, terminal, memory) | **REAL** | Supported by GAMBIT planner + CAP governance + Runtime execution. Filesystem, terminal, memory tools installed. |
| **Search, read, and summarize files, documents, and projects** | Line 17: "Search, read, and summarize files, documents, and projects" | `engine.py:46`, `response_formatter.py:91-92`, `capability_registry.py:210` (filesystem) | **REAL** | Filesystem tool provides read/glob/grep. No dedicated "summarize" tool but LLM can summarize read content. |
| **Write, edit, and refactor code** | Line 18: "Write, edit, and refactor code" | `engine.py:47`, `response_formatter.py:92-93`, `capability_registry.py:210` (filesystem) | **REAL** | Filesystem tool provides write/edit. Refactor is manual via read+edit cycles. |
| **Run commands and operate the system through approved tools** | Line 19: "Run commands and operate the system through approved tools" | `engine.py:48`, `response_formatter.py:93`, `capability_registry.py:210` (terminal) | **REAL** | Terminal tool (bash/powershell) provides command execution. |
| **Remember preferences, projects, and workflows across sessions** | Line 20: "Remember preferences, projects, and workflows across sessions" | `engine.py:49`, `response_formatter.py:93-94`, `capability_registry.py:210` (memory) | **REAL** | Memory tool provides keyword-based storage. **NOT RAG** - only exact keyword matching. |
| **Explain reasoning and decisions clearly** | Line 21: "Explain reasoning and decisions clearly" | `engine.py:50`, `response_formatter.py:94` | **REAL** | Behavior engine + response formatter produce structured explanations. |
| **Run static analysis or tests** | **NOT IN FILE** | No capability domain for "static-analysis" or "testing" in `capability_registry.py:209-215` | **NOT REAL** | No installed capability for static analysis or test running. Terminal can run commands but not a dedicated capability. |
| **Show the chain of thought** | **NOT IN FILE** | No capability for chain-of-thought display. `response_formatter.py` sanitizes internal identifiers (`_BANNED_PHRASES`). | **NOT REAL** | Chain of thought is internal (GAMBIT plans, CAP decisions). Response formatter strips internal details. |
| **Persistent memory across sessions (keyword only, no RAG)** | Line 20: "Remember preferences, projects, and workflows across sessions" | `capability_registry.py:210` (memory = INTERNAL_ONLY), `models.py:36` (execution_mode=INTERNAL_ONLY) | **PARTIAL** | Memory tool exists but is `INTERNAL_ONLY` (local keyword store only). No vector/RAG memory. |
| **Many languages** | **NOT IN FILE** | No language-specific capability domains. Filesystem tool can read/write any text file. | **PARTIAL** | Can edit code in any language (files are just text), but no language-specific tools (LSP, type checking, etc.). |
| **Edit/refactor larger codebases** | Line 18: "Write, edit, and refactor code" | `capability_registry.py:210` (filesystem), filesystem tool supports read/write/edit/glob/grep | **PARTIAL** | Can edit/refactor via filesystem tools, but no semantic understanding (no LSP, no multi-file refactoring automation). Limited by context window. |

## Detailed Analysis

### Claims from samaktha_identity.md (ALL REAL)
These 6 capabilities are explicitly listed in the identity file AND have corresponding code support:

1. **Plan and execute multi-step tasks with governance approval** → GAMBIT + CAP + Runtime pipeline
2. **Search, read, and summarize files, documents, and projects** → Filesystem tool (read, glob, grep)
3. **Write, edit, and refactor code** → Filesystem tool (write, edit)
4. **Run commands and operate the system through approved tools** → Terminal tool (bash, powershell)
5. **Remember preferences, projects, and workflows across sessions** → Memory tool (keyword-based, INTERNAL_ONLY)
6. **Explain reasoning and decisions clearly** → Behavior engine + ResponseFormatter

### Claims NOT in samaktha_identity.md (NOT REAL)
These claims appear in HELP_TEXT or are assumed but NOT in the identity file:

7. **Run static analysis or tests** → No capability domain exists. Would need `static-analysis` or `testing` domain.
8. **Show the chain of thought** → Internal details are explicitly stripped by ResponseFormatter._BANNED_PHRASES.

### Claims PARTIALLY supported
9. **Persistent memory across sessions (keyword only, no RAG)** → Memory tool exists but is `INTERNAL_ONLY` (keyword matching only, no vector search/RAG).
10. **Many languages** → Can edit any text file, but no language-specific tooling (LSP, type checking, semantic refactoring).
11. **Edit/refactor larger codebases** → Can edit via filesystem tools, but no semantic understanding for large-scale refactoring.

## HELP_TEXT vs Identity File Discrepancies

**HELP_TEXT (response_formatter.py:90-95):**
> "I can plan and execute multi-step tasks with governance approval, read and summarize files, documents, and projects, write and refactor code, run commands through approved tools, and remember preferences, projects, and workflows across sessions."

**samaktha_identity.md (lines 16-21):**
1. Plan and execute multi-step tasks with governance approval
2. Search, read, and summarize files, documents, and projects
3. Write, edit, and refactor code
4. Run commands and operate the system through approved tools
5. Remember preferences, projects, and workflows across sessions
6. Explain reasoning and decisions clearly

**Discrepancies:**
- HELP_TEXT omits "Search" from capability 2
- HELP_TEXT omits "edit" from capability 3  
- HELP_TEXT omits "operate the system" from capability 4
- HELP_TEXT omits capability 6 entirely ("Explain reasoning and decisions clearly")

## Recommendation
Update `samaktha_identity.md` to be the single source of truth, then update:
1. `SAMAKTHA_IDENTITY_PROFILE` in `engine.py` to match exactly
2. `HELP_TEXT` in `response_formatter.py` to match exactly
3. Add test to validate "what can you do" output matches identity file