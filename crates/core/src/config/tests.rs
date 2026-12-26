//! Expected values were checked with the original server when the behaviour of Spring Boot is not obvious.
use super::*;
use tempfile::TempDir;

/// Settings from arguments, environment variables, and files. `@` is replaced by a temporary directory, which has a
/// `config` directory for `komga.config-dir`, and `work` for the working directory.
struct Case {
    root: TempDir,
    result: Result<Config>,
}

fn load(arguments: &[&str], variables: &[(&str, &str)], files: &[(&str, &str)]) -> Case {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().display().to_string();
    for directory in ["config", "work"] {
        std::fs::create_dir(root.path().join(directory)).unwrap();
    }
    for (name, content) in files {
        let file = root.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content.replace('@', &path)).unwrap();
    }
    let arguments: Vec<String> = arguments.iter().map(|a| a.replace('@', &path)).collect();
    let mut variables: Vec<(String, String)> = variables
        .iter()
        .map(|(k, v)| (k.to_string(), v.replace('@', &path)))
        .collect();
    if !variables
        .iter()
        .any(|(name, _)| name.to_uppercase().starts_with("KOMGA_CONFIG"))
    {
        variables.push(("KOMGA_CONFIGDIR".into(), format!("{path}/config")));
    }
    let result = Config::load_from(&arguments, variables, &root.path().join("work"));
    Case { root, result }
}

impl Case {
    fn config(&self) -> &Config {
        self.result.as_ref().unwrap()
    }

    fn error(&self) -> String {
        self.result.as_ref().unwrap_err().to_string()
    }

    fn relative(&self, path: &str) -> String {
        path.replace(&self.root.path().display().to_string(), "@")
    }
}

#[test]
fn defaults() {
    let case = load(&[], &[], &[]);
    let config = case.config();
    let komga = &config.komga;
    assert_eq!(case.relative(komga.config_dir.as_ref().unwrap()), "@/config");
    assert_eq!(case.relative(&komga.database.file), "@/config/database.sqlite");
    assert_eq!(case.relative(&komga.tasks_db.file), "@/config/tasks.sqlite");
    assert_eq!(case.relative(&komga.sessions_db.file), "@/config/sessions.sqlite");
    assert_eq!(case.relative(&komga.lucene.data_directory), "@/config/lucene");
    assert_eq!(case.relative(&komga.fonts_data_directory), "@/config/fonts");
    assert_eq!(komga.page_hashing, 3);
    assert_eq!(komga.epub_divina_letter_count_threshold, 15);
    assert!(!komga.oauth2_account_creation);
    assert!(komga.oidc_email_verification && komga.jdbc_session_enabled);
    assert_eq!(komga.database.batch_chunk_size, 1000);
    assert_eq!((komga.database.pool_size, komga.database.max_pool_size), (None, None));
    assert_eq!(komga.database.journal_mode, Some(JournalMode::Wal));
    assert_eq!(komga.database.busy_timeout, None);
    assert!(komga.database.pragmas.is_empty() && komga.database.check_local_filesystem);
    assert_eq!(komga.sessions_db.pragmas["synchronous"], "NORMAL");
    assert!(!komga.postgresql.enabled());
    assert_eq!(komga.postgresql.connection().unwrap(), None);
    assert!(komga.cors_allowed_origins.is_empty());
    assert_eq!(komga.lucene.commit_delay, Duration::from_secs(2));
    assert_eq!((komga.lucene.min_gram, komga.lucene.max_gram), (3, 10));
    assert!(komga.lucene.preserve_original);
    assert_eq!((komga.kobo.sync_item_limit, &komga.kobo.kepubify_path), (100, &None));

    let week = Some(Duration::from_secs(7 * 86400));
    assert_eq!((config.server.port, config.server.address), (25600, None));
    assert_eq!(config.server.context_path, None);
    assert!(config.server.forward_headers);
    assert_eq!(config.server.ssl, None);
    assert_eq!(config.server.session_timeout, week);
    assert_eq!(config.server.session_cookie.name, "KOMGA-SESSION");
    assert_eq!(config.server.session_cookie.max_age, week);
    assert_eq!(config.multipart.max_file_size, Some(1 << 20));
    assert_eq!(config.multipart.max_request_size, Some(10 << 20));
    let log_file = config.logging.file.as_ref().unwrap().display().to_string();
    assert_eq!(case.relative(&log_file), "@/config/logs/komga.log");
    assert_eq!(
        (config.logging.max_history, config.logging.max_file_size),
        (7, 10 << 20)
    );
    assert_eq!(config.logging.total_size_cap, 1 << 30);
    assert!(config.logging.levels.is_empty() && config.logging.clean_history_on_start);
    assert!(config.oauth2.registration.is_empty() && config.oauth2.provider.is_empty());
    assert_eq!(config.management.base_path, "/actuator");
    assert_eq!(config.management.health_show_details, "when-authorized");
    assert!(config.management.is_exposed("health"));
    let placeholders: Vec<(&str, &str)> = config
        .flyway_placeholders
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        placeholders,
        [
            ("library-file-hashing", "true"),
            ("library-scan-startup", "false"),
            ("delete-empty-collections", "true"),
            ("delete-empty-read-lists", "true"),
        ]
    );
}

