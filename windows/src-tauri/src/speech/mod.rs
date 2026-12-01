// Speech to text on this computer: NVIDIA's Parakeet (25 languages) through
// sherpa-onnx, and the small models that tell the voices of a call apart. The
// Mac runs the same Parakeet through FluidAudio (ParakeetEngine.swift).
//
// Nothing is downloaded until the user clicks Download in Coucou → Settings.
// The files come from Hugging Face at a pinned revision, are checked against
// their SHA-256 and kept in %LOCALAPPDATA%\Coucou\Models (Windows) or
// ~/.local/share/coucou/Models (Linux). From then on everything runs offline.

pub mod audio;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineTransducerModelConfig,
};
use tauri::{AppHandle, Emitter};

use crate::notes::builder::{TimedWord, Turn};

/// Every model works on 16 kHz mono.
pub const SAMPLE_RATE: u32 = 16_000;

struct ModelFile {
    /// Nome do arquivo no disco.
    name: &'static str,
    /// Nome do modelo, para mostrar (nome próprio: não se traduz).
    label: &'static str,
    /// Papel do arquivo: "recognition", "segmentation" ou "embedding".
    role: &'static str,
    /// Revisão fixa do repositório no Hugging Face (a mesma que está na URL).
    revision: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

/// A set of files downloaded together.
pub struct ModelSet {
    pub id: &'static str,
    /// Nome para mostrar (nomes próprios, fora de `t`).
    name: &'static str,
    version: &'static str,
    /// "recognition", "diarization" ou "embedding".
    role: &'static str,
    files: &'static [ModelFile],
}

impl ModelSet {
    pub fn dir(&self) -> PathBuf {
        models_dir().join(self.id)
    }

    fn path(&self, name: &str) -> String {
        self.dir().join(name).to_string_lossy().to_string()
    }

