//! Inference for the research forecasters `lgbm-ext` and `logreg-ext` (#65).
//!
//! A model is a metadata JSON written by the retrain job
//! (`sidecar/scripts/retrain/retrain_forecaster.py`, #71) or, for the committed
//! fixture, by the research exporter of #65 (`git show
//! b1021ca:sidecar/scripts/export_forecaster.py`): format version, name,
//! training cutoff, feature order,
//! antisymmetric flags, a digest of the training data, and either the logreg
//! parameters or the file name and SHA-256 of a LightGBM text model beside it.
//! [`Forecaster::load`] refuses a model whose feature order differs from the
//! order this code computes ([`features`]).
//!
//! Like the research `Model.predict`, a prediction evaluates both orientations
//! of the row (antisymmetric columns negated for the swapped one) and returns
//! `p = (f(x) + 1 - f(swap x)) / 2`, clipped to `[1e-6, 1 - 1e-6]`, so
//! P(A beats B) = 1 - P(B beats A) exactly.
//!
//! The live bot runs it through the `Forecaster` policy ([`live`], #72).
pub mod features;
mod lightgbm;
pub mod live;
pub mod models;

use crate::Result;
use chrono::{DateTime, Utc};
use features::Feature;
use serde::Deserialize;
use std::{fs, path::Path};

pub const LGBM: &str = "lgbm-ext";
pub const LOGREG: &str = "logreg-ext";
/// The metadata format this code reads.
pub const FORMAT_VERSION: u32 = 1;

