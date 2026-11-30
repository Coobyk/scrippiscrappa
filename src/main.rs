#[tokio::main]
async fn main() -> anyhow::Result<()> {
    scrippiscrappa::run_cli().await
}
