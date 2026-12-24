//! The `lit` command. Everything it does is in the library, in `litgraph::cli`.

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let code = litgraph::cli::run(std::env::args_os()).await;
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
