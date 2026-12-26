//! Where settings come from, and how they are found. Follows the externalized configuration of Spring Boot.
use crate::{Error, Result};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_yaml_ng::Value;
use std::path::{Path, PathBuf};

/// The settings of `application.yml` upstream which are used here.
const DEFAULTS: &str = r#"
logging:
  logback:
    rollingpolicy:
      max-history: 7
      total-size-cap: 1GB
      clean-history-on-start: true
      max-file-size: 10MB
  file:
    name: ${komga.config-dir}/logs/komga.log
komga:
  database:
    file: ${komga.config-dir}/database.sqlite
  lucene:
    data-directory: ${komga.config-dir}/lucene
  fonts:
    data-directory: ${komga.config-dir}/fonts
  config-dir: ${user.home}/.komga
  tasks-db:
    file: ${komga.config-dir}/tasks.sqlite
  sessions-db:
    file: ${komga.config-dir}/sessions.sqlite
    pragmas:
      synchronous: NORMAL
  jdbc-session-enabled: true
spring:
  session:
    timeout: 7d
  flyway:
    placeholders:
      library-file-hashing: ${komga.file-hashing:true}
      library-scan-startup: ${komga.libraries-scan-startup:false}
      delete-empty-collections: ${komga.delete-empty-collections:true}
      delete-empty-read-lists: ${komga.delete-empty-read-lists:true}
server:
  servlet:
    session:
      cookie:
        name: KOMGA-SESSION
        max-age: ${spring.session.timeout}
  forward-headers-strategy: framework
  port: 25600
management:
  endpoints.web.exposure.include: "*"
  endpoint:
    health:
      show-details: when_authorized
"#;

/// `application-docker.yml` upstream.
const DOCKER_DEFAULTS: &str = "komga.kobo.kepubify-path: /usr/bin/kepubify";

