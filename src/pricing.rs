//! Model pricing from LiteLLM's public price table (same source ccusage uses).
//! Cached on disk so the app works offline after the first successful fetch.

use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

const URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

#[derive(Clone, Copy, Debug, Default)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_read: f64,
}

#[derive(Default)]
pub struct Pricing {
    table: HashMap<String, Price>,
    memo: HashMap<String, Option<Price>>,
}

fn cache_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("tokenwatch").join("prices.json"))
}

impl Pricing {
    pub fn sample() -> Self {
        let mut p = Self::default();
        for (model, price) in [
            ("claude-sonnet-4-5", 3.),
            ("claude-opus-4-5", 5.),
            ("claude-haiku-4-5", 1.),
            ("gpt-5-codex", 1.25),
        ] {
            let input = price / 1e6;
            p.table.insert(
                model.into(),
                Price {
                    input,
                    output: input * 5.,
                    cache_write: input * 1.25,
                    cache_read: input * 0.1,
                },
            );
        }
        p
    }

    pub fn load(offline: bool) -> Self {
        let fresh = (!offline)
            .then(|| {
                ureq::get(URL)
                    .config()
                    .timeout_global(Some(std::time::Duration::from_secs(15)))
                    .build()
                    .call()
                    .ok()
                    .and_then(|mut r| r.body_mut().read_to_string().ok())
            })
            .flatten()
            .filter(|s| {
                serde_json::from_str::<Value>(s).ok().is_some_and(|v| {
                    v.as_object()
                        .is_some_and(|o| o.values().any(|p| p["input_cost_per_token"].is_number()))
                })
            });
        let text = match (&fresh, cache_path()) {
            (Some(t), Some(p)) => {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&p, t);
                Some(t.clone())
            }
            (Some(t), None) => Some(t.clone()),
            (None, Some(p)) => std::fs::read_to_string(p).ok(),
            (None, None) => None,
        };
        let mut table = HashMap::new();
        if let Some(Ok(Value::Object(map))) = text.map(|t| serde_json::from_str(&t)) {
            for (k, v) in map {
                let f = |key: &str| v.get(key).and_then(Value::as_f64).unwrap_or(0.0);
                let input = f("input_cost_per_token");
                if input == 0.0 {
                    continue;
                }
                table.insert(
                    k.to_lowercase(),
                    Price {
                        input,
                        output: f("output_cost_per_token"),
                        cache_write: f("cache_creation_input_token_cost"),
                        cache_read: f("cache_read_input_token_cost"),
                    },
                );
            }
        }
        Pricing {
            table,
            memo: HashMap::new(),
        }
    }

    pub fn available(&self) -> bool {
        !self.table.is_empty()
    }

    pub fn cost(&mut self, e: &crate::usage::Event) -> Option<f64> {
        let p = self.get(&e.model)?;
        Some(
            e.input as f64 * p.input
                + e.output as f64 * p.output
                + e.cache_write as f64 * p.cache_write
                + e.cache_read as f64 * p.cache_read,
        )
    }

    pub fn get(&mut self, model: &str) -> Option<Price> {
        if let Some(p) = self.memo.get(model) {
            return *p;
        }
        let m = model.to_lowercase();
        let found = [m.clone(), format!("anthropic/{m}"), format!("openai/{m}")]
            .iter()
            .find_map(|k| self.table.get(k).copied())
            .or_else(|| {
                let (base, date) = m.rsplit_once('-')?;
                let base = if date.len() == 8
                    && date.bytes().all(|b| b.is_ascii_digit())
                    && chrono::NaiveDate::parse_from_str(date, "%Y%m%d").is_ok()
                {
                    base
                } else {
                    let n = m.len().checked_sub(10)?;
                    let date = m.get(n..)?;
                    if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
                        return None;
                    }
                    m.get(..n)?.strip_suffix('-')?
                };
                self.table
                    .get(base)
                    .or_else(|| self.table.get(&format!("anthropic/{base}")))
                    .or_else(|| self.table.get(&format!("openai/{base}")))
                    .copied()
            });
        self.memo.insert(model.to_string(), found);
        found
    }
}

#[test]
fn prices_only_match_real_dates() {
    let mut pricing = Pricing::default();
    pricing.table.insert("model".into(), Price::default());
    assert!(pricing.get("model-20260101").is_some());
    assert!(pricing.get("model-2026-12-01").is_some());
    assert!(pricing.get("model-something-new").is_none());
    assert!(pricing.get("model-20261440").is_none());
}
