use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const USAGE: &str = "\
Usage: nyawit-cli run <SOURCE> [OPTIONS]
       nyawit-cli request [METHOD] <URL> [OPTIONS]
       nyawit-cli import <SOURCE> --to <FOLDER> [--force]
       nyawit-cli export <SOURCE> [--format <FORMAT>] [-o <PATH>]
       nyawit-cli codegen <SOURCE> --lang <LANG> [--request <NAME>]
       nyawit-cli validate <SOURCE> [--json] [--strict]
       nyawit-cli docs generate [SOURCE] [OPTIONS]
       nyawit-cli scenario run <COLLECTION> <SCENARIO> [OPTIONS]
       nyawit-cli scenario list|validate|history <COLLECTION> [SCENARIO]
       nyawit-cli git <ACTION> [PATH] [OPTIONS]
       nyawit-cli mcp [--headless] [--when-closed launch|headless|error] [--bridge 127.0.0.1:PORT]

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
  --parallel <N>     Send up to N requests at once [default: 1]. Script
                     variables do not carry between parallel requests,
                     and --delay does not combine with it
  --delay <MS>       Wait this long between requests
  --contract <PATH>  Check every exchange against this OpenAPI/Swagger
                     document (JSON or YAML); a violation fails the request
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
  --extensions-dir <DIR>  Override where installed extensions live
  --safe-mode        Disable third-party WASM extensions for this run
  -h, --help         Print this help
  -V, --version      Print the version

Ad-hoc request (no collection): METHOD defaults to GET, or POST
when --data/--form is given. Options: -H 'Name: value' (repeatable),
--query K=V, -d/--data <BODY>, --body-type none|json|text|form|graphql,
--form K=V (repeatable), --bearer <TOKEN>, --basic <USER:PASSWORD>,
--curl '<curl or httpie command>', --var K=V ({{variables}} in the
URL, headers and body), --timeout, --insecure, --json (status,
headers and body as JSON), -o <PATH> (body to a file), --fail (exit
1 when the status is 400 or more; a transport error always exits 1).

Import reads any supported collection file or folder (Postman,
OpenAPI/Swagger, Insomnia, HAR, Bruno/OpenCollection, Nyawit native)
and writes it as a Bruno/OpenCollection folder under --to, one
subfolder per collection when the source holds several. It refuses
to write into a non-empty folder without --force, and never writes
secrets. Export writes one collection (several: a JSON/YAML list for
native, otherwise the first with a warning) as --format native
(default), postman, openapi, openapi-yaml, bruno or har, to stdout
or -o; secrets are stripped unless --include-secrets. Codegen prints
one request (--request names it; a one-request collection needs
none, --curl '<command>' works without a collection) as --lang rust,
kotlin, csharp, swift, node, python, javascript, go or curl, with
{{variables}} expanded from --env/--var. Validate parses the source
and reports empty URLs, duplicate names in a folder, invalid JSON
bodies and unresolved {{variables}}; unresolved variables are
warnings unless --strict, errors exit 1.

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

Scenario tester (Nyawit API only, not Bruno): a scenario is a YAML file
under scenarios/ in a collection, bound to that collection's requests.
The same scenario runs in two modes: --mode flow (Flow Simulation: few
users, prove register -> login -> booking -> checkout end to end) and
--mode load (Performance/Load: many isolated virtual users, ramp-up or
--preset fixed|ramp-up|spike|peak, thresholds decide pass/fail).
Options: --env <NAME>, --var K=V, --users N, --iterations N,
--duration 60s, --ramp-up 30s, --think-time 500ms, --executor
per-vu-iterations|constant-vus|ramping-vus|shared-iterations,
--timeout MS, --insecure, --no-scripts, --json, --reporter-json/
--reporter-html/--reporter-junit <PATH>, --yes (confirm a load run
against a non-local target). Exit 0 passed, 1 failed or a threshold
broke, 2 the scenario is invalid. scenario list/validate/history read
the collection's scenarios and local run history; scenario
migrate-chain <COLLECTION> --chain <FILE.json> --name <NAME> turns an
exported local request chain into a scenario file.

MCP server, for AI agents: `nyawit-cli mcp` serves the collections
the user checked in the app's MCP menu over stdio (Model Context
Protocol). Like PhotoCraft, it reads agent-connection.json before
every tool call: while the Nyawit API window is open and agents are
allowed, tools work in that window and changes appear live;
otherwise it serves headless. --headless always serves without a
window; --when-closed overrides the menu's choice for a closed
app; --bridge points at a running app's server explicitly. The
app itself also serves MCP over HTTP on loopback (address and
token in its MCP menu). Agents have no other door: run/docs/git
above are for humans.

Git actions, on a workspace or collection folder that is a git
repository; PATH is that folder and defaults to the current folder:
  git status [PATH] [--json]     Branch, ahead/behind, changed files
  git diff [PATH] [-- <file>]    Uncommitted changes, or one file's
  git stage [PATH] <file...>     Stage files; unstage and discard work
                                 the same way, discard also needs --yes
  git commit [PATH] -m <MSG> [--all]
                                 Commit the staged files, or everything
                                 with --all; the identity is git's own
                                 user.name/user.email for the folder
  git log [PATH] [-n N] [--json] Recent commits [default: 20]
  git branch [PATH] [<name>]     List branches (* is current), or
                                 create <name>
  git switch [PATH] <name>       Switch branch; refuses while dirty
  git fetch|pull|push [PATH]     Talk to the origin remote
  git init [PATH]                Make the folder a git repository
  --path <PATH>                  The folder, said outright

For stage, unstage, discard and branch, a first argument that is an
existing folder is read as PATH, so `git stage a.yml b.yml` stages in
the current folder and `git stage ../api a.yml` stages in ../api; use
--path when a file or branch name could be mistaken for a folder.

A data file's row variables are available as {{variables}} and through
get_var for that iteration, over --env and --var. Variables that scripts
set carry over to the requests after them, across iterations too. A request
fails when no response came back, its status is 400 or more, or a test or
assertion failed. Exit status: 0 when no request failed (and for a git
action that worked), 1 when a request failed, 2 when nothing could be
run or a git action failed.";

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
    Request(Box<AdHocOptions>),
    Transfer(Box<TransferOptions>),
    Docs(Box<DocsOptions>),
    Scenario(Box<ScenarioOptions>),
    Git(Box<GitOptions>),
    Mcp(McpOptions),
    /// Help for one subcommand, or the whole usage for `None`.
    Help(Option<&'static str>),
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

/// One `scenario` action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScenarioAction {
    Run,
    List,
    Validate,
    History,
    MigrateChain,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ScenarioOptions {
    pub(crate) action: ScenarioAction,
    pub(crate) collection: String,
    pub(crate) scenario: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) env: Option<String>,
    pub(crate) vars: Vec<(String, String)>,
    pub(crate) users: Option<u32>,
    pub(crate) iterations: Option<u32>,
    pub(crate) duration: Option<String>,
    pub(crate) ramp_up: Option<String>,
    pub(crate) preset: Option<String>,
    pub(crate) think_time: Option<String>,
    pub(crate) executor: Option<String>,
    pub(crate) timeout: Duration,
    pub(crate) insecure: bool,
    pub(crate) scripts: bool,
    pub(crate) json: bool,
    pub(crate) reporter_json: Option<PathBuf>,
    pub(crate) html: Option<PathBuf>,
    pub(crate) junit: Option<PathBuf>,
    pub(crate) yes: bool,
    pub(crate) chain_file: Option<PathBuf>,
    pub(crate) name: Option<String>,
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
    pub(crate) parallel: usize,
    pub(crate) delay: Duration,
    pub(crate) contract_file: Option<PathBuf>,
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
    pub(crate) extensions_dir: Option<PathBuf>,
    pub(crate) safe_mode: bool,
}

