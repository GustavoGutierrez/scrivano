//! The models Scrivano knows how to download: what each one is, where it comes from
//! (a Hugging Face repository pinned to one commit) and how to check the file.
//!
//! Every entry was verified against the Hugging Face API: the commit is the repository's
//! `sha`, and `bytes` / `sha256` are the file's LFS size and `oid` at that commit. A
//! download is accepted only when both match.

/// What a model is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelKind {
    /// Turns speech into text.
    Speech,
    /// Writes and answers in text (the built-in AI, part B).
    Text,
}

/// The engine that runs a model file. New engines (Parakeet over ONNX, …) are added
/// here; the rest of the app only matches on the ones it can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Engine {
    /// whisper.cpp GGML files (`ggml-*.bin`).
    WhisperCpp,
    /// llama.cpp GGUF files (`*.gguf`).
    LlamaCpp,
}

impl Engine {
    /// The kind of model this engine runs.
    pub fn kind(self) -> ModelKind {
        match self {
            Engine::WhisperCpp => ModelKind::Speech,
            Engine::LlamaCpp => ModelKind::Text,
        }
    }
}

/// Where a model sits among the others of its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// The default: the best balance of quality and speed.
    Recommended,
    /// Better quality, larger and slower.
    Quality,
    /// For machines with little memory and no graphics card.
    Light,
    /// Shipped by older versions: recognised when installed, never offered.
    Legacy,
}

/// One downloadable model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogModel {
    /// Stable identifier (settings, measurements).
    pub id: &'static str,
    /// Name people read, in Spanish (see [`CatalogModel::display_name`]).
    pub name: &'static str,
    /// [`name`](Self::name) in English.
    pub name_en: &'static str,
    /// One sentence in plain Spanish (see [`CatalogModel::description`]).
    pub about: &'static str,
    /// [`about`](Self::about) in English.
    pub about_en: &'static str,
    pub engine: Engine,
    pub tier: Tier,
    /// Hugging Face repository (`owner/name`).
    pub repo: &'static str,
    /// The repository commit the file is pinned to.
    pub commit: &'static str,
    /// File name in the repository (and on disk).
    pub file: &'static str,
    /// Exact size in bytes.
    pub bytes: u64,
    /// SHA-256 of the file (the Hugging Face LFS `oid`), lowercase hex.
    pub sha256: &'static str,
    /// SPDX license identifier.
    pub license: &'static str,
    /// Memory the model needs to run comfortably, in bytes.
    pub min_ram: u64,
}

const GB: u64 = 1_000_000_000;

impl CatalogModel {
    pub fn kind(&self) -> ModelKind {
        self.engine.kind()
    }

    /// HTTPS address of the pinned file.
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.commit, self.file
        )
    }

    /// Offered for download (legacy entries are only recognised).
    pub fn listed(&self) -> bool {
        self.tier != Tier::Legacy
    }

    /// Name in the interface language.
    pub fn display_name(&self) -> &'static str {
        match crate::i18n::lang() {
            crate::i18n::Lang::Es => self.name,
            crate::i18n::Lang::En => self.name_en,
        }
    }

    /// One plain sentence about the model, in the interface language.
    pub fn description(&self) -> &'static str {
        match crate::i18n::lang() {
            crate::i18n::Lang::Es => self.about,
            crate::i18n::Lang::En => self.about_en,
        }
    }

    /// "MIT", "Apache 2.0": the license for people.
    pub fn license_label(&self) -> String {
        match self.license {
            "apache-2.0" => "Apache 2.0".to_string(),
            "mit" => "MIT".to_string(),
            other => other.to_string(),
        }
    }
}