    /// Esse arquivo do conjunto está lá com o tamanho certo.
    fn has(&self, name: &str) -> bool {
        self.files.iter().any(|f| f.name == name && std::fs::metadata(self.dir().join(f.name)).map(|m| m.len() == f.size).unwrap_or(false))
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Every file is there with its size (the hash was checked when it came in).
    pub fn is_present(&self) -> bool {
        self.files.iter().all(|f| std::fs::metadata(self.dir().join(f.name)).map(|m| m.len() == f.size).unwrap_or(false))
    }
}

/// Parakeet TDT 0.6B v3, int8: the dictation and the calls' words (about 670 MB).
pub static PARAKEET: ModelSet = ModelSet {
    id: "parakeet-tdt-0.6b-v3-int8",
    name: "Parakeet TDT 0.6B v3 int8",
    version: "v3",
    role: "recognition",
    files: &[
        ModelFile {
            name: "encoder.int8.onnx",
            label: "Parakeet TDT 0.6B v3",
            role: "recognition",
            revision: "2bda32ec70b097a55adaa07d9a7173915b43cc78",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/encoder.int8.onnx",
            size: 652_184_281,
            sha256: "acfc2b4456377e15d04f0243af540b7fe7c992f8d898d751cf134c3a55fd2247",
        },
        ModelFile {
            name: "decoder.int8.onnx",
            label: "Parakeet TDT 0.6B v3",
            role: "recognition",
            revision: "2bda32ec70b097a55adaa07d9a7173915b43cc78",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/decoder.int8.onnx",
            size: 11_845_275,
            sha256: "179e50c43d1a9de79c8a24149a2f9bac6eb5981823f2a2ed88d655b24248db4e",
        },
        ModelFile {
            name: "joiner.int8.onnx",
            label: "Parakeet TDT 0.6B v3",
            role: "recognition",
            revision: "2bda32ec70b097a55adaa07d9a7173915b43cc78",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/joiner.int8.onnx",
            size: 6_355_277,
            sha256: "3164c13fc2821009440d20fcb5fdc78bff28b4db2f8d0f0b329101719c0948b3",
        },
        ModelFile {
            name: "tokens.txt",
            label: "Parakeet TDT 0.6B v3",
            role: "recognition",
            revision: "2bda32ec70b097a55adaa07d9a7173915b43cc78",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/tokens.txt",
            size: 93_939,
            sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        },
    ],
};

/// pyannote's segmentation and a speaker embedding model: who speaks when, in a
/// call (about 30 MB).
pub static DIARIZER: ModelSet = ModelSet {
    id: "diarizer",
    name: "pyannote-segmentation-3-0 int8 + 3D-Speaker CampPlus",
    version: "3.0",
    role: "diarization",
    files: &[
        ModelFile {
            name: "segmentation.int8.onnx",
            label: "pyannote-segmentation-3-0 int8",
            role: "segmentation",
            revision: "9403a6902bb58e3d5ae8c7e77c3422de279db2e0",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/9403a6902bb58e3d5ae8c7e77c3422de279db2e0/model.int8.onnx",
            size: 1_540_506,
            sha256: "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d",
        },
        ModelFile {
            name: "embedding.onnx",
            label: "3D-Speaker CampPlus (zh+en)",
            role: "embedding",
            revision: "0743f301363dec56491a490f6d6cbc9d67f9a3bf",
            url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
            size: 28_281_164,
            sha256: "aa3cfc16963a10586a9393f5035d6d6b57e98d358b347f80c2a30bf4f00ceba2",
        },
    ],
};

/// Embedding alternativo: WeSpeaker CAM++ LM (inglês). Baixado só se escolhido.
pub static EMBED_WESPEAKER: ModelSet = ModelSet {
    id: "embedding-wespeaker-en-campplus-lm",
    name: "WeSpeaker CAM++ LM",
    version: "voxceleb",
    role: "embedding",
    files: &[ModelFile {
        name: "wespeaker_en_voxceleb_CAM++_LM.onnx",
        label: "WeSpeaker CAM++ LM (en)",
        role: "embedding",
        revision: "0743f301363dec56491a490f6d6cbc9d67f9a3bf",
        url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf/wespeaker_en_voxceleb_CAM++_LM.onnx",
        size: 29_292_687,
        sha256: "e197af7e9d473030cf486b3124149a19bf37014d0e4485e4c70c483b0ec10cb2",
    }],
};

/// Embedding de qualidade maior: NVIDIA TitaNet Small (inglês). Baixado só se escolhido.
pub static EMBED_TITANET: ModelSet = ModelSet {
    id: "embedding-titanet-small",
    name: "NVIDIA TitaNet Small",
    version: "small",
    role: "embedding",
    files: &[ModelFile {
        name: "nemo_en_titanet_small.onnx",
        label: "NVIDIA TitaNet Small (en)",
        role: "embedding",
        revision: "0743f301363dec56491a490f6d6cbc9d67f9a3bf",
        url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf/nemo_en_titanet_small.onnx",
        size: 40_257_283,
        sha256: "ad4a1802485d8b34c722d2a9d04249662f2ece5d28a7a039063ca22f515a789e",
    }],
};

/// Todos os conjuntos, na ordem em que aparecem na tela.
fn all_sets() -> [&'static ModelSet; 4] {
    [&PARAKEET, &DIARIZER, &EMBED_WESPEAKER, &EMBED_TITANET]
}

/// O modelo de voz (embedding) que separa as pessoas. Reverb fica de fora: licença não comercial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum Embedding {
    /// 3D-Speaker CampPlus zh+en: o que já vinha no diarizador.
    #[default]
    #[serde(rename = "campplus_zh_en")]
    CampplusZhEn,
    #[serde(rename = "wespeaker_en_CAMpp_LM")]
    WespeakerEn,
    /// Alta qualidade, o maior dos três.
    #[serde(rename = "titanet_small")]
    TitanetSmall,
}

/// Um nome desconhecido (prefs.json de outra versão) vira o padrão: o erro não pode
/// jogar fora as outras preferências, que são lidas juntas.
impl<'de> Deserialize<'de> for Embedding {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(d)?.as_str() {
            "wespeaker_en_CAMpp_LM" => Embedding::WespeakerEn,
            "titanet_small" => Embedding::TitanetSmall,
            _ => Embedding::CampplusZhEn,
        })
    }
}

impl Embedding {
    pub const ALL: [Embedding; 3] = [Embedding::CampplusZhEn, Embedding::WespeakerEn, Embedding::TitanetSmall];