/// One `git` action on a workspace or collection folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitVerb {
    Status,
    Diff,
    Stage,
    Unstage,
    Discard,
    Commit,
    Log,
    Branch,
    Switch,
    Fetch,
    Pull,
    Push,
    Init,
}

impl GitVerb {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "status" => Self::Status,
            "diff" => Self::Diff,
            "stage" => Self::Stage,
            "unstage" => Self::Unstage,
            "discard" => Self::Discard,
            "commit" => Self::Commit,
            "log" => Self::Log,
            "branch" => Self::Branch,
            "switch" => Self::Switch,
            "fetch" => Self::Fetch,
            "pull" => Self::Pull,
            "push" => Self::Push,
            "init" => Self::Init,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Diff => "diff",
            Self::Stage => "stage",
            Self::Unstage => "unstage",
            Self::Discard => "discard",
            Self::Commit => "commit",
            Self::Log => "log",
            Self::Branch => "branch",
            Self::Switch => "switch",
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
            Self::Init => "init",
        }
    }
}

/// How many commits `git log` shows without `-n`.
const DEFAULT_LOG_LIMIT: usize = 20;

/// A parsed `git` action. The positionals stay unresolved here: which of
/// them is PATH and which are files or a branch name can depend on what
/// exists on disk, and [`GitOptions::target`] settles that.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GitOptions {
    pub(crate) verb: GitVerb,
    /// `--path`, said outright; wins over any positional PATH.
    pub(crate) path: Option<PathBuf>,
    /// Positional arguments before `--`, in order.
    pub(crate) args: Vec<String>,
    /// Positional arguments after `--`: the diff's file, or files to
    /// stage, unstage or discard whose names start with `-`.
    pub(crate) separated: Vec<String>,
    pub(crate) json: bool,
    pub(crate) yes: bool,
    pub(crate) all: bool,
    pub(crate) message: Option<String>,
    pub(crate) limit: usize,
}

impl GitOptions {
    fn new(verb: GitVerb) -> Self {
        Self {
            verb,
            path: None,
            args: Vec::new(),
            separated: Vec::new(),
            json: false,
            yes: false,
            all: false,
            message: None,
            limit: DEFAULT_LOG_LIMIT,
        }
    }
}

/// Where a `git` action works and what it names there: files for
/// stage/unstage/discard, at most one file for diff, a branch name for
/// branch (none lists) and switch, nothing for the rest.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GitTarget {
    pub(crate) path: PathBuf,
    pub(crate) names: Vec<String>,
}