/// Every known model, by kind, the recommended one first.
pub const CATALOG: [CatalogModel; 7] = [
    CatalogModel {
        id: "whisper-large-v3-turbo-q5_0",
        name: "Large v3 Turbo",
        name_en: "Large v3 Turbo",
        about: "Muy preciso y rápido. La mejor opción para casi todos los equipos.", // i18n-ignore
        about_en: "Very accurate and fast. The best choice for almost any computer.",
        engine: Engine::WhisperCpp,
        tier: Tier::Recommended,
        repo: "ggerganov/whisper.cpp",
        commit: "5359861c739e955e79d9a303bcbc70fb988958b1",
        file: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        license: "mit",
        min_ram: 4 * GB,
    },
    CatalogModel {
        id: "whisper-large-v3-turbo-q8_0",
        name: "Large v3 Turbo (máxima calidad)", // i18n-ignore
        name_en: "Large v3 Turbo (best quality)",
        about: "Algo más fiel que el recomendado, pero ocupa más y tarda un poco más.", // i18n-ignore
        about_en: "A bit more faithful than the recommended one, but larger and a little slower.",
        engine: Engine::WhisperCpp,
        tier: Tier::Quality,
        repo: "ggerganov/whisper.cpp",
        commit: "5359861c739e955e79d9a303bcbc70fb988958b1",
        file: "ggml-large-v3-turbo-q8_0.bin",
        bytes: 874_188_075,
        sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1", // i18n-ignore
        license: "mit",
        min_ram: 6 * GB,
    },
    CatalogModel {
        id: "whisper-small-q5_1",
        name: "Small",
        name_en: "Small",
        about: "Ligero, para equipos con poca memoria y sin tarjeta gráfica. Comete más errores.", // i18n-ignore
        about_en: "Light, for computers with little memory and no graphics card. Makes more mistakes.",
        engine: Engine::WhisperCpp,
        tier: Tier::Light,
        repo: "ggerganov/whisper.cpp",
        commit: "5359861c739e955e79d9a303bcbc70fb988958b1",
        file: "ggml-small-q5_1.bin",
        bytes: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        license: "mit",
        min_ram: 2 * GB,
    },
    CatalogModel {
        id: "whisper-medium-q5_0",
        name: "Medium",
        name_en: "Medium",
        about: "El modelo de versiones anteriores de Scrivano.", // i18n-ignore
        about_en: "The model used by earlier versions of Scrivano.",
        engine: Engine::WhisperCpp,
        tier: Tier::Legacy,
        repo: "ggerganov/whisper.cpp",
        commit: "5359861c739e955e79d9a303bcbc70fb988958b1",
        file: "ggml-medium-q5_0.bin",
        bytes: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        license: "mit",
        min_ram: 4 * GB,
    },
    CatalogModel {
        id: "qwen3.5-4b-q4_k_m",
        name: "Qwen 3.5 4B",
        name_en: "Qwen 3.5 4B",
        about: "Buen equilibrio entre calidad y velocidad para resúmenes y tareas. Necesita unos 5 GB de memoria.", // i18n-ignore
        about_en: "Good balance of quality and speed for summaries and tasks. Needs about 5 GB of memory.",
        engine: Engine::LlamaCpp,
        tier: Tier::Recommended,
        repo: "unsloth/Qwen3.5-4B-GGUF",
        commit: "e87f176479d0855a907a41277aca2f8ee7a09523",
        file: "Qwen3.5-4B-Q4_K_M.gguf",
        bytes: 2_740_937_888,
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        license: "apache-2.0",
        min_ram: 7 * GB,
    },
    CatalogModel {
        id: "gemma-4-e4b-it-q4_k_m",
        name: "Gemma 4 E4B",
        name_en: "Gemma 4 E4B",
        about: "Redacta bien e inventa menos, pero ocupa más: unos 5 GB en la tarjeta gráfica u 8 GB de memoria.", // i18n-ignore
        about_en: "Writes well and makes up less, but is larger: about 5 GB on the graphics card or 8 GB of memory.",
        engine: Engine::LlamaCpp,
        tier: Tier::Quality,
        repo: "unsloth/gemma-4-E4B-it-GGUF",
        commit: "bfc15c382204943c3a8fff0c750b94ae2364d7a3",
        file: "gemma-4-E4B-it-Q4_K_M.gguf",
        bytes: 4_977_171_584,
        sha256: "85a896a047553e842f25297ee5b031d64ff30147d9c4af17b1e4b394cd1fab87",
        license: "apache-2.0",
        min_ram: 12 * GB,
    },
    CatalogModel {
        id: "qwen3.5-2b-q4_k_m",
        name: "Qwen 3.5 2B",
        name_en: "Qwen 3.5 2B",
        about: "Ligero, para equipos con menos de 8 GB de memoria. Comete más errores.", // i18n-ignore
        about_en: "Light, for computers with less than 8 GB of memory. Makes more mistakes.",
        engine: Engine::LlamaCpp,
        tier: Tier::Light,
        repo: "unsloth/Qwen3.5-2B-GGUF",
        commit: "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        bytes: 1_280_835_840,
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        license: "apache-2.0",
        min_ram: 4 * GB,
    },
];

