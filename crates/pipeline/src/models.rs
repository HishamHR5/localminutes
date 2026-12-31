//! Model download (constraint 2): the only code that connects to the internet.
//! The CLI command `download-models` and the Download buttons on the Models
//! page use it. Nothing downloads in the background.
//!
//! It runs the system `curl` (https only, two allowed hosts, resume, retries),
//! checks the SHA-256 of each file, and unpacks archives with the system `tar`.
//! Without an internet connection it stops after a few quick tries with
//! [`NO_INTERNET`].

use std::io::Read;
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use lm_core::Settings;
use lm_core::models::{ModelSpec, RemoteFile};
use lm_core::settings::AsrModel;
use lm_core::types::{SpeechModelInfo, SpeechModels, SummaryModelInfo, SummaryModels};
use lm_llm::models::{
    OWN_MODELS_FOLDER, SEARCH_MODEL, SUMMARY_MODELS, SummaryModel, catalog_model, installed_path, own_models, same_model,
};
use sha2::{Digest, Sha256};

/// curl runs again after a network error, up to this many times.
const MAX_ATTEMPTS: u32 = 30;
pub use lm_asr::asr_spec;

/// curl could not write the file (for example, the disk is full).
const CURL_WRITE_ERROR: i32 = 23;
/// Tries when the internet cannot be reached, before the download stops.
const OFFLINE_ATTEMPTS: u32 = 3;
/// The only hosts that model downloads may use.
const ALLOWED_HOSTS: &[&str] = &["github.com", "huggingface.co"];

/// Error text when the download cannot reach the internet.
pub const NO_INTERNET: &str = "No internet connection. Connect to the internet, then click Download again. \
     The download continues where it stopped.";

/// The parts that every speech model needs: voice activity and speaker detection.
pub fn shared_specs() -> Vec<ModelSpec> {
    vec![lm_asr::vad_spec(), lm_diarize::spec()]
}

/// All models that the current settings need.
pub fn required_specs(settings: &Settings) -> Vec<ModelSpec> {
    specs_for(settings.asr_model)
}

/// One speech model and the shared parts.
pub fn specs_for(model: AsrModel) -> Vec<ModelSpec> {
    let mut specs = shared_specs();
    specs.insert(1, lm_asr::asr_spec(model));
    specs
}

/// The speech models for the Models page.
pub fn speech_models(settings: &Settings) -> SpeechModels {
    let dir = &settings.models_dir;
    let shared = shared_specs();
    SpeechModels {
        models: AsrModel::ALL
            .into_iter()
            .map(|id| {
                let info = lm_asr::asr_info(id);
                let spec = lm_asr::asr_spec(id);
                SpeechModelInfo {
                    id,
                    name: info.name.into(),
                    languages: info.languages.into(),
                    note: info.note.into(),
                    size_bytes: spec.total_size(),
                    installed: spec.is_installed(dir),
                    selected: id == settings.asr_model,
                    recommended: info.recommended,
                }
            })
            .collect(),
        shared_size_bytes: shared.iter().map(ModelSpec::total_size).sum(),
        shared_installed: shared.iter().all(|s| s.is_installed(dir)),
        models_dir: dir.display().to_string(),
    }
}

/// The summary models for the Models page: the app's list, then the model
/// files that the user added.
pub fn summary_models(settings: &Settings) -> SummaryModels {
    let dir = &settings.models_dir;
    let llm = settings.llm_model.trim();
    let info = |m: &SummaryModel, selected: bool| {
        let file = installed_path(dir, m.id);
        SummaryModelInfo {
            name: m.id.into(),
            size_bytes: Some(file.as_ref().and_then(|p| std::fs::metadata(p).ok()).map_or(m.size, |f| f.len())),
            note: m.note.into(),
            installed: file.is_some(),
            selected,
            recommended: m.recommended,
            in_catalog: true,
            in_ollama: file.is_none() && ollama_copy(m).is_some(),
        }
    };
    let own = |name: &str, size: Option<u64>| SummaryModelInfo {
        name: name.into(),
        size_bytes: size,
        note: String::new(),
        installed: size.is_some(),
        selected: same_model(name, llm),
        recommended: false,
        in_catalog: false,
        in_ollama: false,
    };
    let mut models: Vec<SummaryModelInfo> = SUMMARY_MODELS.iter().map(|m| info(m, same_model(m.id, llm))).collect();
    models.extend(own_models(dir).iter().map(|(name, size)| own(name, Some(*size))));
    // A selected model that is not installed and not in the list.
    if !llm.is_empty() && !models.iter().any(|m| same_model(&m.name, llm)) {
        models.push(own(llm, None));
    }
    SummaryModels { models, search: info(&SEARCH_MODEL, true), own_folder: dir.join(OWN_MODELS_FOLDER).display().to_string() }
}

