//! The configuration file and the environment variables that change it. Only what has an effect is described
//! here. Everything else in the file is reported to the user as having none

use crate::error::FeagiError;
use feagi_core::interop::transport::rest::server::web_page_access::{
    WebPageAccess, WebPageOrigins,
};
use serde::Deserialize;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "feagi_configuration.toml";

/// How many folders above the current one are searched for the configuration file
const PARENT_FOLDERS_SEARCHED: usize = 5;

/// Ports below this need special rights on most systems
const LOWEST_PORT: u16 = 1024;

/// Addresses that mean "every network", which other programs cannot connect to
const WILDCARD_HOSTS: [&str; 4] = ["0.0.0.0", "::", "[::]", "*"];

/// Variables the old FEAGI read and this one does not
const VARIABLES_WITHOUT_EFFECT: [&str; 23] = [
    "FEAGI_API_WORKERS",
    "FEAGI_API_RELOAD",
    "FEAGI_ZMQ_HOST",
    "FEAGI_ZMQ_BIND_HOST",
    "FEAGI_ZMQ_ADVERTISED_HOST",
    "FEAGI_ZMQ_REQ_REP_PORT",
    "FEAGI_ZMQ_PUB_SUB_PORT",
    "FEAGI_ZMQ_PUSH_PULL_PORT",
    "FEAGI_ZMQ_SENSORY_PORT",
    "FEAGI_ZMQ_VISUALIZATION_PORT",
    "FEAGI_ZMQ_REST_PORT",
    "FEAGI_ZMQ_MOTOR_PORT",
    "FEAGI_WS_HOST",
    "FEAGI_WS_BIND_HOST",
    "FEAGI_WS_ADVERTISED_HOST",
    "FEAGI_AGENT_HOST",
    "FEAGI_AGENT_BIND_HOST",
    "FEAGI_AGENT_ADVERTISED_HOST",
    "FEAGI_AGENT_DEFAULT_HOST",
    "FEAGI_IO_PLATE_RESERVATION_SCOPE",
    "FEAGI_MAX_CORES",
    "FEAGI_LOG_LEVEL",
    "FEAGI_LOG_RING_BUFFER_CAPACITY",
];

/// The settings that have an effect
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Configuration {
    pub api: Api,
    pub zenoh: Zenoh,
    pub system: System,
}

/// Where FEAGI keeps its files
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct System {
    /// As the file or the environment names it. Empty for the default, see [`System::data_folder`]
    data_dir: PathBuf,
}

impl System {
    /// Where saved brains go, below `cache/.genome`: the folder named, else `.feagi` in the home folder, as the old
    /// FEAGI did. None if neither is known
    pub fn data_folder(&self) -> Option<PathBuf> {
        self.data_folder_in(std::env::home_dir())
    }

    fn data_folder_in(&self, home: Option<PathBuf>) -> Option<PathBuf> {
        if !self.data_dir.as_os_str().is_empty() {
            return Some(self.data_dir.clone());
        }
        home.filter(|home| !home.as_os_str().is_empty())
            .map(|home| home.join(".feagi"))
    }
}

/// The REST server
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Api {
    /// Name or address the server listens on
    pub bind_host: String,
    /// Name or address other programs reach it at
    pub advertised_host: String,
    pub port: u16,
    web_page_access: WebPageAccessSetting,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            bind_host: "127.0.0.1".to_string(),
            advertised_host: "127.0.0.1".to_string(),
            port: 8000,
            web_page_access: WebPageAccessSetting::Name(THIS_COMPUTER.to_string()),
        }
    }
}

const THIS_COMPUTER: &str = "this-computer";
const EVERY_PAGE: &str = "every-page";

/// `web_page_access` as it is written in the file
#[derive(Debug, Deserialize)]
#[serde(
    untagged,
    expecting = "expected \"this-computer\", \"every-page\" or a list of web page addresses"
)]
enum WebPageAccessSetting {
    Name(String),
    Addresses(Vec<String>),
}

