//! `localminutes` command-line tool.

mod download;
mod library;
mod process;
mod record;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use lm_core::settings::cloud_sync_warning;
use lm_core::{AppPaths, Settings};

#[derive(Parser)]
#[command(name = "localminutes", version, about = "Local meeting recorder and summarizer")]
struct Cli {
    /// Also print log lines to stderr.
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the data folders and the settings file. Optionally set the vault and your name.
    Init {
        /// Path of your Obsidian vault.
        #[arg(long)]
        vault: Option<PathBuf>,
        /// Your name (used for your person note).
        #[arg(long)]
        name: Option<String>,
    },
    /// Print the data folders and files.
    Paths,
    /// Show or check the settings.
    Settings {
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },
    /// Record a meeting: the meeting app's audio to others.wav, your microphone to me.wav.
    Record {
        /// Start now and stop with Ctrl-C (no meeting detection).
        #[arg(long)]
        manual: bool,
        /// Stop after this many seconds.
        #[arg(long)]
        seconds: Option<u64>,
        /// Meeting title (default: "Meeting HH:MM").
        #[arg(long)]
        title: Option<String>,
        /// Meeting app to record.
        #[arg(long, value_enum, default_value_t = record::AppArg::Auto)]
        app: record::AppArg,
        /// Browser that runs Google Meet. A browser given with --app auto means Meet.
        #[arg(long, value_enum, default_value_t = record::BrowserArg::Auto)]
        browser: record::BrowserArg,
    },
    /// Show the meeting apps (Teams, Zoom, WhatsApp, browsers) that have audio processes now.
    Apps,
    /// Finish a recording that a crash left open (join the audio chunks).
    Recover { audio_dir: PathBuf },
    /// Process a recording folder: transcript, speakers, summary, vault notes, index.
    Process {
        audio_dir: PathBuf,
        /// Only transcribe and diarize (write transcript.json, no notes).
        #[arg(long)]
        transcript_only: bool,
    },
    /// Run the pipeline again for a meeting. Keeps your text outside the app blocks.
    Reprocess { lm_id: String },
    /// Continue meetings that wait for a summary model or for the vault.
    Retry,
    /// Rebuild the index from the vault and the voiceprint file.
    Reindex {
        /// Rebuild everything (the only mode).
        #[arg(long)]
        full: bool,
    },
    /// Search past meetings (keywords, or meaning with --semantic).
    Search {
        query: String,
        #[arg(long)]
        semantic: bool,
        /// First date, YYYY-MM-DD.
        #[arg(long)]
        from: Option<String>,
        /// Last date, YYYY-MM-DD.
        #[arg(long)]
        to: Option<String>,
        /// Only lines of this speaker.
        #[arg(long)]
        person: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// List action items from all meetings.
    Actions {
        #[arg(long)]
        owner: Option<String>,
        /// Only items that are not done.
        #[arg(long)]
        open: bool,
    },
    /// List the people and their voiceprint samples.
    People,
    /// Watch the vault and update the index on changes (foreground).
    Watch,
    /// Ask a question about past meetings. The answer cites Obsidian links.
    Ask {
        question: String,
        /// Save the answer as a note in <vault>/Questions/.
        #[arg(long)]
        save: bool,
    },
    /// List the summary models and the search model.
    LlmModels,
    /// Download a speech model or a summary model. The only command that uses the internet.
    DownloadModels {
        /// Only show which models are installed.
        #[arg(long)]
        check: bool,
        /// The speech model: parakeet-tdt-v3, parakeet-tdt-v2,
        /// whisper-large-v3-turbo, sense-voice or moonshine-base-en.
        /// Default: the model in the settings.
        #[arg(long)]
        model: Option<String>,
        /// Download this summary model (see llm-models) in place of a speech model.
        #[arg(long, conflicts_with_all = ["check", "model"])]
        summary_model: Option<String>,
    },
}

#[derive(Subcommand, Clone)]
enum SettingsAction {
    /// Print the settings file (default).
    Show,
    /// Validate the settings and print warnings.
    Check,
    /// Print the path of the settings file.
    Path,
    /// Set one setting, for example: settings set llm_model qwen3:8b
    Set { key: String, value: String },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let paths = AppPaths::resolve()?;
    let (mut settings, created) = lm_core::bootstrap(&paths)?;
    let _log_guard = lm_core::logging::init(&paths, "cli", cli.verbose)?;
    if created {
        tracing::info!(path = %paths.settings_file.display(), "created the settings file");
    }

