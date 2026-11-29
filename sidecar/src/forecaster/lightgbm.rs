use crate::Result;
use std::{collections::HashMap, str::FromStr};

const ZERO_THRESHOLD: f64 = 1e-35_f32 as f64;
type Fields<'a> = HashMap<&'a str, &'a str>;

fn fields(text: &str) -> Fields<'_> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .collect()
}

fn value<'a>(fields: &Fields<'a>, key: &str) -> Result<&'a str> {
    fields
        .get(key)
        .copied()
        .ok_or_else(|| format!("LightGBM field {key} is missing").into())
}

fn parse<T: FromStr>(token: &str, key: &str) -> Result<T> {
    token
        .parse()
        .map_err(|_| format!("invalid LightGBM {key}: {token}").into())
}

fn array<T: FromStr>(fields: &Fields<'_>, key: &str, len: usize) -> Result<Vec<T>> {
    // A one-leaf tree writes its split arrays empty (or older writers omit them).
    let text = match fields.get(key) {
        None if len == 0 => return Ok(Vec::new()),
        _ => value(fields, key)?,
    };
    let items = text
        .split_whitespace()
        .map(|token| parse(token, key))
        .collect::<Result<Vec<_>>>()?;
    if items.len() != len {
        return Err(format!("LightGBM {key}: expected {len} values, got {}", items.len()).into());
    }
    Ok(items)
}

/// A LightGBM text model (`save_model`) of a binary objective with constant
/// leaves. Split routing follows `Tree::NumericalDecision` and
/// `Tree::CategoricalDecision` in LightGBM's `include/LightGBM/tree.h` (v4).
pub(super) struct Booster {
    trees: Vec<Tree>,
    sigmoid: f64,
    average: bool,
}

