mod approval;
mod file_rules;
mod identity;
mod policy;
mod preview;
mod rate_limit;
mod script_identity;
mod service;
mod setup;

pub use approval::{
    ApprovalCard, ApprovalCoordinator, ApprovalEvent, ApprovalOutcome, ApprovalScope,
};
pub use file_rules::AgentFileRules;
pub use identity::{IdentityStrength, PeerIdentity, SessionApproval, helper_path};
pub use policy::{AgentPolicySource, AgentSettings, CategoryNameSource, Clock, SystemClock};
pub use preview::{DefaultImagePreview, ImagePreview};
pub use script_identity::{
    is_process_launcher, is_shared_runtime_name, normalize_interpreter_name,
    resolve_script_identity,
};
pub use service::AgentService;
pub use setup::{
    AgentCliConfiguration, AgentSetupClient, AgentSetupState, AgentSetupStatus,
    cli_command_for_copy, generic_mcp_json, mcp_server_name_for_data_directory, shell_quote,
    sync_helper_endpoint_metadata, write_desktop_installer,
};
pub use wdrop_agent_protocol::CallToken as AgentCallToken;