/// The model with this identifier.
pub fn by_id(id: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.id == id)
}

/// The model stored under this file name.
pub fn by_file(file: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.file == file)
}

/// Models of `kind`, in catalog order (recommended first), legacy ones included.
pub fn of_kind(kind: ModelKind) -> impl Iterator<Item = &'static CatalogModel> {
    CATALOG.iter().filter(move |m| m.kind() == kind)
}

/// The default model of `kind`.
pub fn recommended(kind: ModelKind) -> &'static CatalogModel {
    of_kind(kind)
        .find(|m| m.tier == Tier::Recommended)
        .unwrap_or(&CATALOG[0])
}

/// Order in which installed speech models are preferred when none is chosen: the
/// recommended, then the higher quality one, the legacy one and the light one.
pub fn speech_preference(model: &CatalogModel) -> u8 {
    match model.tier {
        Tier::Recommended => 0,
        Tier::Quality => 1,
        Tier::Legacy => 2,
        Tier::Light => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_pinned_to_a_commit_with_a_full_sha256() {
        for model in &CATALOG {
            assert_eq!(model.commit.len(), 40, "{}", model.id);
            assert!(model.commit.chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(model.sha256.len(), 64, "{}", model.id);
            assert!(model
                .sha256
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
            assert!(model.bytes > 100_000_000, "{}", model.id);
            assert!(!model.license.is_empty());
        }
    }

    #[test]
    fn urls_are_https_and_pinned_to_the_commit_not_a_branch() {
        let turbo = by_id("whisper-large-v3-turbo-q5_0").expect("turbo");
        assert_eq!(
            turbo.url(),
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/\
             5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin"
        );
        for model in &CATALOG {
            let url = model.url();
            assert!(url.starts_with("https://huggingface.co/"), "{url}");
            assert!(!url.contains("/resolve/main/"), "{url}");
        }
    }

    #[test]
    fn ids_and_files_are_unique() {
        for (i, a) in CATALOG.iter().enumerate() {
            for b in &CATALOG[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.file, b.file);
            }
        }
    }

    #[test]
    fn engines_match_file_formats() {
        for model in &CATALOG {
            match model.engine {
                Engine::WhisperCpp => assert!(model.file.starts_with("ggml-")),
                Engine::LlamaCpp => assert!(model.file.ends_with(".gguf")),
            }
        }
    }

    #[test]
    fn the_recommended_models_are_turbo_and_qwen_4b() {
        assert_eq!(
            recommended(ModelKind::Speech).file,
            "ggml-large-v3-turbo-q5_0.bin"
        );
        assert_eq!(recommended(ModelKind::Text).file, "Qwen3.5-4B-Q4_K_M.gguf");
        assert_eq!(of_kind(ModelKind::Speech).count(), 4);
        assert_eq!(of_kind(ModelKind::Text).count(), 3);
    }

    #[test]
    fn the_legacy_medium_model_is_recognised_but_not_offered() {
        let medium = by_file("ggml-medium-q5_0.bin").expect("medium");
        assert!(!medium.listed());
        assert_eq!(medium.bytes, 539_212_467);
        assert!(by_file("ggml-large-v3-turbo-q5_0.bin").is_some_and(|m| m.listed()));
        assert_eq!(by_file("ggml-unknown.bin"), None);
    }

    #[test]
    fn installed_speech_models_prefer_turbo() {
        let mut models: Vec<_> = of_kind(ModelKind::Speech).collect();
        models.sort_by_key(|m| speech_preference(m));
        let order: Vec<_> = models.iter().map(|m| m.file).collect();
        assert_eq!(
            order,
            [
                "ggml-large-v3-turbo-q5_0.bin",
                "ggml-large-v3-turbo-q8_0.bin",
                "ggml-medium-q5_0.bin",
                "ggml-small-q5_1.bin"
            ]
        );
    }

    #[test]
    fn licenses_read_well() {
        assert_eq!(CATALOG[0].license_label(), "MIT");
        assert_eq!(
            by_id("qwen3.5-4b-q4_k_m").expect("qwen").license_label(),
            "Apache 2.0"
        );
    }
}