impl Booster {
    pub(super) fn parse(text: &str, width: usize) -> Result<Self> {
        let mut blocks = text.split("\nTree=");
        let header = blocks.next().unwrap_or_default();
        let metadata = fields(header);
        let objective = value(&metadata, "objective")?;
        let sigmoid: f64 = parse(
            objective
                .strip_prefix("binary sigmoid:")
                .ok_or("expected LightGBM binary objective")?,
            "sigmoid",
        )?;
        if !sigmoid.is_finite()
            || sigmoid <= 0.0
            || value(&metadata, "num_class")? != "1"
            || value(&metadata, "num_tree_per_iteration")? != "1"
            || parse::<usize>(value(&metadata, "max_feature_idx")?, "max_feature_idx")?
                .checked_add(1)
                != Some(width)
            || value(&metadata, "feature_names")?
                .split_whitespace()
                .count()
                != width
        {
            return Err("unsupported LightGBM model or feature width mismatch".into());
        }
        let trees = blocks
            .enumerate()
            .map(|(index, block)| {
                let (id, tree) = block.split_once('\n').ok_or("missing LightGBM tree body")?;
                if parse::<usize>(id.trim_end(), "tree index")? != index {
                    return Err("LightGBM trees are out of order".into());
                }
                Tree::parse(
                    &fields(tree.split("\nend of trees").next().unwrap_or_default()),
                    width,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        if trees.is_empty() || !text.lines().any(|line| line == "end of trees") {
            return Err("LightGBM model has no complete tree section".into());
        }
        if value(&metadata, "tree_sizes")?.split_whitespace().count() != trees.len() {
            return Err("LightGBM tree count does not match header".into());
        }
        Ok(Self {
            sigmoid,
            trees,
            average: header.lines().any(|line| line == "average_output"),
        })
    }

    pub(super) fn predict(&self, row: &[f64]) -> f64 {
        // LightGBM's dense-row reader keeps only values with |x| > kZeroThreshold
        // (or NaN) and reads every other feature as 0.0.
        let row: Vec<f64> = row
            .iter()
            .map(|&x| if x.abs() <= ZERO_THRESHOLD { 0.0 } else { x })
            .collect();
        let mut score: f64 = self.trees.iter().map(|tree| tree.predict(&row)).sum();
        if self.average {
            score /= self.trees.len() as f64;
        }
        super::sigmoid(score * self.sigmoid)
    }
}

struct Tree {
    splits: Vec<Split>,
    leaves: Vec<f64>,
}

struct Split {
    feature: usize,
    rule: Rule,
    children: [i32; 2],
}

enum Rule {
    Numerical {
        threshold: f64,
        missing: Missing,
        default_left: bool,
    },
    Categorical(Vec<u32>),
}

enum Missing {
    None,
    Zero,
    Nan,
}

impl Rule {
    fn goes_left(&self, mut x: f64) -> bool {
        match self {
            Self::Numerical {
                threshold,
                missing,
                default_left,
            } => {
                if x.is_nan() && !matches!(missing, Missing::Nan) {
                    x = 0.0;
                }
                if (matches!(missing, Missing::Zero) && x.abs() <= ZERO_THRESHOLD)
                    || (matches!(missing, Missing::Nan) && x.is_nan())
                {
                    *default_left
                } else {
                    x <= *threshold
                }
            }
            Self::Categorical(words) => {
                let category = x.trunc();
                if !(0.0..=f64::from(i32::MAX)).contains(&category) {
                    return false;
                }
                let category = category as usize;
                words
                    .get(category / 32)
                    .is_some_and(|word| word & (1 << (category % 32)) != 0)
            }
        }
    }
}

impl Tree {
    fn parse(fields: &Fields<'_>, width: usize) -> Result<Self> {
        let count: usize = parse(value(fields, "num_leaves")?, "num_leaves")?;
        let cats: usize = parse(value(fields, "num_cat")?, "num_cat")?;
        if count == 0 || cats >= count || fields.get("is_linear").is_some_and(|v| *v != "0") {
            return Err("unsupported LightGBM tree".into());
        }
        let leaves = array::<f64>(fields, "leaf_value", count)?;
        if leaves.iter().any(|v| !v.is_finite()) {
            return Err("non-finite LightGBM leaf".into());
        }
        let (bounds, words) = if cats != 0 {
            let bounds = array::<usize>(fields, "cat_boundaries", cats + 1)?;
            if bounds[0] != 0 || bounds.windows(2).any(|pair| pair[0] > pair[1]) {
                return Err("invalid LightGBM categorical boundaries".into());
            }
            let words = array::<u32>(fields, "cat_threshold", bounds[cats])?;
            (bounds, words)
        } else {
            (Vec::new(), Vec::new())
        };
        let n = count - 1;
        let features = array::<usize>(fields, "split_feature", n)?;
        let thresholds = array::<f64>(fields, "threshold", n)?;
        let decisions = array::<u8>(fields, "decision_type", n)?;
        let left = array::<i32>(fields, "left_child", n)?;
        let right = array::<i32>(fields, "right_child", n)?;
        let mut splits = Vec::with_capacity(n);
        for i in 0..n {
            let feature = features[i];
            let threshold = thresholds[i];
            let decision = decisions[i];
            if feature >= width || threshold.is_nan() || decision > 11 {
                return Err("invalid LightGBM split".into());
            }
            let rule = if decision & 1 != 0 {
                let idx = threshold as usize;
                if threshold != idx as f64 || idx >= cats {
                    return Err("invalid LightGBM categorical split".into());
                }
                Rule::Categorical(words[bounds[idx]..bounds[idx + 1]].to_vec())
            } else {
                let missing = match decision >> 2 {
                    0 => Missing::None,
                    1 => Missing::Zero,
                    _ => Missing::Nan,
                };
                Rule::Numerical {
                    threshold,
                    missing,
                    default_left: decision & 2 != 0,
                }
            };
            splits.push(Split {
                feature,
                rule,
                children: [left[i], right[i]],
            });
        }
        let tree = Self { leaves, splits };
        tree.validate_children()?;
        Ok(tree)
    }

    fn validate_children(&self) -> Result<()> {
        let mut splits = vec![false; self.splits.len()];
        let mut leaves = vec![false; self.leaves.len()];
        let root = if splits.is_empty() { -1 } else { 0 };
        let mut pending = vec![root];
        while let Some(index) = pending.pop() {
            let seen = if index < 0 {
                leaves.get_mut(!index as usize)
            } else {
                let index = index as usize;
                let node = self
                    .splits
                    .get(index)
                    .ok_or("invalid LightGBM child index")?;
                pending.extend(node.children);
                splits.get_mut(index)
            };
            let seen = seen.ok_or("invalid LightGBM child index")?;
            if std::mem::replace(seen, true) {
                return Err("repeated LightGBM child index".into());
            }
        }
        if splits.into_iter().chain(leaves).any(|seen| !seen) {
            return Err("unreachable LightGBM nodes".into());
        }
        Ok(())
    }

    fn predict(&self, row: &[f64]) -> f64 {
        if self.splits.is_empty() {
            return self.leaves[0];
        }
        let mut index = 0;
        while index >= 0 {
            let split = &self.splits[index as usize];
            index = split.children[usize::from(!split.rule.goes_left(row[split.feature]))];
        }
        self.leaves[!index as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stump(decision: u8, threshold: f64, categories: &str) -> Tree {
        let num_cat = decision & 1;
        let text = format!(
            "num_leaves=2\nnum_cat={num_cat}\nleaf_value=1 -1\nsplit_feature=0\n\
             threshold={threshold}\ndecision_type={decision}\nleft_child=-1\nright_child=-2\n\
             {categories}"
        );
        Tree::parse(&fields(&text), 1).unwrap()
    }

    #[test]
    fn numerical_splits_route_missing_values_using_the_node_flags() {
        let none = stump(0, 0.0, "");
        assert_eq!(none.predict(&[f64::NAN]), 1.0);
        assert_eq!(none.predict(&[0.0]), 1.0);
        assert_eq!(none.predict(&[0.01]), -1.0);

        let zero = stump(4, 1.0, "");
        for x in [f64::NAN, 0.0, -ZERO_THRESHOLD, ZERO_THRESHOLD] {
            assert_eq!(zero.predict(&[x]), -1.0);
        }
        assert_eq!(zero.predict(&[ZERO_THRESHOLD * 2.0]), 1.0);
        assert_eq!(stump(6, -1.0, "").predict(&[0.0]), 1.0);

        let nan = stump(10, -1.0, "");
        assert_eq!(nan.predict(&[f64::NAN]), 1.0);
        assert_eq!(nan.predict(&[0.0]), -1.0);
        assert_eq!(stump(8, 1.0, "").predict(&[f64::NAN]), -1.0);
    }

    #[test]
    fn categorical_splits_use_the_bitset_and_send_unknown_values_right() {
        // Codes 0 and 33, each in a different 32-bit word.
        let tree = stump(3, 0.0, "cat_boundaries=0 2\ncat_threshold=1 2");
        for x in [0.0, -0.9, 33.0, 33.9] {
            assert_eq!(tree.predict(&[x]), 1.0);
        }
        for x in [f64::NAN, -1.0, 1.0, 32.0, 65.0] {
            assert_eq!(tree.predict(&[x]), -1.0);
        }
    }

    #[test]
    fn a_one_leaf_tree_is_its_leaf_with_or_without_empty_split_arrays() {
        for text in [
            "num_leaves=1
num_cat=0
leaf_value=0.25
",
            "num_leaves=1
num_cat=0
split_feature=
threshold=
decision_type=
             left_child=
right_child=
leaf_value=0.25
",
        ] {
            let tree = Tree::parse(&fields(text), 1).unwrap();
            assert_eq!(tree.predict(&[f64::NAN]), 0.25);
        }
    }

    #[test]
    fn values_lightgbm_reads_as_zero_take_the_zero_branch() {
        // `x <= 0` with no missing type: 1e-40 is read as 0 (left), 1e-30 is not (right).
        let booster = Booster {
            trees: vec![stump(0, 0.0, "")],
            sigmoid: 1.0,
            average: false,
        };
        let left = super::super::sigmoid(1.0);
        assert_eq!(booster.predict(&[1e-40]), left);
        assert_eq!(booster.predict(&[-1e-36]), left);
        assert_eq!(booster.predict(&[1e-30]), super::super::sigmoid(-1.0));
    }
}
