use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

pub(crate) const USAGE: &str = "\
Usage: nyawit-cli run <SOURCE> [OPTIONS]
       nyawit-cli docs generate [SOURCE] [OPTIONS]

Sends every request in a collection, in the order the app lists them, and
prints one line per request.

SOURCE is a collection file (Nyawit API or Postman), a Bruno collection or
workspace folder, or the name or id of a collection saved in the app.

Options:
  --request <NAME>   Send only the requests with this name or id
  --env <NAME>       Expand {{variables}} from this environment (saved, or in the folder)
  --var <KEY=VALUE>  Set a variable, over --env; repeatable (Bruno: --env-var)
  --env-var <K=V>    Bruno's spelling of --var
  --timeout <MS>     Timeout per request, in milliseconds [default: 30000]
  --insecure         Accept invalid TLS certificates
  --no-scripts       Don't run pre-request and test scripts
  --tests-only       Only run requests that have a test script or an assertion
  --tags <A,B>       Only run requests with any of these tags (a request's
                     own plus its folders'; Bruno's --tags, repeatable)
  --exclude-tags <A,B>  Leave out requests with any of these tags
  --bail             Stop after the first failed request
  --delay <MS>       Wait this long between requests
  --csv-file-path <PATH>   Run once per CSV row (header names the variables)
  --json-file-path <PATH>  Run once per object of a JSON array
  --iteration-count <N>    Run the collection N times [default: 1; a data
                           file's rows decide instead, as in Bruno]
  --json             Print the results as JSON
  --reporter-json <PATH>   Write the JSON report to this file
  --reporter-html <PATH>   Write an HTML report to this file (alias: --html)
  --reporter-junit <PATH>  Write a JUnit XML report to this file (alias: --junit)
  -o, --output <PATH>      Write the report to this file, in --format's format
  -f, --format <FORMAT>    json (default), junit or html, for --output
  --data-dir <DIR>   Where the app keeps its data [default: the app's]
  -h, --help         Print this help
  -V, --version      Print the version

Docs options (Bruno's `bru docs generate`):
  -o, --output <PATH>  Where to write the page [default:
                       <collection>-documentation.html]
  --envs <A,B>         Environments to include (comma-separated)
  --all-envs           Include every environment
  --exclude-envs <A,B> Environments to leave out
  --tags <A,B>         Only document requests with any of these tags
  --exclude-tags <A,B> Leave out requests with any of these tags
  --data-dir <DIR>     Where the app keeps its data [default: the app's]

The docs page is one standalone HTML file: no CDN, no scripts to load,
credential values masked. SOURCE defaults to the current folder, as in
Bruno. Environments ride along only when asked for, as in Bruno.

A data file's row variables are available as {{variables}} and through
bru.getVar for that iteration, over --env and --var. Variables that scripts
set carry over to the requests after them, across iterations too. A request
fails when no response came back, its status is 400 or more, or a test or
assertion failed. Exit status: 0 when no request failed, 1 when one did, 2
when nothing could be run.";

/// Which report `--output` writes, Bruno's `--format` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportFormat {
    Json,
    Junit,
    Html,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Run(Box<RunOptions>),
    Docs(Box<DocsOptions>),
    Help,
    Version,
}

/// `docs generate`: Bruno's spellings, minus `--git-link`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DocsOptions {
    pub(crate) source: Option<String>,
    pub(crate) output: Option<PathBuf>,
    pub(crate) envs: Vec<String>,
    pub(crate) exclude_envs: Vec<String>,
    pub(crate) all_envs: bool,
    pub(crate) tags: Vec<String>,
    pub(crate) exclude_tags: Vec<String>,
    pub(crate) data_dir: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RunOptions {
    pub(crate) source: String,
    pub(crate) request: Option<String>,
    pub(crate) env: Option<String>,
    pub(crate) vars: Vec<(String, String)>,
    pub(crate) timeout: Duration,
    pub(crate) insecure: bool,
    pub(crate) scripts: bool,
    pub(crate) tests_only: bool,
    pub(crate) tags: Vec<String>,
    pub(crate) exclude_tags: Vec<String>,
    pub(crate) bail: bool,
    pub(crate) delay: Duration,
    pub(crate) csv_file: Option<PathBuf>,
    pub(crate) json_file: Option<PathBuf>,
    pub(crate) iteration_count: usize,
    pub(crate) json: bool,
    pub(crate) reporter_json: Option<PathBuf>,
    pub(crate) html: Option<PathBuf>,
    pub(crate) junit: Option<PathBuf>,
    pub(crate) output: Option<PathBuf>,
    pub(crate) format: ReportFormat,
    pub(crate) data_dir: Option<PathBuf>,
}

/// The arguments as text, or an error naming the first that isn't UTF-8.
pub(crate) fn utf8(args: impl IntoIterator<Item = OsString>) -> Result<Vec<String>, String> {
    args.into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|arg| format!("argument '{}' is not valid UTF-8", arg.to_string_lossy()))
        })
        .collect()
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        Some("run") => parse_run(args).map(|options| Command::Run(Box::new(options))),
        Some("docs") => parse_docs(args).map(|options| Command::Docs(Box::new(options))),
        Some("-h" | "--help" | "help") => Ok(Command::Help),
        Some("-V" | "--version") => Ok(Command::Version),
        Some(other) => Err(format!("unknown command '{other}'")),
        None => Err("missing command".to_owned()),
    }
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            source: String::new(),
            request: None,
            env: None,
            vars: Vec::new(),
            timeout: Duration::from_secs(30),
            insecure: false,
            scripts: true,
            tests_only: false,
            tags: Vec::new(),
            exclude_tags: Vec::new(),
            bail: false,
            delay: Duration::ZERO,
            csv_file: None,
            json_file: None,
            iteration_count: 1,
            json: false,
            reporter_json: None,
            html: None,
            junit: None,
            output: None,
            format: ReportFormat::Json,
            data_dir: None,
        }
    }
}

