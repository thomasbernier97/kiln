//! Reads benchmark results from the core's serial output and compares them
//! with `bench/budgets.toml`.
//!
//! The core prints one line per result: `bench: <name> <value> <unit>`, and
//! `bench: done` when it has finished.

use std::collections::BTreeMap;

use crate::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measurement {
    pub name: String,
    pub value: u64,
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    /// The largest acceptable value.
    pub max: u64,
    pub unit: String,
    /// If true, going over `max` fails the run. If false it is only reported;
    /// used for wall-clock style numbers that are noise on shared machines.
    pub gate: bool,
}

/// Results found in serial output, and whether the core said it finished.
pub fn parse_results(serial: &str) -> Result<(Vec<Measurement>, bool)> {
    let mut results = Vec::new();
    let mut done = false;
    for line in serial.lines() {
        let Some(rest) = line.trim().strip_prefix("bench: ") else {
            continue;
        };
        if rest == "done" {
            done = true;
            continue;
        }
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let [name, value, unit] = fields[..] else {
            return Err(format!("malformed benchmark line: `{line}`").into());
        };
        let value = value
            .parse()
            .map_err(|_| format!("benchmark value is not a whole number: `{line}`"))?;
        results.push(Measurement {
            name: name.into(),
            value,
            unit: unit.into(),
        });
    }
    Ok((results, done))
}

/// Parses the budgets file. The format is a small subset of TOML: a
/// `[name]` line starts a budget, followed by `max`, `unit` and `gate` lines.
pub fn parse_budgets(text: &str) -> Result<BTreeMap<String, Budget>> {
    #[derive(Default)]
    struct Partial {
        name: String,
        max: Option<u64>,
        unit: Option<String>,
        gate: Option<bool>,
    }

    fn finish(budgets: &mut BTreeMap<String, Budget>, partial: Option<Partial>) -> Result<()> {
        if let Some(Partial {
            name,
            max,
            unit,
            gate,
        }) = partial
        {
            let budget = Budget {
                max: max.ok_or_else(|| format!("budget [{name}] has no `max`"))?,
                unit: unit.ok_or_else(|| format!("budget [{name}] has no `unit`"))?,
                gate: gate.ok_or_else(|| format!("budget [{name}] has no `gate`"))?,
            };
            if budgets.insert(name.clone(), budget).is_some() {
                return Err(format!("budget [{name}] appears twice").into());
            }
        }
        Ok(())
    }

    let mut budgets = BTreeMap::new();
    let mut current: Option<Partial> = None;

    for (number, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let bad = || {
            format!(
                "budgets file line {}: cannot understand `{raw}`",
                number + 1
            )
        };
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            finish(&mut budgets, current.take())?;
            current = Some(Partial {
                name: name.trim().to_string(),
                ..Default::default()
            });
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(bad)?;
        let (key, value) = (key.trim(), value.trim());
        let entry = current.as_mut().ok_or_else(bad)?;
        match key {
            "max" => entry.max = Some(value.replace('_', "").parse().map_err(|_| bad())?),
            "unit" => {
                let unit = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
                entry.unit = Some(unit.ok_or_else(bad)?.to_string());
            }
            "gate" => entry.gate = Some(value.parse().map_err(|_| bad())?),
            _ => return Err(bad().into()),
        }
    }
    finish(&mut budgets, current)?;
    Ok(budgets)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// At or under the budget.
    Within,
    /// Over a budget that is only reported.
    OverReported,
    /// Over a budget that fails the run.
    OverGated,
    /// The budgets file lists it but the core did not report it.
    Missing,
    /// The core reported it but there is no budget, or the unit differs.
    NoBudget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub value: Option<u64>,
    pub max: Option<u64>,
    pub unit: String,
    pub verdict: Verdict,
}

impl Row {
    pub fn fails(&self) -> bool {
        matches!(
            self.verdict,
            Verdict::OverGated | Verdict::Missing | Verdict::NoBudget
        )
    }
}

/// Compares results with budgets. Every result needs a budget and every
/// budget needs a result, so the two cannot drift apart unnoticed.
pub fn compare(results: &[Measurement], budgets: &BTreeMap<String, Budget>) -> Vec<Row> {
    let mut rows = Vec::new();
    for result in results {
        let budget = budgets.get(&result.name).filter(|b| b.unit == result.unit);
        let verdict = match budget {
            None => Verdict::NoBudget,
            Some(b) if result.value <= b.max => Verdict::Within,
            Some(b) if b.gate => Verdict::OverGated,
            Some(_) => Verdict::OverReported,
        };
        rows.push(Row {
            name: result.name.clone(),
            value: Some(result.value),
            max: budget.map(|b| b.max),
            unit: result.unit.clone(),
            verdict,
        });
    }
    for (name, budget) in budgets {
        if !results.iter().any(|r| &r.name == name) {
            rows.push(Row {
                name: name.clone(),
                value: None,
                max: Some(budget.max),
                unit: budget.unit.clone(),
                verdict: Verdict::Missing,
            });
        }
    }
    rows
}

