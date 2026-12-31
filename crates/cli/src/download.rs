//! `localminutes download-models` (constraint 2). The download code is in
//! `lm_pipeline::models`; the settings window uses the same code.

use std::sync::atomic::AtomicBool;

use anyhow::{Result, bail};
use lm_core::Settings;
use lm_core::settings::AsrModel;
use lm_pipeline::models::{self, DownloadProgress, Downloader};

pub fn run(settings: &Settings, check_only: bool, model: Option<&str>) -> Result<()> {
    let mut settings = settings.clone();
    if let Some(m) = model {
        settings.asr_model = serde_json::from_value(serde_json::Value::String(m.into())).map_err(|_| {
            let ids: Vec<String> = AsrModel::ALL
                .iter()
                .filter_map(|m| serde_json::to_value(m).ok().and_then(|v| v.as_str().map(String::from)))
                .collect();
            anyhow::anyhow!("unknown speech model {m:?}. Use one of: {}", ids.join(", "))
        })?;
    }
    let settings = &settings;
    let status = models::status(settings);
    for s in &status {
        println!("{:<34} {:>7.1} MB  {}", s.name, s.size_bytes as f64 / 1e6, if s.installed { "installed" } else { "missing" });
    }
    let missing = status.iter().filter(|s| !s.installed).count();
    if check_only {
        if missing > 0 {
            bail!("{missing} model(s) missing. Run: localminutes download-models");
        }
        return Ok(());
    }
    if missing == 0 {
        println!("All models are installed in {}.", settings.models_dir.display());
        return Ok(());
    }
    download(settings, "speech", models::required_specs(settings))
}

/// One summary model or the search model.
pub fn summary(settings: &Settings, name: &str) -> Result<()> {
    let Some(model) = lm_llm::models::catalog_model(name) else {
        bail!("unknown summary model {name:?}. Run: localminutes llm-models");
    };
    let spec = model.spec();
    if !spec.is_installed(&settings.models_dir) && models::copy_from_ollama(&settings.models_dir, model)? {
        println!("{} is installed: copied from Ollama on this Mac.", model.title);
        return Ok(());
    }
    download(settings, "summary", vec![spec])
}

fn download(settings: &Settings, kind: &str, specs: Vec<lm_core::models::ModelSpec>) -> Result<()> {
    let cancel = AtomicBool::new(false);
    let last = std::sync::Mutex::new(String::new());
    let on_progress = |p: &DownloadProgress| {
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if p.file != *last && !p.file.is_empty() {
            println!("\n== {} {}", p.model, p.file);
            *last = p.file.clone();
        }
        if !p.message.is_empty() {
            println!("{}", p.message);
        }
    };
    Downloader {
        models_dir: &settings.models_dir,
        specs,
        kind,
        target: "",
        terminal: true,
        cancel: &cancel,
        on_progress: &on_progress,
    }
    .run()
}