/// A millisecond option's value, named in its error.
fn millis(flag: &str, value: &str) -> Result<Duration, String> {
    value
        .parse::<u64>()
        .map(Duration::from_millis)
        .map_err(|_| format!("{flag} takes milliseconds, not '{value}'"))
}

/// A comma-separated option's names, as Bruno reads `--envs a,b`.
fn names(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_docs(mut args: impl Iterator<Item = String>) -> Result<DocsOptions, String> {
    match args.next().as_deref() {
        Some("generate") => {}
        Some(other) => return Err(format!("unknown docs command '{other}'; use 'generate'")),
        None => return Err("missing docs command; use 'generate'".to_owned()),
    }
    let mut options = DocsOptions::default();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (arg, None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "-o" | "--output" => options.output = Some(PathBuf::from(value()?)),
            "--envs" => options.envs.extend(names(&value()?)),
            "--exclude-envs" => options.exclude_envs.extend(names(&value()?)),
            "--all-envs" => options.all_envs = true,
            "--tags" => options.tags.extend(names(&value()?)),
            "--exclude-tags" => options.exclude_tags.extend(names(&value()?)),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value()?)),
            flag if flag.starts_with('-') => return Err(format!("unknown option '{flag}'")),
            _ if options.source.is_none() => options.source = Some(flag),
            extra => return Err(format!("unexpected argument '{extra}'")),
        }
    }
    Ok(options)
}

