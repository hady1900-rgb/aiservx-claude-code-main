OC-Titan Pipeline — End-to-End Validation & Stabilization
Repo: ibrahimhady131-cloud/aiservx-claude-code-main

This playbook captures the multi-phase validation + stabilization workflow we ran on the OC-Titan pipeline (see source session 4ef35f4e…, PRs #2–#10). Follow the phases in order. Do not skip ahead — later phases depend on earlier ones being shipped.

Guiding rules (apply to every phase)
Baseline first: run cargo test --lib in desktop/src-tauri/ and record pass count (expected: all green). Do not modify toolchain files to make it compile — install the required Rust version + system libs on the VM instead.
One concern per PR. Keep diffs small and single-file where possible.
No changes to: pipeline event schema, ai:step contract, frontend, state-machine shape. Control-flow / gating only.
When a task description conflicts with the actual code (e.g. a "shim" that is not a shim), stop and surface options to the user before coding. Do not silently redefine the task.
Address every Devin Review comment on each PR before moving to the next phase (docs-only follow-up PR is fine).
Never hard-code an OpenRouter key. Request OPENROUTER_API_KEY via the secrets tool (session-only is fine for observation runs).
Phase 1 — OpenRouter UI Test Plan (TC-1 → TC-6)
Goal: confirm UI regressions are clean before shipping any cleanup.

Enter test mode (enter_test_mode).
Source of truth: test-plan-pr-n.md in repo root (PR-N OC-Titan pipeline UI tests, TC-1..TC-7). If the user references an "OpenRouter UI Test Plan" that does not exist as a separate file, confirm this is the intended plan before running.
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
Ship as a single-file PR (ai.rs only). Run cargo test --lib → 191/191. No new warnings.
Phase 3 — Real pipeline observation (observation only, no fixes)
Goal: capture an authentic ai:step event stream end-to-end.

Enable in settings: security_gate_execute_enabled=true, runtime_validation_enabled=true, autoinstall_enabled=true.
Use a stable JSON-compliant model (e.g. openai/gpt-4o-mini). Do not use models that return HTTP 400 on structured output (observed failure mode with OpenRouter auto-routed models).
Set warning_mode=allow, max_retries=1, max_tasks=1, max_compile_retries=1 to keep the event stream legible.
Create a tiny project in /tmp/obs-simple/ (e.g. package.json only, no deps) with a goal that forces dependency.missing (e.g. "use lodash shuffle").
Trigger the codegen envelope via controller::run_codegen_envelope — not start_goal / ai::run_chat_turn (the OC-Titan role chain guard → autoinstall → compiler → security → execution only fires inside run_codegen_envelope).
Observe and report only: event ordering, retries, timing gaps, unexpected transitions, cycle count, duplicates. Do not fix anything.
Fast-path to launch if cargo install tauri-cli is slow: vite build the frontend once, then cargo run the Tauri binary directly (skip the CLI wrapper).

Phase 4 — Stabilization PRs (control-flow only)
Ship each as its own PR, in this order. After each PR merges, address any Devin Review comments in a docs-only follow-up PR before the next phase.

Idempotency guard on run_codegen_envelope — add a goal_running mutex at the entry of controller.rs::run_codegen_envelope. Two concurrent IPC invocations must result in R1 fulfilled + R2 rejected with "already running", not 4× duplicate cycles. Update PROJECT_MEMORY.md to reflect the expanded goal_running semantics.
P0 — correlation + 4-state FSM + validator (Idle → Planning → Executing → Validating → Terminal). turn_id stable per goal; cycle_id changes only on retry. No event emitted outside the FSM.
P0-B — downstream emits migration to the new correlation fields + review fixes.
P0.5 — compiler gate detects workspace-hoisted tsc (monorepo pnpm layout). Fix the off-by-one on retry budget here too.
P1 — security classifier rules for node, npx, tsx, ts-node, deno. Implement real autonomousConfirm (no spam). Scope state to turn_id.
P2 — promote executor to first-class PipelineRole. Note: types.ts JSDoc on the role unions will need updating (no longer "disjoint").
Cleanup — remove obsolete DEVIN_RESUME_LOCK.md and stale test-plan-pr-n.md artifacts once replaced by the new plan.
All phases: preserve event schema, ai:step contract, frontend, and state-machine shape. Control-flow + guards only.

Phase 5 — Tiered integration validation (weak / medium / high)
Run after all stabilization PRs are merged and CI is green. Measure on every tier: (a) turn_id stable per goal, (b) cycle_id changes only on retry, (c) no events emitted outside the FSM.

Tier 1 — Weak (basic correctness). Single-command goal, no retries, no toolchain complexity. Expect: FSM walks Idle → Planning → Executing → Validating → Terminal; run_cmd.started / completed paired; runtime.ok (or runtime.skipped) emitted exactly once; zero duplicates.
Tier 2 — Medium. Goal that triggers dependency.missing → autoinstall → compiler → execution → runtime. Expect: exactly one cycle per unique failure, cycle_id increments on each retry, autonomousConfirm prompts only on classifier-required commands.
Tier 3 — High. Multi-task goal with at least one compile failure + one runtime retry. Expect: correlation fields consistent across all emits, no stale events after Terminal, no post-terminal re-entry.
Record each tier as a separate screen capture. Output PASS/FAIL per tier plus the three correlation metrics.

Done criteria
All Phase 4 PRs merged, CI green, no open Devin Review comments.
All three Phase 5 tiers PASS with duplicates=0 and correlation consistent.
PROJECT_MEMORY.md reflects current goal_running + FSM semantics.