    /// Conjunto e arquivo do modelo no disco.
    fn file(self) -> (&'static ModelSet, &'static str) {
        match self {
            Embedding::CampplusZhEn => (&DIARIZER, "embedding.onnx"),
            Embedding::WespeakerEn => (&EMBED_WESPEAKER, "wespeaker_en_voxceleb_CAM++_LM.onnx"),
            Embedding::TitanetSmall => (&EMBED_TITANET, "nemo_en_titanet_small.onnx"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Embedding::CampplusZhEn => "3D-Speaker CampPlus (zh+en)",
            Embedding::WespeakerEn => "WeSpeaker CAM++ LM (en)",
            Embedding::TitanetSmall => "NVIDIA TitaNet Small (en)",
        }
    }

    /// Limiar inicial de cada modelo. Só o do CampPlus (0.7) foi medido aqui; os
    /// outros dois são pontos de partida, para ajustar com o controle de sensibilidade.
    pub fn default_threshold(self) -> f32 {
        match self {
            Embedding::CampplusZhEn => 0.7,
            Embedding::WespeakerEn => 0.6,
            Embedding::TitanetSmall => 0.6,
        }
    }

    pub fn is_present(self) -> bool {
        let (set, file) = self.file();
        set.has(file)
    }
}

/// Os limites aceitos para o limiar de agrupamento das vozes.
pub const THRESHOLD_MIN: f32 = 0.3;
pub const THRESHOLD_MAX: f32 = 0.95;
/// Máximo de pessoas que se pode pedir.
pub const SPEAKERS_MAX: i32 = 10;

/// O que o usuário escolheu para separar as vozes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiarizeOpts {
    /// -1 = o número de pessoas é descoberto; 1 a 10 = esse número.
    pub speakers: i32,
    /// Quanto mais alto, mais as vozes parecidas se fundem (0.3 a 0.95).
    pub threshold: f32,
    pub embedding: Embedding,
}

impl Default for DiarizeOpts {
    fn default() -> Self {
        Self { speakers: -1, threshold: 0.7, embedding: Embedding::default() }
    }
}

impl DiarizeOpts {
    /// Valores fora do intervalo (um prefs.json editado à mão, NaN) voltam para
    /// algo válido: threshold preso a 0.3–0.95, pessoas fora de 1–10 viram automático.
    pub fn sanitized(self) -> Self {
        let threshold = if self.threshold.is_finite() { self.threshold.clamp(THRESHOLD_MIN, THRESHOLD_MAX) } else { 0.7 };
        let speakers = if (1..=SPEAKERS_MAX).contains(&self.speakers) { self.speakers } else { -1 };
        Self { speakers, threshold, embedding: self.embedding }
    }
}

pub fn models_dir() -> PathBuf {
    crate::settings::local_dir().join("Models")
}

// ── Download state ────────────────────────────────────────────────────────────

/// What the Settings page shows about the models.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum ModelState {
    Missing,
    Downloading { fraction: f64 },
    Ready,
    Failed { error: String },
    /// O SHA-256 de algum arquivo não confere (achado por "Verificar").
    Corrupt { files: Vec<String> },
}

/// Um arquivo de um conjunto, como a tela mostra.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub name: String,
    pub label: String,
    pub role: String,
    pub revision: String,
    pub size: u64,
    pub sha256: String,
    pub present: bool,
    /// O hash foi conferido nesta sessão (ao baixar ou em "Verificar").
    pub verified: bool,
    pub path: String,
}

/// Um conjunto de modelos: o que é, de onde veio, em que estado está.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Revisões fixas dos repositórios (curtas, sem repetir).
    pub revision: String,
    pub role: String,
    pub files: Vec<FileInfo>,
    pub state: ModelState,
    pub total_size: u64,
}

/// Uma opção de embedding, para o seletor.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingInfo {
    pub id: Embedding,
    pub name: String,
    pub set_id: String,
    pub default_threshold: f32,
    pub present: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsStatus {
    pub parakeet: ModelState,
    /// Size of the whole download in MB, both sets.
    pub download_mb: u64,
    /// Cada conjunto, com seus arquivos (campo novo: o antigo continua igual).
    pub sets: Vec<ModelInfo>,
    pub embeddings: Vec<EmbeddingInfo>,
}

struct Downloads {
    running: bool,
    fraction: f64,
    error: Option<String>,
    /// Arquivos que "Verificar" achou com hash errado, por id de conjunto.
    bad: HashMap<&'static str, Vec<String>>,
    /// "conjunto/arquivo" cujo hash foi conferido nesta sessão.
    verified: HashSet<String>,
    /// Conjunto de embedding escolhido que entra no próximo download.
    extra: Option<&'static ModelSet>,
}

fn downloads() -> &'static Mutex<Downloads> {
    static D: OnceLock<Mutex<Downloads>> = OnceLock::new();
    D.get_or_init(|| {
        Mutex::new(Downloads { running: false, fraction: 0.0, error: None, bad: HashMap::new(), verified: HashSet::new(), extra: None })
    })
}