impl GitOptions {
    /// Splits the positionals into PATH and names. PATH defaults to the
    /// current folder. For stage/unstage/discard a first positional that
    /// is an existing folder is PATH when more files follow (or follow
    /// `--`); a lone positional is always a file, so staging a folder of
    /// the collection works. For branch a lone existing folder is PATH
    /// to list; any other lone name is a branch to create here. `is_dir`
    /// is asked rather than the disk directly so this stays testable.
    pub(crate) fn target(&self, is_dir: impl Fn(&Path) -> bool) -> Result<GitTarget, String> {
        let here = || PathBuf::from(".");
        let target = |path: PathBuf, names: Vec<String>| GitTarget { path, names };
        Ok(match self.verb {
            GitVerb::Diff => target(
                self.path
                    .clone()
                    .or_else(|| self.args.first().map(PathBuf::from))
                    .unwrap_or_else(here),
                self.separated.clone(),
            ),
            GitVerb::Stage | GitVerb::Unstage | GitVerb::Discard => {
                if let Some(path) = &self.path {
                    let mut names = self.args.clone();
                    names.extend(self.separated.iter().cloned());
                    target(path.clone(), names)
                } else if !self.separated.is_empty() {
                    match self.args.first() {
                        Some(first) if is_dir(Path::new(first)) => {
                            if let Some(extra) = self.args.get(1) {
                                return Err(format!("unexpected argument '{extra}'"));
                            }
                            target(PathBuf::from(first), self.separated.clone())
                        }
                        _ => {
                            let mut names = self.args.clone();
                            names.extend(self.separated.iter().cloned());
                            target(here(), names)
                        }
                    }
                } else if self.args.len() >= 2 && is_dir(Path::new(&self.args[0])) {
                    target(PathBuf::from(&self.args[0]), self.args[1..].to_vec())
                } else {
                    target(here(), self.args.clone())
                }
            }
            GitVerb::Branch => {
                if let Some(path) = &self.path {
                    target(path.clone(), self.args.clone())
                } else if self.args.len() == 2 {
                    target(PathBuf::from(&self.args[0]), vec![self.args[1].clone()])
                } else if self.args.len() == 1 && is_dir(Path::new(&self.args[0])) {
                    target(PathBuf::from(&self.args[0]), Vec::new())
                } else {
                    target(here(), self.args.clone())
                }
            }
            GitVerb::Switch => {
                if let Some(path) = &self.path {
                    target(path.clone(), self.args.clone())
                } else if self.args.len() == 2 {
                    target(PathBuf::from(&self.args[0]), vec![self.args[1].clone()])
                } else {
                    target(here(), self.args.clone())
                }
            }
            _ => target(
                self.path
                    .clone()
                    .or_else(|| self.args.first().map(PathBuf::from))
                    .unwrap_or_else(here),
                Vec::new(),
            ),
        })
    }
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

/// The subcommands that carry their own help text.
const TOPICS: [&str; 10] = [
    "run", "request", "import", "export", "codegen", "validate", "docs", "git", "mcp", "scenario",
];

/// Help for one subcommand (`None` is the whole usage). Every topic
/// names its usage line and options, so `nyawit-cli mcp --help`
/// answers without the full manual.
pub(crate) fn help_for(topic: Option<&str>) -> &'static str {
    match topic {
        Some("run") => {
            "Usage: nyawit-cli run <SOURCE> [OPTIONS]\n\nSends every request in a collection, in the order the app lists them,\nand prints one line per request. SOURCE is a collection file, a Bruno\ncollection or workspace folder, or a saved collection's name or id.\n\nOptions:\n  --request <NAME>   Send only requests with this name or id\n  --env <NAME>       Expand {{variables}} from this environment\n  --var <KEY=VALUE>  Set a variable, over --env; repeatable\n  --timeout <MS>     Timeout per request [default: 30000]\n  --insecure         Accept invalid TLS certificates\n  --no-scripts       Don't run pre-request and test scripts\n  --tests-only       Only requests with a test script or assertion\n  --tags <A,B>       Only requests with any of these tags\n  --exclude-tags <A,B>  Leave out requests with any of these tags\n  --bail             Stop after the first failed request\n  --parallel <N>     Send up to N requests at once [default: 1]\n  --delay <MS>       Wait this long between requests\n  --contract <PATH>  Check exchanges against an OpenAPI document\n  --csv-file-path <PATH> / --json-file-path <PATH>\n                     Run once per data row / array object\n  --iteration-count <N>  Run the collection N times [default: 1]\n  --json             Print the results as JSON\n  --reporter-json/--reporter-html/--reporter-junit <PATH>\n                     Write that report to a file\n  -o, --output <PATH>  Write the report here, in --format's format\n  -f, --format <FORMAT>  json (default), junit or html\n  --data-dir <DIR>   Where the app keeps its data\n  --extensions-dir <DIR>  Where installed extensions live\n  --safe-mode        Disable third-party WASM extensions\n  -h, --help         Print this help"
        }
        Some("request") => {
            "Usage: nyawit-cli request [METHOD] <URL> [OPTIONS]\n\nSends one ad-hoc request. METHOD defaults to GET, or POST when\n--data/--form is given.\n\nOptions:\n  -H 'Name: value'   A header; repeatable\n  --query <K=V>      A query parameter; repeatable\n  -d, --data <BODY>  The request body\n  --body-type <TYPE> none, json, text, form or graphql\n  --form <K=V>       A form field; repeatable\n  --bearer <TOKEN>   Authorization: Bearer <TOKEN>\n  --basic <USER:PASSWORD>  HTTP basic auth\n  --curl '<command>' Import a curl or httpie command instead\n  --var <K=V>        {{variables}} in the URL, headers and body\n  --timeout <MS>     Timeout in milliseconds\n  --insecure         Accept invalid TLS certificates\n  --json             Status, headers and body as JSON\n  -o <PATH>          Write the body to a file\n  --fail             Exit 1 when the status is 400 or more\n  -h, --help         Print this help"
        }
        Some("import") => {
            "Usage: nyawit-cli import <SOURCE> --to <FOLDER> [--force]\n\nReads any supported collection file or folder (Postman, OpenAPI,\nInsomnia, HAR, Bruno/OpenCollection, Nyawit native) and writes it as\na Bruno/OpenCollection folder under --to, one subfolder per\ncollection. Refuses a non-empty folder without --force and never\nwrites secrets.\n\nOptions:\n  --to <FOLDER>      Where to write the folder(s) (required)\n  --force            Write into a non-empty folder\n  -h, --help         Print this help"
        }
        Some("export") => {
            "Usage: nyawit-cli export <SOURCE> [--format <FORMAT>] [-o <PATH>]\n\nWrites one collection as --format native (default), postman,\nopenapi, openapi-yaml, bruno or har, to stdout or -o. Secrets are\nstripped unless --include-secrets.\n\nOptions:\n  --format <FORMAT>  The export format\n  -o, --output <PATH>  Write here instead of stdout\n  --include-secrets  Keep secret values in the export\n  -h, --help         Print this help"
        }
        Some("codegen") => {
            "Usage: nyawit-cli codegen <SOURCE> --lang <LANG> [--request <NAME>]\n\nPrints one request as code: --lang rust, kotlin, csharp, swift,\nnode, python, javascript, go or curl. --request names the request\n(a one-request collection needs none); --curl '<command>' works\nwithout a collection. {{variables}} expand from --env/--var.\n\nOptions:\n  --lang <LANG>      The language to generate (required)\n  --request <NAME>   Which request to generate\n  --env <NAME>       Environment for {{variables}}\n  --var <KEY=VALUE>  Set a variable; repeatable\n  -h, --help         Print this help"
        }
        Some("validate") => {
            "Usage: nyawit-cli validate <SOURCE> [--json] [--strict]\n\nParses the source and reports empty URLs, duplicate names in a\nfolder, invalid JSON bodies and unresolved {{variables}}.\nUnresolved variables are warnings unless --strict; errors exit 1.\n\nOptions:\n  --json             Print the findings as JSON\n  --strict           Unresolved variables are errors too\n  -h, --help         Print this help"
        }
        Some("docs") => {
            "Usage: nyawit-cli docs generate [SOURCE] [OPTIONS]\n\nWrites one standalone HTML documentation page (no CDN, no scripts,\ncredential values masked). SOURCE defaults to the current folder.\nEnvironments ride along only when asked for.\n\nOptions:\n  -o, --output <PATH>  Where to write [default:\n                       <collection>-documentation.html]\n  --envs <A,B>         Environments to include\n  --all-envs           Include every environment\n  --exclude-envs <A,B> Environments to leave out\n  --tags <A,B>         Only document requests with these tags\n  --exclude-tags <A,B> Leave out requests with these tags\n  --data-dir <DIR>     Where the app keeps its data\n  -h, --help           Print this help"
        }
        Some("git") => {
            "Usage: nyawit-cli git <ACTION> [PATH] [OPTIONS]\n\nGit actions on a workspace or collection folder that is a git\nrepository; PATH defaults to the current folder.\n\nActions:\n  git status [PATH] [--json]     Branch, ahead/behind, changed files\n  git diff [PATH] [-- <file>]    Uncommitted changes, or one file's\n  git stage [PATH] <file...>     Stage files (unstage/discard likewise;\n                                 discard also needs --yes)\n  git commit [PATH] -m <MSG> [--all]  Commit staged, or everything\n  git log [PATH] [-n N] [--json] Recent commits [default: 20]\n  git branch [PATH] [<name>]     List branches, or create <name>\n  git switch [PATH] <name>       Switch branch; refuses while dirty\n  git fetch|pull|push [PATH]     Talk to the origin remote\n  git init [PATH]                Make the folder a git repository\n  --path <PATH>                  The folder, said outright\n  -h, --help                     Print this help"
        }
        Some("scenario") => {
            "Usage: nyawit-cli scenario run <COLLECTION> <SCENARIO> [OPTIONS]\n       nyawit-cli scenario list|validate|history <COLLECTION> [SCENARIO]\n       nyawit-cli scenario migrate-chain <COLLECTION> --chain <FILE> --name <NAME>\n\nA scenario is scenarios/<name>.yml inside a collection, bound to that\ncollection's requests (Nyawit API only). Two modes: --mode flow (Flow\nSimulation, prove the flow) and --mode load (Performance/Load, many\nisolated virtual users, thresholds decide).\n\nOptions:\n  --mode flow|load   Which question the run answers\n  --env <NAME>       Environment for {{variables}}\n  --var <K=V>        Set a variable; repeatable\n  --users <N>        Virtual users\n  --iterations <N>   Iterations per user\n  --duration <60s>   Load duration\n  --ramp-up <30s>    Users join over this long\n  --preset <NAME>    fixed, ramp-up, spike or peak (load)\n  --think-time <500ms>  Pause between steps\n  --executor <NAME>  per-vu-iterations, constant-vus, ramping-vus,\n                     shared-iterations\n  --timeout <MS>     Timeout per request\n  --insecure         Accept invalid TLS certificates\n  --no-scripts       Don't run scripts\n  --json             Print the report as JSON\n  --reporter-json/--reporter-html/--reporter-junit <PATH>\n  --yes              Confirm a load run at a non-local target\n  -h, --help         Print this help\n\nExit: 0 passed, 1 failed/threshold broke, 2 scenario invalid."
        }
        Some("mcp") => {
            "Usage: nyawit-cli mcp [--headless] [--when-closed launch|headless|error]\n                      [--bridge 127.0.0.1:PORT]\n\nServes the collections checked in the app's MCP menu to AI agents\nover stdio (Model Context Protocol). While the Nyawit API window is\nopen and agents are allowed, tools work in that window and changes\nappear live; otherwise it serves headless.\n\nOptions:\n  --headless         Always serve without a window\n  --when-closed <MODE>  launch, headless or error while the app is\n                     closed, overriding the menu's choice\n  --bridge <127.0.0.1:PORT>  A running app's server, said outright\n  -h, --help         Print this help"
        }
        _ => USAGE,
    }
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let args: Vec<String> = args.into_iter().collect();
    // `help <topic>` and `<topic> --help|-h|help` print that topic's
    // help and exit 0, wherever the flag sits before a `--` separator
    // (after it, `--help` is a file name, as in `git diff -- --help`).
    let topic = args
        .first()
        .and_then(|a| TOPICS.iter().find(|topic| a == *topic).copied());
    if let Some(topic) = topic {
        let asked = args.get(1).is_some_and(|a| a == "help")
            || args[1..]
                .iter()
                .take_while(|arg| arg.as_str() != "--")
                .any(|arg| matches!(arg.as_str(), "-h" | "--help"));
        if asked {
            return Ok(Command::Help(Some(topic)));
        }
    }
    if args.first().is_some_and(|a| a == "help")
        && let Some(topic) = args
            .get(1)
            .and_then(|a| TOPICS.iter().find(|topic| a == *topic).copied())
    {
        return Ok(Command::Help(Some(topic)));
    }
    let mut args = args.into_iter();
    match args.next().as_deref() {
        Some("run") => parse_run(args).map(|options| Command::Run(Box::new(options))),
        Some("request") => parse_request(args).map(|options| Command::Request(Box::new(options))),
        Some("import") => parse_transfer(TransferKind::Import, args)
            .map(|options| Command::Transfer(Box::new(options))),
        Some("export") => parse_transfer(TransferKind::Export, args)
            .map(|options| Command::Transfer(Box::new(options))),
        Some("codegen") => parse_transfer(TransferKind::Codegen, args)
            .map(|options| Command::Transfer(Box::new(options))),
        Some("validate") => parse_transfer(TransferKind::Validate, args)
            .map(|options| Command::Transfer(Box::new(options))),
        Some("docs") => parse_docs(args).map(|options| Command::Docs(Box::new(options))),
        Some("git") => parse_git(args).map(|options| Command::Git(Box::new(options))),
        Some("mcp") => parse_mcp(args).map(Command::Mcp),
        Some("scenario") => {
            parse_scenario(args).map(|options| Command::Scenario(Box::new(options)))
        }
        Some("-h" | "--help" | "help") => Ok(Command::Help(None)),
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
            parallel: 1,
            delay: Duration::ZERO,
            contract_file: None,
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
            extensions_dir: None,
            safe_mode: false,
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

fn parse_git(mut args: impl Iterator<Item = String>) -> Result<GitOptions, String> {
    let verb = match args.next() {
        Some(name) => {
            GitVerb::parse(&name).ok_or_else(|| format!("unknown git action '{name}'"))?
        }
        None => {
            return Err(
                "missing git action; use status, diff, stage, unstage, discard, \
                 commit, log, branch, switch, fetch, pull, push or init"
                    .to_owned(),
            );
        }
    };
    let mut options = GitOptions::new(verb);
    while let Some(arg) = args.next() {
        if arg == "--" {
            options.separated.extend(args.by_ref());
            break;
        }
        // `-mMSG` and `-n5`, as git spells them, beside `-m MSG`.
        let (flag, inline) = if let Some(value) = arg
            .strip_prefix("-m")
            .filter(|value| !value.is_empty() && !arg.starts_with("--"))
        {
            (
                "-m".to_owned(),
                Some(value.trim_start_matches('=').to_owned()),
            )
        } else if let Some(value) = arg
            .strip_prefix("-n")
            .filter(|value| !value.is_empty() && !arg.starts_with("--"))
        {
            (
                "-n".to_owned(),
                Some(value.trim_start_matches('=').to_owned()),
            )
        } else {
            match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => {
                    (flag.to_owned(), Some(value.to_owned()))
                }
                _ => (arg, None),
            }
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match (verb, flag.as_str()) {
            (_, "--path") => options.path = Some(PathBuf::from(value()?)),
            (GitVerb::Status | GitVerb::Log, "--json") => options.json = true,
            (GitVerb::Discard, "--yes") => options.yes = true,
            (GitVerb::Commit, "--all" | "-a") => options.all = true,
            (GitVerb::Commit, "-m" | "--message") => options.message = Some(value()?),
            (GitVerb::Log, "-n" | "--limit") => {
                let count = value()?;
                options.limit = count
                    .parse()
                    .ok()
                    .filter(|count| *count > 0)
                    .ok_or_else(|| format!("-n takes a positive number, not '{count}'"))?;
            }
            (_, flag) if flag.starts_with('-') && flag != "-" => {
                return Err(format!("unknown option '{flag}' for git {}", verb.name()));
            }
            _ => options.args.push(flag),
        }
    }
    check_git(&options)?;
    Ok(options)
}

/// The positionals and required options each action takes, before
/// [`GitOptions::target`] decides which positional is PATH.
fn check_git(options: &GitOptions) -> Result<(), String> {
    let verb = options.verb;
    let unexpected = |arg: &String| format!("unexpected argument '{arg}'");
    match verb {
        GitVerb::Status
        | GitVerb::Log
        | GitVerb::Commit
        | GitVerb::Fetch
        | GitVerb::Pull
        | GitVerb::Push
        | GitVerb::Init => {
            if let Some(extra) = options.separated.first() {
                return Err(unexpected(extra));
            }
            if let Some(extra) = options.args.get(1) {
                return Err(unexpected(extra));
            }
            if options.path.is_some()
                && let Some(positional) = options.args.first()
            {
                return Err(format!("PATH given twice: --path and '{positional}'"));
            }
        }
        GitVerb::Diff => {
            if let Some(extra) = options.separated.get(1) {
                return Err(format!(
                    "git diff takes one file after --, not '{extra}' too"
                ));
            }
            if let Some(extra) = options.args.get(1) {
                return Err(format!(
                    "unexpected argument '{extra}'; name the file after --"
                ));
            }
            if options.path.is_some()
                && let Some(positional) = options.args.first()
            {
                return Err(format!("PATH given twice: --path and '{positional}'"));
            }
        }
        GitVerb::Stage | GitVerb::Unstage | GitVerb::Discard => {
            if options.args.is_empty() && options.separated.is_empty() {
                return Err(format!("git {} needs at least one file", verb.name()));
            }
            if verb == GitVerb::Discard && !options.yes {
                return Err("git discard throws changes away; add --yes to confirm".to_owned());
            }
        }
        GitVerb::Branch => {
            if let Some(extra) = options.separated.first() {
                return Err(unexpected(extra));
            }
            let most = if options.path.is_some() { 1 } else { 2 };
            if let Some(extra) = options.args.get(most) {
                return Err(unexpected(extra));
            }
        }
        GitVerb::Switch => {
            if let Some(extra) = options.separated.first() {
                return Err(unexpected(extra));
            }
            if options.args.is_empty() {
                return Err("git switch needs a branch name".to_owned());
            }
            let most = if options.path.is_some() { 1 } else { 2 };
            if let Some(extra) = options.args.get(most) {
                return Err(unexpected(extra));
            }
        }
    }
    if verb == GitVerb::Commit {
        match &options.message {
            None => return Err("git commit needs -m <message>".to_owned()),
            Some(message) if message.trim().is_empty() => {
                return Err("git commit message must not be empty".to_owned());
            }
            Some(_) => {}
        }
    }
    Ok(())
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
            "--contract" => options.contract_file = Some(PathBuf::from(value()?)),
            "--csv-file-path" => options.csv_file = Some(PathBuf::from(value()?)),
            "--json-file-path" => options.json_file = Some(PathBuf::from(value()?)),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value()?)),
            "--extensions-dir" => options.extensions_dir = Some(PathBuf::from(value()?)),
            "--safe-mode" => options.safe_mode = true,
            "--insecure" => options.insecure = true,
            "--no-scripts" => options.scripts = false,
            "--tests-only" => options.tests_only = true,
            "--tags" => options.tags.extend(names(&value()?)),
            "--exclude-tags" => options.exclude_tags.extend(names(&value()?)),
            "--bail" => options.bail = true,
            "--parallel" => {
                let count = value()?;
                options.parallel = count
                    .parse()
                    .ok()
                    .filter(|count: &usize| (1..=64).contains(count))
                    .ok_or_else(|| {
                        format!("--parallel takes a number from 1 to 64, not '{count}'")
                    })?;
            }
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
    if options.parallel > 1 && !options.delay.is_zero() {
        return Err("--parallel and --delay cannot be used together".to_owned());
    }
    if format_given && options.output.is_none() {
        return Err("--format needs --output to write the report to".to_owned());
    }
    options.source = source.ok_or("missing SOURCE")?;
    Ok(options)
}

