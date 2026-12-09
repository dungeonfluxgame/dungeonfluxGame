//! Loopback account service for a trusted HTTPS reverse proxy.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> std::io::Result<()> {
    // `staff ...` grants, revokes and enrols staff on the server (planning/staff-access.md 5).
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("staff") {
        return match df_hosted::staff_command::run(&arguments[1..]).await {
            Ok(output) => {
                println!("{output}");
                Ok(())
            }
            Err(message) => Err(std::io::Error::other(message)),
        };
    }
    let config = df_hosted::config::Config::from_env().map_err(|error| {
        std::io::Error::other(format!("hosted configuration refused: {error:?}"))
    })?;
    // `--check-config` validates the environment exactly as startup does and prints checkout
    // readiness as JSON.
    if std::env::args().nth(1).as_deref() == Some("--check-config") {
        println!("{}", config.checkout_readiness_json().await);
        return Ok(());
    }
    let hosted = df_hosted::Hosted::open(config)
        .await
        .map_err(|error| std::io::Error::other(format!("hosted startup refused: {error:?}")))?;
    hosted.serve().await
}

#[cfg(target_arch = "wasm32")]
fn main() {}
