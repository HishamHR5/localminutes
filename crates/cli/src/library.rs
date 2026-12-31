//! `reindex`, `search`, `actions`, `people`, `watch`, `ask`, `llm-models`.

use std::io::Write;

use anyhow::{Context, Result};
use lm_core::{AppPaths, Settings};
use lm_index::{Embedder, Index, TextFilter};
use lm_llm::Engine;
use lm_pipeline::ask::{Asker, source_link};
use lm_vault::Vault;

pub fn reindex(paths: &AppPaths, settings: &Settings) -> Result<()> {
    let report = lm_pipeline::service::reindex_full(&lm_pipeline::Ctx { settings, paths })?;
    println!(
        "Index rebuilt: {} meetings, {} people, {} merges.",
        report.meetings_indexed.len(),
        report.people_updated.len(),
        report.merges.len()
    );
    println!("Index file: {}", paths.index_db.display());
    Ok(())
}

pub struct SearchArgs {
    pub query: String,
    pub semantic: bool,
    pub from: Option<String>,
    pub to: Option<String>,
    pub person: Option<String>,
    pub limit: usize,
}

pub fn search(paths: &AppPaths, settings: &Settings, a: SearchArgs) -> Result<()> {
    let index = Index::open(&paths.index_db)?;
    let hits = if a.semantic {
        let emb = lm_pipeline::embedder(settings).context("no embedding model is set")?;
        let v = emb.embed(std::slice::from_ref(&a.query))?.pop().unwrap_or_default();
        index.search_vector(&v, a.limit)?
    } else {
        let f = TextFilter { date_from: a.from.as_deref(), date_to: a.to.as_deref(), person: a.person.as_deref() };
        index.search_text(&a.query, f, a.limit)?
    };
    if hits.is_empty() {
        println!("No results.");
        return Ok(());
    }
    let mut last = String::new();
    for h in hits {
        if h.lm_id != last {
            println!("\n{}  {}  [[{}]]", h.date, h.title, h.meeting_note);
            last = h.lm_id.clone();
        }
        let link = source_link(h.transcript_note.as_deref(), h.block_id.as_deref(), h.start_ms, &h.meeting_note);
        let who = h.speaker.map(|s| format!("{s}: ")).unwrap_or_default();
        println!("  {link}  {who}{}", h.text);
    }
    Ok(())
}

pub fn actions(paths: &AppPaths, owner: Option<&str>, open_only: bool) -> Result<()> {
    let index = Index::open(&paths.index_db)?;
    let rows = index.action_items(owner, open_only.then_some(false))?;
    if rows.is_empty() {
        println!("No action items.");
    }
    for a in rows {
        let due = a.due.map(|d| format!(" (due {d})")).unwrap_or_default();
        let owner = a.owner.map(|o| format!(" — {o}")).unwrap_or_default();
        println!("[{}] {}{owner}{due}  [[{}]]", if a.done { "x" } else { " " }, a.task, a.meeting_note);
    }
    Ok(())
}

pub fn people(paths: &AppPaths) -> Result<()> {
    let index = Index::open(&paths.index_db)?;
    println!("{:<10} {:<30} {:>8}  note", "id", "name", "samples");
    for p in index.people()? {
        let me = if p.is_me { " (me)" } else { "" };
        println!("{:<10} {:<30} {:>8}  {}", p.lm_person_id, format!("{}{me}", p.name), p.samples, p.note_path);
    }
    Ok(())
}

/// Runs the vault watcher in the foreground (the app runs it in the background).
pub fn watch(paths: &AppPaths, settings: &Settings) -> Result<()> {
    let vault = Vault::from_settings(settings)?;
    vault.check_available()?;
    let (p, s) = (paths.clone(), settings.clone());
    let _w = lm_watcher::start(&vault.root, move |batch| {
        let result =
            lm_pipeline::service::sync_changes(&lm_pipeline::Ctx { settings: &s, paths: &p }, &batch.changed, &batch.removed);
        match result {
            Ok(r) => println!(
                "changed {} removed {} -> meetings {:?} removed {:?} people {:?} merges {:?}",
                batch.changed.len(),
                batch.removed.len(),
                r.meetings_indexed,
                r.meetings_removed,
                r.people_updated,
                r.merges
            ),
            Err(e) => eprintln!("error: {e:#}"),
        }
    })?;
    println!("Watching {} (Ctrl-C to stop).", vault.root.display());
    loop {
        std::thread::park();
    }
}

pub fn ask(paths: &AppPaths, settings: &Settings, question: &str, save: bool) -> Result<()> {
    let index = Index::open(&paths.index_db)?;
    let engine = Engine::new(&settings.models_dir);
    let emb = lm_pipeline::embedder(settings);
    let asker =
        Asker { index: &index, engine: &engine, model: &settings.llm_model, embedder: emb.as_ref().map(|e| e as &dyn Embedder) };
    let answer = asker.ask(question, &[], &mut |t| {
        print!("{t}");
        let _ = std::io::stdout().flush();
    })?;
    println!();
    if save && answer.found {
        let vault = Vault::from_settings(settings)?;
        let p = lm_pipeline::ask::save_answer(&vault, question, &answer.text, &settings.llm_model)?;
        println!("Saved: {}", p.display());
    }
    Ok(())
}

pub fn llm_models(settings: &Settings) -> Result<()> {
    let list = lm_pipeline::models::summary_models(settings);
    for m in list.models.iter().chain([&list.search]) {
        let state = if m.installed { "installed" } else { "not installed" };
        let size = m.size_bytes.unwrap_or(0) as f64 / 1e9;
        println!("{:<20} {size:>5.1} GB  {state}{}", m.name, if m.selected { " (selected)" } else { "" });
    }
    println!("Download one with: localminutes download-models --summary-model <name>");
    Ok(())
}