pub fn render(rows: &[Row]) -> String {
    let show = |v: Option<u64>| v.map_or("-".to_string(), |v| v.to_string());
    let mut out = format!(
        "{:<28} {:>12} {:>12}  {:<12} {}\n",
        "benchmark", "value", "budget", "unit", "verdict"
    );
    for row in rows {
        let verdict = match row.verdict {
            Verdict::Within => "within budget",
            Verdict::OverReported => "OVER budget (reported only)",
            Verdict::OverGated => "OVER budget (fails)",
            Verdict::Missing => "MISSING: no result (fails)",
            Verdict::NoBudget => "NO matching budget (fails)",
        };
        out.push_str(&format!(
            "{:<28} {:>12} {:>12}  {:<12} {}\n",
            row.name,
            show(row.value),
            show(row.max),
            row.unit,
            verdict
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUDGETS: &str = "
# comment
[fast]
max = 1_000   # ticks
unit = \"tsc_ticks\"
gate = true

[slow]
max = 5
unit = \"ns\"
gate = false
";

    fn m(name: &str, value: u64, unit: &str) -> Measurement {
        Measurement {
            name: name.into(),
            value,
            unit: unit.into(),
        }
    }

    #[test]
    fn parses_results_and_ignores_other_lines() {
        let serial = "BdsDxe: starting\nkiln: hi\nbench: fast 42 tsc_ticks\n  bench: slow 7 ns\nbench: done\n";
        let (results, done) = parse_results(serial).unwrap();
        assert_eq!(
            results,
            vec![m("fast", 42, "tsc_ticks"), m("slow", 7, "ns")]
        );
        assert!(done);
    }

    #[test]
    fn notices_an_unfinished_run_and_bad_lines() {
        assert!(!parse_results("bench: fast 1 ns\n").unwrap().1);
        assert!(parse_results("bench: fast ns\n").is_err());
        assert!(parse_results("bench: fast 1.5 ns\n").is_err());
    }

    #[test]
    fn parses_budgets() {
        let budgets = parse_budgets(BUDGETS).unwrap();
        assert_eq!(budgets.len(), 2);
        assert_eq!(
            budgets["fast"],
            Budget {
                max: 1000,
                unit: "tsc_ticks".into(),
                gate: true
            }
        );
        assert_eq!(
            budgets["slow"],
            Budget {
                max: 5,
                unit: "ns".into(),
                gate: false
            }
        );
    }

    #[test]
    fn rejects_broken_budgets() {
        assert!(parse_budgets("max = 1\n").is_err());
        assert!(parse_budgets("[a]\nmax = 1\nunit = \"ns\"\n").is_err());
        assert!(parse_budgets("[a]\nmax = x\n").is_err());
        assert!(parse_budgets("[a]\ncolour = 1\n").is_err());
        let twice =
            "[a]\nmax = 1\nunit = \"ns\"\ngate = true\n[a]\nmax = 1\nunit = \"ns\"\ngate = true\n";
        assert!(parse_budgets(twice).is_err());
    }

    #[test]
    fn compares_each_case() {
        let budgets = parse_budgets(BUDGETS).unwrap();
        let verdicts = |results: &[Measurement]| -> Vec<(String, Verdict)> {
            compare(results, &budgets)
                .into_iter()
                .map(|r| (r.name, r.verdict))
                .collect()
        };
        assert_eq!(
            verdicts(&[m("fast", 1000, "tsc_ticks"), m("slow", 5, "ns")]),
            vec![
                ("fast".into(), Verdict::Within),
                ("slow".into(), Verdict::Within)
            ]
        );
        assert_eq!(
            verdicts(&[m("fast", 1001, "tsc_ticks"), m("slow", 6, "ns")]),
            vec![
                ("fast".into(), Verdict::OverGated),
                ("slow".into(), Verdict::OverReported)
            ]
        );
        assert_eq!(
            verdicts(&[m("fast", 1, "ns"), m("other", 1, "ns")]),
            vec![
                ("fast".into(), Verdict::NoBudget),
                ("other".into(), Verdict::NoBudget),
                ("slow".into(), Verdict::Missing)
            ]
        );
    }

    #[test]
    fn only_some_verdicts_fail() {
        let row = |verdict| Row {
            name: "x".into(),
            value: None,
            max: None,
            unit: "ns".into(),
            verdict,
        };
        assert!(!row(Verdict::Within).fails());
        assert!(!row(Verdict::OverReported).fails());
        assert!(row(Verdict::OverGated).fails());
        assert!(row(Verdict::Missing).fails());
        assert!(row(Verdict::NoBudget).fails());
    }
}
