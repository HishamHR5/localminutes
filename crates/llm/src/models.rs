//! Summary models: the list that the Models page offers, the search model,
//! and the folder for model files that the user adds.
//!
//! Each model is one GGUF file from Hugging Face, at a fixed revision with
//! its SHA-256. `lm_pipeline::models::Downloader` downloads it, only when
//! the user clicks Download (constraint 2).

use std::path::{Path, PathBuf};

use lm_core::models::{ModelSpec, hugging_face};

/// The user puts other model files (`.gguf`) into this folder.
pub const OWN_MODELS_FOLDER: &str = "summary-models";

/// One model file that the app offers.
pub struct SummaryModel {
    /// The name in the settings, for example `qwen3:8b`.
    pub id: &'static str,
    /// The name in texts, for example "Qwen 3 8B".
    pub title: &'static str,
    pub note: &'static str,
    pub recommended: bool,
    /// Longest context (tokens).
    pub context: u32,
    /// The folder in the models folder.
    folder: &'static str,
    repo: &'static str,
    revision: &'static str,
    file: &'static str,
    sha256: &'static str,
    pub size: u64,
    /// SHA-256 of the same model in Ollama. An existing copy on this Mac is
    /// then used, without a download. Only for files that were tested.
    pub ollama_sha256: Option<&'static str>,
}

/// The models that the app offers. All of them support tools (needed for
/// Ask) and structured output (needed for summaries). 2026-12-31.
pub const SUMMARY_MODELS: &[SummaryModel] = &[
    SummaryModel {
        id: "llama3.2:3b",
        title: "Llama 3.2 3B",
        note: "The smallest. For Macs with 8 GB memory. Short summaries.",
        recommended: false,
        context: 131_072,
        folder: "llama-3.2-3b",
        repo: "bartowski/Llama-3.2-3B-Instruct-GGUF",
        revision: "5ab33fa94d1d04e903623ae72c95d1696f09f9e8",
        file: "Llama-3.2-3B-Instruct-Q4_K_M.gguf",
        sha256: "6c1a2b41161032677be168d354123594c0e6e67d2b9227c84f296ad037c728ff",
        size: 2_019_377_696,
        ollama_sha256: None,
    },
    SummaryModel {
        id: "qwen3:4b",
        title: "Qwen 3 4B",
        note: "Small and fast. For Macs with 8 GB memory.",
        recommended: false,
        context: 40_960,
        folder: "qwen3-4b",
        repo: "Qwen/Qwen3-4B-GGUF",
        revision: "bc640142c66e1fdd12af0bd68f40445458f3869b",
        file: "Qwen3-4B-Q4_K_M.gguf",
        sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        size: 2_497_280_256,
        ollama_sha256: None,
    },
    SummaryModel {
        id: "gemma4:e4b",
        title: "Gemma 4 E4B",
        note: "Good summaries in many languages. Needs 16 GB memory.",
        recommended: false,
        context: 131_072,
        folder: "gemma-4-e4b",
        repo: "ggml-org/gemma-4-E4B-it-GGUF",
        revision: "8903cb408c7df39cde2ed15fac397e6d7be92951",
        file: "gemma-4-E4B-it-Q4_0.gguf",
        sha256: "a555b900214b477d8880e7832e0b8925e139b0159640036b09fe472b6f2097f2",
        size: 4_590_807_392,
        ollama_sha256: None,
    },
    SummaryModel {
        id: "llama3.1:8b",
        title: "Llama 3.1 8B",
        note: "Good English summaries. Needs 16 GB memory.",
        recommended: false,
        context: 131_072,
        folder: "llama-3.1-8b",
        repo: "bartowski/Meta-Llama-3.1-8B-Instruct-GGUF",
        revision: "bf5b95e96dac0462e2a09145ec66cae9a3f12067",
        file: "Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf",
        sha256: "7b064f5842bf9532c91456deda288a1b672397a54fa729aa665952863033557c",
        size: 4_920_739_232,
        ollama_sha256: None,
    },
    SummaryModel {
        id: "qwen3:8b",
        title: "Qwen 3 8B",
        note: "Good summaries in many languages. Needs 16 GB memory.",
        recommended: true,
        context: 40_960,
        folder: "qwen3-8b",
        repo: "Qwen/Qwen3-8B-GGUF",
        revision: "7c41481f57cb95916b40956ab2f0b139b296d974",
        file: "Qwen3-8B-Q4_K_M.gguf",
        sha256: "d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785",
        size: 5_027_783_488,
        ollama_sha256: Some("a3de86cd1c132c822487ededd47a324c50491393e6565cd14bafa40d0b8e686f"),
    },
    SummaryModel {
        id: "qwen3:14b",
        title: "Qwen 3 14B",
        note: "The best summaries. Slower. Needs 24 GB memory or more.",
        recommended: false,
        context: 40_960,
        folder: "qwen3-14b",
        repo: "Qwen/Qwen3-14B-GGUF",
        revision: "530227a7d994db8eca5ab5ced2fb692b614357fd",
        file: "Qwen3-14B-Q4_K_M.gguf",
        sha256: "500a8806e85ee9c83f3ae08420295592451379b4f8cf2d0f41c15dffeb6b81f0",
        size: 9_001_752_960,
        ollama_sha256: None,
    },
];

