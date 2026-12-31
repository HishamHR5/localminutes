//! `process`, `reprocess`, `retry`: the pipeline from the command line.

use std::path::Path;

use anyhow::Result;
use lm_core::{AppPaths, Settings};
use lm_pipeline::{Ctx, Outcome, Step};

fn progress(step: Step, pct: u8) {
    let total = (step.base_percent() as u32 + pct as u32 / 20).min(100);
    eprintln!("[{total:>3}%] {step:?}");
}

fn report(o: &Outcome) {
    if let Some(r) = &o.vault_pending {
        println!("Notes are waiting: {r}");
        println!("Run `localminutes retry` when the vault is available.");
        return;
    }
    println!("Meeting: {}", o.title);
    if let Some(p) = &o.meeting_note {
        println!("Note:    {}", p.display());
        if let Some(v) = &o.vault_name {
            println!("Open:    {}", lm_pipeline::service::obsidian_uri(v, &o.note_in_vault.clone().unwrap_or_else(|| p.clone())));
        }
    }
    if let Some(r) = &o.summary_pending {
        println!("Summary pending: {r}");
        println!("Run `localminutes retry` later.");
    }
}

pub fn run(paths: &AppPaths, settings: &Settings, dir: &Path, transcript_only: bool) -> Result<()> {
    if transcript_only {
        let t = lm_pipeline::transcribe::run(settings, dir, &progress)?;
        print!("{}", lm_core::transcript::render_text(&t.utterances, &settings.my_name));
        return Ok(());
    }
    let ctx = Ctx { settings, paths };
    let o = lm_pipeline::process(&ctx, dir, &progress)?;
    report(&o);
    Ok(())
}

pub fn reprocess(paths: &AppPaths, settings: &Settings, lm_id: &str) -> Result<()> {
    let dir = lm_pipeline::service::find_audio_dir(paths, settings, lm_id)?;
    run(paths, settings, &dir, false)
}

pub fn retry(paths: &AppPaths, settings: &Settings) -> Result<()> {
    let pending = lm_pipeline::list_pending(paths);
    if pending.is_empty() {
        println!("Nothing is pending.");
        return Ok(());
    }
    let ctx = Ctx { settings, paths };
    for (m, r) in lm_pipeline::retry_pending(&ctx, &progress) {
        println!("--- {} ({})", m.lm_id, m.audio_dir.display());
        match r {
            Ok(o) => report(&o),
            Err(e) => println!("error: {e:#}"),
        }
    }
    Ok(())
}