/// Names of the installed summary models.
pub fn installed_summary_models(settings: &Settings) -> Vec<String> {
    summary_models(settings).models.into_iter().filter(|m| m.installed).map(|m| m.name).collect()
}

/// Why the app cannot write summaries now, or `None` when the summary model
/// is selected and installed.
pub fn summary_problem(settings: &Settings) -> Option<String> {
    let llm = settings.llm_model.trim();
    if llm.is_empty() {
        return Some("No summary model is selected. Open Models and download one.".into());
    }
    if installed_path(&settings.models_dir, llm).is_none() {
        return Some(format!("The summary model {} is not installed. Open Models and download it.", summary_title(llm)));
    }
    lm_llm::engine::find_engine().err().map(|e| format!("{e:#}"))
}

/// The name of a summary model for texts: "Qwen 3 8B" for `qwen3:8b`.
pub fn summary_title(name: &str) -> &str {
    catalog_model(name).map_or(name.trim(), |m| m.title)
}

/// The file of this model in Ollama on this Mac, or `None`.
fn ollama_copy(model: &SummaryModel) -> Option<PathBuf> {
    let file = format!(".ollama/models/blobs/sha256-{}", model.ollama_sha256?);
    Some(lm_core::paths::expand_tilde(&Path::new("~").join(file))).filter(|p| p.is_file())
}

/// Copies a model from Ollama, so that it does not download again. On the
/// same disk, macOS shares the data: the copy is fast and needs no space.
/// Returns `false` when Ollama does not have the model.
pub fn copy_from_ollama(models_dir: &Path, model: &SummaryModel) -> Result<bool> {
    let (Some(from), Some(hash)) = (ollama_copy(model), model.ollama_sha256) else { return Ok(false) };
    copy_checked(&from, hash, &model.path(models_dir))?;
    Ok(true)
}