/// The search model (text vectors for "search by meaning").
pub const SEARCH_MODEL: SummaryModel = SummaryModel {
    id: "nomic-embed-text",
    title: "Nomic Embed Text",
    note: "Needed for search by meaning. Small.",
    recommended: false,
    context: 2_048,
    folder: "nomic-embed-text",
    repo: "nomic-ai/nomic-embed-text-v1.5-GGUF",
    revision: "0188c9bf409793f810680a5a431e7b899c46104c",
    file: "nomic-embed-text-v1.5.f16.gguf",
    sha256: "f7af6f66802f4df86eda10fe9bbcfc75c39562bed48ef6ace719a251cf1c2fdb",
    size: 274_290_560,
    ollama_sha256: Some("970aa74c0a90ef7482477cf803618e776e173c007bf957f635f1015bfcfef0e6"),
};

impl SummaryModel {
    pub fn spec(&self) -> ModelSpec {
        let (files, installed) = hugging_face(self.repo, self.revision, self.folder, &[(self.file, self.sha256, self.size)]);
        ModelSpec { name: self.title, files, installed, root: self.folder.into() }
    }

    pub fn path(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(self.folder).join(self.file)
    }
}

/// `true` when two names are the same model. `x` and `x:latest` are the same
/// (settings of versions that used Ollama).
pub fn same_model(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(":latest").to_ascii_lowercase();
    norm(a) == norm(b)
}

/// A summary model of the app's list.
pub fn summary_model(name: &str) -> Option<&'static SummaryModel> {
    SUMMARY_MODELS.iter().find(|m| same_model(m.id, name))
}

/// A summary model or the search model of the app's list.
pub fn catalog_model(name: &str) -> Option<&'static SummaryModel> {
    static SEARCH: SummaryModel = SEARCH_MODEL;
    if same_model(SEARCH.id, name) { Some(&SEARCH) } else { summary_model(name) }
}

/// The name of a file that the user added: one file name that ends in
/// `.gguf`, with no folder.
pub fn is_own_model(name: &str) -> bool {
    let name = name.trim();
    name.to_ascii_lowercase().ends_with(".gguf") && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

/// The files that the user added: `(name, size)`, in name order.
pub fn own_models(models_dir: &Path) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = std::fs::read_dir(models_dir.join(OWN_MODELS_FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let meta = std::fs::metadata(e.path()).ok()?;
            (meta.is_file() && is_own_model(&name)).then_some((name, meta.len()))
        })
        .collect();
    out.sort();
    out
}

/// The file of an installed model, or `None`.
pub fn installed_path(models_dir: &Path, name: &str) -> Option<PathBuf> {
    let path = match catalog_model(name) {
        Some(m) => m.path(models_dir),
        None if is_own_model(name) => models_dir.join(OWN_MODELS_FOLDER).join(name.trim()),
        None => return None,
    };
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(same_model("nomic-embed-text", "nomic-embed-text:latest"));
        assert!(!same_model("qwen3:8b", "qwen3:4b"));
        assert_eq!(summary_model(" qwen3:8b ").map(|m| m.title), Some("Qwen 3 8B"));
        assert!(summary_model("nomic-embed-text").is_none() && catalog_model("nomic-embed-text").is_some());
        assert_eq!(SUMMARY_MODELS.iter().filter(|m| m.recommended).count(), 1);
        for ok in ["My Model-Q4.gguf", "x.GGUF"] {
            assert!(is_own_model(ok), "{ok}");
        }
        for bad in ["", "x", "../x.gguf", "a/b.gguf", ".x.gguf", "x.gguf.part"] {
            assert!(!is_own_model(bad), "{bad}");
        }
    }

    #[test]
    fn finds_installed_models() {
        let dir = std::env::temp_dir().join(format!("lm-models-{}", uuid::Uuid::new_v4()));
        assert_eq!(installed_path(&dir, "qwen3:8b"), None);
        let own = dir.join(OWN_MODELS_FOLDER);
        std::fs::create_dir_all(&own).unwrap();
        for f in ["b.gguf", "a.gguf", "note.txt"] {
            std::fs::write(own.join(f), b"x").unwrap();
        }
        assert_eq!(own_models(&dir), [("a.gguf".to_string(), 1), ("b.gguf".to_string(), 1)]);
        assert_eq!(installed_path(&dir, "a.gguf"), Some(own.join("a.gguf")));
        assert_eq!(installed_path(&dir, "../summary-models/a.gguf"), None);
        let m = summary_model("qwen3:8b").unwrap();
        std::fs::create_dir_all(dir.join(m.folder)).unwrap();
        std::fs::write(m.path(&dir), b"x").unwrap();
        assert_eq!(installed_path(&dir, "qwen3:8b"), Some(m.path(&dir)));
        assert!(m.spec().is_installed(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
