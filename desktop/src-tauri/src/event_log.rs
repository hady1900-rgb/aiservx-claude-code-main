//! Event correlation + lifecycle state machine for the OC-Titan
//! pipeline (P0).
//!
//! # Why this module exists
//!
//! Real-pipeline observation in earlier sessions surfaced four
//! classes of `ai:step` anomalies that correlated strongly with
//! concurrent pipeline entry:
//!
//! 1. `run_cmd.started` emitted multiple times for the same command
//!    within one logical cycle.
//! 2. `run_cmd.completed` observed with no preceding `run_cmd.started`
//!    in the same cycle.
//! 3. Stale `autoinstall.ok` payloads re-emitted during unrelated
//!    downstream cycles (e.g. while `npx tsx` was running).
//! 4. Full pipeline re-runs after a successful `runtime.ok` that had
//!    already broken out of the retry loop.
//!
//! The idempotency guard on `run_codegen_envelope` (PR #3) eliminated
//! the concurrent-entry root cause. This module adds the **correlation
//! + enforcement** layer on top, so future regressions surface as
//! dropped-with-warning events (visible in traces + logs) rather than
//! silently corrupt UI state.
//!
//! # Design — per user guidance (keep the FSM tiny)
//!
//! - A single turn of `run_codegen_envelope` corresponds to a `turn_id`
//!   (UUID v4). One turn spans the full retry budget.
//! - Each iteration of the retry loop is a `cycle_id` (UUID v4).
//!   Events tagged with the same `cycle_id` form an ordered,
//!   non-duplicated sequence.
//! - The per-cycle FSM is deliberately **four states** — sub-phases
//!   (`guard` / `compiler` / `classify` / `exec` / `confirm` /
//!   `autoinstall` / `apply`) ride as `phase` **metadata**, not as
//!   distinct transitions. This avoids the state-explosion trap and
//!   keeps the validator focused on ordering + pairing.
//!
//! ```text
//!   Idle → Planning → Executing → Validating → Terminal
//!            ↑           ↓
//!            └───────────┘   (Executing → Planning: repair-retry
//!                             allowed within one cycle)
//! ```
//!
//! # Enforcement the validator performs at emit time
//!
//! - **Post-terminal drop.** Once a cycle transitions to `Terminal`,
//!   any further `emit_step` calls tagged with that cycle are dropped
//!   and logged at `warn` level. This closes the re-entry loophole.
//! - **`run_cmd.started` pairing.** A given `cmd` may fire
//!   `run_cmd.started` at most once per cycle. Duplicate starts are
//!   dropped.
//! - **Correlation fields always injected.** `turn_id`, `cycle_id`,
//!   `attempt`, `role`, `label`, `status`, and (when provided) `phase`
//!   are merged into the payload. Caller-supplied fields win on
//!   collision so existing event shapes (`exit_code`, `duration_ms`,
//!   `reason`, …) remain unchanged.
//!
//! The validator **never panics** on a rejected event. Dropping with a
//! `tracing::warn!` is deliberate: the pipeline should degrade
//! gracefully, and tests / traces still surface the regression.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

/// The four-state pipeline FSM. Everything more granular rides as
/// `phase` metadata on the emitted event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleState {
    /// Freshly constructed cycle, no work started.
    Idle,
    /// Envelope generation + repair-retries. Guard / compiler /
    /// classifier all emit under `phase=guard|compiler|classify`
    /// while state is `Planning` — they are decisions inside this
    /// phase, not separate states.
    Planning,
    /// The `run_cmd` apply/execute step. Entered when the envelope
    /// has been fully generated, guarded, compiled, and classified,
    /// and we are about to spawn the child process (or await a
    /// confirm modal).
    Executing,
    /// §V.3 runtime validation — reprompt the LLM on a non-zero
    /// exit, or break-out on a zero exit.
    Validating,
    /// Terminal state. No further emits permitted on this cycle.
    /// Reached on `runtime.ok`, `runtime.skipped`, a final
    /// `runtime.errors` when the retry budget is exhausted, or any
    /// error-path that returns from `run_codegen_envelope`.
    Terminal,
}