/// Estado de um conjunto sozinho.
fn set_state(d: &Downloads, set: &ModelSet) -> ModelState {
    let in_download = std::ptr::eq(set, &PARAKEET) || std::ptr::eq(set, &DIARIZER) || d.extra.is_some_and(|x| std::ptr::eq(x, set));
    if d.running && in_download && !set.is_present() {
        ModelState::Downloading { fraction: d.fraction }
    } else if let Some(files) = d.bad.get(set.id).filter(|f| !f.is_empty()) {
        ModelState::Corrupt { files: files.clone() }
    } else if set.is_present() {
        ModelState::Ready
    } else if let Some(error) = &d.error {
        ModelState::Failed { error: error.clone() }
    } else {
        ModelState::Missing
    }
}

fn short(revision: &str) -> &str {
    &revision[..revision.len().min(8)]
}

fn info(d: &Downloads, set: &ModelSet) -> ModelInfo {
    let mut revisions: Vec<&str> = Vec::new();
    for f in set.files {
        if !revisions.contains(&short(f.revision)) {
            revisions.push(short(f.revision));
        }
    }
    ModelInfo {
        id: set.id.into(),
        name: set.name.into(),
        version: set.version.into(),
        revision: revisions.join(" + "),
        role: set.role.into(),
        files: set
            .files
            .iter()
            .map(|f| FileInfo {
                name: f.name.into(),
                label: f.label.into(),
                role: f.role.into(),
                revision: f.revision.into(),
                size: f.size,
                sha256: f.sha256.into(),
                present: set.has(f.name),
                verified: d.verified.contains(&format!("{}/{}", set.id, f.name)),
                path: set.path(f.name),
            })
            .collect(),
        state: set_state(d, set),
        total_size: set.total_size(),
    }
}

/// Both sets count as one download: dictation and the Notetaker are ready together.
pub fn status() -> ModelsStatus {
    let d = downloads().lock().unwrap();
    // `parakeet` não mostra "corrompido": a ditação continua funcionando e a tela antiga
    // não conhece esse estado. Ele aparece em `sets`, por conjunto.
    let parakeet = if d.running {
        ModelState::Downloading { fraction: d.fraction }
    } else if PARAKEET.is_present() && DIARIZER.is_present() {
        ModelState::Ready
    } else if let Some(error) = &d.error {
        ModelState::Failed { error: error.clone() }
    } else {
        ModelState::Missing
    };
    ModelsStatus {
        parakeet,
        download_mb: (PARAKEET.total_size() + DIARIZER.total_size()) / 1_000_000,
        sets: all_sets().iter().map(|s| info(&d, s)).collect(),
        embeddings: Embedding::ALL
            .iter()
            .map(|e| EmbeddingInfo {
                id: *e,
                name: e.name().into(),
                set_id: e.file().0.id.into(),
                default_threshold: e.default_threshold(),
                present: e.is_present(),
            })
            .collect(),
    }
}

