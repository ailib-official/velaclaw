use crate::agent::dispatcher::ToolDispatcher;
use crate::agent::memory_loader::{DefaultMemoryLoader, MemoryLoader};
use crate::agent::prompt::{PromptContext, SystemPromptBuilder};
use crate::approval::{ApprovalHub, ApprovalManager, HumanInputHub};
use crate::cli_render::{prefix_agent_lines, RenderOpts};
use crate::config::{Config, DEFAULT_PROTOCOL_MODEL_ID};
use crate::memory::{self, Memory, MemoryCategory};
use crate::observability::{Observer, ObserverEvent};
use crate::providers::{ChatMessage, ConversationMessage, Provider};
use crate::security::PolicyHandle;
use crate::tools::{HumanInputAttach, Tool, ToolSpec};
use anyhow::Result;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;
use velaclaw_agent_runtime::{conversation_from_tool_loop_history, reintegrate_prepared_chat};

pub struct Agent {
    #[cfg(feature = "ai-protocol")]
    execution: Option<crate::execution::ExecutionHandle>,
    provider: Box<dyn Provider>,
    tools: Vec<Box<dyn Tool>>,
    tool_specs: Vec<ToolSpec>,
    memory: Arc<dyn Memory>,
    observer: Arc<dyn Observer>,
    prompt_builder: SystemPromptBuilder,
    tool_dispatcher: Box<dyn ToolDispatcher>,
    memory_loader: Box<dyn MemoryLoader>,
    config: crate::config::AgentConfig,
    model_name: String,
    temperature: f64,
    workspace_dir: std::path::PathBuf,
    identity_config: crate::config::IdentityConfig,
    skills: Vec<crate::skills::Skill>,
    skills_prompt_mode: crate::config::SkillsPromptInjectionMode,
    auto_save: bool,
    /// VL-MEM-001: fresh session on agent construct; Conversation autosave/recall scoped here.
    session_id: String,
    history: Vec<ConversationMessage>,
    classification_config: crate::config::QueryClassificationConfig,
    available_hints: Vec<String>,
    peer_logical_ids: Vec<String>,
    model_routes: Vec<crate::config::ModelRouteConfig>,
    host_aliases: Vec<String>,
    security: PolicyHandle,
    gateway_approval: Option<(ApprovalManager, Arc<ApprovalHub>)>,
    /// Shared attach slot for `request_human_input` (same Arc as the tool).
    human_input_attach: HumanInputAttach,
    /// Active hub when gateway HITL is enabled (for secret_slot resolution).
    human_input_hub: Option<Arc<HumanInputHub>>,
    /// When set, `turn` / `run_interactive` render Markdown and prefix agent lines for CLI.
    cli_render: Option<RenderOpts>,
    /// CR-CAP-003: opt-in intent→Tag→index route host context (default-off).
    #[cfg(feature = "ai-protocol")]
    intent_route_host: Option<crate::agent::intent_route::IntentRouteHost>,
    /// ORCH-HOST-001: opt-in host Decide context (default-off).
    #[cfg(feature = "ai-protocol")]
    host_decide_host: Option<crate::orchestration::HostDecideHost>,
    /// Explicit user pick (Web `model_id` / CLI `-p/--model`); beats host_decide.
    explicit_model: Option<String>,
    /// Last turn's model decision (observe / UX honesty).
    #[cfg(feature = "ai-protocol")]
    last_turn_model: Option<crate::orchestration::TurnModelDecision>,
    /// Per-turn cancel (Web Stop / CLI double-Esc).
    cancellation_token: Option<tokio_util::sync::CancellationToken>,
    /// Optional progress fan-out for Web WS frames.
    progress_tx: Option<tokio::sync::mpsc::Sender<crate::agent::turn_progress::TurnProgress>>,
    /// VL-MA-004: Plan blocks mutating tools; default Build.
    host_phase: crate::agent::host_phase::HostPhase,
}

pub struct AgentBuilder {
    #[cfg(feature = "ai-protocol")]
    execution: Option<crate::execution::ExecutionHandle>,
    provider: Option<Box<dyn Provider>>,
    tools: Option<Vec<Box<dyn Tool>>>,
    memory: Option<Arc<dyn Memory>>,
    observer: Option<Arc<dyn Observer>>,
    prompt_builder: Option<SystemPromptBuilder>,
    tool_dispatcher: Option<Box<dyn ToolDispatcher>>,
    memory_loader: Option<Box<dyn MemoryLoader>>,
    config: Option<crate::config::AgentConfig>,
    model_name: Option<String>,
    temperature: Option<f64>,
    workspace_dir: Option<std::path::PathBuf>,
    identity_config: Option<crate::config::IdentityConfig>,
    skills: Option<Vec<crate::skills::Skill>>,
    skills_prompt_mode: Option<crate::config::SkillsPromptInjectionMode>,
    auto_save: Option<bool>,
    classification_config: Option<crate::config::QueryClassificationConfig>,
    available_hints: Option<Vec<String>>,
    peer_logical_ids: Option<Vec<String>>,
    model_routes: Option<Vec<crate::config::ModelRouteConfig>>,
    host_aliases: Option<Vec<String>>,
    security: Option<PolicyHandle>,
    human_input_attach: Option<HumanInputAttach>,
    #[cfg(feature = "ai-protocol")]
    intent_route_host: Option<crate::agent::intent_route::IntentRouteHost>,
    #[cfg(feature = "ai-protocol")]
    host_decide_host: Option<crate::orchestration::HostDecideHost>,
    explicit_model: Option<String>,
}