#[test]
fn names_are_relaxed() {
    // name of the setting, how it is written
    for variable in [
        "KOMGA_TASKSDB_FILE",
        "KOMGA_TASKS_DB_FILE",
        "komga_tasksdb_file",
        "komga.tasks-db.file",
    ] {
        assert_eq!(
            load(&[], &[(variable, "/x")], &[]).config().komga.tasks_db.file,
            "/x",
            "{variable}"
        );
    }
    for name in [
        "komga.tasks-db.file",
        "komga.tasksDb.file",
        "komga.tasks_db.file",
        "KOMGA.TASKSDB.FILE",
    ] {
        let argument = format!("--{name}=/x");
        assert_eq!(
            load(&[&argument], &[], &[]).config().komga.tasks_db.file,
            "/x",
            "{name}"
        );
        for file in ["config/application.yml", "config/application.properties"] {
            let content = if file.ends_with("yml") {
                format!("{name}: /x")
            } else {
                format!("{name}=/x")
            };
            assert_eq!(
                load(&[], &[], &[(file, &content)]).config().komga.tasks_db.file,
                "/x",
                "{name} {file}"
            );
        }
    }
    // the documented name has priority
    let both = load(&[], &[("KOMGA_TASKS_DB_FILE", "/b"), ("KOMGA_TASKSDB_FILE", "/a")], &[]);
    assert_eq!(both.config().komga.tasks_db.file, "/a");
    for variable in ["KOMGA_CONFIGDIR", "KOMGA_CONFIG_DIR", "komga_configdir"] {
        let case = load(&[], &[(variable, "/other")], &[]);
        assert_eq!(
            case.config().komga.database.file,
            "/other/database.sqlite",
            "{variable}"
        );
    }
    for variable in ["KOMGA_LIBRARIES_SCAN_STARTUP", "KOMGA_LIBRARIESSCANSTARTUP"] {
        let case = load(&[], &[(variable, "true")], &[]);
        assert_eq!(
            case.config().flyway_placeholders["library-scan-startup"],
            "true",
            "{variable}"
        );
    }
}