/// SHA-256 de um arquivo, em hexadecimal; lê aos poucos, sem carregar tudo na memória.
fn sha256_of(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// "Verificar": refaz o hash dos arquivos presentes (de um conjunto, ou de todos) e
/// marca os que não conferem. Bloqueante (o Parakeet tem 670 MB): chame fora da UI.
pub fn verify(app: &AppHandle, set_id: Option<&str>) {
    for set in all_sets().into_iter().filter(|s| set_id.is_none_or(|id| id == s.id)) {
        let mut bad = Vec::new();
        let mut checked = Vec::new();
        for f in set.files.iter().filter(|f| set.has(f.name)) {
            match sha256_of(&set.dir().join(f.name)) {
                Ok(hex) if hex == f.sha256 => checked.push(format!("{}/{}", set.id, f.name)),
                _ => bad.push(f.name.to_string()),
            }
        }
        let mut d = downloads().lock().unwrap();
        d.verified.retain(|k| !k.starts_with(&format!("{}/", set.id)));
        d.verified.extend(checked);
        if bad.is_empty() {
            d.bad.remove(set.id);
        } else {
            crate::log::line(format!("speech models: {} does not match its SHA-256: {}", set.id, bad.join(", ")));
            d.bad.insert(set.id, bad);
        }
    }
    emit_status(app);
}

/// Escolhe o embedding que o próximo download deve incluir (além dos dois conjuntos de sempre).
pub fn want_embedding(e: Embedding) {
    let set = e.file().0;
    downloads().lock().unwrap().extra = if std::ptr::eq(set, &DIARIZER) { None } else { Some(set) };
}

pub fn is_ready() -> bool {
    PARAKEET.is_present()
}

fn emit_status(app: &AppHandle) {
    let _ = app.emit("speech-models", status());
    crate::voice::sync(app);
}

/// Downloads what is missing, with the progress in `speech-models` events.
pub fn download(app: AppHandle) {
    {
        let mut d = downloads().lock().unwrap();
        if d.running {
            return;
        }
        d.running = true;
        d.fraction = 0.0;
        d.error = None;
    }
    emit_status(&app);
    tauri::async_runtime::spawn(async move {
        let result = download_all(&app).await;
        {
            let mut d = downloads().lock().unwrap();
            d.running = false;
            if let Err(err) = &result {
                d.error = Some(err.clone());
            }
        }
        match result {
            Ok(()) => {
                crate::log::line("speech models downloaded");
                preload();
            }
            Err(err) => crate::log::line(format!("speech models download failed: {err}")),
        }
        emit_status(&app);
    });
}

async fn download_all(app: &AppHandle) -> Result<(), String> {
    let extra = downloads().lock().unwrap().extra;
    let mut sets: Vec<&'static ModelSet> = vec![&PARAKEET, &DIARIZER];
    sets.extend(extra);
    let total: u64 = sets.iter().map(|s| s.total_size()).sum();
    let mut done: u64 = 0;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("Coucou/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_emit = Instant::now();
    for set in sets {
        let dir = set.dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for file in set.files {
            let path = dir.join(file.name);
            // Um arquivo que "Verificar" achou errado é baixado de novo, mesmo com o tamanho certo.
            let flagged = downloads().lock().unwrap().bad.get(set.id).is_some_and(|b| b.iter().any(|n| n == file.name));
            if !flagged && std::fs::metadata(&path).map(|m| m.len() == file.size).unwrap_or(false) {
                done += file.size;
                continue;
            }
            let part = dir.join(format!("{}.part", file.name));
            let mut response = client.get(file.url).send().await.map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("{} — HTTP {}", file.name, response.status().as_u16()));
            }
            let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
            let mut got: u64 = 0;
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                out.write_all(&chunk).map_err(|e| e.to_string())?;
                hash.update(&chunk);
                got += chunk.len() as u64;
                if got > file.size {
                    break;
                }
                if last_emit.elapsed() > Duration::from_millis(250) {
                    last_emit = Instant::now();
                    downloads().lock().unwrap().fraction = (done + got) as f64 / total as f64;
                    emit_status(app);
                }
            }
            out.flush().map_err(|e| e.to_string())?;
            drop(out);
            let digest = hash.finish();
            let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            if got != file.size || hex != file.sha256 {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: the file that came in is not the expected one", file.name));
            }
            std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
            {
                let mut d = downloads().lock().unwrap();
                if let Some(b) = d.bad.get_mut(set.id) {
                    b.retain(|n| n != file.name);
                }
                d.verified.insert(format!("{}/{}", set.id, file.name));
            }
            done += file.size;
        }
    }
    Ok(())
}

/// Deletes the models (Settings → Remove the models).
pub fn remove(app: &AppHandle) {
    unload();
    let _ = std::fs::remove_dir_all(PARAKEET.dir());
    for set in all_sets().into_iter().skip(1) {
        let _ = std::fs::remove_dir_all(set.dir());
    }
    {
        let mut d = downloads().lock().unwrap();
        d.error = None;
        d.bad.clear();
        d.verified.clear();
    }
    emit_status(app);
}

// ── Recognition ───────────────────────────────────────────────────────────────

fn recognizer_slot() -> &'static Mutex<Option<Arc<OfflineRecognizer>>> {
    static R: OnceLock<Mutex<Option<Arc<OfflineRecognizer>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

/// Serialises loading: two callers never load the 650 MB model twice.
fn load_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

fn threads() -> i32 {
    std::thread::available_parallelism().map(|n| n.get().clamp(1, 4) as i32).unwrap_or(2)
}