impl CycleState {
    /// Allowed forward transitions. `Planning → Executing →
    /// Validating → Terminal` is the happy path. `Executing →
    /// Planning` (repair-retry within one cycle) is allowed because
    /// the pipeline can re-enter the planner on a compile / guard
    /// failure. `Terminal` absorbs everything.
    fn can_transition_to(self, next: CycleState) -> bool {
        use CycleState::*;
        match (self, next) {
            // Forward happy path.
            (Idle, Planning) => true,
            (Planning, Executing) => true,
            (Executing, Validating) => true,
            (Validating, Terminal) => true,

            // Early terminal (policy refusal, unrecoverable error)
            // from any non-terminal state.
            (_, Terminal) if self != Terminal => true,

            // Repair-retry within a cycle: a compile / guard failure
            // can bounce us back to Planning from Executing.
            (Executing, Planning) => true,
            (Validating, Planning) => true,

            // Idempotent self-transitions (repeated phase-stamp
            // emits) are a no-op, neither accepted nor rejected at
            // the FSM level. The validator treats them as "no
            // transition" rather than a rejected one.
            (s, n) if s == n => true,

            _ => false,
        }
    }
}

/// Per-cycle correlation context. Cheap to clone (`Arc` of inner
/// state). Cloned across async boundaries so the same mutable-inner
/// state is visible wherever the cycle is in flight.
#[derive(Clone)]
pub struct CycleCtx {
    pub turn_id: String,
    pub cycle_id: String,
    pub attempt: u32,
    inner: Arc<Mutex<CycleCtxInner>>,
}

struct CycleCtxInner {
    state: CycleState,
    /// Commands that have already fired `run_cmd.started` in this
    /// cycle. Duplicate `started` events for the same `(cycle_id,
    /// cmd)` are dropped at the emit layer (anomaly #1 from the
    /// observation run).
    seen_started: HashSet<String>,
}

impl CycleCtx {
    /// Construct a new cycle under an existing turn. Caller is
    /// responsible for generating `turn_id` once per
    /// `run_codegen_envelope` call and threading it through.
    pub fn new(turn_id: String, attempt: u32) -> Self {
        Self {
            turn_id,
            cycle_id: Uuid::new_v4().to_string(),
            attempt,
            inner: Arc::new(Mutex::new(CycleCtxInner {
                state: CycleState::Idle,
                seen_started: HashSet::new(),
            })),
        }
    }

    /// Transition the FSM. Rejected transitions log a warning and
    /// leave the state unchanged. Returns `true` if the transition
    /// was accepted (including idempotent self-transitions).
    pub fn transition(&self, next: CycleState) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.state.can_transition_to(next) {
            inner.state = next;
            true
        } else {
            tracing::warn!(
                "cycle {} rejected transition {:?} -> {:?}",
                self.cycle_id,
                inner.state,
                next
            );
            false
        }
    }

    pub fn state(&self) -> CycleState {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).state
    }

    pub fn is_terminal(&self) -> bool {
        self.state() == CycleState::Terminal
    }

    /// Emit an `ai:step` event with correlation + validation.
    ///
    /// `extra` is merged on top of the auto-injected correlation
    /// fields; caller wins on collision so existing event shapes are
    /// preserved bit-for-bit.
    ///
    /// Returns `true` if the event was emitted, `false` if it was
    /// dropped by the validator (post-terminal or duplicate
    /// `run_cmd.started`).
    pub fn emit_step(
        &self,
        app: &AppHandle,
        role: &str,
        label: &str,
        status: &str,
        phase: Option<&str>,
        extra: Value,
    ) -> bool {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());

            // Post-terminal guard — closes anomaly #4.
            if inner.state == CycleState::Terminal {
                tracing::warn!(
                    "dropped post-terminal event cycle={} label={}",
                    self.cycle_id,
                    label
                );
                return false;
            }

            // `run_cmd.started` pairing — closes anomaly #1.
            if label == "run_cmd.started" {
                if let Some(cmd) = extra.get("cmd").and_then(|c| c.as_str()) {
                    if !inner.seen_started.insert(cmd.to_string()) {
                        tracing::warn!(
                            "dropped duplicate run_cmd.started cycle={} cmd={}",
                            self.cycle_id,
                            cmd
                        );
                        return false;
                    }
                }
            }
        }

        let payload = merge_correlation(
            extra,
            &self.turn_id,
            &self.cycle_id,
            self.attempt,
            role,
            label,
            status,
            phase,
        );
        let _ = app.emit("ai:step", payload);
        true
    }
}