impl AgentBuilder {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "ai-protocol")]
            execution: None,
            provider: None,
            tools: None,
            memory: None,
            observer: None,
            prompt_builder: None,
            tool_dispatcher: None,
            memory_loader: None,
            config: None,
            model_name: None,
            temperature: None,
            workspace_dir: None,
            identity_config: None,
            skills: None,
            skills_prompt_mode: None,
            auto_save: None,
            classification_config: None,
            available_hints: None,
            peer_logical_ids: None,
            model_routes: None,
            host_aliases: None,
            security: None,
            human_input_attach: None,
            #[cfg(feature = "ai-protocol")]
            intent_route_host: None,
            #[cfg(feature = "ai-protocol")]
            host_decide_host: None,
            explicit_model: None,
        }
    }

    pub fn provider(mut self, provider: Box<dyn Provider>) -> Self {
        self.provider = Some(provider);
        self
    }

    #[cfg(feature = "ai-protocol")]
    pub fn execution(mut self, execution: Option<crate::execution::ExecutionHandle>) -> Self {
        self.execution = execution;
        self
    }

    pub fn tools(mut self, tools: Vec<Box<dyn Tool>>) -> Self {
        self.tools = Some(tools);
        self
    }

    pub fn memory(mut self, memory: Arc<dyn Memory>) -> Self {
        self.memory = Some(memory);
        self
    }

    pub fn observer(mut self, observer: Arc<dyn Observer>) -> Self {
        self.observer = Some(observer);
        self
    }

    pub fn prompt_builder(mut self, prompt_builder: SystemPromptBuilder) -> Self {
        self.prompt_builder = Some(prompt_builder);
        self
    }

    pub fn tool_dispatcher(mut self, tool_dispatcher: Box<dyn ToolDispatcher>) -> Self {
        self.tool_dispatcher = Some(tool_dispatcher);
        self
    }

    pub fn memory_loader(mut self, memory_loader: Box<dyn MemoryLoader>) -> Self {
        self.memory_loader = Some(memory_loader);
        self
    }

    pub fn config(mut self, config: crate::config::AgentConfig) -> Self {
        self.config = Some(config);
        self
    }

    pub fn model_name(mut self, model_name: String) -> Self {
        self.model_name = Some(model_name);
        self
    }

    pub fn temperature(mut self, temperature: f64) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn workspace_dir(mut self, workspace_dir: std::path::PathBuf) -> Self {
        self.workspace_dir = Some(workspace_dir);
        self
    }

    pub fn identity_config(mut self, identity_config: crate::config::IdentityConfig) -> Self {
        self.identity_config = Some(identity_config);
        self
    }

    pub fn skills(mut self, skills: Vec<crate::skills::Skill>) -> Self {
        self.skills = Some(skills);
        self
    }

    pub fn skills_prompt_mode(
        mut self,
        skills_prompt_mode: crate::config::SkillsPromptInjectionMode,
    ) -> Self {
        self.skills_prompt_mode = Some(skills_prompt_mode);
        self
    }

    pub fn auto_save(mut self, auto_save: bool) -> Self {
        self.auto_save = Some(auto_save);
        self
    }

    pub fn classification_config(
        mut self,
        classification_config: crate::config::QueryClassificationConfig,
    ) -> Self {
        self.classification_config = Some(classification_config);
        self
    }

    pub fn available_hints(mut self, available_hints: Vec<String>) -> Self {
        self.available_hints = Some(available_hints);
        self
    }

    pub fn peer_logical_ids(mut self, peer_logical_ids: Vec<String>) -> Self {
        self.peer_logical_ids = Some(peer_logical_ids);
        self
    }

    pub fn model_routes(mut self, model_routes: Vec<crate::config::ModelRouteConfig>) -> Self {
        self.model_routes = Some(model_routes);
        self
    }

    pub fn host_aliases(mut self, host_aliases: Vec<String>) -> Self {
        self.host_aliases = Some(host_aliases);
        self
    }

    pub fn security(mut self, security: PolicyHandle) -> Self {
        self.security = Some(security);
        self
    }

    pub fn human_input_attach(mut self, attach: HumanInputAttach) -> Self {
        self.human_input_attach = Some(attach);
        self
    }

    #[cfg(feature = "ai-protocol")]
    pub fn intent_route_host(
        mut self,
        intent_route_host: Option<crate::agent::intent_route::IntentRouteHost>,
    ) -> Self {
        self.intent_route_host = intent_route_host;
        self
    }

    #[cfg(feature = "ai-protocol")]
    pub fn host_decide_host(
        mut self,
        host_decide_host: Option<crate::orchestration::HostDecideHost>,
    ) -> Self {
        self.host_decide_host = host_decide_host;
        self
    }

    pub fn explicit_model(mut self, explicit_model: Option<String>) -> Self {
        self.explicit_model = explicit_model;
        self
    }

    pub fn build(self) -> Result<Agent> {
        let tools = self
            .tools
            .ok_or_else(|| anyhow::anyhow!("tools are required"))?;
        let tool_specs = tools.iter().map(|tool| tool.spec()).collect();

        Ok(Agent {
            #[cfg(feature = "ai-protocol")]
            execution: self.execution,
            provider: self
                .provider
                .ok_or_else(|| anyhow::anyhow!("provider is required"))?,
            tools,
            tool_specs,
            memory: self
                .memory
                .ok_or_else(|| anyhow::anyhow!("memory is required"))?,
            observer: self
                .observer
                .ok_or_else(|| anyhow::anyhow!("observer is required"))?,
            prompt_builder: self
                .prompt_builder
                .unwrap_or_else(SystemPromptBuilder::with_defaults),
            tool_dispatcher: self
                .tool_dispatcher
                .ok_or_else(|| anyhow::anyhow!("tool_dispatcher is required"))?,
            memory_loader: self
                .memory_loader
                .unwrap_or_else(|| Box::new(DefaultMemoryLoader::default())),
            config: self.config.unwrap_or_default(),
            model_name: self
                .model_name
                .unwrap_or_else(|| DEFAULT_PROTOCOL_MODEL_ID.into()),
            temperature: self.temperature.unwrap_or(0.7),
            workspace_dir: self
                .workspace_dir
                .unwrap_or_else(|| std::path::PathBuf::from(".")),
            identity_config: self.identity_config.unwrap_or_default(),
            skills: self.skills.unwrap_or_default(),
            skills_prompt_mode: self.skills_prompt_mode.unwrap_or_default(),
            auto_save: self.auto_save.unwrap_or(false),
            session_id: memory::new_session_id(),
            history: Vec::new(),
            classification_config: self.classification_config.unwrap_or_default(),
            available_hints: self.available_hints.unwrap_or_default(),
            peer_logical_ids: self.peer_logical_ids.unwrap_or_default(),
            model_routes: self.model_routes.unwrap_or_default(),
            host_aliases: self.host_aliases.unwrap_or_default(),
            security: self
                .security
                .ok_or_else(|| anyhow::anyhow!("security is required"))?,
            gateway_approval: None,
            human_input_attach: self
                .human_input_attach
                .unwrap_or_else(|| Arc::new(Mutex::new(None))),
            human_input_hub: None,
            cli_render: None,
            #[cfg(feature = "ai-protocol")]
            intent_route_host: self.intent_route_host,
            #[cfg(feature = "ai-protocol")]
            host_decide_host: self.host_decide_host,
            explicit_model: self.explicit_model,
            #[cfg(feature = "ai-protocol")]
            last_turn_model: None,
            cancellation_token: None,
            progress_tx: None,
            host_phase: crate::agent::host_phase::HostPhase::Build,
        })
    }
}

impl Agent {
    pub fn builder() -> AgentBuilder {
        AgentBuilder::new()
    }

