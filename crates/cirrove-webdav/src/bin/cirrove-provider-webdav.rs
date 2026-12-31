use cirrove_webdav::{MANIFEST, Plugin};
use std::{
    io::{self, Write},
    process::ExitCode,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let success = match &args[..] {
        [] => cirrove_plugin_sdk::serve_stdio(Plugin::default())
            .await
            .is_ok(),
        [flag] if flag == "--manifest" => io::stdout().write_all(MANIFEST.as_bytes()).is_ok(),
        _ => false,
    };
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
