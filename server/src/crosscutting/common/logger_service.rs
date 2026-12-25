use std::io::{self, Write};

use serde_json::{Value, json};

use super::{EnvironmentService, now, to_iso};

const LEVELS: [&str; 3] = ["info", "warn", "error"];

/// One line per call in stdout, for whatever collects the logs of the container
///
/// The fields are flat and have the same names as in Bia, so they are searched in the same way.
pub struct LoggerService {
    level: String,
    is_text: bool,
    version: Option<String>,
}

impl LoggerService {
    pub fn new(environment: &EnvironmentService) -> LoggerService {
        LoggerService {
            level: environment.log_level.clone(),
            is_text: environment.log_format == "text",
            version: environment.app_version.clone(),
        }
    }

    pub fn info(&self, message: &str, fields: Value) {
        self.log("info", message, fields);
    }

    pub fn warn(&self, message: &str, fields: Value) {
        self.log("warn", message, fields);
    }

    pub fn error(&self, message: &str, fields: Value) {
        self.log("error", message, fields);
    }

    fn log(&self, level: &str, message: &str, fields: Value) {
        let position = |level: &str| LEVELS.iter().position(|other| *other == level);
        // A level that does not exist hides nothing
        if position(level) < position(&self.level) {
            return;
        }

        let line = if self.is_text {
            to_text(level, message, &fields)
        } else {
            self.to_json(level, message, fields)
        };
        // If nobody can read the logs, there is nobody to tell it to
        let _ = writeln!(io::stdout().lock(), "{line}");
    }

    fn to_json(&self, level: &str, message: &str, mut fields: Value) -> String {
        // Last, so no field can pretend to be them
        fields["time"] = json!(to_iso(now()));
        fields["level"] = json!(level);
        fields["msg"] = json!(message);
        fields["log_type"] = json!("app");
        fields["service"] = json!("block-io");

        if let Some(version) = &self.version {
            fields["version"] = json!(version);
        }

        fields.to_string()
    }
}

/// For the terminal of who develops
fn to_text(level: &str, message: &str, fields: &Value) -> String {
    let mut line = format!("{} {} {message}", to_iso(now()), level.to_uppercase());

    for (name, value) in fields.as_object().into_iter().flatten() {
        line += &format!(" {name}={value}");
    }

    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_not_let_the_fields_change_the_rest() {
        let environment = EnvironmentService::from(|_| None).unwrap();
        let line = LoggerService::new(&environment).to_json("info", "hello\n", json!({ "level": "x", "port": 1 }));
        let value: Value = serde_json::from_str(&line).unwrap();

        assert_eq!(
            (&value["level"], &value["msg"], &value["port"]),
            (&json!("info"), &json!("hello\n"), &json!(1))
        );
        assert!(!line.contains('\n'));
    }
}
