//! Inference for cutoff-trained extended-archive models.
mod lightgbm;

use crate::Result;
use serde::Deserialize;
use std::{fs, path::Path};

pub const LGBM: &str = "lgbm-ext";
pub const LOGREG: &str = "logreg-ext";

#[derive(Deserialize)]
struct Metadata {
    version: u32,
    name: String,
    cutoff: chrono::DateTime<chrono::Utc>,
    features: Vec<String>,
    antisymmetric: Vec<bool>,
    booster_sha256: Option<String>,
    #[serde(flatten)]
    logreg: Option<Logreg>,
}

#[derive(Deserialize)]
struct Logreg {
    intercept: f64,
    coefficients: Vec<f64>,
    means: Vec<f64>,
    scales: Vec<f64>,
}

enum Predictor {
    LightGbm(lightgbm::Booster),
    Logreg(Logreg),
}

pub struct Forecaster {
    pub(crate) identity: String,
    pub(crate) name: String,
    pub cutoff: chrono::DateTime<chrono::Utc>,
    features: Vec<String>,
    antisymmetric: Vec<bool>,
    predictor: Predictor,
}

pub struct Probabilities {
    pub forward: f64,
    pub reverse: f64,
    pub symmetric: f64,
}

fn sigmoid(score: f64) -> f64 {
    1.0 / (1.0 + (-score).exp())
}

impl Forecaster {
    /// Loads the exported JSON. For LightGBM, the text model is its fixed-name sibling.
    pub fn load(path: &Path) -> Result<Self> {
        Self::read(path).map_err(|error| format!("forecaster ({}): {error}", path.display()).into())
    }

    fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        let meta: Metadata = serde_json::from_slice(&bytes)?;
        let width = meta.features.len();
        let unique: std::collections::HashSet<_> = meta.features.iter().collect();
        if meta.version != 1
            || width == 0
            || meta.antisymmetric.len() != width
            || unique.len() != width
            || meta.features.iter().any(String::is_empty)
        {
            return Err("invalid forecaster feature metadata".into());
        }
        let predictor = match meta.name.as_str() {
            LGBM => {
                let text = fs::read_to_string(path.with_file_name("lgbm-ext.txt"))?;
                if meta.booster_sha256.as_deref() != Some(crate::digest(text.as_bytes()).as_str()) {
                    return Err("LightGBM model checksum does not match its metadata".into());
                }
                Predictor::LightGbm(lightgbm::Booster::parse(&text, width)?)
            }
            LOGREG => {
                let model = meta.logreg.ok_or("missing logreg parameters")?;
                if [
                    model.coefficients.len(),
                    model.means.len(),
                    model.scales.len(),
                ] != [width; 3]
                    || model.scales.iter().any(|scale| *scale <= 0.0)
                {
                    return Err("invalid logreg parameter dimensions or scales".into());
                }
                Predictor::Logreg(model)
            }
            other => return Err(format!("unknown forecaster {other}").into()),
        };
        Ok(Self {
            identity: format!("{}/{}", meta.name, crate::digest(&bytes)),
            name: meta.name,
            cutoff: meta.cutoff,
            features: meta.features,
            antisymmetric: meta.antisymmetric,
            predictor,
        })
    }

    pub fn features(&self) -> &[String] {
        &self.features
    }

    /// Evaluates a feature row in the exported column order. NaN marks a
    /// missing LightGBM value. Logreg expects the research features' fills.
    pub fn predict(&self, row: &[f64]) -> Result<Probabilities> {
        if row.len() != self.features.len() {
            return Err(format!(
                "expected {} forecaster features, got {}",
                self.features.len(),
                row.len()
            )
            .into());
        }
        if matches!(self.predictor, Predictor::Logreg(_)) && row.iter().any(|x| !x.is_finite()) {
            return Err("logreg features must be finite".into());
        }
        let swapped: Vec<_> = row
            .iter()
            .zip(&self.antisymmetric)
            .map(|(&x, &anti)| if anti { -x } else { x })
            .collect();
        let forward = self.raw(row);
        let reverse = self.raw(&swapped);
        Ok(Probabilities {
            forward,
            reverse,
            symmetric: ((forward + 1.0 - reverse) / 2.0).clamp(1e-6, 1.0 - 1e-6),
        })
    }

    fn raw(&self, row: &[f64]) -> f64 {
        match &self.predictor {
            Predictor::LightGbm(booster) => booster.predict(row),
            Predictor::Logreg(model) => {
                let dot: f64 = row
                    .iter()
                    .zip(&model.means)
                    .zip(&model.scales)
                    .zip(&model.coefficients)
                    .map(|(((x, mean), scale), coefficient)| ((x - mean) / scale) * coefficient)
                    .sum();
                sigmoid(model.intercept + dot)
            }
        }
    }
}
