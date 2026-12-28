//! The engines that read pages.
//!
//! Each engine runs on Modal and answers the same OCR API. Its connection
//! file is written by `sh cloud/deploy.sh <engine>` or the Connect form.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Engine {
    #[default]
    LightOn,
    Oxr,
    Surya,
    Chandra,
    Xiaomi,
    Unlimited,
    Paddle,
    Ocria,
    Glm,
    Nanonets,
    Indra,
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

pub const ENGINES: [Spec; 11] = [
    Spec {
        id: Engine::LightOn,
        label: "LightOnOCR",
        about: "LightOnOCR runs on Modal and reads maths well.",
        model: "lightonai/LightOnOCR-3-4B",
        note_label: "lighton-3-4b",
        // `--max-num-seqs` in cloud/modal_ocr.py.
        in_flight: 32,
        file: "ocr.json",
        read_again: true,
    },
    Spec {
        id: Engine::Oxr,
        label: "OXR",
        about: "OXR runs on Modal too: a small model that reads a page block by block, fast.",
        model: "SoMarkAI/OXR-1.0",
        note_label: "oxr-1.0",
        in_flight: 16,
        file: "oxr.json",
        read_again: true,
    },
    Spec {
        id: Engine::Surya,
        label: "Surya",
        about: "Surya (Datalab) runs on Modal and reads a whole page at once: small and fast.",
        model: "datalab-to/surya-ocr-2.5",
        note_label: "surya-ocr-2.5",
        in_flight: 32,
        file: "surya.json",
        read_again: true,
    },
    Spec {
        id: Engine::Chandra,
        label: "Chandra",
        about: "Recommended for quality. Chandra led both OCR studies, including textbook code.",
        model: "datalab-to/chandra-ocr-2",
        note_label: "chandra-ocr-2",
        in_flight: 32,
        file: "chandra.json",
        read_again: true,
    },
    Spec {
        id: Engine::Xiaomi,
        label: "Xiaomi",
        about: "Xiaomi runs on Modal too: a small model that reads a whole page into markdown, but finds no figures.",
        model: "xiaomi-research/Xiaomi-OCR-0",
        note_label: "xiaomi-ocr-0",
        in_flight: 32,
        file: "xiaomi.json",
        read_again: true,
    },
    Spec {
        id: Engine::Unlimited,
        label: "Unlimited-OCR-2",
        about: "Unlimited-OCR-2 (Baidu) runs on Modal: a 3B model that reads a whole page into layout blocks, figures included.",
        model: "baidu/Unlimited-OCR-2",
        note_label: "unlimited-ocr-2",
        in_flight: 16,
        file: "unlimited.json",
        read_again: true,
    },
    Spec {
        id: Engine::Paddle,
        label: "PaddleOCR-VL",
        about: "PaddleOCR-VL-1.8 (Baidu) runs on Modal: a 0.9B model with PP-DocLayoutV4 layout analysis, figures included.",
        model: "PaddlePaddle/PaddleOCR-VL-1.8",
        note_label: "paddleocr-vl-1.8",
        in_flight: 16,
        file: "paddle.json",
        read_again: true,
    },
    Spec {
        id: Engine::Ocria,
        label: "OCRia-nano",
        about: "OCRia-nano runs on Modal CPU. It reads tables and layout well and is rough on maths.",
        model: "llamaindex/OCRia-nano",
        note_label: "ocria-nano-1.5.2",
        in_flight: 4,
        file: "ocria.json",
        read_again: false,
    },
    Spec {
        id: Engine::Glm,
        label: "GLM-OCR",
        about: "A compact 0.9B model for text recognition. Reads the whole page without separate layout detection.",
        model: "zai-org/GLM-OCR",
        note_label: "glm-ocr",
        in_flight: 16,
        file: "glm.json",
        read_again: true,
    },
    Spec {
        id: Engine::Nanonets,
        label: "Nanonets-OCR-s",
        about: "Reads pages into Markdown with LaTeX equations and HTML tables. Describes images instead of cropping them.",
        model: "nanonets/Nanonets-OCR-s",
        note_label: "nanonets-ocr-s",
        in_flight: 1,
        file: "nanonets.json",
        read_again: true,
    },
    Spec {
        id: Engine::Indra,
        label: "Indra",
        about: "Indra runs on Modal CPU and reads handwriting and multilingual text.",
        model: "datalab-to/indra-ocr",
        note_label: "indra-ocr-1.2.0",
        in_flight: 4,
        file: "indra.json",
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
    /// Queue one upload behind the CPU process pool or the serialized
    /// Nanonets generator so a free worker need not wait for a round trip.
    pub fn dispatch_limit(&self) -> usize {
        match self.id {
            Engine::Indra | Engine::Ocria | Engine::Nanonets => self.in_flight + 1,
            _ => self.in_flight,
        }
    }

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
    fn only_serial_and_cpu_workers_queue_an_extra_page() {
        for spec in ENGINES {
            let expected = match spec.id {
                Engine::Indra | Engine::Ocria => 5,
                Engine::Nanonets => 2,
                _ => spec.in_flight,
            };
            assert_eq!(spec.dispatch_limit(), expected);
        }
    }

    /// The Modal app, the adapter it runs (if any) and what `deploy.sh`
    /// names for each cloud engine, which must agree with its row.
    fn sources(engine: Engine) -> (&'static str, Option<&'static str>) {
        match engine {
            Engine::LightOn => (include_str!("../cloud/modal_ocr.py"), None),
            Engine::Oxr => (
                include_str!("../cloud/modal_oxr.py"),
                Some(include_str!("../cloud/oxr_server.py")),
            ),
            Engine::Surya => (include_str!("../cloud/modal_surya.py"), None),
            Engine::Chandra => (include_str!("../cloud/modal_chandra.py"), None),
            Engine::Xiaomi => (include_str!("../cloud/modal_xiaomi.py"), None),
            Engine::Unlimited => (include_str!("../cloud/modal_unlimited.py"), None),
            Engine::Paddle => (
                include_str!("../cloud/modal_paddle.py"),
                Some(include_str!("../cloud/paddle_server.py")),
            ),
            Engine::Ocria => (include_str!("../cloud/modal_ocria.py"), None),
            Engine::Glm => (include_str!("../cloud/modal_glm.py"), None),
            Engine::Nanonets => (include_str!("../cloud/modal_nanonets.py"), None),
            Engine::Indra => (include_str!("../cloud/modal_indra.py"), None),
        }
    }

    #[test]
    fn the_app_and_the_servers_agree() {
        const DEPLOY: &str = include_str!("../cloud/deploy.sh");
        for spec in &ENGINES {
            let (app, server) = sources(spec.id);
            let model = format!("MODEL = \"{}\"", spec.model);
            assert!(app.contains(&model), "{:?}: {model}", spec.id);
            if let Some(server) = server {
                assert!(server.contains(&model), "{:?}: adapter {model}", spec.id);
            }
            let file = spec.file;
            let pages = match spec.id {
                Engine::LightOn => format!("\"--max-num-seqs\", \"{}\"", spec.in_flight),
                _ => format!("PAGES = {}\n", spec.in_flight),
            };
            assert!(app.contains(&pages), "{:?}: {pages}", spec.id);
            assert!(
                DEPLOY.contains(&format!("MODEL=\"{}\"", spec.model)),
                "{:?}: deploy.sh's model",
                spec.id
            );
            let conf = if spec.id == Engine::LightOn {
                "CONF=\"$KEY_CONF\"".to_string()
            } else {
                format!("CONF=\"$CONF_DIR/{file}\"")
            };
            assert!(DEPLOY.contains(&conf), "{:?}: {conf}", spec.id);
        }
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
        let json = serde_json::to_value(Engine::LightOn.spec().info(true)).unwrap();
        assert_eq!(json["id"], "lightOn");
        assert_eq!(json["label"], "LightOnOCR");
        assert_eq!(json["readAgain"], true);
        assert_eq!(json["connected"], true);
        assert!(json.get("model").is_none());
        assert_eq!(serde_json::to_value(Engine::Ocria).unwrap(), "ocria");
        assert_eq!(serde_json::to_value(Engine::Indra).unwrap(), "indra");
    }
}