/// Case, dashes and underscores are ignored.
fn normalize(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

struct Entry {
    /// As written by the user.
    name: String,
    value: String,
}

struct Source {
    /// For error messages.
    description: String,
    /// The keys are normalized.
    entries: IndexMap<String, Entry>,
    /// Environment variables, with names in uppercase.
    variables: IndexMap<String, String>,
    java_options: Vec<(String, String)>,
}

impl Source {
    fn new(description: impl Into<String>) -> Self {
        Source {
            description: description.into(),
            entries: IndexMap::new(),
            variables: IndexMap::new(),
            java_options: vec![],
        }
    }

    fn insert(&mut self, name: &str, value: String) {
        let name = name.to_string();
        self.entries.insert(normalize(&name), Entry { name, value });
    }

    fn variables(environment: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut source = Source::new("environment variables");
        for (name, value) in environment {
            // what Komga reads from `-D` options of Java is not read here
            if ["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"].contains(&name.as_str()) {
                source.java_options.push((name, value));
            } else if name.contains('.') {
                source.insert(&name, value);
            } else {
                source.variables.insert(name.to_uppercase(), value);
            }
        }
        source
    }

    /// `--name=value`. Other arguments are ignored.
    fn arguments(arguments: &[String]) -> Self {
        let mut source = Source::new("command line");
        for argument in arguments.iter().filter_map(|a| a.strip_prefix("--")) {
            let (name, value) = argument.split_once('=').unwrap_or((argument, ""));
            match source.entries.get_mut(&normalize(name)) {
                Some(entry) => {
                    entry.value.push(',');
                    entry.value.push_str(value);
                }
                None => source.insert(name, value.to_string()),
            }
        }
        source
    }

    fn yaml(description: &str, text: &str, profiles: &[String]) -> Result<Self> {
        let mut source = Source::new(description);
        for document in serde_yaml_ng::Deserializer::from_str(text) {
            let invalid = |e: serde_yaml_ng::Error| Error::Configuration(format!("{description} is not valid: {e}"));
            let mut value = Value::deserialize(document).map_err(invalid)?;
            value.apply_merge().map_err(invalid)?;
            let mut values = vec![];
            flatten(String::new(), value, &mut values);
            let condition = values
                .iter()
                .find(|(name, _)| normalize(name).starts_with("spring.config.activate.onprofile"));
            if condition.is_some_and(|(_, names)| !names.split(',').any(|n| profiles.iter().any(|p| p == n.trim()))) {
                continue;
            }
            for (name, value) in values {
                source.insert(&name, value);
            }
        }
        Ok(source)
    }

    fn file(path: &Path, profiles: &[String]) -> Result<Self> {
        let description = path.display().to_string();
        let bytes =
            std::fs::read(path).map_err(|e| Error::Configuration(format!("{description} can't be read: {e}")))?;
        if path.extension().is_some_and(|e| e == "properties") {
            let mut source = Source::new(description);
            // these files are in Latin-1
            for (name, value) in parse_properties(&bytes.iter().map(|b| char::from(*b)).collect::<String>()) {
                source.insert(&name, value);
            }
            return Ok(source);
        }
        let text =
            String::from_utf8(bytes).map_err(|_| Error::Configuration(format!("{description} is not in UTF-8")))?;
        Self::yaml(&description, text.trim_start_matches('\u{FEFF}'), profiles)
    }

    fn get(&self, name: &str) -> Option<&str> {
        if let Some(entry) = self.entries.get(&normalize(name)) {
            return Some(&entry.value);
        }
        if self.variables.is_empty() {
            return None;
        }
        // the name without dashes is the documented one, but both work
        let variable = name.replace(['.', '['], "_").replace(']', "").to_uppercase();
        self.variables
            .get(&variable.replace('-', ""))
            .or_else(|| self.variables.get(&variable.replace('-', "_")))
            .map(String::as_str)
    }

    /// Names which start with `prefix`, without it, and their values.
    fn starting_with(&self, prefix: &str) -> Vec<(String, &str)> {
        let depth = prefix.split('.').count();
        let normalized = format!("{}.", normalize(prefix));
        let mut found: Vec<(String, &str)> = self
            .entries
            .iter()
            .filter(|(key, _)| key.starts_with(&normalized))
            .filter_map(|(_, entry)| Some((entry.name.splitn(depth + 1, '.').nth(depth)?, entry)))
            .map(|(rest, entry)| (rest.replace(['[', ']'], ""), entry.value.as_str()))
            .collect();
        let variable = prefix.replace('.', "_").to_uppercase();
        for prefix in [variable.replace('-', ""), variable.replace('-', "_")] {
            for (name, value) in &self.variables {
                if let Some(rest) = name.strip_prefix(&prefix).and_then(|r| r.strip_prefix('_')) {
                    let rest = rest.to_lowercase().replace('_', ".");
                    if !found.iter().any(|(name, _)| *name == rest) {
                        found.push((rest, value));
                    }
                }
            }
        }
        found
    }
}

fn flatten(name: String, value: Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Null => out.push((name, String::new())),
        Value::Bool(b) => out.push((name, b.to_string())),
        Value::Number(n) => out.push((name, n.to_string())),
        Value::String(s) => out.push((name, s)),
        Value::Sequence(values) if values.is_empty() => out.push((name, String::new())),
        Value::Sequence(values) => {
            for (i, value) in values.into_iter().enumerate() {
                flatten(format!("{name}[{i}]"), value, out);
            }
        }
        Value::Mapping(values) => {
            for (key, value) in values {
                let key = match key {
                    Value::String(s) => s,
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                let name = if name.is_empty() { key } else { format!("{name}.{key}") };
                flatten(name, value, out);
            }
        }
        Value::Tagged(tagged) => flatten(name, tagged.value, out),
    }
}

/// The format of `java.util.Properties`.
fn parse_properties(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut line = line.trim_start().to_string();
        if line.is_empty() || line.starts_with(['#', '!']) {
            continue;
        }
        // a line continues on the next one after an odd number of backslashes
        while line.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1 {
            line.pop();
            match lines.next() {
                Some(next) => line.push_str(next.trim_start()),
                None => break,
            }
        }
        let mut name = String::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next_if(|c| !matches!(c, '=' | ':' | ' ' | '\t')) {
            name.push(if c == '\\' { unescape(&mut chars) } else { c });
        }
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.next_if(|c| matches!(c, '=' | ':')).is_some() {
            while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            value.push(if c == '\\' { unescape(&mut chars) } else { c });
        }
        out.push((name, value));
    }
    out
}