#[test]
fn priority() {
    let other = "--spring.config.additional-location=file:@/other/";
    let hashing = |n: u32| format!("komga.page-hashing: {n}");
    let (five, six, seven) = (&hashing(5), &hashing(6), &hashing(7));
    type Values<'a> = &'a [(&'a str, &'a str)];
    let cases: &[(&str, &[&str], Values, Values, u32)] = &[
        (
            "yaml over yml",
            &[],
            &[],
            &[("config/application.yaml", six), ("config/application.yml", five)],
            6,
        ),
        (
            "properties over yaml",
            &[],
            &[],
            &[
                ("config/application.properties", six),
                ("config/application.yaml", five),
            ],
            6,
        ),
        (
            "yml over yaml in others",
            &[other],
            &[],
            &[("other/application.yml", six), ("other/application.yaml", five)],
            6,
        ),
        (
            "properties over yml in others",
            &[other],
            &[],
            &[("other/application.yml", five), ("other/application.properties", six)],
            6,
        ),
        (
            "additional over config-dir",
            &[other],
            &[],
            &[("other/application.yml", six), ("config/application.properties", five)],
            6,
        ),
        (
            "working directory over config-dir",
            &[],
            &[],
            &[("work/application.yml", six), ("config/application.yml", five)],
            6,
        ),
        (
            "config in the working directory",
            &[],
            &[],
            &[("work/application.yml", five), ("work/config/application.yml", six)],
            6,
        ),
        (
            "additional over working directory",
            &[other],
            &[],
            &[("work/application.yml", five), ("other/application.yml", six)],
            6,
        ),
        (
            "variable over file",
            &[],
            &[("KOMGA_PAGEHASHING", "8")],
            &[("other/application.yml", five)],
            8,
        ),
        (
            "argument over variable",
            &["--komga.page-hashing=9"],
            &[("KOMGA_PAGEHASHING", "8")],
            &[],
            9,
        ),
        (
            "JSON over variable",
            &[],
            &[
                ("SPRING_APPLICATION_JSON", r#"{"komga":{"page-hashing":11}}"#),
                ("KOMGA_PAGEHASHING", "8"),
            ],
            &[],
            11,
        ),
        (
            "profile",
            &[],
            &[("SPRING_PROFILES_ACTIVE", "foo")],
            &[("config/application.yml", five), ("config/application-foo.yml", six)],
            6,
        ),
        (
            "inactive profile",
            &[],
            &[],
            &[("config/application.yml", five), ("config/application-foo.yml", six)],
            5,
        ),
        (
            "last document",
            &[],
            &[],
            &[("config/application.yml", &format!("{five}\n---\n{six}"))],
            6,
        ),
        (
            "document of an inactive profile",
            &[],
            &[],
            &[(
                "config/application.yml",
                &format!("{five}\n---\nspring.config.activate.on-profile: foo\n{seven}"),
            )],
            5,
        ),
        (
            "document of an active profile",
            &["--spring.profiles.active=foo"],
            &[],
            &[(
                "config/application.yml",
                &format!("{five}\n---\nspring.config.activate.on-profile: foo\n{seven}"),
            )],
            7,
        ),
        (
            "additional file",
            &["--spring.config.additional-location=@/x.yml"],
            &[],
            &[("x.yml", six)],
            6,
        ),
        (
            "missing optional file",
            &["--spring.config.additional-location=optional:file:@/nope.yml"],
            &[],
            &[],
            3,
        ),
        (
            "config-dir set in a file",
            &[other],
            &[("KOMGA_CONFIGURED", "")],
            &[
                ("other/application.yml", "komga.config-dir: '@/elsewhere'"),
                ("elsewhere/application.yml", six),
            ],
            6,
        ),
    ];
    for (name, arguments, variables, files, expected) in cases {
        let case = load(arguments, variables, files);
        assert_eq!(case.config().komga.page_hashing, *expected, "{name}");
    }
}

#[test]
fn docker_profile() {
    let case = load(&["--spring.profiles.include=docker"], &[], &[]);
    assert_eq!(
        case.config().komga.kobo.kepubify_path.as_deref(),
        Some("/usr/bin/kepubify")
    );
    let file = ("config/application.yml", "komga.kobo.kepubify-path: /mine");
    let case = load(&["--spring.profiles.include=docker"], &[], &[file]);
    assert_eq!(case.config().komga.kobo.kepubify_path.as_deref(), Some("/mine"));
}

#[test]
fn placeholders() {
    for (value, expected) in [
        ("${MYDIR}/db", "/my/db"),
        ("${NOPE:/def}/db", "/def/db"),
        ("${NOPE}/db", "${NOPE}/db"),
        ("${NOPE:${MYDIR:/b}/c}/db", "/my/c/db"),
        ("${NOPE:}/db", "/db"),
        ("${other.name}/db", "/my/other/db"),
        ("${other.NAME}", "/my/other"),
        ("${MY${suffix}}", "/my"),
        (r"\${MYDIR}/db", "${MYDIR}/db"),
        ("${MYDIR", "${MYDIR"),
        ("$MYDIR{}", "$MYDIR{}"),
    ] {
        let content = format!("other.name: ${{MYDIR}}/other\nsuffix: DIR\nkomga.database.file: '{value}'");
        let case = load(&[], &[("MYDIR", "/my")], &[("config/application.yml", &content)]);
        assert_eq!(case.config().komga.database.file, expected, "{value}");
    }
    let case = load(&["--komga.database.file=${komga.configDir}/x"], &[], &[]);
    assert_eq!(case.relative(&case.config().komga.database.file), "@/config/x");
    let case = load(&["--a=${b}", "--b=${a}", "--komga.database.file=${a}"], &[], &[]);
    assert!(case.error().contains("Circular placeholder reference"));
}

#[test]
fn lists() {
    let origins = |arguments: &[&str], variables: &[(&str, &str)], yaml: &str| {
        let case = load(arguments, variables, &[("config/application.yml", yaml)]);
        case.config().komga.cors_allowed_origins.join(" ")
    };
    let name = "--komga.cors.allowed-origins";
    assert_eq!(
        origins(&[], &[("KOMGA_CORS_ALLOWEDORIGINS", "http://a, http://b")], ""),
        "http://a http://b"
    );
    let indexed = [
        ("KOMGA_CORS_ALLOWEDORIGINS_0", "a"),
        ("KOMGA_CORS_ALLOWEDORIGINS_1", "b"),
    ];
    assert_eq!(origins(&[], &indexed, ""), "a b");
    assert_eq!(origins(&[], &[("KOMGA_CORS_ALLOWED_ORIGINS_0", "a")], ""), "a");
    assert_eq!(
        origins(&[&format!("{name}[0]=a"), &format!("{name}[1]=b")], &[], ""),
        "a b"
    );
    assert_eq!(origins(&[&format!("{name}=a"), &format!("{name}=b")], &[], ""), "a b");
    let yaml = "komga:\n  cors.allowed-origins:\n    - a\n    - b";
    assert_eq!(origins(&[], &[], yaml), "a b");
    assert_eq!(origins(&[], &[], "komga.cors.allowed-origins: [a, b]"), "a b");
    // lists are not merged
    assert_eq!(origins(&[], &[("KOMGA_CORS_ALLOWEDORIGINS", "x")], yaml), "x");
    assert_eq!(origins(&[], &[("KOMGA_CORS_ALLOWEDORIGINS", "")], yaml), "");
}

#[test]
fn maps_are_merged() {
    let yaml = "komga.sessions-db.pragmas:\n  cache_size: 100\n  mmap-size: 5";
    let case = load(
        &[],
        &[("KOMGA_SESSIONSDB_PRAGMAS_FOO", "1")],
        &[("config/application.yml", yaml)],
    );
    let mut pragmas = case.config().komga.sessions_db.all_pragmas();
    pragmas.sort();
    let expected = [
        ("cache_size", "100"),
        ("foo", "1"),
        ("mmap-size", "5"),
        ("synchronous", "NORMAL"),
    ];
    assert_eq!(pragmas, expected.map(|(k, v)| (k.to_string(), v.to_string())));

    let yaml = "logging.level:\n  root: warn\n  org.Foo: trace\n  a.b: off";
    let case = load(
        &[],
        &[("LOGGING_LEVEL_ORG_GOTSON_KOMGA", "DEBUG")],
        &[("config/application.yml", yaml)],
    );
    let levels = &case.config().logging.levels;
    assert_eq!(levels["root"], LogLevel::Warn);
    assert_eq!(levels["org.Foo"], LogLevel::Trace);
    assert_eq!(levels["a.b"], LogLevel::Off);
    assert_eq!(levels["org.gotson.komga"], LogLevel::Debug);
}

#[test]
fn durations_and_sizes() {
    let seconds = |s| Ok(Some(Duration::from_secs(s)));
    for (text, expected) in [
        ("5", seconds(5)),
        ("5S", seconds(5)),
        ("2m", seconds(120)),
        ("7d", seconds(604800)),
        ("PT1M30S", seconds(90)),
        ("pt5s", seconds(5)),
        ("P1DT1H", seconds(90000)),
        ("1500ms", Ok(Some(Duration::from_millis(1500)))),
        ("PT0.5S", Ok(Some(Duration::from_millis(500)))),
        ("-5", Ok(None)),
        ("-PT5S", Ok(None)),
    ] {
        assert_eq!(parse_duration(text), expected, "{text}");
    }
    for text in [
        "5 s",
        "5x",
        "PT",
        "P",
        "abc",
        "99999999999999999999",
        "999999999999999999d",
    ] {
        assert!(parse_duration(text).is_err(), "{text}");
    }
    for (text, expected) in [
        ("1000", Some(1000)),
        ("20MB", Some(20 << 20)),
        ("1B", Some(1)),
        ("-1", None),
    ] {
        assert_eq!(parse_size(text), Ok(expected), "{text}");
    }
    for text in ["20mb", "MB", "1.5MB", "9999999999999TB"] {
        assert!(parse_size(text).is_err(), "{text}");
    }
}

#[test]
fn values() {
    for (value, expected) in [
        ("yes", true),
        ("1", true),
        ("ON", true),
        ("no", false),
        ("False", false),
    ] {
        let case = load(&[], &[("KOMGA_OAUTH2ACCOUNTCREATION", value)], &[]);
        assert_eq!(case.config().komga.oauth2_account_creation, expected, "{value}");
    }
    let hashing = |value| {
        load(&[], &[("KOMGA_PAGEHASHING", value)], &[])
            .config()
            .komga
            .page_hashing
    };
    assert_eq!((hashing(" 4 "), hashing("0x10")), (4, 16));
    let journal = |value| {
        load(&[], &[("KOMGA_DATABASE_JOURNALMODE", value)], &[])
            .config()
            .komga
            .database
            .journal_mode
    };
    assert_eq!((journal("delete"), journal("")), (Some(JournalMode::Delete), None));
    // empty is the same as not set, when there can be no value
    let case = load(
        &[],
        &[("KOMGA_DATABASE_POOLSIZE", ""), ("KOMGA_LUCENE_COMMITDELAY", "")],
        &[],
    );
    assert_eq!(case.config().komga.database.pool_size, None);
    assert_eq!(case.config().komga.lucene.commit_delay, Duration::from_secs(2));
}

#[test]
fn invalid_values() {
    for (variable, value, message) in [
        ("KOMGA_PAGEHASHING", "0", "komga.page-hashing"),
        ("KOMGA_PAGEHASHING", "", "komga.page-hashing"),
        ("KOMGA_PAGEHASHING", "3.0", "whole number"),
        (
            "KOMGA_DATABASE_POOLSIZE",
            "abc",
            "'abc' for komga.database.pool-size in environment variables",
        ),
        ("KOMGA_OAUTH2ACCOUNTCREATION", "maybe", "true or false"),
        ("KOMGA_OAUTH2ACCOUNTCREATION", "", "true or false"),
        ("KOMGA_DATABASE_JOURNALMODE", "foo", "WAL"),
        ("KOMGA_POSTGRESQL_SCHEMA", "Bad", "komga.postgresql.schema"),
        ("KOMGA_POSTGRESQL_POOLSIZE", "0", "komga.postgresql.pool-size"),
        ("KOMGA_LUCENE_COMMITDELAY", "5x", "duration"),
        ("KOMGA_LUCENE_INDEXANALYZER_MINGRAM", "20", "max-gram"),
        ("SERVER_PORT", "70000", "65535"),
        ("SERVER_ADDRESS", "nope", "IP address"),
        ("SERVER_SERVLET_CONTEXTPATH", "komga", "start with /"),
        ("SERVER_SSL_KEYSTORE", "/a.p12", "PEM"),
        ("LOGGING_LEVEL_ROOT", "loud", "logging.level.root"),
        ("SPRING_CONFIG_ADDITIONALLOCATION", "file:/missing/", "cannot be found"),
        ("SPRING_SERVLET_MULTIPART_MAXFILESIZE", "20mb", "MB"),
        (
            "SPRING_SECURITY_OAUTH2_CLIENT_REGISTRATION_IDP_CLIENTSECRET",
            "a",
            "Client id of registration 'idp'",
        ),
    ] {
        let error = load(&[], &[(variable, value)], &[]).error();
        assert!(error.contains(message), "{variable}={value}: {error}");
    }
    let error = load(&[], &[], &[("config/application.yml", "komga:\n\tfoo: [")]).error();
    assert!(error.contains("application.yml is not valid"), "{error}");
    // these would start the server with other settings than Komga
    for (variable, value, message) in [
        (
            "SPRING_CONFIG_LOCATION",
            "file:/y/",
            "use spring.config.additional-location",
        ),
        (
            "SPRING_CONFIG_IMPORT",
            "optional:file:/y.yml",
            "use spring.config.additional-location",
        ),
        ("SPRING_CONFIG_NAME", "komga", "name the file application.yml"),
        (
            "KOMGA_DATABASE_FILE",
            "/${random.uuid}.sqlite",
            "${random.uuid} in komga.database.file",
        ),
        (
            "JAVA_TOOL_OPTIONS",
            "-Xmx1g '-Dkomga.database.file=/secret'",
            "-Dkomga.database.file in JAVA_TOOL_OPTIONS",
        ),
        ("JDK_JAVA_OPTIONS", "-Dserver.port=1", "for server.port"),
    ] {
        let error = load(&[], &[(variable, value)], &[]).error();
        assert!(error.contains(message), "{variable}={value}: {error}");
        assert!(!error.contains("secret"));
    }
    for file in ["config/application.yml", "work/application.yml"] {
        let error = load(&[], &[], &[(file, "spring.config.import: 'configtree:/run/secrets/'")]).error();
        assert!(
            error.contains("spring.config.import") && error.contains("application.yml"),
            "{error}"
        );
    }
    for text in ["spring.profiles.active: foo", "spring.profiles.include: [foo]"] {
        let error = load(&[], &[], &[("config/application.yml", text)]).error();
        assert!(error.contains("SPRING_PROFILES_ACTIVE"), "{error}");
    }
    for (variable, value) in [
        ("SPRING_PROFILES_ACTIVE", "foo"),
        ("JAVA_TOOL_OPTIONS", "-Xmx4g -XX:+UseZGC -Duser.timezone=UTC"),
        ("SPRING_CONFIG_NAME", "application"),
        ("SPRING_CONFIG_IMPORT", ""),
    ] {
        assert!(
            load(&[], &[(variable, value)], &[]).result.is_ok(),
            "{variable}={value}"
        );
    }
    // unknown settings are ignored
    let case = load(
        &["--bar", "x"],
        &[("KOMGA_FOO", "1")],
        &[("config/application.yml", "komga.unknown.thing: 1")],
    );
    assert!(case.result.is_ok());
}

#[test]
fn server_settings() {
    let variables = [
        ("SERVER_PORT", "8080"),
        ("SERVER_ADDRESS", "127.0.0.1"),
        ("SERVER_SERVLET_CONTEXT_PATH", "/komga/"),
        ("SPRING_SESSION_TIMEOUT", "30m"),
        ("SERVER_SERVLET_SESSION_COOKIE_SECURE", "true"),
        ("SERVER_SERVLET_SESSION_COOKIE_SAMESITE", "Lax"),
        ("SERVER_FORWARDHEADERSSTRATEGY", "none"),
        ("SERVER_SSL_CERTIFICATE", "file:/cert.pem"),
        ("SERVER_SSL_CERTIFICATE_PRIVATE_KEY", "/key.pem"),
        ("SPRING_SERVLET_MULTIPART_MAX_FILE_SIZE", "-1"),
        ("LOGGING_FILE_NAME", ""),
        ("MANAGEMENT_ENDPOINTS_WEB_EXPOSURE_EXCLUDE", "metrics"),
        ("MANAGEMENT_ENDPOINT_SHUTDOWN_ACCESS", "none"),
        ("MANAGEMENT_ENDPOINT_INFO_ENABLED", "false"),
    ];
    let case = load(&[], &variables, &[]);
    let Config {
        server,
        management,
        multipart,
        logging,
        ..
    } = case.config();
    assert_eq!((server.port, server.address), (8080, Some([127, 0, 0, 1].into())));
    assert_eq!(server.context_path.as_deref(), Some("/komga"));
    // the cookie follows the session
    let half_hour = Some(Duration::from_secs(1800));
    assert_eq!(
        (server.session_timeout, server.session_cookie.max_age),
        (half_hour, half_hour)
    );
    assert_eq!(server.session_cookie.secure, Some(true));
    assert_eq!(server.session_cookie.same_site.as_deref(), Some("lax"));
    assert!(!server.forward_headers);
    let ssl = server.ssl.as_ref().unwrap();
    assert_eq!(
        (ssl.certificate.as_str(), ssl.certificate_private_key.as_str()),
        ("/cert.pem", "/key.pem")
    );
    assert_eq!(multipart.max_file_size, None);
    assert_eq!(logging.file, None);
    let exposed = ["health", "metrics", "shutdown", "info"].map(|e| management.is_exposed(e));
    assert_eq!(exposed, [true, false, false, false]);
    for (access, is_exposed) in [("read-only", false), ("unrestricted", true)] {
        let case = load(&[], &[("MANAGEMENT_ENDPOINT_SHUTDOWN_ACCESS", access)], &[]);
        assert_eq!(case.config().management.is_exposed("shutdown"), is_exposed, "{access}");
    }
    assert_eq!(
        load(&[], &[("SERVER_SERVLET_CONTEXTPATH", "/")], &[])
            .config()
            .server
            .context_path,
        None
    );
}

#[test]
fn oauth2() {
    let yaml = "
spring.security.oauth2.client:
  registration:
    My-Idp:
      client-id: abc
      clientSecret: secret
      scope: openid,email
      redirect-uri: '{baseUrl}/{action}/oauth2/code/{registrationId}'
  provider:
    My-Idp:
      issuer-uri: https://idp.example.org
      user-name-attribute: sub";
    let prefix = "SPRING_SECURITY_OAUTH2_CLIENT_REGISTRATION_GOOGLE";
    let names = ["CLIENT_ID", "CLIENTSECRET", "SCOPE"].map(|n| format!("{prefix}_{n}"));
    let variables = [
        (names[0].as_str(), "gid"),
        (names[1].as_str(), "s"),
        (names[2].as_str(), "openid, email"),
    ];
    let case = load(&[], &variables, &[("config/application.yml", yaml)]);
    let client = &case.config().oauth2;
    assert_eq!(client.registration.keys().collect::<Vec<_>>(), ["My-Idp", "google"]);
    for (id, client_id, secret) in [("My-Idp", "abc", "secret"), ("google", "gid", "s")] {
        let registration = &client.registration[id];
        assert_eq!(registration.client_id, client_id);
        assert_eq!(registration.client_secret.as_deref(), Some(secret));
        assert_eq!(registration.scope.as_ref().unwrap(), &["openid", "email"]);
    }
    let redirect = client.registration["My-Idp"].redirect_uri.as_deref();
    assert_eq!(redirect, Some("{baseUrl}/{action}/oauth2/code/{registrationId}"));
    let provider = &client.provider["My-Idp"];
    assert_eq!(provider.issuer_uri.as_deref(), Some("https://idp.example.org"));
    assert_eq!(provider.user_name_attribute.as_deref(), Some("sub"));
    assert!(!format!("{client:?}").contains("secret"));
}

#[test]
fn postgresql_urls() {
    let connection = |url: &str| {
        let variables = [
            ("KOMGA_POSTGRESQL_URL", url),
            ("KOMGA_POSTGRESQL_USERNAME", "me"),
            ("KOMGA_POSTGRESQL_PASSWORD", "pw"),
        ];
        load(&[], &variables, &[]).config().komga.postgresql.connection()
    };
    for (url, host, port, database) in [
        ("jdbc:postgresql://host:5433/db", "host", 5433, "db"),
        ("jdbc:postgresql://host/db", "host", 5432, "db"),
        ("jdbc:postgresql://host/", "host", 5432, "me"),
        ("jdbc:postgresql:my%20db", "localhost", 5432, "my db"),
        ("jdbc:postgresql:///db", "localhost", 5432, "db"),
        ("jdbc:postgresql://[::1]:5433/db", "[::1]", 5433, "db"),
        ("jdbc:postgresql://[::1]/db", "[::1]", 5432, "db"),
    ] {
        let actual = connection(url).unwrap().unwrap();
        assert_eq!(
            (actual.host.as_str(), actual.port, actual.database.as_str()),
            (host, port, database),
            "{url}"
        );
        assert_eq!(
            (actual.username.as_deref(), actual.password.as_deref()),
            (Some("me"), Some("pw"))
        );
        assert_eq!(actual.ssl_mode, None);
    }
    let url = "jdbc:postgresql://host/db?sslmode=require&user=other&password=a%26b&sslrootcert=/ca.pem&ApplicationName=x&tcpKeepAlive=true";
    let actual = connection(url).unwrap().unwrap();
    assert_eq!(
        (actual.username.as_deref(), actual.password.as_deref()),
        (Some("other"), Some("a&b"))
    );
    assert_eq!(
        (actual.ssl_mode.as_deref(), actual.ssl_root_cert.as_deref()),
        (Some("require"), Some("/ca.pem"))
    );
    assert_eq!(actual.application_name.as_deref(), Some("x"));
    assert_eq!(actual.ignored, ["tcpKeepAlive"]);
    assert!(!format!("{actual:?}").contains("a&b"));
    let ssl = connection("jdbc:postgresql://host/db?ssl=true").unwrap().unwrap();
    assert_eq!(ssl.ssl_mode.as_deref(), Some("verify-full"));
    for url in [
        "postgresql://host/db",
        "jdbc:mysql://host/db",
        "jdbc:postgresql://a:1,b:2/db",
        "jdbc:postgresql://me:pw@host/db",
        "jdbc:postgresql://host:x/db",
        "jdbc:postgresql://host/db?sslmode=x",
    ] {
        assert!(connection(url).is_err(), "{url}");
    }
    let case = load(&[], &[("KOMGA_POSTGRESQL_URL", " ")], &[]);
    assert!(!case.config().komga.postgresql.enabled());
}

#[test]
fn sqlite_options() {
    let database = |file: &str, variables: &[(&str, &str)]| {
        let argument = format!("--komga.database.file={file}");
        load(&[&argument], variables, &[]).config().komga.database.clone()
    };
    let memory = database("file:database?mode=memory", &[("KOMGA_DATABASE_POOLSIZE", "5")]);
    assert!(memory.is_memory() && !memory.should_separate_read_from_writes());
    assert_eq!((memory.path(), memory.read_pool_size()), (None, 1));
    let file = database(
        "/a.sqlite?cache=shared&synchronous=OFF",
        &[("KOMGA_DATABASE_POOLSIZE", "5")],
    );
    assert!(!file.is_memory() && file.should_separate_read_from_writes());
    assert_eq!((file.path(), file.read_pool_size()), (Some("/a.sqlite"), 5));
    assert_eq!(file.all_pragmas(), [("synchronous".to_string(), "OFF".to_string())]);
    let other = database("/a.sqlite", &[("KOMGA_DATABASE_JOURNALMODE", "DELETE")]);
    assert!(!other.should_separate_read_from_writes());
    assert_eq!(other.read_pool_size(), 4);
}

#[test]
fn local_filesystem_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let mounts = |kind: &str| {
        format!(
            "1 0 0:1 / / rw - overlay overlay rw\n2 1 0:2 / {} rw shared:1 - {kind} server:/x rw\n3 1 0:3 / /other rw - nfs4 x rw",
            path.display()
        )
    };
    let check = |kind: &str| check_if_remote(&path, &mounts(kind), "a: false");
    assert!(check("ext4").is_ok());
    for kind in ["nfs", "nfs4", "cifs"] {
        let error = check(kind).unwrap_err().to_string();
        assert!(error.contains("'a: false'") && error.contains(kind), "{error}");
    }
    assert!(check_if_remote(&path.join("missing"), &mounts("nfs"), "").is_ok());
    assert_eq!(
        filesystem_type(Path::new("/elsewhere"), &mounts("nfs")),
        Some("overlay")
    );
}

#[test]
fn directories_are_created() {
    let case = load(&["--komga.database.file=@/a/b/db.sqlite"], &[], &[]);
    let komga = &case.config().komga;
    komga.make_dirs();
    assert!(case.root.path().join("a/b").is_dir());
    komga.check_databases_path().unwrap();
}