fn parse_run(mut args: impl Iterator<Item = String>) -> Result<RunOptions, String> {
    let mut source = None;
    let mut format_given = false;
    let mut options = RunOptions::default();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (arg, None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--request" => options.request = Some(value()?),
            "--env" => options.env = Some(value()?),
            "--var" | "--env-var" => {
                let var = value()?;
                let (key, value) = var
                    .split_once('=')
                    .ok_or_else(|| format!("{flag} takes KEY=VALUE, not '{var}'"))?;
                options.vars.push((key.to_owned(), value.to_owned()));
            }
            "--timeout" => options.timeout = millis("--timeout", &value()?)?,
            "--delay" => options.delay = millis("--delay", &value()?)?,
            "--iteration-count" => {
                let count = value()?;
                let count: usize =
                    count
                        .parse()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| {
                            format!("--iteration-count takes a positive number, not '{count}'")
                        })?;
                options.iteration_count = count;
            }
            "--csv-file-path" => options.csv_file = Some(PathBuf::from(value()?)),
            "--json-file-path" => options.json_file = Some(PathBuf::from(value()?)),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value()?)),
            "--insecure" => options.insecure = true,
            "--no-scripts" => options.scripts = false,
            "--tests-only" => options.tests_only = true,
            "--tags" => options.tags.extend(names(&value()?)),
            "--exclude-tags" => options.exclude_tags.extend(names(&value()?)),
            "--bail" => options.bail = true,
            "--json" => options.json = true,
            "--reporter-json" => options.reporter_json = Some(PathBuf::from(value()?)),
            "--reporter-html" | "--html" => options.html = Some(PathBuf::from(value()?)),
            "--reporter-junit" | "--junit" => options.junit = Some(PathBuf::from(value()?)),
            "-o" | "--output" => options.output = Some(PathBuf::from(value()?)),
            "-f" | "--format" => {
                let format = value()?;
                options.format = match format.as_str() {
                    "json" => ReportFormat::Json,
                    "junit" => ReportFormat::Junit,
                    "html" => ReportFormat::Html,
                    _ => {
                        return Err(format!(
                            "format must be one of \"json\", \"junit\" or \"html\", not '{format}'"
                        ));
                    }
                };
                format_given = true;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option '{flag}'")),
            _ if source.is_none() => source = Some(flag),
            extra => return Err(format!("unexpected argument '{extra}'")),
        }
    }
    if options.csv_file.is_some() && options.json_file.is_some() {
        return Err("--csv-file-path and --json-file-path cannot be used together".to_owned());
    }
    if format_given && options.output.is_none() {
        return Err("--format needs --output to write the report to".to_owned());
    }
    options.source = source.ok_or("missing SOURCE")?;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<RunOptions, String> {
        let args = std::iter::once("run")
            .chain(args.iter().copied())
            .map(str::to_owned);
        match parse(args)? {
            Command::Run(options) => Ok(*options),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_option_is_read_in_either_spelling() {
        let options = run(&[
            "api.json",
            "--env",
            "Staging",
            "--var=host=x.io",
            "--env-var",
            "token=a=b",
            "--timeout=1500",
            "--request",
            "List",
            "--insecure",
            "--no-scripts",
            "--tests-only",
            "--bail",
            "--delay=25",
            "--csv-file-path",
            "data.csv",
            "--iteration-count",
            "3",
            "--json",
            "--reporter-json",
            "report.json",
            "--html",
            "report.html",
            "--junit=report.xml",
            "-o",
            "out.xml",
            "-f",
            "junit",
            "--data-dir",
            "/tmp/rm",
        ])
        .unwrap();
        assert_eq!(options.source, "api.json");
        assert_eq!(options.env.as_deref(), Some("Staging"));
        assert_eq!(
            options.vars,
            [
                ("host".into(), "x.io".into()),
                ("token".into(), "a=b".into())
            ]
        );
        assert_eq!(options.timeout, Duration::from_millis(1500));
        assert_eq!(options.request.as_deref(), Some("List"));
        assert!(options.insecure && options.json && !options.scripts);
        assert!(options.tests_only && options.bail);
        assert_eq!(options.delay, Duration::from_millis(25));
        assert_eq!(options.csv_file, Some(PathBuf::from("data.csv")));
        assert_eq!(options.iteration_count, 3);
        assert_eq!(options.reporter_json, Some(PathBuf::from("report.json")));
        assert_eq!(options.html, Some(PathBuf::from("report.html")));
        assert_eq!(options.junit, Some(PathBuf::from("report.xml")));
        assert_eq!(options.output, Some(PathBuf::from("out.xml")));
        assert_eq!(options.format, ReportFormat::Junit);
        assert_eq!(options.data_dir, Some(PathBuf::from("/tmp/rm")));
    }

    #[test]
    fn bruno_reporter_spellings_are_read() {
        let options = run(&[
            "col",
            "--json-file-path=data.json",
            "--reporter-html",
            "r.html",
            "--reporter-junit=r.xml",
            "--output=r.json",
        ])
        .unwrap();
        assert_eq!(options.json_file, Some(PathBuf::from("data.json")));
        assert_eq!(options.html, Some(PathBuf::from("r.html")));
        assert_eq!(options.junit, Some(PathBuf::from("r.xml")));
        assert_eq!(options.output, Some(PathBuf::from("r.json")));
        assert_eq!(options.format, ReportFormat::Json);
        assert_eq!(options.iteration_count, 1);
    }

    #[test]
    fn tag_filters_parse_for_run_and_docs() {
        let options = run(&[
            "col",
            "--tags",
            "smoke,regression",
            "--tags=folder-tag",
            "--exclude-tags",
            "slow",
        ])
        .unwrap();
        assert_eq!(options.tags, ["smoke", "regression", "folder-tag"]);
        assert_eq!(options.exclude_tags, ["slow"]);
        let args = [
            "docs",
            "generate",
            "col",
            "--tags=smoke",
            "--exclude-tags",
            "slow",
        ]
        .into_iter()
        .map(str::to_owned);
        match parse(args).unwrap() {
            Command::Docs(options) => {
                assert_eq!(options.tags, ["smoke"]);
                assert_eq!(options.exclude_tags, ["slow"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(run(&[]).unwrap_err(), "missing SOURCE");
        assert_eq!(run(&["a", "b"]).unwrap_err(), "unexpected argument 'b'");
        assert_eq!(
            run(&["a", "--nope"]).unwrap_err(),
            "unknown option '--nope'"
        );
        assert_eq!(run(&["a", "--env"]).unwrap_err(), "--env needs a value");
        assert_eq!(run(&["a", "--html"]).unwrap_err(), "--html needs a value");
        assert_eq!(run(&["a", "--junit"]).unwrap_err(), "--junit needs a value");
        assert_eq!(
            run(&["a", "--reporter-junit"]).unwrap_err(),
            "--reporter-junit needs a value"
        );
        assert_eq!(
            run(&["a", "--var", "x"]).unwrap_err(),
            "--var takes KEY=VALUE, not 'x'"
        );
        assert_eq!(
            run(&["a", "--timeout", "soon"]).unwrap_err(),
            "--timeout takes milliseconds, not 'soon'"
        );
        assert_eq!(
            run(&[
                "a",
                "--csv-file-path",
                "d.csv",
                "--json-file-path",
                "d.json"
            ])
            .unwrap_err(),
            "--csv-file-path and --json-file-path cannot be used together"
        );
        assert_eq!(
            run(&["a", "--iteration-count", "0"]).unwrap_err(),
            "--iteration-count takes a positive number, not '0'"
        );
        assert_eq!(
            run(&["a", "-o", "x.out", "-f", "yaml"]).unwrap_err(),
            "format must be one of \"json\", \"junit\" or \"html\", not 'yaml'"
        );
        assert_eq!(
            run(&["a", "--format", "html"]).unwrap_err(),
            "--format needs --output to write the report to"
        );
        assert_eq!(parse(Vec::new()).unwrap_err(), "missing command");
    }

    #[test]
    fn docs_generate_reads_brunos_spellings() {
        let docs = |args: &[&str]| -> Result<DocsOptions, String> {
            match parse(args.iter().map(|a| (*a).to_owned())) {
                Ok(Command::Docs(options)) => Ok(*options),
                other => panic!("{other:?}"),
            }
        };
        // Bare, as in a collection folder: source and output default.
        assert_eq!(docs(&["docs", "generate"]).unwrap(), DocsOptions::default());
        let options = docs(&[
            "docs",
            "generate",
            "collection",
            "-o",
            "docs/api.html",
            "--envs",
            "staging,prod",
            "--exclude-envs=prod",
            "--all-envs",
            "--data-dir",
            "/tmp/rm",
        ])
        .unwrap();
        assert_eq!(options.source.as_deref(), Some("collection"));
        assert_eq!(options.output, Some(PathBuf::from("docs/api.html")));
        assert_eq!(options.envs, ["staging", "prod"]);
        assert_eq!(options.exclude_envs, ["prod"]);
        assert!(options.all_envs);
        assert_eq!(options.data_dir, Some(PathBuf::from("/tmp/rm")));
        assert_eq!(
            parse(["docs".to_owned()]).unwrap_err(),
            "missing docs command; use 'generate'"
        );
        assert_eq!(
            parse(["docs".to_owned(), "build".to_owned()]).unwrap_err(),
            "unknown docs command 'build'; use 'generate'"
        );
        assert_eq!(parse(["--help".to_owned()]).unwrap(), Command::Help);
    }
}