    pub fn history(&self) -> &[ConversationMessage] {
        &self.history
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// Start a fresh memory session (Conversation/Daily isolation); Core unchanged.
    pub fn start_new_session(&mut self) {
        self.session_id = memory::new_session_id();
        self.history.clear();
    }

    /// Align Agent memory / host_decide session key with an external session id (Web chat).
    pub fn set_session_id(&mut self, session_id: impl Into<String>) {
        let id = session_id.into();
        if !id.trim().is_empty() {
            self.session_id = id;
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Mark an explicit user model pick (Web picker / CLI flags). Beats `host_decide`.
    pub fn set_explicit_model(&mut self, model: Option<String>) {
        self.explicit_model = model.filter(|m| !m.trim().is_empty());
    }

    #[cfg(feature = "ai-protocol")]
    pub fn last_turn_model(&self) -> Option<&crate::orchestration::TurnModelDecision> {
        self.last_turn_model.as_ref()
    }

    /// Enable CLI Markdown rendering and `>>` speaker prefixes for this agent session.
    pub fn set_cli_render(&mut self, opts: RenderOpts) {
        self.cli_render = Some(opts);
    }

    fn format_agent_output(&self, text: &str) -> String {
        if let Some(render_opts) = self.cli_render {
            let rendered = render_opts.render(text);
            prefix_agent_lines(&rendered, render_opts.style)
        } else {
            text.to_string()
        }
    }

    /// Cancel token for the next `turn` (Web Stop / CLI double-Esc).
    pub fn set_cancellation_token(&mut self, token: Option<tokio_util::sync::CancellationToken>) {
        self.cancellation_token = token;
    }

    /// Progress sink for the next `turn` (WebSocket status/step frames).
    pub fn set_progress_tx(
        &mut self,
        tx: Option<tokio::sync::mpsc::Sender<crate::agent::turn_progress::TurnProgress>>,
    ) {
        self.progress_tx = tx;
    }

    pub fn set_host_phase(&mut self, phase: crate::agent::host_phase::HostPhase) {
        self.host_phase = phase;
    }

    /// Enable interactive tool approval for gateway/Web chat (`VL-UI-004`).
    pub fn enable_gateway_approval(
        &mut self,
        hub: Arc<ApprovalHub>,
        config: &crate::config::Config,
    ) -> anyhow::Result<()> {
        let manager = crate::config::create_approval_manager(config)?;
        self.gateway_approval = Some((manager, hub));
        Ok(())
    }

    /// Enable interactive human-input prompts (choice / text / secret / handoff).
    pub fn enable_gateway_hitl(&mut self, hub: Arc<HumanInputHub>) {
        *self.human_input_attach.lock() = Some(Arc::clone(&hub));
        self.human_input_hub = Some(hub);
    }

    pub fn from_config(config: &Config) -> Result<Self> {
        let assembled = crate::agent::assemble::assemble_runtime(
            config,
            crate::config::BootstrapOptions {
                with_embedding_routes: true,
            },
        )?;
        let security = assembled.boot.security;
        let memory = assembled.boot.memory;
        let observer = assembled.boot.observer;
        let tools = assembled.boot.tools;
        let human_input_attach = assembled.boot.human_input_attach;
        let provider = assembled.provider;
        let model_name = assembled.model_name;
        let tool_dispatcher = assembled.tool_dispatcher;

        let available_hints: Vec<String> =
            config.model_routes.iter().map(|r| r.hint.clone()).collect();

        #[cfg(feature = "ai-protocol")]
        let builder = Agent::builder()
            .execution(assembled.execution)
            .provider(provider);
        #[cfg(not(feature = "ai-protocol"))]
        let builder = Agent::builder().provider(provider);

        let builder = builder
            .tools(tools)
            .memory(memory)
            .observer(observer)
            .tool_dispatcher(tool_dispatcher)
            .memory_loader(Box::new(DefaultMemoryLoader::new(
                5,
                config.memory.min_relevance_score,
            )))
            .prompt_builder(SystemPromptBuilder::with_defaults())
            .config(config.agent.clone())
            .model_name(model_name)
            .temperature(config.default_temperature)
            .workspace_dir(config.workspace_dir.clone())
            .classification_config(config.query_classification.clone())
            .available_hints(available_hints)
            .peer_logical_ids(crate::agent::loop_::logical_ids_from_config(config))
            .model_routes(config.model_routes.clone())
            .host_aliases({
                #[cfg(feature = "ai-protocol")]
                {
                    crate::agent::capability_contract::host_aliases_from_deploy(
                        &config.deploy.servers,
                    )
                }
                #[cfg(not(feature = "ai-protocol"))]
                {
                    Vec::new()
                }
            })
            .identity_config(config.identity.clone())
            .skills(crate::skills::load_skills_with_config(
                &config.workspace_dir,
                config,
            ))
            .skills_prompt_mode(config.skills.prompt_injection_mode)
            .auto_save(config.memory.auto_save)
            .security(security)
            .human_input_attach(human_input_attach);

        #[cfg(feature = "ai-protocol")]
        let builder = builder.intent_route_host(Some(
            crate::agent::intent_route::IntentRouteHost::from_config(config),
        ));

        #[cfg(feature = "ai-protocol")]
        let builder = builder.host_decide_host(Some(
            crate::orchestration::HostDecideHost::from_config(config),
        ));

        builder.build()
    }

    /// BYOK execution handle when the agent was built from config (VL-EVO-001).
    #[cfg(feature = "ai-protocol")]
    pub fn execution(&self) -> Option<&crate::execution::ExecutionHandle> {
        self.execution.as_ref()
    }

    /// Mid-loop message-count safety net (not a second orch pipeline).
    /// Full compact+layered runs at turn start/end via [`prepare_history_after_turn`].
    fn trim_conversation_cap(&mut self) {
        let max = self.config.max_history_messages;
        if self.history.len() <= max {
            return;
        }

        let mut system_messages = Vec::new();
        let mut other_messages = Vec::new();

        for msg in self.history.drain(..) {
            match &msg {
                ConversationMessage::Chat(chat) if chat.role == "system" => {
                    system_messages.push(msg);
                }
                _ => other_messages.push(msg),
            }
        }

        if other_messages.len() > max {
            let drop_count = other_messages.len() - max;
            other_messages.drain(0..drop_count);
        }

        self.history = system_messages;
        self.history.extend(other_messages);
    }

    /// End-of-turn history prepare (GOV-007 / VL-CTX-001): compact + layered or trim.
    async fn prepare_history_after_turn(&mut self) -> Result<()> {
        self.prepare_conversation_history().await
    }

    /// Run [`prepare_turn_history`] on Chat frames and reintegrate without
    /// reordering native `AssistantToolCalls` / `ToolResults` frames.
    async fn prepare_conversation_history(&mut self) -> Result<()> {
        self.prepare_conversation_history_inner(true, None).await
    }

    async fn prepare_conversation_history_inner(
        &mut self,
        include_turn_retrieve: bool,
        hop_model: Option<&str>,
    ) -> Result<()> {
        let original_chat_count = self
            .history
            .iter()
            .filter(|m| matches!(m, ConversationMessage::Chat(_)))
            .count();
        let mut chat_hist: Vec<ChatMessage> = self
            .history
            .iter()
            .filter_map(|m| match m {
                ConversationMessage::Chat(c) => Some(c.clone()),
                _ => None,
            })
            .collect();
        if chat_hist.is_empty() {
            self.trim_conversation_cap();
            return Ok(());
        }
        let summarizer = crate::agent::context_orch::HistorySummarizer {
            provider: self.provider.as_ref(),
            model: &self.model_name,
        };
        let extra_chunks = if include_turn_retrieve {
            crate::agent::context_contract::retrieve_turn_extra_chunks(
                &self.workspace_dir,
                self.memory.as_ref(),
                chat_hist
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .map(|m| m.content.as_str())
                    .unwrap_or(""),
                Some(self.session_id.as_str()),
            )
            .await
        } else {
            Vec::new()
        };
        let context_window = self.hop_envelope_window(hop_model);
        crate::agent::context_orch::prepare_turn_history(
            &mut chat_hist,
            crate::agent::context_orch::PrepareHistoryOpts {
                layered: self.config.envelope_assemble,
                compact_context: self.config.compact_context,
                async_pool: self.config.envelope_assemble_async,
                max_history: self.config.max_history_messages,
                compact_context_ratio: self.config.compact_context_ratio,
                extra_chunks: &extra_chunks,
                context_window,
                summarizer: Some(&summarizer),
            },
        )
        .await
        .map_err(|err| {
            crate::agent::envelope_pilot::annotate_hop_budget_error(
                err,
                hop_model.unwrap_or(&self.model_name),
                context_window,
            )
        })?;
        self.history = reintegrate_prepared_chat(&self.history, chat_hist, original_chat_count);
        self.trim_conversation_cap();
        Ok(())
    }

    fn hop_envelope_window(&self, hop_model: Option<&str>) -> Option<u32> {
        #[cfg(feature = "ai-protocol")]
        {
            let routes = self
                .intent_route_host
                .as_ref()
                .map(|h| h.model_routes.as_slice())
                .unwrap_or(&[]);
            if let Some(hop) = hop_model {
                crate::protocol_registry::lookup_hop_context_window(hop, routes)
            } else {
                crate::protocol_registry::lookup_context_window(&self.model_name)
            }
        }
        #[cfg(not(feature = "ai-protocol"))]
        {
            let _ = hop_model;
            None
        }
    }

    fn build_system_prompt(&self) -> Result<String> {
        let instructions = self.tool_dispatcher.prompt_instructions(&self.tools);
        let ctx = PromptContext {
            workspace_dir: &self.workspace_dir,
            model_name: &self.model_name,
            tools: &self.tools,
            skills: &self.skills,
            skills_prompt_mode: self.skills_prompt_mode,
            identity_config: Some(&self.identity_config),
            dispatcher_instructions: &instructions,
            prompt_mode: crate::agent::prompt_composer::PromptMode::Full,
            compact_tool_catalog: false,
        };
        let mut prompt = self.prompt_builder.build(&ctx)?;
        if let Some(note) = self.host_phase.system_note() {
            prompt.push_str("\n\n");
            prompt.push_str(note);
        }
        Ok(prompt)
    }

    fn build_work_node_system_prompt(&self) -> Result<String> {
        let instructions = self.tool_dispatcher.prompt_instructions(&self.tools);
        let ctx = PromptContext {
            workspace_dir: &self.workspace_dir,
            model_name: &self.model_name,
            tools: &self.tools,
            skills: &self.skills,
            skills_prompt_mode: crate::config::SkillsPromptInjectionMode::Compact,
            identity_config: Some(&self.identity_config),
            dispatcher_instructions: &instructions,
            prompt_mode: crate::agent::prompt_composer::PromptMode::Minimal,
            compact_tool_catalog: true,
        };
        let mut prompt = self.prompt_builder.build(&ctx)?;
        if let Some(note) = self.host_phase.system_note() {
            prompt.push_str("\n\n");
            prompt.push_str(note);
        }
        Ok(prompt)
    }

    fn classify_model(&self, user_message: &str) -> Result<String> {
        #[cfg(feature = "ai-protocol")]
        {
            let req = crate::orchestration::TurnModelRequest {
                user_message,
                session_key: self.session_id.as_str(),
                default_model: self.model_name.as_str(),
                explicit_model: self.explicit_model.as_deref(),
                host_decide: self.host_decide_host.as_ref(),
                intent_route: self.intent_route_host.as_ref(),
                classification: &self.classification_config,
                available_hints: &self.available_hints,
                lane: crate::orchestration::TurnLane::WorkCognition,
            };
            let decision = crate::orchestration::resolve_turn_model(&req)?;
            Ok(decision.model)
        }
        #[cfg(not(feature = "ai-protocol"))]
        {
            let _ = user_message;
            Ok(super::classifier::resolve_model_for_message(
                &self.classification_config,
                &self.available_hints,
                &self.model_name,
                user_message,
            ))
        }
    }

    /// Resolve turn model and remember the decision for observe/UX.
    fn classify_model_tracked(&mut self, user_message: &str) -> Result<String> {
        #[cfg(feature = "ai-protocol")]
        {
            let req = crate::orchestration::TurnModelRequest {
                user_message,
                session_key: self.session_id.as_str(),
                default_model: self.model_name.as_str(),
                explicit_model: self.explicit_model.as_deref(),
                host_decide: self.host_decide_host.as_ref(),
                intent_route: self.intent_route_host.as_ref(),
                classification: &self.classification_config,
                available_hints: &self.available_hints,
                lane: crate::orchestration::TurnLane::WorkCognition,
            };
            let decision = crate::orchestration::resolve_turn_model(&req)?;
            let model = decision.model.clone();
            self.last_turn_model = Some(decision);
            Ok(model)
        }
        #[cfg(not(feature = "ai-protocol"))]
        self.classify_model(user_message)
    }

    /// Ensure the system prompt is the first history entry (for Web UI history seeding).
    pub fn ensure_system_prompt(&mut self) -> Result<()> {
        if self.history.is_empty() {
            let system_prompt = self.build_system_prompt()?;
            self.history
                .push(ConversationMessage::Chat(ChatMessage::system(
                    system_prompt,
                )));
        }
        Ok(())
    }

    /// Append a chat message to history (used when seeding prior Web UI turns).
    pub fn push_chat_message(&mut self, message: ChatMessage) {
        self.history.push(ConversationMessage::Chat(message));
    }

    pub async fn turn(&mut self, user_message: &str) -> Result<String> {
        self.ensure_system_prompt()?;

        if self.auto_save {
            if let Err(err) = self
                .memory
                .store(
                    "user_msg",
                    user_message,
                    MemoryCategory::Conversation,
                    Some(self.session_id.as_str()),
                )
                .await
            {
                tracing::warn!(error = %err, "auto_save failed to store user message");
            }
        }

        let context = self
            .memory_loader
            .load_context(
                self.memory.as_ref(),
                user_message,
                Some(self.session_id.as_str()),
            )
            .await
            .unwrap_or_default();

        let enriched = if context.is_empty() {
            user_message.to_string()
        } else {
            format!("{context}{user_message}")
        };

        self.history
            .push(ConversationMessage::Chat(ChatMessage::user(
                enriched.clone(),
            )));

        #[cfg(feature = "ai-protocol")]
        let skip_pre_envelope = crate::agent::bounded_dag_live::skip_session_prepare_for_live(
            self.config.bounded_dag_live,
            self.host_phase,
        );
        #[cfg(not(feature = "ai-protocol"))]
        let skip_pre_envelope = false;
        if !skip_pre_envelope {
            self.prepare_conversation_history().await?;
        }

        crate::agent::bounded_dag_live::note_live_scheduler_retired(self.config.bounded_dag_live);

        #[cfg(feature = "ai-protocol")]
        if self.config.macro_task_graph_enabled {
            return crate::agent::macro_task_graph::run_task_graph_turn(self, user_message).await;
        }

        self.invoke_tool_loop_once(user_message).await
    }

    /// One `run_tool_call_loop` over current history (GOV-007 canonical body).
    pub(super) async fn invoke_tool_loop_once(&mut self, user_message: &str) -> Result<String> {
        let effective_model = self.classify_model_tracked(user_message)?;
        self.invoke_tool_loop_resolved_with(effective_model, true)
            .await
    }

    async fn invoke_tool_loop_resolved(&mut self, effective_model: String) -> Result<String> {
        self.invoke_tool_loop_resolved_with(effective_model, true)
            .await
    }

    async fn invoke_tool_loop_resolved_with(
        &mut self,
        effective_model: String,
        allow_tools: bool,
    ) -> Result<String> {
        // VL-CTX-002 / GOV-007: single tool-iteration body (`run_tool_call_loop`).
        // ApprovalHub / HumanInputHub stay as backend adapters via gate_extras.
        let mut loop_history = self.tool_dispatcher.to_provider_messages(&self.history);
        let provider_name = crate::protocol_registry::provider_id_from_logical(&effective_model);
        let text_tool_result_history = !self.tool_dispatcher.should_send_tool_specs();

        let approval_hub = self.gateway_approval.as_ref().and_then(|(mgr, hub)| {
            // Full autonomy + auto_approve: do not block REST/Web turns on ApprovalHub
            // when no browser modal is connected (CLI path never wires a hub).
            if mgr.is_full_autonomy() {
                None
            } else {
                Some(Arc::clone(hub))
            }
        });
        let gate_extras = crate::agent::tool_batch::ToolBatchGateExtras {
            approval_hub,
            human_input_hub: self.human_input_hub.clone(),
            host_phase: self.host_phase,
            macro_stages: self.config.macro_stages.clone(),
            loop_compact: Some(crate::agent::tool_batch::ToolLoopCompact {
                max_history: self.config.max_history_messages,
                compact_context_ratio: self.config.compact_context_ratio,
                context_window: self.hop_envelope_window(None),
            }),
            read_roots: Vec::new(),
            no_product_edit: false,
            no_scratch_write: false,
            turn_scratch_rel: None,
        };
        let approval_mgr = self.gateway_approval.as_ref().map(|(mgr, _)| mgr);

        let soft_fail = crate::agent::loop_::SoftFailLoopCtx {
            session_key: self.session_id.as_str(),
            config: None,
            #[cfg(feature = "ai-protocol")]
            host_decide: self.host_decide_host.as_ref(),
            surface: velaclaw_agent_runtime::SoftFailSurface::Web,
            peer_logical_ids: &self.peer_logical_ids,
            model_routes: self.model_routes.as_slice(),
            session_model: self
                .explicit_model
                .as_deref()
                .or(Some(self.model_name.as_str())),
            probe: None,
            hop_tool_accum: None,
            block_retrieve_tools: false,
        };

        let render_opts = self.cli_render.unwrap_or(RenderOpts {
            style: crate::cli_render::RenderStyle {
                ansi: false,
                markdown: true,
            },
            fold_lines: 10,
            fold_enabled: false,
        });

        let observer: Arc<dyn Observer> = if let Some(tx) = &self.progress_tx {
            Arc::new(crate::agent::turn_progress::ProgressObserver::forwarding(
                Arc::clone(&self.observer),
                tx.clone(),
            ))
        } else if self.cli_render.is_some() || self.cancellation_token.is_some() {
            Arc::new(crate::agent::turn_progress::ProgressObserver::cli(
                Arc::clone(&self.observer),
            ))
        } else {
            Arc::clone(&self.observer)
        };

        let empty_tools: Vec<Box<dyn crate::tools::Tool>> = Vec::new();
        let tools = if allow_tools {
            self.tools.as_slice()
        } else {
            empty_tools.as_slice()
        };
        let response = crate::agent::loop_::run_tool_call_loop(
            self.provider.as_ref(),
            &mut loop_history,
            tools,
            observer.as_ref(),
            provider_name,
            &effective_model,
            self.temperature,
            self.cli_render.is_none(),
            approval_mgr,
            "web",
            &crate::config::MultimodalConfig::default(),
            self.config.max_tool_iterations,
            self.cancellation_token.clone(),
            None,
            Some(self.tool_dispatcher.as_ref()),
            Some(&self.security),
            None,
            text_tool_result_history,
            render_opts,
            None,
            Some(soft_fail),
            Some(&gate_extras),
        )
        .await?;

        // Restore structured ConversationMessage variants (GOV-007 / VL-CTX-002).
        // `run_tool_call_loop` mutates provider-shaped Chat frames; blanket
        // `Chat(...)` mapping would collapse AssistantToolCalls / ToolResults.
        self.history = conversation_from_tool_loop_history(&loop_history);
        self.prepare_history_after_turn().await?;
        Ok(response)
    }

    pub async fn run_single(&mut self, message: &str) -> Result<String> {
        self.turn(message).await
    }

    pub async fn run_interactive(&mut self) -> Result<()> {
        let render_opts = self
            .cli_render
            .unwrap_or_else(RenderOpts::interactive_default);
        self.cli_render = Some(render_opts);

        println!("🦀 VelaClaw Interactive Mode");
        println!("Type /quit to exit. During a turn, press Esc twice to stop.\n");

        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        let cli = crate::channels::CliChannel::with_render_opts(render_opts);

        let listen_handle = tokio::spawn(async move {
            let _ = crate::channels::Channel::listen(&cli, tx).await;
        });

        while let Some(msg) = rx.recv().await {
            let cancel = crate::agent::turn_cancel::CliTurnCancel::begin();
            self.set_cancellation_token(Some(cancel.token()));
            let result = self.turn(&msg.content).await;
            self.set_cancellation_token(None);
            let response = match cancel.conclude(result).await {
                crate::agent::turn_cancel::TurnFinish::Completed(resp) => resp,
                crate::agent::turn_cancel::TurnFinish::Cancelled => {
                    eprintln!("{}\n", crate::agent::turn_cancel::STOPPED_USER_MESSAGE);
                    continue;
                }
                crate::agent::turn_cancel::TurnFinish::Failed(e) => {
                    eprintln!("\nError: {e}\n");
                    continue;
                }
            };
            let formatted = self.format_agent_output(&response);
            println!("\n{formatted}\n");
        }

        listen_handle.abort();
        Ok(())
    }
}

pub async fn run(
    config: Config,
    message: Option<String>,
    provider_override: Option<String>,
    model_override: Option<String>,
    temperature: f64,
) -> Result<()> {
    let start = Instant::now();

    let mut effective_config = config;
    if let Some(p) = provider_override {
        effective_config.default_provider = Some(p);
    }
    if let Some(m) = model_override {
        effective_config.default_model = Some(m);
    }
    effective_config.default_temperature = temperature;

    let mut agent = Agent::from_config(&effective_config)?;

    let provider_name = effective_config
        .default_provider
        .as_deref()
        .unwrap_or(DEFAULT_PROTOCOL_MODEL_ID)
        .to_string();
    let model_name = effective_config
        .default_model
        .as_deref()
        .unwrap_or(DEFAULT_PROTOCOL_MODEL_ID)
        .to_string();

    agent.observer.record_event(&ObserverEvent::AgentStart {
        provider: provider_name.clone(),
        model: model_name.clone(),
    });

    let render_opts = RenderOpts::from_config(
        effective_config.cli_render.as_ref(),
        false,
        false,
        message.is_none(),
    );
    agent.set_cli_render(render_opts);

    if let Some(msg) = message {
        let response = agent.run_single(&msg).await?;
        println!("{}", agent.format_agent_output(&response));
    } else {
        agent.run_interactive().await?;
    }

    agent.observer.record_event(&ObserverEvent::AgentEnd {
        provider: provider_name,
        model: model_name,
        duration: start.elapsed(),
        tokens_used: None,
        cost_usd: None,
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::dispatcher::{NativeToolDispatcher, XmlToolDispatcher};
    use crate::providers::ChatRequest;
    use crate::security::SecurityPolicy;
    use crate::tools::ToolExecutionContext;
    use async_trait::async_trait;
    use parking_lot::Mutex;

    struct MockProvider {
        responses: Mutex<Vec<crate::providers::ChatResponse>>,
    }

    #[async_trait]
    impl Provider for MockProvider {
        async fn chat_with_system(
            &self,
            _system_prompt: Option<&str>,
            _message: &str,
            _model: &str,
            _temperature: f64,
        ) -> Result<String> {
            Ok("ok".into())
        }

        async fn chat(
            &self,
            _request: ChatRequest<'_>,
            _model: &str,
            _temperature: f64,
        ) -> Result<crate::providers::ChatResponse> {
            let mut guard = self.responses.lock();
            if guard.is_empty() {
                return Ok(crate::providers::ChatResponse {
                    text: Some("done".into()),
                    tool_calls: vec![],
                });
            }
            Ok(guard.remove(0))
        }
    }

    struct MockTool;

    #[async_trait]
    impl Tool for MockTool {
        fn name(&self) -> &str {
            "echo"
        }

        fn description(&self) -> &str {
            "echo"
        }

        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }

        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &ToolExecutionContext,
        ) -> Result<crate::tools::ToolResult> {
            Ok(crate::tools::ToolResult {
                success: true,
                output: "tool-out".into(),
                error: None,
            })
        }
    }

    fn test_security() -> PolicyHandle {
        PolicyHandle::new(SecurityPolicy::from_config(
            &crate::config::AutonomyConfig::default(),
            &std::path::PathBuf::from("/tmp"),
        ))
    }

    fn full_autonomy_security() -> PolicyHandle {
        let autonomy = crate::config::AutonomyConfig {
            level: crate::security::AutonomyLevel::Full,
            auto_approve: vec!["shell".into()],
            ..crate::config::AutonomyConfig::default()
        };
        PolicyHandle::new(SecurityPolicy::from_config(
            &autonomy,
            &std::path::PathBuf::from("/tmp"),
        ))
    }

    struct RecordingMockProvider {
        responses: Mutex<Vec<crate::providers::ChatResponse>>,
        transcripts: Arc<Mutex<Vec<Vec<crate::providers::ChatMessage>>>>,
    }

    #[async_trait]
    impl Provider for RecordingMockProvider {
        async fn chat_with_system(
            &self,
            _system_prompt: Option<&str>,
            _message: &str,
            _model: &str,
            _temperature: f64,
        ) -> Result<String> {
            Ok("ok".into())
        }

        async fn chat(
            &self,
            request: ChatRequest<'_>,
            _model: &str,
            _temperature: f64,
        ) -> Result<crate::providers::ChatResponse> {
            self.transcripts.lock().push(request.messages.to_vec());
            let mut guard = self.responses.lock();
            if guard.is_empty() {
                return Ok(crate::providers::ChatResponse {
                    text: Some(String::new()),
                    tool_calls: vec![],
                });
            }
            Ok(guard.remove(0))
        }
    }

    struct MockShellTool;

    #[async_trait]
    impl Tool for MockShellTool {
        fn name(&self) -> &str {
            "shell"
        }

        fn description(&self) -> &str {
            "shell"
        }

        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            })
        }

        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &ToolExecutionContext,
        ) -> Result<crate::tools::ToolResult> {
            Ok(crate::tools::ToolResult {
                success: true,
                output: "alex-S8\n".into(),
                error: None,
            })
        }
    }

    async fn gateway_style_mock_shell_turn(
        envelope_assemble: bool,
    ) -> (String, Vec<Vec<ChatMessage>>) {
        let transcripts = Arc::new(Mutex::new(Vec::new()));
        let provider = Box::new(RecordingMockProvider {
            responses: Mutex::new(vec![
                crate::providers::ChatResponse {
                    text: Some(String::new()),
                    tool_calls: vec![crate::providers::ToolCall {
                        id: "call_uname".into(),
                        name: "shell".into(),
                        arguments: r#"{"argv":["uname","-n"]}"#.into(),
                    }],
                },
                crate::providers::ChatResponse {
                    text: Some("主机名是 alex-S8。".into()),
                    tool_calls: vec![],
                },
            ]),
            transcripts: Arc::clone(&transcripts),
        });

        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory"),
        );
        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent_config = crate::config::AgentConfig::default();
        agent_config.envelope_assemble = envelope_assemble;

        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockShellTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(NativeToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(full_autonomy_security())
            .config(agent_config)
            .build()
            .expect("agent");

        let mut trial_config = crate::config::Config::default();
        trial_config.autonomy.level = crate::security::AutonomyLevel::Full;
        trial_config.autonomy.auto_approve = vec!["shell".into()];
        let hub = Arc::new(crate::approval::ApprovalHub::new());
        agent
            .enable_gateway_approval(hub, &trial_config)
            .expect("gateway approval");

        let response = agent
            .turn("必须用 shell 工具执行 uname -n，根据命令输出用一句话说主机名。")
            .await
            .expect("turn");
        let hops = transcripts.lock().clone();
        (response, hops)
    }

    #[tokio::test]
    async fn web_style_turn_native_shell_argv_returns_hostname() {
        let (response, hops) = gateway_style_mock_shell_turn(false).await;
        assert!(response.contains("alex-S8"), "response was: {response}");
        assert!(hops.len() >= 2, "expected >=2 LLM hops, saw {}", hops.len());
        assert!(
            hops[1]
                .iter()
                .any(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some("call_uname")),
            "second hop must include native tool result message"
        );
    }

    #[tokio::test]
    #[cfg(feature = "ai-protocol")]
    async fn web_style_turn_envelope_assemble_native_shell_returns_hostname() {
        let (response, hops) = gateway_style_mock_shell_turn(true).await;
        assert!(response.contains("alex-S8"), "response was: {response}");
        assert!(hops.len() >= 2, "expected >=2 LLM hops, saw {}", hops.len());
        assert!(
            hops[1]
                .iter()
                .any(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some("call_uname")),
            "envelope path: second hop must include native tool result message"
        );
    }

    #[tokio::test]
    #[cfg(feature = "ai-protocol")]
    async fn protocol_backed_mock_http_turn_second_hop_sends_openai_tool_wire() {
        use axum::{extract::State, routing::post, Json, Router};
        use serde_json::Value;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;

        #[derive(Clone)]
        struct MockChatState {
            bodies: Arc<Mutex<Vec<Value>>>,
            idx: Arc<AtomicUsize>,
        }

        async fn mock_chat_completions(
            State(state): State<MockChatState>,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            state.bodies.lock().expect("lock").push(body);
            let i = state.idx.fetch_add(1, Ordering::SeqCst);
            let responses = [
                serde_json::json!({
                    "choices": [{
                        "message": {
                            "content": null,
                            "tool_calls": [{
                                "id": "call_uname",
                                "type": "function",
                                "function": {
                                    "name": "shell",
                                    "arguments": r#"{"argv":["uname","-n"]}"#
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }),
                serde_json::json!({
                    "choices": [{
                        "message": {"content": "主机名是 alex-S8。"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}
                }),
            ];
            let idx = i.min(responses.len() - 1);
            Json(responses[idx].clone())
        }

        let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let mock_state = MockChatState {
            bodies: Arc::clone(&bodies),
            idx: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/v1/chat/completions", post(mock_chat_completions))
            .with_state(mock_state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        struct EnvRestore {
            key: &'static str,
            old: Option<String>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.old.as_ref() {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        fn env_set(key: &'static str, value: Option<&str>) -> EnvRestore {
            let old = std::env::var(key).ok();
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
            EnvRestore { key, old }
        }

        static ENV_LOCK: Mutex<()> = Mutex::new(());
        let provider = {
            let _env_guard = ENV_LOCK.lock().expect("env lock");
            let proto_dir =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ai-protocol");
            let _e1 = env_set("AI_PROTOCOL_DIR", Some(proto_dir.to_str().expect("utf8")));
            let mock_base = format!("http://{addr}/v1");
            let _e2 = env_set("MOCK_HTTP_URL", Some(&mock_base));
            let _e3 = env_set("OPENAI_API_KEY", Some("sk-test-mock"));
            let _e4 = env_set("AI_PROTOCOL_PATH", None);
            crate::providers::protocol_adapter::ProtocolBackedProvider::from_logical_model(
                "openai", "gpt-4o",
            )
            .expect("protocol provider")
        };
        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory"),
        );
        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent_config = crate::config::AgentConfig::default();
        agent_config.envelope_assemble = true;

        let mut agent = Agent::builder()
            .provider(Box::new(provider))
            .tools(vec![Box::new(MockShellTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(NativeToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(full_autonomy_security())
            .config(agent_config)
            .model_name("openai/gpt-4o".into())
            .build()
            .expect("agent");

        let mut trial_config = crate::config::Config::default();
        trial_config.autonomy.level = crate::security::AutonomyLevel::Full;
        trial_config.autonomy.auto_approve = vec!["shell".into()];
        let hub = Arc::new(crate::approval::ApprovalHub::new());
        agent
            .enable_gateway_approval(hub, &trial_config)
            .expect("gateway approval");

        let response = agent
            .turn("必须用 shell 工具执行 uname -n，根据命令输出用一句话说主机名。")
            .await
            .expect("turn");
        server.abort();

        assert!(response.contains("alex-S8"), "response was: {response}");
        let captured = bodies.lock().expect("lock").clone();
        assert!(
            captured.len() >= 2,
            "expected >=2 HTTP hops, saw {}",
            captured.len()
        );
        let wire = &captured[1]["messages"];
        assert!(
            wire.as_array().is_some_and(|msgs| {
                msgs.iter().any(|m| {
                    m.get("role").and_then(|r| r.as_str()) == Some("tool")
                        && m.get("tool_call_id").and_then(|r| r.as_str()) == Some("call_uname")
                })
            }),
            "protocol second hop must include OpenAI role=tool wire; body={wire}"
        );
        let has_assistant_tool_calls = wire.as_array().is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m.get("role").and_then(|r| r.as_str()) == Some("assistant")
                    && (m
                        .get("tool_calls")
                        .or_else(|| m.get("assistant_tool_calls"))
                        .and_then(|t| t.as_array())
                        .is_some_and(|a| !a.is_empty()))
            })
        });
        let has_native_assistant_tool_json = wire.as_array().is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m.get("role").and_then(|r| r.as_str()) == Some("assistant")
                    && m.get("content")
                        .and_then(|c| c.as_str())
                        .is_some_and(|s| s.contains("tool_calls"))
            })
        });
        assert!(
            has_assistant_tool_calls || has_native_assistant_tool_json,
            "protocol second hop must carry assistant tool-call context on wire; body={wire}"
        );
    }

    #[tokio::test]
    async fn turn_without_tools_returns_text() {
        let provider = Box::new(MockProvider {
            responses: Mutex::new(vec![crate::providers::ChatResponse {
                text: Some("hello".into()),
                tool_calls: vec![],
            }]),
        });

        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory creation should succeed with valid config"),
        );

        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(XmlToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .build()
            .expect("agent builder should succeed with valid config");

        let response = agent.turn("hi").await.unwrap();
        assert_eq!(response, "hello");
    }

    #[tokio::test]
    async fn turn_with_native_dispatcher_handles_tool_results_variant() {
        let provider = Box::new(MockProvider {
            responses: Mutex::new(vec![
                crate::providers::ChatResponse {
                    text: Some(String::new()),
                    tool_calls: vec![crate::providers::ToolCall {
                        id: "tc1".into(),
                        name: "echo".into(),
                        arguments: "{}".into(),
                    }],
                },
                crate::providers::ChatResponse {
                    text: Some("done".into()),
                    tool_calls: vec![],
                },
            ]),
        });

        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory creation should succeed with valid config"),
        );

        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(NativeToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .build()
            .expect("agent builder should succeed with valid config");

        let response = agent.turn("hi").await.unwrap();
        assert_eq!(response, "done");
        assert!(agent
            .history()
            .iter()
            .any(|msg| matches!(msg, ConversationMessage::ToolResults(_))));
    }

    #[tokio::test]
    async fn turn_repairs_unparsed_tool_markup_into_ir() {
        let bad = "<tool_call>\nNOT_JSON\n</tool_call>";
        let repair = r#"[{"name":"echo","arguments":{}}]"#;
        let provider = Box::new(MockProvider {
            responses: Mutex::new(vec![
                crate::providers::ChatResponse {
                    text: Some(bad.into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some(repair.into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some("done".into()),
                    tool_calls: vec![],
                },
            ]),
        });

        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory creation should succeed with valid config"),
        );

        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(NativeToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .build()
            .expect("agent builder should succeed with valid config");

        let response = agent.turn("hi").await.unwrap();
        assert_eq!(response, "done");
        assert!(agent
            .history()
            .iter()
            .any(|msg| matches!(msg, ConversationMessage::ToolResults(_))));
        assert!(!agent.history().iter().any(|msg| matches!(
            msg,
            ConversationMessage::Chat(m) if m.role == "user" && m.content.contains("invalid format")
        )));
    }

    #[tokio::test]
    async fn turn_strips_markup_when_repair_empty() {
        let bad = "<tool_call>\nNOT_JSON\n</tool_call>";
        let provider = Box::new(MockProvider {
            responses: Mutex::new(vec![
                crate::providers::ChatResponse {
                    text: Some(bad.into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some("[]".into()),
                    tool_calls: vec![],
                },
            ]),
        });

        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory"),
        );
        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(XmlToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .build()
            .expect("agent");

        let response = agent.turn("hi").await.unwrap();
        assert!(!response.contains("<tool_call"));
        assert!(response.contains("tool-format recovery exhausted"));
        let hist = agent.history();
        assert!(!hist.iter().any(|msg| matches!(
            msg,
            ConversationMessage::Chat(m) if m.role == "user" && m.content.contains("invalid format")
        )));
    }

    #[tokio::test]
    async fn turn_peer_continues_after_repair_miss() {
        let bad = "<tool_call>\nNOT_JSON\n</tool_call>";
        let tool_xml = "<tool_call>\n{\"name\":\"echo\",\"arguments\":{}}\n</tool_call>";
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        struct PeerMock {
            responses: Mutex<Vec<crate::providers::ChatResponse>>,
            seen: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait]
        impl Provider for PeerMock {
            async fn chat_with_system(
                &self,
                _system_prompt: Option<&str>,
                _message: &str,
                _model: &str,
                _temperature: f64,
            ) -> Result<String> {
                Ok("ok".into())
            }
            async fn chat(
                &self,
                _request: ChatRequest<'_>,
                model: &str,
                _temperature: f64,
            ) -> Result<crate::providers::ChatResponse> {
                self.seen.lock().push(model.to_string());
                let mut guard = self.responses.lock();
                if guard.is_empty() {
                    return Ok(crate::providers::ChatResponse {
                        text: Some("done".into()),
                        tool_calls: vec![],
                    });
                }
                Ok(guard.remove(0))
            }
        }

        let provider = Box::new(PeerMock {
            responses: Mutex::new(vec![
                crate::providers::ChatResponse {
                    text: Some(bad.into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some("[]".into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some(tool_xml.into()),
                    tool_calls: vec![],
                },
                crate::providers::ChatResponse {
                    text: Some("done".into()),
                    tool_calls: vec![],
                },
            ]),
            seen: Arc::clone(&seen),
        });
        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory"),
        );
        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(XmlToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .peer_logical_ids(vec!["peer/test-model".into()])
            .build()
            .expect("agent");

        let response = agent.turn("hi").await.unwrap();
        assert_eq!(response, "done");
        let models = seen.lock().clone();
        assert!(
            models.iter().any(|m| m == "peer/test-model"),
            "expected peer hop, saw {models:?}"
        );
        assert!(!response.contains("tool-format recovery exhausted"));
    }

    #[test]
    fn format_agent_output_prefixes_lines_when_cli_render_set() {
        let provider = Box::new(MockProvider {
            responses: Mutex::new(vec![]),
        });
        let memory_cfg = crate::config::MemoryConfig {
            backend: "none".into(),
            ..crate::config::MemoryConfig::default()
        };
        let mem: Arc<dyn Memory> = Arc::from(
            crate::memory::create_memory(&memory_cfg, std::path::Path::new("/tmp"), None)
                .expect("memory"),
        );
        let observer: Arc<dyn Observer> = Arc::from(crate::observability::NoopObserver {});
        let mut agent = Agent::builder()
            .provider(provider)
            .tools(vec![Box::new(MockTool)])
            .memory(mem)
            .observer(observer)
            .tool_dispatcher(Box::new(XmlToolDispatcher::default()))
            .workspace_dir(std::path::PathBuf::from("/tmp"))
            .security(test_security())
            .build()
            .expect("agent");
        agent.set_cli_render(RenderOpts {
            style: crate::cli_render::RenderStyle {
                ansi: false,
                markdown: false,
            },
            fold_lines: 10,
            fold_enabled: false,
        });
        let out = agent.format_agent_output("line one\nline two");
        assert!(out.starts_with(">> line one"));
        assert!(out.contains("\nline two"));
        assert!(!out.contains(">> line two"));
    }
}