/// `request`: one ad-hoc request, no collection needed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AdHocOptions {
    pub(crate) method: Option<String>,
    pub(crate) url: Option<String>,
    /// A whole curl/HTTPie command to send instead of METHOD/URL.
    pub(crate) curl: Option<String>,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) body: Option<String>,
    /// none, json, text, form or graphql; inferred from --data when
    /// unset (JSON-looking data is json, anything else text).
    pub(crate) body_type: Option<String>,
    pub(crate) form: Vec<(String, String)>,
    pub(crate) bearer: Option<String>,
    pub(crate) basic: Option<String>,
    pub(crate) vars: Vec<(String, String)>,
    pub(crate) timeout: Duration,
    pub(crate) insecure: bool,
    pub(crate) json: bool,
    pub(crate) output: Option<PathBuf>,
    pub(crate) fail: bool,
}

impl Default for AdHocOptions {
    fn default() -> Self {
        Self {
            method: None,
            url: None,
            curl: None,
            headers: Vec::new(),
            query: Vec::new(),
            body: None,
            body_type: None,
            form: Vec::new(),
            bearer: None,
            basic: None,
            vars: Vec::new(),
            timeout: Duration::from_secs(30),
            insecure: false,
            json: false,
            output: None,
            fail: false,
        }
    }
}