/// Free-function emit for call sites that **do not** have a
/// `CycleCtx` in scope (e.g. the legacy `start_goal` / `send_chat`
/// paths that predate the envelope pipeline). Correlation fields
/// are omitted — the UI can tell "bare" legacy events apart from
/// correlated envelope events by the absence of `turn_id`.
///
/// This function exists so non-envelope callers can migrate to the
/// unified helper incrementally without being forced to invent a
/// synthetic cycle context.
pub fn emit_bare(
    app: &AppHandle,
    role: &str,
    label: &str,
    status: &str,
    phase: Option<&str>,
    extra: Value,
) {
    let mut payload = extra;
    if let Some(obj) = payload.as_object_mut() {
        obj.entry("role".to_string()).or_insert(json!(role));
        obj.entry("label".to_string()).or_insert(json!(label));
        obj.entry("status".to_string()).or_insert(json!(status));
        if let Some(phase) = phase {
            obj.entry("phase".to_string()).or_insert(json!(phase));
        }
    }
    let _ = app.emit("ai:step", payload);
}

/// Unified emit helper used by every pipeline site that lives
/// **inside** the envelope path (controller, run_cmd_gate,
/// autoinstall, compiler_gate, dependency_guard, runtime_validation).
///
/// Looks up the currently-active `CycleCtx` via the caller-supplied
/// `active_cycle` slot. If present, emission goes through
/// `CycleCtx::emit_step` (correlation + FSM + pairing enforcement).
/// If absent (legacy path, synchronous pre-loop emit, etc.), falls
/// back to `emit_bare`.
///
/// The slot is threaded explicitly rather than pulled from
/// thread-local / task-local storage because the envelope pipeline
/// crosses Tokio task boundaries (spawned sub-futures for confirm
/// modals, child stdout readers, etc.) and task-locals do not
/// propagate across `spawn`.
pub fn emit_ai_step(
    app: &AppHandle,
    active_cycle: &Mutex<Option<Arc<CycleCtx>>>,
    role: &str,
    label: &str,
    status: &str,
    phase: Option<&str>,
    extra: Value,
) -> bool {
    // Lock briefly, clone the `Arc` out, drop the lock before emit
    // so no std Mutex is held across the `app.emit` call.
    let ctx = {
        let guard = active_cycle.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().cloned()
    };
    match ctx {
        Some(c) => c.emit_step(app, role, label, status, phase, extra),
        None => {
            emit_bare(app, role, label, status, phase, extra);
            true
        }
    }
}

/// Construct a new `turn_id` (UUID v4). Call once per
/// `run_codegen_envelope` invocation; thread the returned `String`
/// through every cycle so their events can be collated upstream.
pub fn new_turn_id() -> String {
    Uuid::new_v4().to_string()
}

