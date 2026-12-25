use std::env;
use std::process;

use pppixel_cli::agent_api::dispatch_cli;
use pppixel_cli::protocol::{ApiEnvelope, OutputFormat};

fn main() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_mode = raw_args.iter().any(|a| a == "--json");
    let format = if json_mode {
        OutputFormat::Json
    } else {
        OutputFormat::Human
    };
    let args: Vec<String> = raw_args.into_iter().filter(|a| a != "--json").collect();

    match dispatch_cli(&args, None) {
        Ok(env) => {
            println!("{}", env.render_output(format));
            process::exit(env.exit_code);
        }
        Err(failure) => {
            let env = ApiEnvelope::from_failure(&failure);
            if json_mode {
                println!("{}", env.render_output(OutputFormat::Json));
            } else {
                eprintln!("{}", env.render_output(OutputFormat::Human));
            }
            process::exit(failure.exit_code);
        }
    }
}