/// Which of the collection tools a [`TransferOptions`] belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferKind {
    Import,
    Export,
    Codegen,
    Validate,
}

impl TransferKind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Export => "export",
            Self::Codegen => "codegen",
            Self::Validate => "validate",
        }
    }
}

/// `import`, `export`, `codegen` and `validate` share one shape:
/// a SOURCE (file, folder, saved collection name, or `--curl` for
/// codegen), the format/language to write, and where to write it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TransferOptions {
    pub(crate) kind: Option<TransferKind>,
    pub(crate) source: Option<String>,
    pub(crate) curl: Option<String>,
    pub(crate) output: Option<PathBuf>,
    pub(crate) format: Option<String>,
    pub(crate) lang: Option<String>,
    pub(crate) request: Option<String>,
    pub(crate) env: Option<String>,
    pub(crate) vars: Vec<(String, String)>,
    pub(crate) data_dir: Option<PathBuf>,
    pub(crate) include_secrets: bool,
    pub(crate) force: bool,
    pub(crate) json: bool,
    pub(crate) strict: bool,
}

/// `KEY=VALUE`, named in its error.
fn key_value(flag: &str, value: &str) -> Result<(String, String), String> {
    let (key, value) = value
        .split_once('=')
        .ok_or_else(|| format!("{flag} takes KEY=VALUE, not '{value}'"))?;
    if key.trim().is_empty() {
        return Err(format!("{flag} takes KEY=VALUE with a name, not '{value}'"));
    }
    Ok((key.to_owned(), value.to_owned()))
}

/// `Name: value`, as curl spells `-H`.
fn header_value(value: &str) -> Result<(String, String), String> {
    let (name, value) = value
        .split_once(':')
        .ok_or_else(|| format!("-H takes 'Name: value', not '{value}'"))?;
    if name.trim().is_empty() {
        return Err(format!("-H takes 'Name: value' with a name, not '{value}'"));
    }
    Ok((name.trim().to_owned(), value.trim().to_owned()))
}

