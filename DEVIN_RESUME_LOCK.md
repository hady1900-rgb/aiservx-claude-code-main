# OC-TITAN — HARD RESUME LOCK

## MODE
DIRECT EXECUTION ONLY

## STATUS
- PR-N: MERGED (UI Tiers + TaskPanel State Machine)
- Backend (PR-A → PR-M): COMPLETE
- Current focus: UI TEST EXECUTION ONLY

---

## RULES (STRICT — DO NOT IGNORE)

The agent MUST NOT:

- analyze repository structure
- summarize architecture
- read PR history
- inspect unrelated files
- explain system design
- modify anything outside test plan

---

## ALLOWED INPUT

ONLY:

1. The test plan explicitly provided in chat (PR-N / OpenRouter UI tests / Settings tests)
2. DOM interactions in Vite browser
3. Console-driven synthetic events if required

---

## TASK INSTRUCTION

START IMMEDIATELY FROM TEST EXECUTION

Do NOT think.

Do NOT analyze.

Do NOT explore.

ONLY execute:

→ TC-1
→ TC-2
→ TC-3
→ TC-4
→ TC-5
→ TC-6

Report format:

- PASS / FAIL ONLY
- no explanation
- no commentary
- no debugging unless a test fails

---

## EXECUTION BOUNDARY

If any step requires understanding code:

❌ STOP thinking
✔ instead: assume implementation is correct and continue testing

---

## CONTEXT FREEZE

Treat the system as already verified:

- UI is implemented correctly
- backend is correct (191/191 tests passed)
- only goal is validation

---

## ENTRY CONDITION

If you are reading this file:

➡ START TEST EXECUTION IMMEDIATELY
➡ DO NOT READ ANY OTHER FILES
➡ DO NOT ASK QUESTIONS