    match cli.command {
        Command::Init { vault, name } => {
            let mut changed = false;
            if let Some(v) = vault {
                let v = std::path::absolute(lm_core::paths::expand_tilde(&v)).context("cannot make the vault path absolute")?;
                if !v.is_dir() {
                    bail!("vault folder {} does not exist", v.display());
                }
                settings.vault_path = Some(v);
                changed = true;
            }
            if let Some(n) = name {
                settings.my_name = n.trim().to_string();
                changed = true;
            }
            if changed {
                settings.save(&paths)?;
            }
            println!("Data folder:   {}", paths.root.display());
            println!("Settings file: {}", paths.settings_file.display());
            print_setup_state(&settings);
        }
        Command::Paths => {
            for (label, p) in [
                ("root", &paths.root),
                ("settings", &paths.settings_file),
                ("index", &paths.index_db),
                ("voiceprints", &paths.voiceprints_backup),
                ("logs", &paths.logs_dir),
                ("audio", &paths.audio_dir),
                ("pending", &paths.pending_dir),
                ("models", &settings.models_dir),
            ] {
                println!("{label:<12} {}", p.display());
            }
            if let Some(v) = settings.vault_dir() {
                println!("{:<12} {}", "vault", v.display());
            }
        }
        Command::Settings { action } => match action.unwrap_or(SettingsAction::Show) {
            SettingsAction::Set { key, value } => {
                let text = std::fs::read_to_string(&paths.settings_file)?;
                let mut table: toml::Table = toml::from_str(&text)?;
                let v = if let Ok(b) = value.parse::<bool>() {
                    toml::Value::Boolean(b)
                } else if let Ok(i) = value.parse::<i64>() {
                    toml::Value::Integer(i)
                } else if let Ok(f) = value.parse::<f64>() {
                    toml::Value::Float(f)
                } else {
                    toml::Value::String(value.clone())
                };
                table.insert(key.clone(), v);
                let new =
                    Settings::from_toml(&toml::to_string(&table)?, &paths).with_context(|| format!("invalid value for {key}"))?;
                new.save(&paths)?;
                println!("{key} = {value}");
            }
            SettingsAction::Show => print!("{}", std::fs::read_to_string(&paths.settings_file)?),
            SettingsAction::Path => println!("{}", paths.settings_file.display()),
            SettingsAction::Check => {
                let problems = settings.validate();
                for p in &problems {
                    println!("problem: {p}");
                }
                print_setup_state(&settings);
                if !problems.is_empty() {
                    bail!("{} problem(s) in the settings", problems.len());
                }
                println!("Settings are valid.");
            }
        },
        Command::Record { manual, seconds, title, app, browser } => {
            record::record(&paths, &settings, record::RecordArgs { manual, seconds, title, app, browser })?
        }
        Command::Apps => record::apps()?,
        Command::Recover { audio_dir } => record::recover(&audio_dir)?,
        Command::Process { audio_dir, transcript_only } => {
            lm_core::priority::apply(settings.processing_speed);
            process::run(&paths, &settings, &audio_dir, transcript_only)?
        }
        Command::Reprocess { lm_id } => {
            lm_core::priority::apply(settings.processing_speed);
            process::reprocess(&paths, &settings, &lm_id)?
        }
        Command::Retry => process::retry(&paths, &settings)?,
        Command::DownloadModels { summary_model: Some(name), .. } => download::summary(&settings, &name)?,
        Command::DownloadModels { check, model, .. } => download::run(&settings, check, model.as_deref())?,
        Command::Reindex { .. } => library::reindex(&paths, &settings)?,
        Command::Search { query, semantic, from, to, person, limit } => {
            library::search(&paths, &settings, library::SearchArgs { query, semantic, from, to, person, limit })?
        }
        Command::Actions { owner, open } => library::actions(&paths, owner.as_deref(), open)?,
        Command::People => library::people(&paths)?,
        Command::Watch => library::watch(&paths, &settings)?,
        Command::Ask { question, save } => library::ask(&paths, &settings, &question, save)?,
        Command::LlmModels => library::llm_models(&settings)?,
    }
    Ok(())
}

fn print_setup_state(settings: &Settings) {
    match settings.vault_dir() {
        Some(v) => {
            println!("Vault:         {}", v.display());
            if !v.is_dir() {
                println!("WARNING: the vault folder does not exist now.");
            }
            if let Some(w) = cloud_sync_warning(&v) {
                println!("WARNING: {w}");
            }
        }
        None => println!("Vault:         (not set) run: localminutes init --vault <path>"),
    }
    if settings.my_name.trim().is_empty() {
        println!("Name:          (not set) run: localminutes init --name <your name>");
    } else {
        println!("Name:          {}", settings.my_name);
    }
}