fn parse_request(mut args: impl Iterator<Item = String>) -> Result<AdHocOptions, String> {
    let mut options = AdHocOptions::default();
    let mut positionals: Vec<String> = Vec::new();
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
            "-H" | "--header" => options.headers.push(header_value(&value()?)?),
            "--query" => options.query.push(key_value("--query", &value()?)?),
            "-d" | "--data" | "--body" => options.body = Some(value()?),
            "--body-type" => {
                let kind = value()?;
                if !matches!(kind.as_str(), "none" | "json" | "text" | "form" | "graphql") {
                    return Err(format!(
                        "--body-type must be none, json, text, form or graphql, not '{kind}'"
                    ));
                }
                options.body_type = Some(kind);
            }
            "--form" => options.form.push(key_value("--form", &value()?)?),
            "--bearer" => options.bearer = Some(value()?),
            "--basic" => options.basic = Some(value()?),
            "--curl" => options.curl = Some(value()?),
            "--var" | "--env-var" => options.vars.push(key_value(&flag, &value()?)?),
            "--timeout" => options.timeout = millis("--timeout", &value()?)?,
            "--insecure" => options.insecure = true,
            "--json" => options.json = true,
            "--fail" => options.fail = true,
            "-o" | "--output" => options.output = Some(PathBuf::from(value()?)),
            "-X" | "--method" => options.method = Some(value()?),
            flag if flag.starts_with('-') => return Err(format!("unknown option '{flag}'")),
            _ => positionals.push(flag),
        }
    }
    match positionals.as_slice() {
        [] => {}
        [url] => options.url = Some(url.clone()),
        [method, url] => {
            if options.method.is_some() {
                return Err("method given twice: -X and the positional".to_owned());
            }
            options.method = Some(method.clone());
            options.url = Some(url.clone());
        }
        [_, _, extra, ..] => return Err(format!("unexpected argument '{extra}'")),
    }
    if options.curl.is_some() && options.url.is_some() {
        return Err("give either a URL or --curl, not both".to_owned());
    }
    if options.curl.is_none() && options.url.is_none() {
        return Err("missing URL (or --curl '<command>')".to_owned());
    }
    if options.bearer.is_some() && options.basic.is_some() {
        return Err("--bearer and --basic cannot be used together".to_owned());
    }
    if let Some(basic) = &options.basic
        && !basic.contains(':')
    {
        return Err("--basic takes USER:PASSWORD".to_owned());
    }
    Ok(options)
}

