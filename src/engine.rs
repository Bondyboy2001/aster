//! The engines that read pages.
//!
//! They run on a computer with an NVIDIA card: `scripts/setup-ocr-local.sh`
//! sets them up and writes their connection files. The Connect form can point
//! one at a server elsewhere.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Engine {
    #[default]
    Surya,
    Chandra,
    Xiaomi,
    Mineru,
}

/// What the UI knows about an engine (for the Model menu).
#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub id: Engine,
    /// Its name in the Model menu.
    pub label: &'static str,
    /// What it is, for the Model menu's tooltip.
    pub about: &'static str,
    /// Reading a page again can give a different text (sampling).
    pub read_again: bool,
    /// The engine has a connection file.
    pub connected: bool,
}

#[derive(Debug)]
pub struct Spec {
    pub id: Engine,
    /// Its name in the Model menu.
    pub label: &'static str,
    /// What it is, for the Model menu's tooltip.
    pub about: &'static str,
    /// The model its pages are cached under (and asked for).
    pub model: &'static str,
    /// What a note's front matter says read its pages.
    pub note_label: &'static str,
    /// Pages sent at once: the pages its server reads at once.
    pub in_flight: usize,
    /// The engine's connection file.
    pub file: &'static str,
    /// Reading a page again can give a different text (sampling).
    pub read_again: bool,
}

pub const ENGINES: [Spec; 4] = [
    Spec {
        id: Engine::Surya,
        label: "Surya",
        about: "The best choice for most books: fast, and accurate on text, code and maths.",
        model: "datalab-to/surya-ocr-2.5",
        note_label: "surya-ocr-2.5",
        in_flight: 32,
        file: "surya.json",
        read_again: true,
    },
    Spec {
        id: Engine::Chandra,
        label: "Chandra",
        about: "The most accurate, above all on scanned maths. Slower than Surya.",
        model: "datalab-to/chandra-ocr-2",
        note_label: "chandra-ocr-2",
        in_flight: 32,
        file: "chandra.json",
        read_again: true,
    },
    Spec {
        id: Engine::Xiaomi,
        label: "Xiaomi",
        about: "A small model that reads a whole page into markdown, but finds no figures.",
        model: "xiaomi-research/Xiaomi-OCR-0",
        note_label: "xiaomi-ocr-0",
        in_flight: 32,
        file: "xiaomi.json",
        read_again: true,
    },
    Spec {
        id: Engine::Mineru,
        label: "MinerU",
        about: "MinerU2.5-Pro finds each part of a page, then reads it. Strong on dense formulas.",
        model: "opendatalab/MinerU2.5-Pro-2605-1.2B",
        note_label: "mineru2.5-pro-2605",
        in_flight: 32,
        file: "mineru.json",
        read_again: false,
    },
];

impl Engine {
    pub fn spec(self) -> &'static Spec {
        ENGINES
            .iter()
            .find(|s| s.id == self)
            .expect("every engine has a row")
    }

    pub fn from_settings(hash: &str) -> Option<Engine> {
        static HASHES: std::sync::OnceLock<Vec<(Engine, String)>> = std::sync::OnceLock::new();
        let table = HASHES.get_or_init(|| {
            ENGINES
                .iter()
                .map(|s| (s.id, crate::ocr::settings_hash(s.model)))
                .collect()
        });
        table.iter().find(|(_, h)| h == hash).map(|(id, _)| *id)
    }
}

impl Spec {
    /// What the UI is told, given whether the engine is connected.
    pub fn info(&self, connected: bool) -> EngineInfo {
        EngineInfo {
            id: self.id,
            label: self.label,
            about: self.about,
            read_again: self.read_again,
            connected,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_and_the_servers_agree() {
        let pins: serde_json::Value =
            serde_json::from_str(include_str!("../models/pins.json")).unwrap();
        assert_eq!(pins.as_object().unwrap().len(), ENGINES.len());
        for spec in &ENGINES {
            let id = serde_json::to_value(spec.id).unwrap();
            let pin = &pins[id.as_str().unwrap()];
            assert_eq!(pin["MODEL"], spec.model);
            assert_eq!(pin["FILE"], spec.file);
        }
        let model = format!("MODEL = \"{}\"", Engine::Mineru.spec().model);
        assert!(include_str!("../models/mineru_server.py").contains(&model));
        assert_eq!(crate::ocr::xiaomi::MODEL, Engine::Xiaomi.spec().model);
        assert_eq!(crate::ocr::datalab::SURYA_MODEL, Engine::Surya.spec().model);
        assert_eq!(
            crate::ocr::datalab::CHANDRA_MODEL,
            Engine::Chandra.spec().model
        );
    }

    #[test]
    fn every_engine_has_one_row() {
        for (i, spec) in ENGINES.iter().enumerate() {
            assert_eq!(spec.id.spec().model, spec.model);
            assert!(ENGINES[..i].iter().all(|s| s.model != spec.model));
        }
    }

    #[test]
    fn engines_go_to_the_ui_by_their_api_names() {
        let json = serde_json::to_value(Engine::Mineru.spec().info(true)).unwrap();
        assert_eq!(json["id"], "mineru");
        assert_eq!(json["label"], "MinerU");
        assert_eq!(json["readAgain"], false);
        assert_eq!(json["connected"], true);
        assert!(json.get("model").is_none());
    }
}
