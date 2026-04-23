OC-Titan: UI Test Plan → Cleanup → Real Pipeline Observation → Stabilization → Tiered Validation.md

Macro: !oc_titan_validate
OC-Titan Pipeline — End-to-End Validation & Stabilization
Repo: ibrahimhady131-cloud/aiservx-claude-code-main

This playbook captures the multi-phase validation + stabilization workflow we ran on the OC-Titan pipeline (see source session 4ef35f4e…, PRs #2–#11). Follow the phases in order. Do not skip ahead — later phases depend on earlier ones being shipped.

Guiding rules (apply to every phase)
Baseline first: run cargo test --lib in desktop/src-tauri/ and record pass count (current baseline after the full arc: 208 passed, 0 failed). Do not modify toolchain files to make it compile — install the required Rust version + system libs on the VM instead.
One concern per PR. Keep diffs small and single-file where possible.
No changes to: pipeline event schema, ai:step contract, frontend, state-machine shape. Control-flow / gating only. (Additive top-level fields like turn_id / cycle_id / attempt are fine — they're already part of the contract after P0.)
When a task description conflicts with the actual code (e.g. a "shim" that is not a shim), stop and surface options to the user before coding. Do not silently redefine the task.
Address every Devin Review comment on each PR before moving to the next phase (docs-only follow-up PR is fine).
Never hard-code an OpenRouter key. Request OPENROUTER_API_KEY via the secrets tool (session-only is fine for observation runs).
Canonical reference for pipeline event contract + UI tier mapping is PROJECT_MEMORY.md §20. The old test-plan-pr-n.md and DEVIN_RESUME_LOCK.md were removed in PR #10 — do not resurrect them.
Phase 1 — UI regression pass (TC-1 → TC-6)
Goal: confirm UI regressions are clean before shipping any cleanup.

Enter test mode (enter_test_mode).
Source of truth: the pipeline UI test cases now live in PROJECT_MEMORY.md §20 (pipeline state machine, 3-tier rendering, dev-mode toggle, turn-start reset). If the user references an "OpenRouter UI Test Plan" or test-plan-pr-n.md, they mean these same cases — test-plan-pr-n.md was removed in PR #10.
Start a screen recording, maximize the Tauri window (wmctrl -r :ACTIVE: -b add,maximized_vert,maximized_horz), run TC-1..TC-6.
Output PASS/FAIL only per test — no explanation, no architecture review, no reasoning.
Stop recording and attach it to the result message.
Exit test mode before moving to Phase 2.
Phase 2 — Cleanup PR: run_cmd gating (NOT a shim removal)
Context: tools::execute_run_cmd_gated and run_cmd_gate::execute_run_cmd are two separate gate implementations with different semantics, not a wrapper/shim pair. Do not delete the legacy path.

At desktop/src-tauri/src/ai.rs:1648 (or wherever the call site is today), gate the swap on the existing feature flag security_gate_execute_enabled:
true → run_cmd_gate::execute_run_cmd (full classifier + run_cmd.* events).
false → keep tools::execute_run_cmd_gated (legacy path, no new ai:step events).
Preserve behavior when gate = false: identical args, no new events, no classifier-driven refusals, no output shape change.
Skip the stdout_tail non-blocking refinement unless there is a reproducible UI stall — flag it to the user and move on.
Ship as a single-file PR (ai.rs only). Run cargo test --lib. No new warnings.
Phase 3 — Real pipeline observation (observation only, no fixes)
Goal: capture an authentic ai:step event stream end-to-end.

Enable in settings: security_gate_execute_enabled=true, runtime_validation_enabled=true, autoinstall_enabled=true.
Use a stable JSON-compliant model (e.g. openai/gpt-4o-mini). Do not use models that return HTTP 400 on structured output (observed failure mode with OpenRouter auto-routed models).
Set warning_mode=allow, max_retries=1, max_tasks=1, max_compile_retries=1 to keep the event stream legible.
Create a tiny project in /tmp/obs-simple/ (e.g. package.json only, no deps) with a goal that forces dependency.missing (e.g. "use lodash shuffle").
Trigger the codegen envelope via controller::run_codegen_envelope — not start_goal / ai::run_chat_turn (the OC-Titan role chain guard → autoinstall → compiler → security → execution only fires inside run_codegen_envelope).
Observe and report only: event ordering, retries, timing gaps, unexpected transitions, cycle count, duplicates. Do not fix anything.
Fast-path to launch if cargo install tauri-cli is slow: vite build the frontend once, then cargo run the Tauri binary directly (skip the CLI wrapper).

Quick correlation audit (paste in devtools while app is running) — after P0-C this should return non-zero counts on every category:


const bag = [];
window.__TAURI__.event.listen('ai:step', e => bag.push(e.payload));
// ... trigger run_codegen_envelope ...
console.log({
  total: bag.length,
  withTurnIdCount: bag.filter(e => e.turn_id).length,
  withCycleIdCount: bag.filter(e => e.cycle_id).length,
});
Phase 4 — Stabilization PRs (control-flow only)
Ship each as its own PR, in this order. After each PR merges, address any Devin Review comments in a docs-only follow-up PR before the next phase.

Idempotency guard on run_codegen_envelope (PR #3) — add a goal_running mutex at the entry of controller.rs::run_codegen_envelope. Two concurrent IPC invocations must result in R1 fulfilled + R2 rejected with "already running", not 4× duplicate cycles. Update PROJECT_MEMORY.md to reflect the expanded goal_running semantics (PR #4).
P0-A — correlation + 4-state FSM + validator (PR #5). FSM is Idle → Planning → Executing → Validating → Terminal. turn_id stable per goal; cycle_id changes only on retry. No event emitted outside the FSM. Forward-only transitions — no re-entry from Terminal.
P0-B — downstream emits migration (PR #6). Migrate run_cmd_gate, autoinstall, compiler_gate, dependency_guard, and the apply path to event_log::emit_ai_step so they carry turn_id / cycle_id / attempt.
P0.5 — compiler gate (PR #7) detects workspace-hoisted tsc (monorepo pnpm layout). Fix the off-by-one on retry budget here too.
P1 — security classifier (PR #8) rules for node, npx, tsx, ts-node, deno. Implement real autonomousConfirm (no spam). Scope state to turn_id.
P2 — promote executor to first-class PipelineRole (PR #9). Note: types.ts JSDoc on the role unions will need updating (no longer "disjoint") — fold into the PR or a docs follow-up.
P0-C — envelope-lifecycle correlation via CycleCtx (PR #11). Migrate the five raw app.emit("ai:step", json!(...)) sites inside ai::run_codegen_envelope_turn to event_log::emit_ai_step(&app, &state.active_cycle, role, label, status, phase, extra). state.active_cycle is already in scope via AppState. phase=None is correct for envelope-lifecycle labels (no existing taxonomy fits — don't invent one). This closes the correlation gap P0-B missed: envelope-lifecycle events were leaking uncorrelated onto the frontend.
Intentionally untouched: the two app.emit("ai:step", ...) sites at ai.rs:~2273 / ~2292 (legacy StepSummary shape for chat-timeline rows, not pipeline events — the frontend's PipelineRole + label membership check already filters them out).
Cleanup (PR #10) — remove obsolete DEVIN_RESUME_LOCK.md and test-plan-pr-n.md. Keep OPENROUTER_VALIDATION_REPORT.md (still referenced from settings.rs, compiler_gate.rs, ai.rs, dependency_guard.rs, PROJECT_MEMORY.md).
All phases: preserve event schema, ai:step contract, frontend, and state-machine shape. Control-flow + guards + additive correlation fields only.

Phase 5 — Tiered integration validation (weak / medium / high)
Run after all stabilization PRs are merged and CI is green. Measure on every tier: (a) turn_id stable per goal, (b) cycle_id changes only on retry, (c) no events emitted outside the FSM, (d) every emitted ai:step carries turn_id + cycle_id (P0-C invariant — including the envelope-lifecycle labels).

Tier 1 — Weak (basic correctness). Single-command goal, no retries, no toolchain complexity. Expect: FSM walks Idle → Planning → Executing → Validating → Terminal; run_cmd.started / completed paired; runtime.ok (or runtime.skipped) emitted exactly once; zero duplicates.
Tier 2 — Medium. Goal that triggers dependency.missing → autoinstall → compiler → execution → runtime. Expect: exactly one cycle per unique failure, cycle_id increments on each retry, autonomousConfirm prompts only on classifier-required commands.
Tier 3 — High. Multi-task goal with at least one compile failure + one runtime retry. Expect: correlation fields consistent across all emits, no stale events after Terminal, no post-terminal re-entry.
Record each tier as a separate screen capture. Output PASS/FAIL per tier plus the three correlation metrics plus the P0-C invariant (withTurnIdCount == total).

Done criteria
All Phase 4 PRs merged (through #11), CI green, no open Devin Review comments.
All three Phase 5 tiers PASS with duplicates=0, correlation consistent, and 100% of ai:step emits carrying turn_id + cycle_id.
PROJECT_MEMORY.md reflects current goal_running + FSM + CycleCtx semantics.
cargo test --lib → 208/208 passing.