/// The loaded recognizer, loading it on first use (about 2 s).
pub fn recognizer() -> Option<Arc<OfflineRecognizer>> {
    if let Some(r) = recognizer_slot().lock().unwrap().clone() {
        return Some(r);
    }
    if !PARAKEET.is_present() {
        return None;
    }
    let _guard = load_lock().lock().unwrap();
    if let Some(r) = recognizer_slot().lock().unwrap().clone() {
        return Some(r);
    }
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.transducer = OfflineTransducerModelConfig {
        encoder: Some(PARAKEET.path("encoder.int8.onnx")),
        decoder: Some(PARAKEET.path("decoder.int8.onnx")),
        joiner: Some(PARAKEET.path("joiner.int8.onnx")),
    };
    config.model_config.tokens = Some(PARAKEET.path("tokens.txt"));
    config.model_config.model_type = Some("nemo_transducer".into());
    config.model_config.num_threads = threads();
    let started = Instant::now();
    let r = OfflineRecognizer::create(&config).map(Arc::new);
    match &r {
        Some(_) => crate::log::line(format!("Parakeet loaded in {:?}", started.elapsed())),
        None => crate::log::line("Parakeet could not be loaded"),
    }
    *recognizer_slot().lock().unwrap() = r.clone();
    r
}

/// Loads the model in the background, so the first dictation is not slowed down.
pub fn preload() {
    if !PARAKEET.is_present() || recognizer_slot().lock().unwrap().is_some() {
        return;
    }
    std::thread::spawn(|| {
        let _ = recognizer();
    });
}

/// Frees the model's memory (dictation turned off, models removed).
pub fn unload() {
    *recognizer_slot().lock().unwrap() = None;
}

/// What was said, and each word with its place in the audio.
#[derive(Debug, Clone, Default)]
pub struct Transcript {
    pub text: String,
    pub words: Vec<TimedWord>,
}

/// Longest stretch given to the model at once. Longer audio is cut where it is
/// quietest, near this length.
const MAX_CHUNK_SECONDS: f64 = 28.0;

/// Silence given to the model before and after each stretch, in samples.
///
/// A dictation starts the moment the key goes down: the microphone opens with
/// a little click and the first word is already under way. Parakeet, which
/// guesses the language by itself, then often starts in English and keeps
/// going ("Okay, that marche plutôt bien. Moi, le truc is that…"). Half a
/// second of silence first, as a call always has, and it hears the language
/// that is spoken (tests: `a_sudden_start_keeps_its_language`).
const LEAD_SILENCE: usize = SAMPLE_RATE as usize / 2;
const TAIL_SILENCE: usize = SAMPLE_RATE as usize * 3 / 10;

/// `chunk` between the silences the model is given it with.
pub fn padded(chunk: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(LEAD_SILENCE + chunk.len() + TAIL_SILENCE);
    out.resize(LEAD_SILENCE, 0.0);
    out.extend_from_slice(chunk);
    out.resize(out.len() + TAIL_SILENCE, 0.0);
    out
}

/// Transcribes 16 kHz mono audio.
pub fn transcribe(samples: &[f32]) -> Option<Transcript> {
    let rec = recognizer()?;
    let mut out = Transcript::default();
    for (offset, chunk) in audio::split_for_model(samples, SAMPLE_RATE, MAX_CHUNK_SECONDS) {
        if chunk.len() < (SAMPLE_RATE as usize) / 4 {
            continue;
        }
        let stream = rec.create_stream();
        let audio = padded(chunk);
        stream.accept_waveform(SAMPLE_RATE as i32, &audio);
        rec.decode(&stream);
        let Some(result) = stream.get_result() else { continue };
        // The words' times count from the start of the silence: take it off.
        let start = (offset as f64 - LEAD_SILENCE as f64) / SAMPLE_RATE as f64;
        let mut words = words_from_tokens(&result.tokens, result.timestamps.as_deref().unwrap_or(&[]), start, audio.len() as f64 / SAMPLE_RATE as f64);
        // A word the model places a hair into the silence starts with the audio.
        let from = offset as f64 / SAMPLE_RATE as f64;
        for w in &mut words {
            w.start = w.start.max(from);
            w.end = w.end.max(w.start);
        }
        let text = result.text.trim();
        if !text.is_empty() {
            if !out.text.is_empty() {
                out.text.push(' ');
            }
            out.text.push_str(text);
        }
        out.words.extend(words);
    }
    Some(out)
}

/// Parakeet's tokens (" Ne", " vous", " dem", "ande", "z") → words with times.
/// A token starting with a space starts a word; a word ends where the next
/// token begins (or a moment after its last token, for the last word).
pub fn words_from_tokens(tokens: &[String], timestamps: &[f32], offset: f64, length: f64) -> Vec<TimedWord> {
    let mut out: Vec<TimedWord> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let at = offset + timestamps.get(i).copied().unwrap_or(0.0) as f64;
        let starts_word = token.starts_with(' ') || token.starts_with('▁') || out.is_empty();
        let piece = token.trim_start_matches([' ', '▁']);
        if starts_word {
            if let Some(last) = out.last_mut() {
                last.end = last.end.max(at);
            }
            if piece.is_empty() {
                continue;
            }
            out.push(TimedWord { text: piece.to_string(), start: at, end: at + 0.08 });
        } else if let Some(last) = out.last_mut() {
            last.text.push_str(piece);
            last.end = at + 0.08;
        }
    }
    if let Some(last) = out.last_mut() {
        last.end = (last.end + 0.25).min(offset + length).max(last.start);
    }
    out.retain(|w| !w.text.is_empty());
    out
}

