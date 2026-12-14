//! 代理引擎模块，实现自主循环、分类与任务分发。
//!
//! ## Turn unification (ORCH cleanup / VL-CTX-001 / VL-CTX-002)
//! - **Shared:** [`crate::orchestration::resolve_turn_model`] (CLI `loop_` + Web
//!   [`agent::Agent::turn`]), [`context_orch::prepare_turn_history`] (compact + layered;
//!   live first hop consumes that history — VL-NA-030),
//!   L2 tool_dispatcher merge, and tool iteration via [`loop_::run_tool_call_loop`]
//!   (Web ApprovalHub / HITL still injected as `ToolBatchGateExtras` adapters).
//! - **Live DAG hop-end:** [`graph_scheduler`] is the GOV-007 entry for
//!   successful hops (CLI `loop_` + Web [`agent::Agent::turn`]); no per-hop
//!   observe on the success path (VL-APE-001). LLM hops default to native
//!   `tool_calls`; tool-only nodes call [`tool_batch::execute_tool_batch`]
//!   (VL-APE-003). Ready-set waves run independent tool nodes in one batch
//!   (VL-APE-004); typed fail freezes the completed prefix (no success splice).
//!   Budget tests (VL-APE-005): chat_only one LLM; success hops add zero observe;
//!   parlor at most one.
//! - **Still dual:** approval backend *adapters* (stdin vs ApprovalHub) and CLI
//!   fold/render — not a second policy or tool-loop body.
//!
//! ## Bootstrap unification (VL-REVIEW2-A0 / GOV-007)
//! - **Canonical:** [`assemble::assemble_runtime`] (Config → security/memory/tools/
//!   provider/dispatcher). Web `Agent::from_config`, CLI `loop_::run` /
//!   `process_message`, and Channel `start_channels` call this entry.
//! - **Single turn entry (GOV-007):** `velaclaw agent -m` (`agent::run`) and gateway
//!   `run_agent_chat` both call [`agent::Agent::turn`] → `invoke_tool_loop_once` →
//!   `loop_::run_tool_call_loop`. Channel/cron interactive paths that still use
//!   `loop_::process_message` share the same tool-loop body but not this turn wrapper.
//! - **Adapters only:** peripherals merge, stdin vs ApprovalHub, channel listeners,
//!   CLI fold/render.
#[allow(clippy::module_inception)]
pub mod agent;
#[cfg(feature = "ai-protocol")]
pub mod artifact_contract;
pub mod assemble;
#[cfg(feature = "ai-protocol")]
pub mod bounded_dag;
#[cfg(feature = "ai-protocol")]
pub mod bounded_dag_context;
#[cfg(feature = "ai-protocol")]
pub mod bounded_dag_delivery;
#[cfg(feature = "ai-protocol")]
pub mod bounded_dag_live;
#[cfg(feature = "ai-protocol")]
pub mod candidate_dag;
#[cfg(feature = "ai-protocol")]
pub mod capability_contract;
#[cfg(feature = "ai-protocol")]
pub mod capability_route;
pub mod classifier;
#[cfg(feature = "ai-protocol")]
pub mod context_contract;
pub mod context_orch;
#[cfg(feature = "ai-protocol")]
pub mod dag_runner;
pub mod dispatcher;
pub mod double_esc;
#[cfg(feature = "ai-protocol")]
pub mod envelope_pilot;
pub mod evidence_window;
#[cfg(feature = "ai-protocol")]
pub mod graph_scheduler;
pub mod hop_stop;
pub mod host_phase;
#[cfg(feature = "ai-protocol")]
pub mod intent_route;
pub mod loop_;
#[cfg(feature = "ai-protocol")]
pub mod macro_task_graph;
pub mod memory_loader;
pub mod probe_dedup;
pub mod prompt;
pub mod prompt_composer;
pub mod session_resume;
pub mod subagent;
pub mod tool_batch;
pub mod turn_cancel;
pub mod turn_progress;
pub mod workspace_undo;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use agent::{Agent, AgentBuilder};
#[allow(unused_imports)]
pub use loop_::{process_message, run, AgentRunOpts};