fn parse_transfer(
    kind: TransferKind,
    mut args: impl Iterator<Item = String>,
) -> Result<TransferOptions, String> {
    let mut options = TransferOptions {
        kind: Some(kind),
        ..TransferOptions::default()
    };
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
            "-o" | "--output" | "--to" => options.output = Some(PathBuf::from(value()?)),
            "--format" => options.format = Some(value()?),
            "--lang" | "--language" => options.lang = Some(value()?),
            "--request" => options.request = Some(value()?),
            "--env" => options.env = Some(value()?),
            "--curl" => options.curl = Some(value()?),
            "--var" | "--env-var" => options.vars.push(key_value(&flag, &value()?)?),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value()?)),
            "--include-secrets" => options.include_secrets = true,
            "--force" => options.force = true,
            "--json" => options.json = true,
            "--strict" => options.strict = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for {}", kind.name()));
            }
            _ if options.source.is_none() => options.source = Some(flag),
            extra => return Err(format!("unexpected argument '{extra}'")),
        }
    }
    // Each tool refuses the others' options rather than ignoring them.
    let refuse = |given: bool, flag: &str| -> Result<(), String> {
        if given {
            Err(format!("{flag} does not belong to {}", kind.name()))
        } else {
            Ok(())
        }
    };
    match kind {
        TransferKind::Import => {
            refuse(options.format.is_some(), "--format")?;
            refuse(options.lang.is_some(), "--lang")?;
            refuse(options.request.is_some(), "--request")?;
            refuse(options.include_secrets, "--include-secrets")?;
            refuse(options.curl.is_some(), "--curl")?;
            if options.output.is_none() {
                return Err("import needs --to <folder> to write the collection into".to_owned());
            }
        }
        TransferKind::Export => {
            refuse(options.lang.is_some(), "--lang")?;
            refuse(options.request.is_some(), "--request")?;
            refuse(options.curl.is_some(), "--curl")?;
            refuse(options.force, "--force")?;
        }
        TransferKind::Codegen => {
            refuse(options.format.is_some(), "--format")?;
            refuse(options.include_secrets, "--include-secrets")?;
            refuse(options.force, "--force")?;
            if options.lang.is_none() {
                return Err(
                    "codegen needs --lang <rust|kotlin|csharp|swift|node|python|javascript|go|curl>"
                        .to_owned(),
                );
            }
            if options.curl.is_some() && options.source.is_some() {
                return Err("give either a SOURCE or --curl, not both".to_owned());
            }
            if options.curl.is_some() && options.request.is_some() {
                return Err("--request does not belong with --curl".to_owned());
            }
        }
        TransferKind::Validate => {
            refuse(options.format.is_some(), "--format")?;
            refuse(options.lang.is_some(), "--lang")?;
            refuse(options.request.is_some(), "--request")?;
            refuse(options.output.is_some(), "--output")?;
            refuse(options.include_secrets, "--include-secrets")?;
            refuse(options.force, "--force")?;
            refuse(options.curl.is_some(), "--curl")?;
        }
    }
    if options.source.is_none() && options.curl.is_none() {
        return Err(format!("missing SOURCE for {}", kind.name()));
    }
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
        assert_eq!(parse(["--help".to_owned()]).unwrap(), Command::Help(None));
        for topic in TOPICS {
            for spelling in [
                vec![topic.to_owned(), "--help".to_owned()],
                vec![topic.to_owned(), "-h".to_owned()],
                vec![topic.to_owned(), "help".to_owned()],
                vec!["help".to_owned(), topic.to_owned()],
            ] {
                assert_eq!(
                    parse(spelling).unwrap(),
                    Command::Help(Some(topic)),
                    "{topic} help"
                );
            }
            assert!(help_for(Some(topic)).contains("Usage: nyawit-cli"));
        }
        assert!(help_for(Some("mcp")).contains("--headless"));
    }

    fn git(args: &[&str]) -> Result<GitOptions, String> {
        let args = std::iter::once("git")
            .chain(args.iter().copied())
            .map(str::to_owned);
        match parse(args)? {
            Command::Git(options) => Ok(*options),
            other => panic!("{other:?}"),
        }
    }

    /// `repo` and `.` are the folders that exist, for target splitting.
    fn folders(path: &Path) -> bool {
        matches!(path.to_str(), Some("repo" | "."))
    }

    #[test]
    fn git_actions_parse_with_their_options() {
        let options = git(&["status", "repo", "--json"]).unwrap();
        assert_eq!(options.verb, GitVerb::Status);
        assert!(options.json);
        assert_eq!(
            options.target(folders).unwrap(),
            GitTarget {
                path: PathBuf::from("repo"),
                names: Vec::new()
            }
        );
        // No PATH: the current folder.
        let options = git(&["fetch"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));
        for verb in ["pull", "push", "init"] {
            assert_eq!(git(&[verb, "repo"]).unwrap().args, ["repo"]);
        }

        let options = git(&["diff", "repo", "--", "ping.yml"]).unwrap();
        assert_eq!(
            options.target(folders).unwrap(),
            GitTarget {
                path: PathBuf::from("repo"),
                names: vec!["ping.yml".into()]
            }
        );
        let options = git(&["diff", "--", "ping.yml"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));

        let options = git(&["commit", "repo", "-m", "add ping", "--all"]).unwrap();
        assert_eq!(options.message.as_deref(), Some("add ping"));
        assert!(options.all);
        assert_eq!(
            git(&["commit", "-madd ping"]).unwrap().message.as_deref(),
            Some("add ping")
        );
        assert_eq!(
            git(&["commit", "--message=add ping", "-a"])
                .unwrap()
                .message
                .as_deref(),
            Some("add ping")
        );

        let options = git(&["log", "repo", "-n", "5", "--json"]).unwrap();
        assert_eq!(options.limit, 5);
        assert!(options.json);
        assert_eq!(git(&["log", "-n5"]).unwrap().limit, 5);
        assert_eq!(git(&["log"]).unwrap().limit, DEFAULT_LOG_LIMIT);

        let options = git(&["discard", "repo", "ping.yml", "--yes"]).unwrap();
        assert!(options.yes);
        assert_eq!(options.target(folders).unwrap().names, ["ping.yml"]);
    }

    #[test]
    fn git_path_and_names_are_split_by_what_exists() {
        // A folder first, then files: PATH and files.
        let options = git(&["stage", "repo", "a.yml", "b.yml"]).unwrap();
        assert_eq!(
            options.target(folders).unwrap(),
            GitTarget {
                path: PathBuf::from("repo"),
                names: vec!["a.yml".into(), "b.yml".into()]
            }
        );
        // Files only, in the current folder; a lone folder is a file to
        // stage, not PATH.
        let options = git(&["stage", "a.yml", "b.yml"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));
        assert_eq!(options.target(folders).unwrap().names, ["a.yml", "b.yml"]);
        let options = git(&["unstage", "repo"]).unwrap();
        assert_eq!(options.target(folders).unwrap().names, ["repo"]);
        // `--` names files a flag could be mistaken for, after PATH.
        let options = git(&["stage", "repo", "--", "-odd.yml"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("repo"));
        assert_eq!(options.target(folders).unwrap().names, ["-odd.yml"]);
        let options = git(&["stage", "--", "-odd.yml"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));
        // --path says it outright, whatever the names look like.
        let options = git(&["stage", "--path", "repo", "repo"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("repo"));
        assert_eq!(options.target(folders).unwrap().names, ["repo"]);

        // Branch: a lone folder lists it, a lone name creates here, two
        // positionals are PATH and the branch to create.
        let options = git(&["branch", "repo"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("repo"));
        assert!(options.target(folders).unwrap().names.is_empty());
        let options = git(&["branch", "feature"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));
        assert_eq!(options.target(folders).unwrap().names, ["feature"]);
        let options = git(&["branch", "repo", "feature"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("repo"));
        assert_eq!(options.target(folders).unwrap().names, ["feature"]);
        let options = git(&["branch"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("."));

        let options = git(&["switch", "feature"]).unwrap();
        assert_eq!(options.target(folders).unwrap().names, ["feature"]);
        let options = git(&["switch", "repo", "feature"]).unwrap();
        assert_eq!(options.target(folders).unwrap().path, PathBuf::from("repo"));
        assert_eq!(options.target(folders).unwrap().names, ["feature"]);
    }

    #[test]
    fn git_mistakes_are_named() {
        assert!(git(&[]).unwrap_err().starts_with("missing git action"));
        assert_eq!(git(&["clone"]).unwrap_err(), "unknown git action 'clone'");
        assert_eq!(
            git(&["status", "a", "b"]).unwrap_err(),
            "unexpected argument 'b'"
        );
        assert_eq!(
            git(&["status", "--path", "a", "b"]).unwrap_err(),
            "PATH given twice: --path and 'b'"
        );
        assert_eq!(
            git(&["fetch", "--json"]).unwrap_err(),
            "unknown option '--json' for git fetch"
        );
        assert_eq!(
            git(&["diff", "repo", "ping.yml"]).unwrap_err(),
            "unexpected argument 'ping.yml'; name the file after --"
        );
        assert_eq!(
            git(&["diff", "--", "a.yml", "b.yml"]).unwrap_err(),
            "git diff takes one file after --, not 'b.yml' too"
        );
        assert_eq!(
            git(&["stage"]).unwrap_err(),
            "git stage needs at least one file"
        );
        assert_eq!(
            git(&["discard", "ping.yml"]).unwrap_err(),
            "git discard throws changes away; add --yes to confirm"
        );
        assert_eq!(
            git(&["commit", "repo"]).unwrap_err(),
            "git commit needs -m <message>"
        );
        assert_eq!(
            git(&["commit", "-m", "  "]).unwrap_err(),
            "git commit message must not be empty"
        );
        assert_eq!(
            git(&["log", "-n", "many"]).unwrap_err(),
            "-n takes a positive number, not 'many'"
        );
        assert_eq!(
            git(&["log", "-n", "0"]).unwrap_err(),
            "-n takes a positive number, not '0'"
        );
        assert_eq!(
            git(&["switch"]).unwrap_err(),
            "git switch needs a branch name"
        );
        assert_eq!(
            git(&["branch", "a", "b", "c"]).unwrap_err(),
            "unexpected argument 'c'"
        );
        assert_eq!(
            git(&["status", "--path"]).unwrap_err(),
            "--path needs a value"
        );
    }
    #[test]
    fn ad_hoc_request_and_transfer_commands_parse() {
        let args = [
            "request",
            "POST",
            "https://x.io/items",
            "-H",
            "Accept: application/json",
            "--query",
            "verbose=true",
            "-d",
            "{\"name\":\"ada\"}",
            "--var",
            "host=x.io",
            "--json",
            "--fail",
        ]
        .into_iter()
        .map(str::to_owned);
        match parse(args).unwrap() {
            Command::Request(options) => {
                assert_eq!(options.method.as_deref(), Some("POST"));
                assert_eq!(options.url.as_deref(), Some("https://x.io/items"));
                assert_eq!(
                    options.headers,
                    [("Accept".into(), "application/json".into())]
                );
                assert!(options.json && options.fail);
            }
            other => panic!("{other:?}"),
        }
        assert!(parse(["request".to_owned()]).is_err());
        assert!(
            parse([
                "request".to_owned(),
                "--curl".to_owned(),
                "curl https://x.io".to_owned()
            ])
            .is_ok()
        );
        for (argv, kind) in [
            (
                vec!["import", "api.json", "--to", "out"],
                TransferKind::Import,
            ),
            (
                vec!["export", "col", "--format", "postman"],
                TransferKind::Export,
            ),
            (
                vec!["codegen", "col", "--lang", "rust"],
                TransferKind::Codegen,
            ),
            (vec!["validate", "col", "--strict"], TransferKind::Validate),
        ] {
            match parse(argv.into_iter().map(str::to_owned)).unwrap() {
                Command::Transfer(options) => assert_eq!(options.kind, Some(kind)),
                other => panic!("{other:?}"),
            }
        }
        assert!(parse(["import".to_owned(), "api.json".to_owned()]).is_err());
        assert!(parse(["codegen".to_owned(), "col".to_owned()]).is_err());
        let options = run(&["col", "--parallel", "4"]).unwrap();
        assert_eq!(options.parallel, 4);
        assert!(run(&["col", "--parallel", "0"]).is_err());
        assert!(run(&["col", "--parallel", "2", "--delay", "10"]).is_err());
    }
}

/// `mcp` options, the `PhotoCraft` spellings.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct McpOptions {
    /// Always headless, whatever the menu says.
    pub headless: bool,
    /// `launch`, `headless` or `error` while the app is closed.
    pub when_closed: Option<String>,
    /// Explicit `127.0.0.1:PORT` of a running app's server.
    pub bridge: Option<String>,
}

fn parse_mcp(args: impl IntoIterator<Item = String>) -> Result<McpOptions, String> {
    let mut options = McpOptions::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => options.headless = true,
            "--when-closed" => {
                let value = args
                    .next()
                    .ok_or("--when-closed needs launch, headless or error")?;
                if !matches!(value.as_str(), "launch" | "headless" | "error") {
                    return Err(format!(
                        "--when-closed '{value}' is not launch, headless or error"
                    ));
                }
                options.when_closed = Some(value);
            }
            "--bridge" => {
                options.bridge = Some(args.next().ok_or("--bridge needs 127.0.0.1:PORT")?);
            }
            other if other.starts_with("--when-closed=") => {
                let value = other.trim_start_matches("--when-closed=").to_owned();
                if !matches!(value.as_str(), "launch" | "headless" | "error") {
                    return Err(format!(
                        "--when-closed '{value}' is not launch, headless or error"
                    ));
                }
                options.when_closed = Some(value);
            }
            other if other.starts_with("--bridge=") => {
                options.bridge = Some(other.trim_start_matches("--bridge=").to_owned());
            }
            other => return Err(format!("unknown mcp option '{other}'")),
        }
    }
    Ok(options)
}

#[allow(clippy::too_many_lines)] // one flag table
fn parse_scenario(mut args: impl Iterator<Item = String>) -> Result<ScenarioOptions, String> {
    let action = match args.next().as_deref() {
        Some("run") => ScenarioAction::Run,
        Some("list") => ScenarioAction::List,
        Some("validate") => ScenarioAction::Validate,
        Some("history") => ScenarioAction::History,
        Some("migrate-chain") => ScenarioAction::MigrateChain,
        Some(other) => {
            return Err(format!(
                "unknown scenario action '{other}' (run, list, validate, history, migrate-chain)"
            ));
        }
        None => return Err("scenario needs an action: run, list, validate, history".to_owned()),
    };
    let mut options = ScenarioOptions {
        action,
        collection: String::new(),
        scenario: None,
        mode: None,
        env: None,
        vars: Vec::new(),
        users: None,
        iterations: None,
        duration: None,
        ramp_up: None,
        preset: None,
        think_time: None,
        executor: None,
        timeout: Duration::from_secs(30),
        insecure: false,
        scripts: true,
        json: false,
        reporter_json: None,
        html: None,
        junit: None,
        yes: false,
        chain_file: None,
        name: None,
        data_dir: None,
    };
    let mut positionals: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or_else(|| format!("{flag} needs a value"));
        match arg.as_str() {
            "--mode" => options.mode = Some(value("--mode")?),
            "--env" => options.env = Some(value("--env")?),
            "--var" | "--env-var" => {
                let pair = value("--var")?;
                let (key, val) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("--var takes KEY=VALUE, not '{pair}'"))?;
                options.vars.push((key.to_owned(), val.to_owned()));
            }
            "--users" => {
                let text = value("--users")?;
                options.users = Some(
                    text.parse()
                        .map_err(|_| format!("--users takes a number, not '{text}'"))?,
                );
            }
            "--iterations" | "--iteration-count" => {
                let text = value("--iterations")?;
                options.iterations = Some(
                    text.parse()
                        .map_err(|_| format!("--iterations takes a number, not '{text}'"))?,
                );
            }
            "--duration" => options.duration = Some(value("--duration")?),
            "--ramp-up" => options.ramp_up = Some(value("--ramp-up")?),
            "--preset" => options.preset = Some(value("--preset")?),
            "--think-time" => options.think_time = Some(value("--think-time")?),
            "--executor" => options.executor = Some(value("--executor")?),
            "--timeout" => options.timeout = millis("--timeout", &value("--timeout")?)?,
            "--insecure" => options.insecure = true,
            "--no-scripts" => options.scripts = false,
            "--json" => options.json = true,
            "--reporter-json" => {
                options.reporter_json = Some(PathBuf::from(value("--reporter-json")?));
            }
            "--reporter-html" | "--html" => {
                options.html = Some(PathBuf::from(value("--reporter-html")?));
            }
            "--reporter-junit" | "--junit" => {
                options.junit = Some(PathBuf::from(value("--reporter-junit")?));
            }
            "--yes" => options.yes = true,
            "--chain" => options.chain_file = Some(PathBuf::from(value("--chain")?)),
            "--name" => options.name = Some(value("--name")?),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value("--data-dir")?)),
            other if other.starts_with("--mode=") => {
                options.mode = Some(other.trim_start_matches("--mode=").to_owned());
            }
            other if other.starts_with("--users=") => {
                let text = other.trim_start_matches("--users=");
                options.users = Some(
                    text.parse()
                        .map_err(|_| format!("--users takes a number, not '{text}'"))?,
                );
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown scenario option '{other}'"));
            }
            _ => positionals.push(arg),
        }
    }
    let mut positionals = positionals.into_iter();
    options.collection = positionals
        .next()
        .ok_or("scenario needs a collection folder")?;
    options.scenario = positionals.next();
    if let Some(extra) = positionals.next() {
        return Err(format!("unexpected argument '{extra}'"));
    }
    if action == ScenarioAction::Run && options.scenario.is_none() {
        return Err("scenario run needs a scenario: scenarios/<name>.yml".to_owned());
    }
    if action == ScenarioAction::MigrateChain && options.chain_file.is_none() {
        return Err("scenario migrate-chain needs --chain <FILE.json>".to_owned());
    }
    Ok(options)
}