fn copy_checked(from: &Path, hash: &str, to: &Path) -> Result<()> {
    let folder = to.parent().context("no models folder")?;
    std::fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let part = PathBuf::from(format!("{}.copy", to.display()));
    let copied = std::fs::copy(from, &part).with_context(|| format!("cannot copy {}", from.display())).and_then(|_| {
        if sha256(&part)? != hash {
            bail!("the copy of {} in Ollama is damaged", to.display());
        }
        Ok(std::fs::rename(&part, to)?)
    });
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

/// Deletes a summary model or the search model.
pub fn delete_summary_model(settings: &Settings, name: &str) -> Result<()> {
    let dir = &settings.models_dir;
    // The helper keeps the file open: stop it first.
    lm_llm::Engine::new(dir).release(name);
    if let Some(m) = catalog_model(name) {
        delete(dir, &m.spec())?;
    } else if let Some(file) = installed_path(dir, name) {
        std::fs::remove_file(&file).with_context(|| format!("cannot delete {}", file.display()))?;
    }
    Ok(())
}

/// `true` when at least one speech model and the shared parts are installed.
pub fn any_speech_model(settings: &Settings) -> bool {
    let dir = &settings.models_dir;
    shared_specs().iter().all(|s| s.is_installed(dir)) && AsrModel::ALL.iter().any(|m| lm_asr::asr_spec(*m).is_installed(dir))
}

/// Deletes the files of one model. Returns `true` if something was deleted.
pub fn delete(models_dir: &Path, spec: &ModelSpec) -> Result<bool> {
    let root = spec.root.as_str();
    if root.is_empty() || root.contains(['/', '\\']) || root.starts_with('.') {
        bail!("refused to delete the model folder {root:?}");
    }
    let mut deleted = false;
    let path = models_dir.join(root);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() => {
            std::fs::remove_dir_all(&path).with_context(|| format!("cannot delete {}", path.display()))?;
            deleted = true;
        }
        Ok(_) => {
            std::fs::remove_file(&path).with_context(|| format!("cannot delete {}", path.display()))?;
            deleted = true;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
    // Parts of a download that did not end.
    for f in &spec.files {
        for p in [
            models_dir.join(".downloads").join(&f.dest),
            models_dir.join(".downloads").join(format!("{}.part", f.dest)),
            models_dir.join(format!("{}.part", f.dest)),
        ] {
            if p.is_file() {
                std::fs::remove_file(&p)?;
                deleted = true;
            }
        }
    }
    Ok(deleted)
}

pub use lm_core::types::{DownloadProgress, ModelStatus};

pub fn status(settings: &Settings) -> Vec<ModelStatus> {
    required_specs(settings)
        .iter()
        .map(|s| ModelStatus {
            name: s.name.to_string(),
            size_bytes: s.total_size(),
            installed: s.is_installed(&settings.models_dir),
        })
        .collect()
}

pub struct Downloader<'a> {
    pub models_dir: &'a Path,
    /// The models to download. Installed ones are skipped.
    pub specs: Vec<ModelSpec>,
    /// What the user selected (copied into each progress event).
    pub kind: &'a str,
    pub target: &'a str,
    /// Show curl's own progress bar (terminal) instead of polling the file size.
    pub terminal: bool,
    pub cancel: &'a AtomicBool,
    pub on_progress: &'a (dyn Fn(&DownloadProgress) + Sync),
}

impl Downloader<'_> {
    pub fn run(&self) -> Result<()> {
        let dir = self.models_dir;
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let todo: Vec<&ModelSpec> = self.specs.iter().filter(|s| !s.is_installed(dir)).collect();
        let total: u64 = todo.iter().map(|s| s.total_size()).sum();
        let mut done_before = 0;
        for spec in todo {
            for (i, f) in spec.files.iter().enumerate() {
                let target = dir.join(&f.dest);
                if !f.unpack && target.is_file() && sha256(&target)? == f.sha256 {
                    done_before += f.size;
                    continue;
                }
                let report = |done: u64, message: &str| {
                    (self.on_progress)(&DownloadProgress {
                        kind: self.kind.into(),
                        target: self.target.into(),
                        model: spec.name.to_string(),
                        file: format!("[{}/{}] {}", i + 1, spec.files.len(), f.dest),
                        done_bytes: done_before + done,
                        total_bytes: total,
                        message: message.into(),
                        finished: false,
                        error: None,
                    })
                };
                report(0, "");
                self.fetch(dir, f, &report)?;
                done_before += f.size;
            }
            let missing = spec.missing(dir);
            if !missing.is_empty() {
                bail!("{} is incomplete after the download: {} is missing", spec.name, missing[0].display());
            }
        }
        (self.on_progress)(&DownloadProgress {
            kind: self.kind.into(),
            target: self.target.into(),
            model: String::new(),
            file: String::new(),
            done_bytes: total,
            total_bytes: total,
            message: format!("Installed in {}. It works offline.", dir.display()),
            finished: true,
            error: None,
        });
        Ok(())
    }

    fn curl(&self, part: &Path, url: &str, size: u64, report: &dyn Fn(u64, &str)) -> Result<std::process::ExitStatus> {
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args(["-fL", "--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
            .args(["--connect-timeout", "20", "--speed-limit", "2000", "--speed-time", "30"])
            .args(["-C", "-", "-A", "localminutes-download-models"])
            .arg("-o")
            .arg(part)
            .arg(url);
        if self.terminal {
            cmd.arg("-#");
        } else {
            cmd.arg("-sS").stdout(Stdio::null()).stderr(Stdio::null());
        }
        let mut child = cmd.spawn().context("cannot run curl")?;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if self.cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("download stopped. Start it again: it continues where it stopped");
            }
            if !self.terminal {
                let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
                report(have.min(size), "");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn fetch(&self, models_dir: &Path, f: &RemoteFile, report: &dyn Fn(u64, &str)) -> Result<()> {
        check_url(&f.url)?;
        let target = models_dir.join(&f.dest);
        let download = if f.unpack { models_dir.join(".downloads").join(&f.dest) } else { target.clone() };
        if let Some(parent) = download.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let done = download.is_file() && sha256(&download)? == f.sha256;
        if !done {
            let part = PathBuf::from(format!("{}.part", download.display()));
            let mut attempt = 0;
            let mut offline = 0;
            loop {
                attempt += 1;
                let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                if have > f.size {
                    std::fs::remove_file(&part)?;
                } else if have > 0 {
                    report(have, &format!("continue at {:.1} of {:.1} MB", have as f64 / 1e6, f.size as f64 / 1e6));
                }
                if have == f.size {
                    break;
                }
                let status = self.curl(&part, &f.url, f.size, report)?;
                if status.success() {
                    break;
                }
                if status.code() == Some(CURL_WRITE_ERROR) {
                    bail!(
                        "cannot write the file. Make sure that the disk has {:.1} GB free, then start the download again",
                        f.size as f64 / 1e9
                    );
                }
                // 130 = Ctrl-C.
                if status.code() == Some(130) || attempt >= MAX_ATTEMPTS {
                    bail!("download failed ({status}). Start it again: it continues where it stopped");
                }
                if is_offline(status.code(), &f.url) {
                    offline += 1;
                    if offline >= OFFLINE_ATTEMPTS {
                        bail!(NO_INTERNET);
                    }
                    report(have, &format!("no internet connection; try {}/{OFFLINE_ATTEMPTS} in 3 s", offline + 1));
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
                offline = 0;
                report(have, &format!("network problem ({status}); try {}/{MAX_ATTEMPTS} in 5 s", attempt + 1));
                std::thread::sleep(Duration::from_secs(5));
            }
            report(f.size, "checking the SHA-256");
            let got = sha256(&part)?;
            if got != f.sha256 {
                std::fs::remove_file(&part)?;
                bail!("{}: wrong SHA-256 ({got}). The file was deleted. Start the download again", f.dest);
            }
            std::fs::rename(&part, &download)?;
        }
        if f.unpack {
            report(f.size, &format!("unpacking {}", f.dest));
            let status = Command::new("/usr/bin/tar")
                .arg("-xjf")
                .arg(&download)
                .arg("-C")
                .arg(models_dir)
                .status()
                .context("cannot run tar")?;
            if !status.success() {
                bail!("cannot unpack {}", download.display());
            }
            std::fs::remove_file(&download)?;
        }
        Ok(())
    }
}

/// curl failed because the internet cannot be reached: the host name has no
/// address (6), the connection failed (7), or the name does not resolve now.
fn is_offline(curl_code: Option<i32>, url: &str) -> bool {
    if matches!(curl_code, Some(6 | 7)) {
        return true;
    }
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    (host.as_str(), 443).to_socket_addrs().map(|mut a| a.next().is_none()).unwrap_or(true)
}

fn check_url(url: &str) -> Result<()> {
    let u = url::Url::parse(url)?;
    let host = u.host_str().unwrap_or_default();
    if u.scheme() != "https" || !ALLOWED_HOSTS.contains(&host) {
        bail!("refused model URL {url}: only https to {ALLOWED_HOSTS:?}");
    }
    Ok(())
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_urls_are_allowed() {
        for model in AsrModel::ALL {
            for spec in specs_for(model) {
                assert!(!spec.files.is_empty(), "{}", spec.name);
                for f in &spec.files {
                    check_url(&f.url).unwrap();
                    assert_eq!(f.sha256.len(), 64, "{}", f.dest);
                    assert!(f.sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{}", f.dest);
                    assert!(f.size > 0, "{}", f.dest);
                }
                // Every installed file is inside the model's own folder (or is it).
                assert!(!spec.root.is_empty() && !spec.root.contains('/'), "{}", spec.name);
                for p in &spec.installed {
                    assert!(p == &spec.root || p.starts_with(&format!("{}/", spec.root)), "{p} not in {}", spec.root);
                }
            }
        }
        // The speech models do not share a folder: deleting one keeps the others.
        let mut roots: Vec<String> = AsrModel::ALL.iter().map(|m| lm_asr::asr_spec(*m).root).collect();
        roots.extend(shared_specs().into_iter().map(|s| s.root));
        let count = roots.len();
        roots.sort();
        roots.dedup();
        assert_eq!(roots.len(), count);
        assert!(check_url("http://github.com/x").is_err());
        assert!(check_url("https://example.com/x").is_err());
    }

    #[test]
    fn sha256_of_known_text() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn summary_models_have_fixed_files() {
        let mut folders: Vec<String> = AsrModel::ALL.iter().map(|m| lm_asr::asr_spec(*m).root).collect();
        folders.extend(shared_specs().into_iter().map(|s| s.root));
        folders.push(OWN_MODELS_FOLDER.into());
        for m in SUMMARY_MODELS.iter().chain([&SEARCH_MODEL]) {
            let spec = m.spec();
            assert_eq!(spec.files.len(), 1);
            check_url(&spec.files[0].url).unwrap();
            assert_eq!(spec.files[0].sha256.len(), 64, "{}", m.id);
            assert!(spec.total_size() > 0 && !spec.root.contains('/'), "{}", m.id);
            folders.push(spec.root);
        }
        let count = folders.len();
        folders.sort();
        folders.dedup();
        assert_eq!(folders.len(), count, "two models share a folder");
    }

    #[test]
    fn summary_model_list_and_delete() {
        let home = tempfile::tempdir().unwrap();
        let mut s = Settings::defaults_for(&lm_core::AppPaths::with_root(home.path()));
        assert!(summary_problem(&s).unwrap().contains("No summary model is selected"));
        s.llm_model = "qwen3:8b".into();
        assert!(summary_problem(&s).unwrap().contains("Qwen 3 8B is not installed"));
        // A name from an older version that the app does not know.
        s.llm_model = "mistral:7b".into();
        let list = summary_models(&s);
        assert!(list.models.iter().any(|m| m.name == "mistral:7b" && m.selected && !m.installed && !m.in_catalog));
        // A file of the user, and a model of the list.
        let own = Path::new(&list.own_folder).to_path_buf();
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("mine.gguf"), b"x").unwrap();
        let m = lm_llm::models::summary_model("qwen3:4b").unwrap();
        std::fs::create_dir_all(m.path(&s.models_dir).parent().unwrap()).unwrap();
        std::fs::write(m.path(&s.models_dir), b"abc").unwrap();
        assert_eq!(installed_summary_models(&s), ["qwen3:4b", "mine.gguf"]);
        delete_summary_model(&s, "mine.gguf").unwrap();
        delete_summary_model(&s, "qwen3:4b").unwrap();
        delete_summary_model(&s, "../settings.toml").unwrap();
        assert!(installed_summary_models(&s).is_empty() && own.is_dir());
    }

    #[test]
    fn a_damaged_copy_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("blob"), dir.path().join("model/m.gguf"));
        std::fs::write(&from, b"abc").unwrap();
        assert!(copy_checked(&from, &"0".repeat(64), &to).is_err());
        assert_eq!(std::fs::read_dir(to.parent().unwrap()).unwrap().count(), 0);
        copy_checked(&from, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", &to).unwrap();
        assert!(to.is_file() && from.is_file());
    }

    fn fake_spec(root: &str, installed: &[&str]) -> ModelSpec {
        ModelSpec {
            name: "test",
            files: vec![RemoteFile {
                url: "https://huggingface.co/x".into(),
                sha256: "0".repeat(64),
                size: 1,
                dest: format!("{root}.tar.bz2"),
                unpack: true,
            }],
            installed: installed.iter().map(|s| s.to_string()).collect(),
            root: root.into(),
        }
    }

    #[test]
    fn delete_removes_only_the_model_folder() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("model-a")).unwrap();
        std::fs::write(d.join("model-a/x.onnx"), b"a").unwrap();
        std::fs::create_dir_all(d.join("model-b")).unwrap();
        std::fs::write(d.join("model-b/x.onnx"), b"b").unwrap();
        std::fs::create_dir_all(d.join(".downloads")).unwrap();
        std::fs::write(d.join(".downloads/model-a.tar.bz2.part"), b"part").unwrap();
        let a = fake_spec("model-a", &["model-a/x.onnx"]);
        assert!(a.is_installed(d));
        assert!(delete(d, &a).unwrap());
        assert!(!d.join("model-a").exists());
        assert!(!d.join(".downloads/model-a.tar.bz2.part").exists());
        assert!(d.join("model-b/x.onnx").is_file());
        // Again: nothing to delete, no error.
        assert!(!delete(d, &a).unwrap());
        // A root that leaves the models folder is refused.
        for bad in ["", "..", "../x", "a/b", ".downloads"] {
            assert!(delete(d, &fake_spec(bad, &[])).is_err(), "{bad}");
        }
    }

    #[test]
    fn host_without_address_means_offline() {
        assert!(is_offline(Some(6), "https://huggingface.co/x"));
        assert!(is_offline(Some(7), "https://huggingface.co/x"));
        // `.invalid` never resolves (RFC 2606).
        assert!(is_offline(Some(56), "https://no-such-host.invalid/x"));
    }
}