// ── Who speaks when ───────────────────────────────────────────────────────────

/// The voices of a recording, as turns "0", "1"… Empty when it can't tell.
/// `opts` traz o número de pessoas, o limiar e o modelo de voz escolhidos.
pub fn diarize(samples: &[f32], opts: DiarizeOpts) -> Vec<Turn> {
    let opts = opts.sanitized();
    // Se o modelo escolhido ainda não foi baixado, usa o CampPlus que sempre vem.
    let (embedding, opts) = if opts.embedding.is_present() {
        (opts.embedding, opts)
    } else {
        crate::log::line(format!("diarizer: {} is not downloaded, using the default", opts.embedding.name()));
        let fallback = Embedding::default();
        (fallback, DiarizeOpts { embedding: fallback, threshold: fallback.default_threshold(), ..opts })
    };
    if !DIARIZER.has("segmentation.int8.onnx") || !embedding.is_present() || samples.len() < SAMPLE_RATE as usize * 2 {
        return Vec::new();
    }
    let (set, file) = embedding.file();
    let mut config = OfflineSpeakerDiarizationConfig::default();
    config.segmentation.pyannote.model = Some(DIARIZER.path("segmentation.int8.onnx"));
    config.segmentation.num_threads = threads();
    config.embedding.model = Some(set.path(file));
    config.embedding.num_threads = threads();
    // Com um número de pessoas pedido, o sherpa ignora o limiar e agrupa nesse número.
    config.clustering.num_clusters = opts.speakers;
    // O padrão do sherpa é 0.5; com 0.7 uma voz não se parte em duas numa chamada.
    config.clustering.threshold = opts.threshold;
    crate::log::line(format!(
        "diarizer: {} · {} · threshold {:.2}",
        if opts.speakers > 0 { format!("{} people", opts.speakers) } else { "auto".into() },
        embedding.name(),
        opts.threshold
    ));
    let Some(d) = OfflineSpeakerDiarization::create(&config) else {
        crate::log::line("diarizer could not be loaded");
        return Vec::new();
    };
    let Some(result) = d.process(samples) else { return Vec::new() };
    result
        .sort_by_start_time()
        .into_iter()
        .map(|s| Turn { speaker: s.speaker.to_string(), start: s.start as f64, end: s.end as f64 })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tokens_make_words_with_their_times() {
        let words = words_from_tokens(
            &toks(&[" Ne", " vous", " dem", "ande", "z", " pas", "."]),
            &[0.0, 0.16, 0.32, 0.4, 0.56, 0.72, 0.8],
            10.0,
            2.0,
        );
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Ne", "vous", "demandez", "pas."]);
        assert!((words[2].start - 10.32).abs() < 1e-6);
        assert!(words[2].end >= 10.72 - 1e-9);
        assert!(words[3].end <= 12.0);
    }

    #[test]
    fn the_downloads_add_up() {
        assert_eq!(PARAKEET.total_size(), 652_184_281 + 11_845_275 + 6_355_277 + 93_939);
        assert!(DIARIZER.total_size() < 40_000_000);
        for set in all_sets() {
            for f in set.files {
                assert_eq!(f.sha256.len(), 64, "{}", f.name);
                assert!(f.url.starts_with("https://huggingface.co/"), "{}", f.name);
                // A revisão declarada é a que está na URL: o manifesto não se contradiz.
                assert!(f.url.contains(&format!("/resolve/{}/", f.revision)), "{}", f.name);
                assert_eq!(f.revision.len(), 40, "{}", f.name);
            }
        }
    }

    #[test]
    fn every_embedding_has_its_own_file_and_hash() {
        let mut hashes = HashSet::new();
        for e in Embedding::ALL {
            let (set, file) = e.file();
            let f = set.files.iter().find(|f| f.name == file).expect("o arquivo está no manifesto");
            assert_eq!(f.role, "embedding");
            assert!(hashes.insert(f.sha256), "{file}: hash repetido");
            assert!((THRESHOLD_MIN..=THRESHOLD_MAX).contains(&e.default_threshold()));
        }
        assert_eq!(Embedding::default().default_threshold(), 0.7);
    }

    #[test]
    fn the_options_are_kept_in_their_range() {
        let ok = DiarizeOpts { speakers: 3, threshold: 0.5, embedding: Embedding::TitanetSmall };
        assert_eq!(ok.sanitized(), ok);
        let low = DiarizeOpts { speakers: 0, threshold: 0.1, ..ok }.sanitized();
        assert_eq!((low.speakers, low.threshold), (-1, THRESHOLD_MIN));
        let high = DiarizeOpts { speakers: 11, threshold: 2.0, ..ok }.sanitized();
        assert_eq!((high.speakers, high.threshold), (-1, THRESHOLD_MAX));
        assert_eq!(DiarizeOpts { speakers: -5, threshold: f32::NAN, ..ok }.sanitized().threshold, 0.7);
        assert_eq!(DiarizeOpts { speakers: 10, ..ok }.sanitized().speakers, 10);
    }

    #[test]
    fn the_embedding_is_written_and_read_by_name() {
        for (e, name) in [
            (Embedding::CampplusZhEn, "campplus_zh_en"),
            (Embedding::WespeakerEn, "wespeaker_en_CAMpp_LM"),
            (Embedding::TitanetSmall, "titanet_small"),
        ] {
            assert_eq!(serde_json::to_string(&e).unwrap(), format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<Embedding>(&format!("\"{name}\"")).unwrap(), e);
        }
        // Um nome desconhecido (prefs.json de outra versão) cai no padrão, sem perder o resto.
        assert_eq!(serde_json::from_str::<Embedding>("\"reverb\"").unwrap(), Embedding::CampplusZhEn);
    }

    #[test]
    fn a_hash_is_recomputed_from_the_file() {
        let path = std::env::temp_dir().join(format!("coucou-sha-{}.bin", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let hex = sha256_of(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

/// With the models downloaded: `COUCOU_TEST_WAV=… cargo test -- --ignored speech`.
#[cfg(test)]
mod with_models {
    #[test]
    fn the_model_hears_silence_around_the_words() {
        let chunk = vec![0.5f32; 1000];
        let audio = super::padded(&chunk);
        assert_eq!(audio.len(), super::LEAD_SILENCE + 1000 + super::TAIL_SILENCE);
        assert!(audio[..super::LEAD_SILENCE].iter().all(|&s| s == 0.0));
        assert_eq!(&audio[super::LEAD_SILENCE..super::LEAD_SILENCE + 1000], &chunk[..]);
        assert!(audio[super::LEAD_SILENCE + 1000..].iter().all(|&s| s == 0.0));
    }

    /// A dictation that starts with the microphone's click and the first word
    /// already under way (a French one, from `COUCOU_SUDDEN_WAV`, 16 kHz):
    /// Parakeet used to write half of it in English.
    /// `cargo test -p coucou --lib a_sudden_start -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a_sudden_start_keeps_its_language() {
        let path = std::env::var("COUCOU_SUDDEN_WAV").expect("COUCOU_SUDDEN_WAV");
        let samples = super::audio::read_wav(std::path::Path::new(&path)).unwrap();
        let t = super::transcribe(&samples).expect("models");
        println!("{}", t.text);
        let english = ["that", "is", "for", "it", "when", "the"];
        let words: Vec<String> = t.text.split(|c: char| !c.is_alphabetic()).map(str::to_lowercase).collect();
        assert!(!words.iter().any(|w| english.contains(&w.as_str())), "{}", t.text);
        assert!(t.words.first().is_some_and(|w| w.start >= 0.0));
    }

    #[test]
    #[ignore]
    fn transcribes_a_recording() {
        let path = std::env::var("COUCOU_TEST_WAV").expect("COUCOU_TEST_WAV");
        let bytes = std::fs::read(&path).unwrap();
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let pcm: Vec<f32> = bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut r = super::audio::Resampler::new(rate);
        let mut samples = Vec::new();
        r.process(&pcm, &mut samples);
        let t = super::transcribe(&samples).expect("models");
        println!("{}\n{:?}", t.text, t.words.iter().map(|w| (&w.text, (w.start * 100.0).round() / 100.0)).collect::<Vec<_>>());
        assert!(!t.text.is_empty());
        let turns = super::diarize(&samples, Default::default());
        println!("{turns:?}");
    }
}
