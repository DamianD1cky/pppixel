pub mod agent_api;
pub mod daemon;
pub mod headless;
pub mod protocol;
pub mod vox_api;

use std::path::PathBuf;

use agent_api::{dispatch_command, ExecutionContext, SceneWorldCache};
use daemon::try_forward_to_daemon;
use protocol::{ApiEnvelope, CliFailure, EXIT_OK};
use serde_json::json;

/// Parses global flags (`--project <dir>`, `--json`, `--no-daemon`) and executes the CLI command.
pub fn run_cli_args(raw_args: &[String]) -> (i32, ApiEnvelope, bool) {
    let mut project_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut json_mode = false;
    let mut no_daemon = false;
    let mut cmd_args = Vec::with_capacity(raw_args.len());

    let mut idx = 0usize;
    while idx < raw_args.len() {
        match raw_args[idx].as_str() {
            "--project" | "-p" => {
                if let Some(val) = raw_args.get(idx + 1) {
                    project_root = PathBuf::from(val);
                    idx += 2;
                    continue;
                }
            }
            "--json" => {
                json_mode = true;
                idx += 1;
                continue;
            }
            "--no-daemon" => {
                no_daemon = true;
                idx += 1;
                continue;
            }
            _ => {}
        }
        cmd_args.push(raw_args[idx].clone());
        idx += 1;
    }

    // Do not forward `project init` to an old daemon; it initializes a fresh directory.
    let is_project_init = cmd_args.len() >= 2 && cmd_args[0] == "project" && cmd_args[1] == "init";
    let is_daemon_cmd = cmd_args.len() >= 2 && cmd_args[0] == "daemon";

    if !no_daemon && !is_project_init {
        if let Some(Ok(resp)) = try_forward_to_daemon(&project_root, &cmd_args) {
            return (resp.exit_code, resp.envelope, json_mode);
        }
    }

    if is_daemon_cmd {
        if cmd_args[1] == "status" {
            return (
                EXIT_OK,
                ApiEnvelope::ok(0, "none", json!({ "running": false })),
                json_mode,
            );
        }
        let fail = CliFailure::schema_error(
            "No running pppixeld daemon found for this project.",
            "Start the daemon with `pppixeld --project <dir>`.",
        );
        return (fail.exit_code, ApiEnvelope::from_failure(&fail), json_mode);
    }

    let mut renderer = None;
    let mut scene_cache = SceneWorldCache::new();
    let mut exec_ctx = ExecutionContext {
        project_root,
        renderer: &mut renderer,
        scene_cache: &mut scene_cache,
    };
    let (code, envelope) = dispatch_command(&mut exec_ctx, &cmd_args);
    (code, envelope, json_mode)
}