fn unescape(chars: &mut std::iter::Peekable<std::str::Chars>) -> char {
    match chars.next() {
        Some('t') => '\t',
        Some('n') => '\n',
        Some('r') => '\r',
        Some('u') => {
            let code = (0..4).try_fold(0, |code, _| Some(code * 16 + chars.next()?.to_digit(16)?));
            code.and_then(char::from_u32).unwrap_or(char::REPLACEMENT_CHARACTER)
        }
        Some(c) => c,
        None => '\\',
    }
}

/// All sources, the first ones have priority.
pub struct Environment(Vec<Source>);

impl Environment {
    /// Files are looked up in `komga.config-dir`, `working_directory`, its `config` directory, and in
    /// `spring.config.additional-location`. The last ones have priority.
    pub fn load(
        arguments: &[String],
        variables: impl IntoIterator<Item = (String, String)>,
        working_directory: &Path,
    ) -> Result<Environment> {
        let mut environment = Environment(vec![Source::arguments(arguments), Source::variables(variables)]);
        if let Some(json) = environment.get("spring.application.json")?.filter(|j| !j.is_empty()) {
            // JSON is also YAML
            environment
                .0
                .insert(1, Source::yaml("SPRING_APPLICATION_JSON", &json, &[])?);
        }

        environment.refuse_unsupported()?;
        let profiles = environment.profiles()?;
        let additional = environment
            .list("spring.config.additional-location")?
            .unwrap_or_default();
        let overrides = environment.0.len();

        // from the lowest priority to the highest
        let mut files = Files {
            profiles,
            common: vec![],
            by_profile: vec![],
        };
        let extensions = ["yaml", "yml", "properties"];
        files.add_directory(working_directory, extensions)?;
        files.add_directory(&working_directory.join("config"), extensions)?;
        for location in additional.iter().flat_map(|l| l.split(';')) {
            let (location, optional) = match location.trim().strip_prefix("optional:") {
                Some(location) => (location, true),
                None => (location.trim(), false),
            };
            if location.starts_with("classpath:") {
                continue;
            }
            let path = working_directory.join(location.strip_prefix("file:").unwrap_or(location));
            if path.is_dir() {
                files.add_directory(&path, extensions)?;
            } else if path.is_file() {
                files.common.push(Source::file(&path, &files.profiles)?);
            } else if !optional {
                return Err(Error::Configuration(format!(
                    "Config data location '{location}' cannot be found"
                )));
            }
        }
        environment.0.extend(files.take());

        let mut defaults = vec![];
        if files.profiles.iter().any(|p| p == "docker") {
            defaults.push(Source::yaml("defaults", DOCKER_DEFAULTS, &[])?);
        }
        defaults.push(Source::yaml("defaults", DEFAULTS, &[])?);
        let position = environment.0.len();
        environment.0.extend(defaults);

        // the location of these depends on all the others
        if let Some(directory) = environment.get("komga.config-dir")?.filter(|d| !d.is_empty()) {
            files.add_directory(&working_directory.join(directory), ["yml", "yaml", "properties"])?;
            let (common, by_profile) = (std::mem::take(&mut files.common), std::mem::take(&mut files.by_profile));
            environment.0.splice(position..position, common.into_iter().rev());
            // those for a profile have priority over all common files
            environment.0.splice(overrides..overrides, by_profile.into_iter().rev());
        }
        environment.refuse_unsupported()?;
        // they were already needed to choose the files
        for source in &environment.0[overrides..] {
            for name in ["spring.profiles.active", "spring.profiles.include"] {
                let names = [name.to_string(), format!("{name}[0]")];
                if names
                    .iter()
                    .any(|n| source.get(n).is_some_and(|v| !v.trim().is_empty()))
                {
                    return Err(Error::Configuration(format!(
                        "{name} ({}) is not supported in a file: use the environment variable SPRING_PROFILES_ACTIVE",
                        source.description
                    )));
                }
            }
        }
        Ok(environment)
    }

