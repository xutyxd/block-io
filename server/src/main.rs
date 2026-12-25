use std::env;
use std::error::Error;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::panic;
use std::process::ExitCode;
use std::time::Duration;

use block_io_server::{App, EnvironmentService, LoggerService};
use serde_json::json;

fn main() -> ExitCode {
    let environment = match EnvironmentService::load() {
        Ok(environment) => environment,
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::FAILURE;
        }
    };

    if env::args().nth(1).as_deref() == Some("health-check") {
        return check_health(environment.server_port);
    }

    let logger = LoggerService::new(&environment);
    capture_crashes(LoggerService::new(&environment));

    if let Err(error) = run(environment) {
        logger.error("Server can not start", json!({ "error_message": error.to_string() }));

        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn run(environment: EnvironmentService) -> Result<(), Box<dyn Error>> {
    App::new(environment)?.run()?;

    Ok(())
}

/// Asks to the service of this machine if it works. For Docker: the image does not have anything else to do it with
fn check_health(port: u16) -> ExitCode {
    match ask_health(port) {
        Ok(answer) if answer.starts_with("HTTP/1.1 200") => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn ask_health(port: u16) -> std::io::Result<String> {
    let mut connection = TcpStream::connect(("127.0.0.1", port))?;
    connection.set_read_timeout(Some(Duration::from_secs(3)))?;
    connection.write_all(b"GET /health-check HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    connection.read_to_string(&mut answer)?;

    Ok(answer)
}

/// A thread that crashes says it through the logger, in one line of the same format as the rest
fn capture_crashes(logger: LoggerService) {
    panic::set_hook(Box::new(move |crash| {
        logger.error("Something crashed", json!({ "error_message": crash.to_string() }));
    }));
}