/// The feature order the code computes for a forecaster name, if it knows it.
pub fn expected_features(name: &str) -> Option<&'static [Feature]> {
    match name {
        LGBM => Some(&features::LGBM_EXT_FEATURES),
        LOGREG => Some(&features::LOGREG_EXT_FEATURES),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Metadata {
    version: u32,
    name: String,
    cutoff: DateTime<Utc>,
    /// When the retrain job (#71) published it; the #65 exporter omits it.
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    features: Vec<String>,
    antisymmetric: Vec<bool>,
    training_rows: u64,
    data_sha256: String,
    booster: Option<String>,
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

/// A loaded, validated forecaster.
pub struct Forecaster {
    identity: String,
    name: String,
    cutoff: DateTime<Utc>,
    created_at: Option<DateTime<Utc>>,
    training_rows: u64,
    data_sha256: String,
    features: &'static [Feature],
    predictor: Predictor,
}

/// P(team A wins) for a row in each orientation, and the symmetric value the
/// forecaster reports (`symmetric` is the one to use).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probabilities {
    /// f(x): the model on the row as given.
    pub forward: f64,
    /// f(swap x): the model on the row with the teams swapped (P(B wins)).
    pub reverse: f64,
    /// (forward + 1 - reverse) / 2, clipped to [1e-6, 1 - 1e-6].
    pub symmetric: f64,
}

fn sigmoid(score: f64) -> f64 {
    1.0 / (1.0 + (-score).exp())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What kind of problem kept a model from loading: the live bot names it when
/// the anchor decides instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadProblem {
    /// The metadata or the LightGBM text model is not there.
    NoModelFile,
    /// The model's feature order or antisymmetric flags differ from the code's.
    FeatureOrder,
    /// Anything else: unreadable, unknown format, missing provenance, bad parameters.
    Invalid,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct LoadError {
    pub problem: LoadProblem,
    pub message: String,
}

/// A model whose columns differ from the code's (kept apart from other errors).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct FeatureOrderMismatch(String);

/// Checks the model's columns against the code's, naming the first difference.
fn check_features(meta: &Metadata, expected: &[Feature]) -> Result<(), FeatureOrderMismatch> {
    let mismatch = |text: String| Err(FeatureOrderMismatch(text));
    if meta.antisymmetric.len() != meta.features.len() {
        return mismatch("feature and antisymmetric lists differ in length".into());
    }
    let found = meta.features.iter().zip(&meta.antisymmetric);
    for (i, (feature, (name, &anti))) in expected.iter().zip(found).enumerate() {
        if feature.name != name {
            return mismatch(format!(
                "feature order differs from the code's at column {i}: model has {name}, code expects {}",
                feature.name
            ));
        }
        if feature.antisymmetric != anti {
            return mismatch(format!(
                "feature {name}: antisymmetric flag differs from the code's"
            ));
        }
    }
    if meta.features.len() != expected.len() {
        return mismatch(format!(
            "model has {} features, code expects {}",
            meta.features.len(),
            expected.len()
        ));
    }
    Ok(())
}

impl Forecaster {
    /// Loads and validates a metadata JSON. A LightGBM model's text file is
    /// read from the same directory under the name the metadata gives.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        Self::read(path).map_err(|error| {
            let problem = if error.is::<FeatureOrderMismatch>() {
                LoadProblem::FeatureOrder
            } else if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                LoadProblem::NoModelFile
            } else {
                LoadProblem::Invalid
            };
            LoadError {
                problem,
                message: format!("forecaster ({}): {error}", path.display()),
            }
        })
    }

    fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        let meta: Metadata = serde_json::from_slice(&bytes)?;
        if meta.version != FORMAT_VERSION {
            return Err(format!("unsupported metadata version {}", meta.version).into());
        }
        let features = expected_features(&meta.name)
            .ok_or_else(|| format!("unknown forecaster {}", meta.name))?;
        check_features(&meta, features)?;
        if !is_sha256(&meta.data_sha256) || meta.training_rows == 0 {
            return Err("missing training data digest or row count".into());
        }
        let width = features.len();
        let predictor = match meta.name.as_str() {
            LGBM => {
                let file = meta
                    .booster
                    .as_deref()
                    .ok_or("missing LightGBM model file name")?;
                let plain = Path::new(file).file_name().is_some_and(|name| name == file);
                if !plain || file.contains(['/', '\\']) {
                    return Err("the LightGBM model file must sit beside its metadata".into());
                }
                let text = fs::read_to_string(path.with_file_name(file))?;
                if meta.booster_sha256.as_deref() != Some(crate::digest(text.as_bytes()).as_str()) {
                    return Err("LightGBM model checksum does not match its metadata".into());
                }
                Predictor::LightGbm(lightgbm::Booster::parse(&text, width)?)
            }
            _ => {
                let model = meta.logreg.ok_or("missing logreg parameters")?;
                if [
                    model.coefficients.len(),
                    model.means.len(),
                    model.scales.len(),
                ] != [width; 3]
                    || model
                        .scales
                        .iter()
                        .any(|scale| !scale.is_finite() || *scale <= 0.0)
                    || model
                        .coefficients
                        .iter()
                        .chain(&model.means)
                        .any(|v| !v.is_finite())
                    || !model.intercept.is_finite()
                {
                    return Err("invalid logreg parameters".into());
                }
                Predictor::Logreg(model)
            }
        };
        Ok(Self {
            identity: format!("{}/{}", meta.name, crate::digest(&bytes)),
            name: meta.name,
            cutoff: meta.cutoff,
            created_at: meta.created_at,
            training_rows: meta.training_rows,
            data_sha256: meta.data_sha256,
            features,
            predictor,
        })
    }

    /// `name/<sha-256 of the metadata>`; the metadata pins the LightGBM text
    /// model by its digest, so this identifies the whole model.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Only Matches whose result was known strictly before this instant trained the model.
    pub fn cutoff(&self) -> DateTime<Utc> {
        self.cutoff
    }

    /// When the retrain job published it (`None` for a #65 export).
    pub fn created_at(&self) -> Option<DateTime<Utc>> {
        self.created_at
    }

    pub fn training_rows(&self) -> u64 {
        self.training_rows
    }

    /// SHA-256 of the training data (feature names, Match ids, features, labels).
    pub fn data_sha256(&self) -> &str {
        &self.data_sha256
    }

    /// The columns [`Self::predict`] expects, in order.
    pub fn features(&self) -> &'static [Feature] {
        self.features
    }

    /// Evaluates a row in [`Self::features`] order. For LightGBM, NaN is a
    /// missing value routed as LightGBM routes it; logreg needs the research
    /// features' fills, so a non-finite value is an error.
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
            .zip(self.features)
            .map(|(&x, feature)| if feature.antisymmetric { -x } else { x })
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