    /// Ways to configure Spring Boot which don't work here. If they were ignored, the server could start with an empty
    /// database, as if everything was lost.
    fn refuse_unsupported(&self) -> Result<()> {
        for (name, instead) in [
            ("spring.config.location", "use spring.config.additional-location"),
            ("spring.config.import", "use spring.config.additional-location"),
            ("spring.config.name", "name the file application.yml"),
        ] {
            let is_default = |v: &String| name.ends_with(".name") && v == "application";
            let values = self.list(name)?.unwrap_or_default();
            if values.iter().any(|v| !is_default(v)) {
                let origin = self.origin(name);
                let message = format!("{name} ({origin}) is not supported: {instead}");
                return Err(Error::Configuration(message));
            }
        }
        for (variable, options) in self.0.iter().flat_map(|source| &source.java_options) {
            let prefixes = ["komga", "spring", "server", "logging", "management"];
            let mut names = options
                .split_whitespace()
                .filter_map(|option| option.trim_matches(['"', '\'']).strip_prefix("-D"))
                .map(|option| option.split('=').next().unwrap_or_default());
            if let Some(name) = names.find(|name| prefixes.contains(&name.split('.').next().unwrap_or_default())) {
                return Err(Error::Configuration(format!(
                    "-D{name} in {variable} is not supported: use an environment variable or application.yml for {name}"
                )));
            }
        }
        Ok(())
    }

    /// The active profiles, which can only be set by arguments and variables.
    pub fn profiles(&self) -> Result<Vec<String>> {
        let mut profiles = self.list("spring.profiles.include")?.unwrap_or_default();
        profiles.extend(self.list("spring.profiles.active")?.unwrap_or_default());
        Ok(profiles)
    }

    /// The value of a setting, where placeholders are replaced.
    pub fn get(&self, name: &str) -> Result<Option<String>> {
        self.lookup(name, &mut vec![])
    }

    fn lookup(&self, name: &str, parents: &mut Vec<String>) -> Result<Option<String>> {
        match self.0.iter().find_map(|source| source.get(name)) {
            Some(value) => {
                let key = normalize(name);
                if parents.contains(&key) {
                    return Err(Error::Configuration(format!("Circular placeholder reference '{name}'")));
                }
                parents.push(key);
                let value = self.replace_placeholders(value, parents)?;
                parents.pop();
                Ok(Some(value))
            }
            None => Ok(match name {
                "user.home" => Some(std::env::var("HOME").unwrap_or_else(|_| "/root".into())),
                "user.dir" => std::env::current_dir().ok().map(|d| d.display().to_string()),
                "java.io.tmpdir" => Some(std::env::temp_dir().display().to_string()),
                _ => None,
            }),
        }
    }

