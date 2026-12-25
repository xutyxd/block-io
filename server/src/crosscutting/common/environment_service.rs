use std::path::PathBuf;
use std::time::Duration;

use super::{parse_duration, parse_size};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Configuration of the service. All of it comes from environment variables
#[derive(Clone)]
pub struct EnvironmentService {
    /// Port of the blobs
    pub server_port: u16,
    /// Port of the metrics. It is another one to be able to open it to who collects them, without giving the blobs
    pub metrics_port: u16,
    /// Folder of the engine
    pub data_folder: PathBuf,
    /// The most that the containers can take on disk. Without it, until the disk is full
    pub max_size: Option<u64>,
    pub container_size: u64,
    /// Uploads and downloads at the same time. The rest are asked to try again later
    pub max_transfers: usize,
    /// How long to wait for who sends or receives, when it stops doing it
    pub transfer_timeout: Duration,
    /// How often the space of what was deleted is recovered. With 0, only when it is asked
    pub maintenance_interval: Duration,
    /// How often everything is read to find damages. With 0, only when it is asked
    pub verification_interval: Duration,
    /// How long a compacted container is kept. A backup has to take less than this
    pub retired_time: Duration,
    /// How long to wait for the uploads and downloads that are not finished, when the service stops
    pub shutdown_timeout: Duration,
    /// If there is one, who uses the blobs must send it
    pub access_token: Option<String>,
    /// Least important level that is written: info, warn or error
    pub log_level: String,
    /// `json` for whatever collects the logs, `text` for a terminal
    pub log_format: String,
    /// Release that runs. Only the image has it
    pub app_version: Option<String>,
    /// Commit the image was built from
    pub app_revision: Option<String>,
}

impl EnvironmentService {
    /// Reads the variables of the process
    pub fn load() -> Result<EnvironmentService, String> {
        EnvironmentService::from(|name| std::env::var(name).ok())
    }

    /// A value that can not be understood is an error: using another one without saying it would be worse
    pub fn from(read: impl Fn(&str) -> Option<String>) -> Result<EnvironmentService, String> {
        // An empty variable is like not having it
        let get = |name: &str| read(name).filter(|value| !value.is_empty());
        let number = |name: &str, default: usize| match get(name) {
            Some(value) => value.parse().map_err(|_| format!("{name} is not a number: {value}")),
            None => Ok(default),
        };
        let port = |name: &str, default: u16| match get(name) {
            Some(value) => value.parse().map_err(|_| format!("{name} is not a port: {value}")),
            None => Ok(default),
        };
        let size = |name: &str| match get(name) {
            Some(value) => match parse_size(&value) {
                Some(size) => Ok(Some(size)),
                None => Err(format!("{name} is not a size like 500GiB: {value}")),
            },
            None => Ok(None),
        };
        let duration = |name: &str, default: Duration| match get(name) {
            Some(value) => parse_duration(&value).ok_or(format!("{name} is not a time like 30s or 24h: {value}")),
            None => Ok(default),
        };
        let max_transfers = number("MAX_TRANSFERS", 64)?;

        if max_transfers == 0 {
            return Err("MAX_TRANSFERS can not be 0".to_string());
        }

        Ok(EnvironmentService {
            server_port: port("SERVER_PORT", 8080)?,
            metrics_port: port("METRICS_PORT", 9090)?,
            data_folder: get("DATA_FOLDER").unwrap_or("data".to_string()).into(),
            max_size: size("MAX_SIZE")?,
            container_size: size("CONTAINER_SIZE")?.unwrap_or(1024 * 1024 * 1024),
            max_transfers,
            transfer_timeout: duration("TRANSFER_TIMEOUT", Duration::from_secs(60))?,
            maintenance_interval: duration("MAINTENANCE_INTERVAL", Duration::from_secs(60 * 60))?,
            verification_interval: duration("VERIFICATION_INTERVAL", 7 * DAY)?,
            retired_time: duration("RETIRED_TIME", DAY)?,
            shutdown_timeout: duration("SHUTDOWN_TIMEOUT", Duration::from_secs(20))?,
            access_token: get("ACCESS_TOKEN"),
            log_level: get("LOG_LEVEL").unwrap_or("info".to_string()).to_lowercase(),
            log_format: get("LOG_FORMAT").unwrap_or("json".to_string()).to_lowercase(),
            app_version: get("APP_VERSION"),
            app_revision: get("APP_REVISION"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_have_a_value_for_everything() {
        let environment = EnvironmentService::from(|_| None).unwrap();

        assert_eq!((environment.server_port, environment.metrics_port), (8080, 9090));
        assert_eq!(environment.max_size, None);
        assert_eq!(environment.verification_interval, 7 * DAY);
    }

    #[test]
    fn should_reject_what_it_does_not_understand() {
        for (name, value) in [
            ("SERVER_PORT", "many"),
            ("MAX_SIZE", "500 bananas"),
            ("MAX_TRANSFERS", "0"),
            ("MAX_TRANSFERS", "-1"),
            ("RETIRED_TIME", "soon"),
        ] {
            let result = EnvironmentService::from(|asked| (asked == name).then(|| value.to_string()));

            assert!(result.is_err_and(|error| error.contains(name)), "{name}={value}");
        }
    }
}