impl Api {
    /// Which web pages may use the REST API. Programs always may, and so may pages of this computer
    pub fn web_page_access(&self) -> Result<WebPageAccess, FeagiError> {
        let invalid = |reason| FeagiError::SettingInvalid {
            setting: "api.web_page_access",
            reason,
        };
        match &self.web_page_access {
            WebPageAccessSetting::Name(name) if name == THIS_COMPUTER => {
                Ok(WebPageAccess::ThisComputer)
            }
            WebPageAccessSetting::Name(name) if name == EVERY_PAGE => Ok(WebPageAccess::EveryPage),
            WebPageAccessSetting::Name(name) => Err(invalid(format!(
                "`{name}` is not \"{THIS_COMPUTER}\", \"{EVERY_PAGE}\" or a list such as [\"https://example.com\"]"
            ))),
            WebPageAccessSetting::Addresses(addresses) => {
                // One by one first, to name the one that is wrong
                for address in addresses {
                    WebPageOrigins::try_from_origins([address.as_str()])
                        .map_err(|error| invalid(format!("`{address}`: {error}")))?;
                }
                WebPageOrigins::try_from_origins(addresses.iter().map(String::as_str))
                    .map(WebPageAccess::ThisComputerAnd)
                    .map_err(|error| invalid(error.to_string()))
            }
        }
    }
}

/// The Zenoh network, which carries the brain's activity
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Zenoh {
    /// Name or address FEAGI listens on
    pub bind_host: String,
    /// Name or address other programs reach it at
    pub advertised_host: String,
    pub port: u16,
}

impl Default for Zenoh {
    fn default() -> Self {
        Self {
            bind_host: "127.0.0.1".to_string(),
            advertised_host: "127.0.0.1".to_string(),
            port: 7446, // Where Brain Visualizer looks if it is not told otherwise
        }
    }
}

/// A configuration, where it came from, and what of it has no effect
#[derive(Debug)]
pub struct LoadedConfiguration {
    pub configuration: Configuration,
    pub path: PathBuf,
    /// Settings of the file, such as `api.workers`. A section that is not used at all is one entry
    pub settings_without_effect: Vec<String>,
    pub variables_without_effect: Vec<&'static str>,
}

impl LoadedConfiguration {
    /// Reads the file at `path`, or searches for one, then applies the environment. `variable` looks up an
    /// environment variable
    pub fn load(
        path: Option<&Path>,
        variable: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, FeagiError> {
        let path = match path {
            Some(path) => path.to_path_buf(),
            None => find_file(&variable)?,
        };
        let text = std::fs::read_to_string(&path).map_err(|error| {
            FeagiError::ConfigurationUnreadable {
                path: path.clone(),
                error,
            }
        })?;
        let mut settings_without_effect = Vec::new();
        let mut configuration = read(&text, &mut settings_without_effect)
            .map_err(|error| invalid(&path, &text, &error))?;
        configuration.apply_environment(&variable)?;
        configuration.check()?;

        Ok(Self {
            configuration,
            path,
            settings_without_effect,
            variables_without_effect: VARIABLES_WITHOUT_EFFECT
                .into_iter()
                .filter(|name| variable(name).is_some())
                .collect(),
        })
    }
}

impl Configuration {
    fn apply_environment(
        &mut self,
        variable: &impl Fn(&str) -> Option<String>,
    ) -> Result<(), FeagiError> {
        if let Some(host) = variable("FEAGI_API_HOST") {
            self.api.bind_host = host.clone();
            self.api.advertised_host = host;
        }
        if let Some(host) = variable("FEAGI_API_BIND_HOST") {
            self.api.bind_host = host;
        }
        if let Some(host) = variable("FEAGI_API_ADVERTISED_HOST") {
            self.api.advertised_host = host;
        }
        if let Some(port) = variable("FEAGI_API_PORT") {
            self.api.port = port.parse().map_err(|_| FeagiError::SettingInvalid {
                setting: "FEAGI_API_PORT",
                reason: format!("`{port}` is not a port number"),
            })?;
        }
        if let Some(folder) = variable("FEAGI_DATA_DIR") {
            self.system.data_dir = PathBuf::from(folder);
        }
        Ok(())
    }

