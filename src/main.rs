use clap::Parser;
use douban_cli::cli::{Cli, run};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;

    if let Err(err) = run(cli).await {
        if json {
            let payload = serde_json::json!({
                "error": err.to_string(),
            });
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            );
        } else {
            eprintln!("error: {err}");
        }
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