    /// Replaces `${name}` and `${name:default}`. The ones which are unknown are kept.
    fn replace_placeholders(&self, text: &str, parents: &mut Vec<String>) -> Result<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            if let Some(before) = rest[..start].strip_suffix('\\') {
                out.push_str(before);
                out.push_str("${");
                rest = &rest[start + 2..];
                continue;
            }
            out.push_str(&rest[..start]);
            let content = &rest[start + 2..];
            let Some(end) = closing_brace(content) else {
                out.push_str(&rest[start..]);
                return Ok(out);
            };
            rest = &content[end + 1..];
            let content = &content[..end];
            let separator = content
                .match_indices(':')
                .map(|(i, _)| i)
                .find(|i| content[..*i].matches("${").count() == content[..*i].matches('}').count());
            let (name, default) = match separator {
                Some(i) => (&content[..i], Some(&content[i + 1..])),
                None => (content, None),
            };
            let name = self.replace_placeholders(name, parents)?;
            if name.starts_with("random.") {
                let setting = parents.last().map(String::as_str).unwrap_or_default();
                return Err(Error::Configuration(format!(
                    "${{{name}}} in {setting} is not supported: use a fixed value"
                )));
            }
            match (self.lookup(&name, parents)?, default) {
                (Some(value), _) => out.push_str(&value),
                (None, Some(default)) => out.push_str(&self.replace_placeholders(default, parents)?),
                (None, None) => {
                    out.push_str("${");
                    out.push_str(&name);
                    out.push('}');
                }
            }
        }
        out.push_str(rest);
        Ok(out)
    }

    /// From the first source which has it: separated by commas, or with indexes.
    pub fn list(&self, name: &str) -> Result<Option<Vec<String>>> {
        for source in &self.0 {
            if let Some(value) = source.get(name) {
                let value = self.replace_placeholders(value, &mut vec![normalize(name)])?;
                return Ok(Some(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(String::from)
                        .collect(),
                ));
            }
            let mut values = vec![];
            while let Some(value) = source.get(&format!("{name}[{}]", values.len())) {
                values.push(self.replace_placeholders(value, &mut vec![normalize(name)])?);
            }
            if !values.is_empty() {
                return Ok(Some(values));
            }
        }
        Ok(None)
    }

    /// All settings which start with a prefix, from all sources.
    pub fn map(&self, prefix: &str) -> Result<IndexMap<String, String>> {
        let mut found: IndexMap<String, (String, String)> = IndexMap::new();
        for source in self.0.iter().rev() {
            for (name, value) in source.starting_with(prefix) {
                let value = self.replace_placeholders(value, &mut vec![normalize(&format!("{prefix}.{name}"))])?;
                found.insert(normalize(&name), (name, value));
            }
        }
        Ok(found.into_values().collect())
    }

    /// The names just after a prefix.
    pub fn children(&self, prefix: &str) -> Vec<String> {
        let mut found: IndexMap<String, String> = IndexMap::new();
        for source in self.0.iter().rev() {
            for (name, _) in source.starting_with(prefix) {
                let child = name.split('.').next().unwrap_or_default();
                found.entry(normalize(child)).or_insert_with(|| child.to_string());
            }
        }
        found.into_values().collect()
    }

    /// Where a setting comes from, for error messages.
    pub fn origin(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|source| source.get(name).is_some())
            .map_or("defaults", |source| source.description.as_str())
    }
}

fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut previous = ' ';
    for (i, c) in text.char_indices() {
        match c {
            '{' if previous == '$' => depth += 1,
            '}' if depth == 0 => return Some(i),
            '}' => depth -= 1,
            _ => {}
        }
        previous = c;
    }
    None
}

struct Files {
    profiles: Vec<String>,
    common: Vec<Source>,
    by_profile: Vec<Source>,
}

impl Files {
    fn add_directory(&mut self, directory: &Path, extensions: [&str; 3]) -> Result<()> {
        let existing = |name: String| -> Vec<PathBuf> {
            extensions
                .iter()
                .map(|extension| directory.join(format!("{name}.{extension}")))
                .filter(|path| path.is_file())
                .collect()
        };
        for path in existing("application".into()) {
            self.common.push(Source::file(&path, &self.profiles)?);
        }
        for profile in &self.profiles {
            for path in existing(format!("application-{profile}")) {
                self.by_profile.push(Source::file(&path, &self.profiles)?);
            }
        }
        Ok(())
    }

    /// The highest priority first.
    fn take(&mut self) -> impl Iterator<Item = Source> + use<> {
        let (common, by_profile) = (std::mem::take(&mut self.common), std::mem::take(&mut self.by_profile));
        by_profile.into_iter().rev().chain(common.into_iter().rev())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_format() {
        let text =
            "# comment\n! other\na=1\nb : two words \nc 3\n\n  d\\ e=\\u00e9\\\\\nf=x\\\n   y\ng\nh=C:\\\\dir\\tz";
        let expected = [
            ("a", "1"),
            ("b", "two words "),
            ("c", "3"),
            ("d e", "é\\"),
            ("f", "xy"),
            ("g", ""),
            ("h", "C:\\dir\tz"),
        ];
        let actual = parse_properties(text);
        assert_eq!(actual.len(), expected.len());
        for ((name, value), expected) in actual.iter().zip(expected) {
            assert_eq!((name.as_str(), value.as_str()), expected);
        }
    }
}