    fn check(&self) -> Result<(), FeagiError> {
        let invalid = |setting, reason: &str| {
            Err(FeagiError::SettingInvalid {
                setting,
                reason: reason.to_string(),
            })
        };
        for (setting, host) in [
            ("api.bind_host", &self.api.bind_host),
            ("api.advertised_host", &self.api.advertised_host),
            ("zenoh.bind_host", &self.zenoh.bind_host),
            ("zenoh.advertised_host", &self.zenoh.advertised_host),
        ] {
            if host.trim().is_empty() {
                return invalid(setting, "it is empty");
            }
        }
        for (setting, host) in [
            ("api.advertised_host", &self.api.advertised_host),
            ("zenoh.advertised_host", &self.zenoh.advertised_host),
        ] {
            if WILDCARD_HOSTS.contains(&host.trim()) {
                return invalid(
                    setting,
                    "other programs cannot connect to a wildcard address",
                );
            }
        }
        for (setting, port) in [("api.port", self.api.port), ("zenoh.port", self.zenoh.port)] {
            if port < LOWEST_PORT {
                return invalid(setting, "it must be from 1024 to 65535");
            }
        }
        Ok(())
    }
}

/// `FEAGI_CONFIG_PATH`, else the current folder and the folders above it
fn find_file(variable: &impl Fn(&str) -> Option<String>) -> Result<PathBuf, FeagiError> {
    if let Some(path) = variable("FEAGI_CONFIG_PATH") {
        return Ok(PathBuf::from(path));
    }
    let folder = std::env::current_dir().unwrap_or_default();
    let found = folder
        .ancestors()
        .take(PARENT_FOLDERS_SEARCHED + 1)
        .map(|folder| folder.join(FILE_NAME))
        .find(|path| path.exists());
    found.ok_or(FeagiError::ConfigurationNotFound(folder))
}

/// Reads the settings, and adds the name of every one that is not used to `without_effect`
fn read(text: &str, without_effect: &mut Vec<String>) -> Result<Configuration, toml::de::Error> {
    let document = toml::Deserializer::parse(text)?;
    serde_ignored::deserialize(document, |path| without_effect.push(path.to_string()))
}

/// Says where the file is wrong in one line, with the line of the file it is about
fn invalid(path: &Path, text: &str, error: &toml::de::Error) -> FeagiError {
    let start = error.span().map_or(0, |span| span.start.min(text.len()));
    let line = text.as_bytes()[..start]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count();
    FeagiError::ConfigurationInvalid {
        path: path.to_path_buf(),
        line: line + 1,
        text: text
            .lines()
            .nth(line)
            .unwrap_or_default()
            .trim()
            .to_string(),
        message: error.message().replace('\n', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str, variables: &[(&str, &str)]) -> Result<LoadedConfiguration, FeagiError> {
        let folder = tempfile::tempdir().expect("a folder can be made");
        let path = folder.path().join(FILE_NAME);
        std::fs::write(&path, text).expect("the file can be written");
        LoadedConfiguration::load(Some(&path), |name| {
            variables
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn settings_that_are_left_out_keep_their_defaults() {
        let loaded =
            load("[api]\nport = 9000\n[zenoh]\nport = 9001\n", &[]).expect("the file is valid");
        let Configuration { api, zenoh, .. } = loaded.configuration;
        assert_eq!((api.bind_host.as_str(), api.port), ("127.0.0.1", 9000));
        assert_eq!((zenoh.bind_host.as_str(), zenoh.port), ("127.0.0.1", 9001));
        assert_eq!(Zenoh::default().port, 7446);
        assert!(loaded.settings_without_effect.is_empty());
    }

    #[test]
    fn the_environment_wins_over_the_file_and_single_hosts_over_both() {
        let variables = [
            ("FEAGI_API_HOST", "10.0.0.1"),
            ("FEAGI_API_BIND_HOST", "0.0.0.0"),
            ("FEAGI_API_PORT", "9001"),
        ];
        let api = load("[api]\nport = 9000\n", &variables)
            .expect("the file is valid")
            .configuration
            .api;
        assert_eq!(
            (
                api.bind_host.as_str(),
                api.advertised_host.as_str(),
                api.port
            ),
            ("0.0.0.0", "10.0.0.1", 9001)
        );
    }

    #[test]
    fn saved_brains_go_where_the_old_feagi_put_them() {
        let folder = |text, variables: &[(&str, &str)], home: Option<&str>| {
            let loaded = load(text, variables).expect("the file is valid");
            let home = home.map(PathBuf::from);
            loaded.configuration.system.data_folder_in(home)
        };
        let default = Some(PathBuf::from("/home/a/.feagi"));
        assert_eq!(folder("", &[], Some("/home/a")), default);
        let empty = "[system]\ndata_dir = \"\"\n";
        assert_eq!(folder(empty, &[], Some("/home/a")), default);
        assert_eq!(folder("", &[], None), None);
        assert_eq!(folder("", &[], Some("")), None);
        let named = "[system]\ndata_dir = \"/from-the-file\"\n";
        let from_file = Some(PathBuf::from("/from-the-file"));
        assert_eq!(folder(named, &[], None), from_file);
        let variables = [("FEAGI_DATA_DIR", "/from-the-environment")];
        let from_environment = Some(PathBuf::from("/from-the-environment"));
        assert_eq!(folder(named, &variables, Some("/home/a")), from_environment);
    }

    #[test]
    fn everything_without_effect_is_reported() {
        let text = "[api]\nworkers = 1\nprot = 9000\n[zmq]\nenabled = true\n[zmq.streams]\n";
        let loaded = load(text, &[("FEAGI_MAX_CORES", "4"), ("FEAGI_ENV", "staging")])
            .expect("the file is valid");
        let mut settings = loaded.settings_without_effect;
        settings.sort();
        assert_eq!(settings, ["api.prot", "api.workers", "zmq"]);
        assert_eq!(loaded.variables_without_effect, ["FEAGI_MAX_CORES"]);
    }

    #[test]
    fn errors_name_the_line_or_the_setting() {
        let wrong = [
            ("[api]\nport = \"abc\"\n", "line 2 (`port = \"abc\"`)"),
            ("[api]\nport = 80\n", "api.port"),
            ("[zenoh]\nport = 80\n", "zenoh.port"),
            ("[api]\nbind_host = \"\"\n", "api.bind_host"),
            ("[zenoh]\nbind_host = \"\"\n", "zenoh.bind_host"),
            (
                "[api]\nadvertised_host = \"0.0.0.0\"\n",
                "api.advertised_host",
            ),
            (
                "[zenoh]\nadvertised_host = \"0.0.0.0\"\n",
                "zenoh.advertised_host",
            ),
            ("[api\n", "line 1 (`[api`)"),
            (
                "[api]\nweb_page_access = true\n",
                "\"every-page\" or a list",
            ),
        ];
        for (text, expected) in wrong {
            let message = load(text, &[])
                .expect_err("the file is not valid")
                .to_string();
            assert!(
                message.contains(expected) && !message.contains('\n'),
                "{message}"
            );
        }
        let message = load("", &[("FEAGI_API_PORT", "abc")])
            .expect_err("not a port")
            .to_string();
        assert!(
            message.contains("FEAGI_API_PORT") && message.contains("`abc`"),
            "{message}"
        );
    }

    #[test]
    fn web_page_access_is_a_name_or_a_list_of_addresses() {
        let access = |value: &str| {
            let text = format!("[api]\nweb_page_access = {value}\n");
            let loaded = load(&text, &[]).expect("the file can be read");
            assert!(loaded.settings_without_effect.is_empty());
            loaded.configuration.api.web_page_access()
        };
        assert!(matches!(
            Api::default().web_page_access(),
            Ok(WebPageAccess::ThisComputer)
        ));
        assert!(matches!(
            access("\"this-computer\""),
            Ok(WebPageAccess::ThisComputer)
        ));
        assert!(matches!(
            access("\"every-page\""),
            Ok(WebPageAccess::EveryPage)
        ));
        assert!(matches!(
            access("[\"https://a.example\", \"http://b.example:81\"]"),
            Ok(WebPageAccess::ThisComputerAnd(_))
        ));

        let nine = format!("[{}]", ["\"https://a.example\""; 9].join(", "));
        for (value, expected) in [
            ("\"everyone\"", "`everyone` is not \"this-computer\""),
            ("\"https://a.example\"", "or a list such as"),
            ("[\"https://a.example\", \"b.example\"]", "`b.example`: "),
            ("[\"https://a.example/\"]", "`https://a.example/`: "),
            ("[\"https://*.example\"]", "wildcard"),
            (nine.as_str(), "more than 8"),
        ] {
            let message = access(value).expect_err(value).to_string();
            assert!(
                message.starts_with("api.web_page_access is not valid: ")
                    && message.contains(expected),
                "{message}"
            );
        }
    }

    /// The file promises that leaving a setting out gives the value shown, and shows nothing without effect
    #[test]
    fn the_configuration_file_of_this_repository_shows_every_default() {
        let text = include_str!("../feagi_configuration.toml");
        let shown = load(text, &[]).expect("the file is valid");
        assert!(shown.settings_without_effect.is_empty());
        let default = load("", &[]).expect("an empty file is valid");
        assert_eq!(
            format!("{:?}", shown.configuration),
            format!("{:?}", default.configuration)
        );
    }
}