fn merge_correlation(
    extra: Value,
    turn_id: &str,
    cycle_id: &str,
    attempt: u32,
    role: &str,
    label: &str,
    status: &str,
    phase: Option<&str>,
) -> Value {
    let mut payload = extra;
    let obj = match payload.as_object_mut() {
        Some(o) => o,
        None => {
            // The caller passed a non-object `Value` (e.g. `json!(null)`
            // or a bare string). Wrap it so correlation metadata has
            // somewhere to land without dropping the original payload.
            let wrapped = json!({ "extra": payload });
            payload = wrapped;
            payload.as_object_mut().expect("wrapped is an object")
        }
    };
    obj.entry("role".to_string()).or_insert(json!(role));
    obj.entry("label".to_string()).or_insert(json!(label));
    obj.entry("status".to_string()).or_insert(json!(status));
    obj.entry("turn_id".to_string()).or_insert(json!(turn_id));
    obj.entry("cycle_id".to_string()).or_insert(json!(cycle_id));
    obj.entry("attempt".to_string()).or_insert(json!(attempt));
    if let Some(phase) = phase {
        obj.entry("phase".to_string()).or_insert(json!(phase));
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> CycleCtx {
        CycleCtx::new("turn-test".to_string(), 0)
    }

    #[test]
    fn fsm_happy_path() {
        let c = ctx();
        assert_eq!(c.state(), CycleState::Idle);
        assert!(c.transition(CycleState::Planning));
        assert!(c.transition(CycleState::Executing));
        assert!(c.transition(CycleState::Validating));
        assert!(c.transition(CycleState::Terminal));
        assert!(c.is_terminal());
    }

    #[test]
    fn fsm_repair_retry_from_executing_allowed() {
        let c = ctx();
        assert!(c.transition(CycleState::Planning));
        assert!(c.transition(CycleState::Executing));
        // Compile failure bounces us back — this is legal within one cycle.
        assert!(c.transition(CycleState::Planning));
        assert!(c.transition(CycleState::Executing));
    }

    #[test]
    fn fsm_early_terminal_from_any_state_allowed() {
        for non_terminal in [
            CycleState::Idle,
            CycleState::Planning,
            CycleState::Executing,
            CycleState::Validating,
        ] {
            let c = ctx();
            if non_terminal != CycleState::Idle {
                assert!(c.transition(CycleState::Planning));
            }
            if matches!(non_terminal, CycleState::Executing | CycleState::Validating) {
                assert!(c.transition(CycleState::Executing));
            }
            if non_terminal == CycleState::Validating {
                assert!(c.transition(CycleState::Validating));
            }
            assert!(c.transition(CycleState::Terminal));
            assert!(c.is_terminal());
        }
    }

    #[test]
    fn fsm_terminal_is_absorbing() {
        let c = ctx();
        assert!(c.transition(CycleState::Planning));
        assert!(c.transition(CycleState::Terminal));
        // No further transitions allowed (except the idempotent
        // self-transition which is a no-op).
        assert!(!c.transition(CycleState::Planning));
        assert!(!c.transition(CycleState::Executing));
        assert!(!c.transition(CycleState::Validating));
        // Self-transition is accepted as a no-op.
        assert!(c.transition(CycleState::Terminal));
    }

    #[test]
    fn fsm_rejects_skip_from_idle() {
        let c = ctx();
        assert!(!c.transition(CycleState::Executing));
        // State unchanged by the rejected transition.
        assert_eq!(c.state(), CycleState::Idle);
    }

    #[test]
    fn merge_correlation_injects_fields_and_caller_wins_on_collision() {
        // Caller supplies `attempt=99`; correlation's `attempt=0`
        // must not overwrite it. Caller also supplies `foo`, which
        // must survive untouched.
        let out = merge_correlation(
            json!({"attempt": 99, "foo": "bar"}),
            "T",
            "C",
            0,
            "r",
            "l",
            "s",
            Some("p"),
        );
        assert_eq!(out["attempt"], json!(99));
        assert_eq!(out["foo"], json!("bar"));
        assert_eq!(out["turn_id"], json!("T"));
        assert_eq!(out["cycle_id"], json!("C"));
        assert_eq!(out["role"], json!("r"));
        assert_eq!(out["phase"], json!("p"));
    }

    #[test]
    fn merge_correlation_wraps_non_object_payload() {
        let out = merge_correlation(json!("just a string"), "T", "C", 0, "r", "l", "s", None);
        assert_eq!(out["extra"], json!("just a string"));
        assert_eq!(out["turn_id"], json!("T"));
    }

    #[test]
    fn seen_started_tracks_dupes_per_cycle_but_not_across_cycles() {
        // We test the HashSet semantics directly rather than going
        // through a real AppHandle (which would require a Tauri
        // test harness).
        let c1 = CycleCtx::new("T".into(), 0);
        let c2 = CycleCtx::new("T".into(), 1);

        let check_insert = |c: &CycleCtx, cmd: &str| -> bool {
            c.inner
                .lock()
                .unwrap()
                .seen_started
                .insert(cmd.to_string())
        };

        assert!(check_insert(&c1, "npm install lodash"));
        // Dup in same cycle → false.
        assert!(!check_insert(&c1, "npm install lodash"));
        // Same cmd in a different cycle → fresh, true.
        assert!(check_insert(&c2, "npm install lodash"));
    }
}
