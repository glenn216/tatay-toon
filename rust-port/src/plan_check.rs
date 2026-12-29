use regex::Regex;
use std::{collections::HashMap, fs};

const SIZES: &[&str] = &[
    "EWS", "WS", "MWS", "MS", "MCU", "CU", "ECU", "INSERT", "OTS", "POV", "TWO", "TWO-SHOT",
];
const ANGLES: &[&str] = &["eye", "high", "low", "bird", "worm", "dutch", "top"];
const MOVES: &[&str] = &[
    "locked", "push", "pull", "follow", "tilt", "pan", "truck", "pedestal", "crane",
];

#[derive(Default)]
struct Shot {
    fields: HashMap<String, String>,
    size: String,
    angle: String,
    move_kind: String,
}

type CheckResult = Result<(Vec<Shot>, Vec<String>, Vec<String>), String>;

pub fn run(path: &str) -> i32 {
    match check(path) {
        Ok((shots, warns, fails)) => {
            let mut sizes = HashMap::<String, usize>::new();
            let mut angles = HashMap::<String, usize>::new();
            let durations: Vec<f64> = shots
                .iter()
                .filter_map(|shot| shot.fields.get("dur"))
                .filter_map(|value| value.trim().trim_end_matches('s').parse().ok())
                .collect();
            for shot in &shots {
                *sizes.entry(shot.size.clone()).or_default() += 1;
                *angles.entry(shot.angle.clone()).or_default() += 1;
            }
            println!(
                "plan_check {path}: {} shots, {:.1} s{}",
                shots.len(),
                durations.iter().sum::<f64>(),
                if durations.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", average {:.1} s",
                        durations.iter().sum::<f64>() / durations.len() as f64
                    )
                }
            );
            println!("  sizes  {}", counts(&sizes));
            println!("  angles {}", counts(&angles));
            for warn in warns {
                println!("  WARN {warn}");
            }
            for fail in fails.iter().take(60) {
                println!("  FAIL {fail}");
            }
            if fails.len() > 60 {
                println!("  ... {} more", fails.len() - 60);
            }
            println!(
                "plan_check: {}",
                if fails.is_empty() { "PASS" } else { "FAIL" }
            );
            if fails.is_empty() {
                0
            } else {
                1
            }
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

fn counts(values: &HashMap<String, usize>) -> String {
    let mut values: Vec<_> = values.iter().collect();
    values.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    values
        .into_iter()
        .map(|(key, value)| format!("{key} {value}"))
        .collect::<Vec<_>>()
        .join("  ")
}

fn check(path: &str) -> CheckResult {
    let text = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    check_text(path, &text)
}

fn check_text(path: &str, text: &str) -> CheckResult {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    let table = (0..lines.len().saturating_sub(1)).find(|&index| {
        lines[index].starts_with('|')
            && lines[index + 1].starts_with('|')
            && lines[index + 1].contains("---")
            && (index == 0 || !lines[index - 1].starts_with('|'))
            && split_row(lines[index])
                .iter()
                .any(|header| header.eq_ignore_ascii_case("id"))
            && split_row(lines[index])
                .iter()
                .any(|header| header.eq_ignore_ascii_case("size"))
    });
    let pick = table.ok_or_else(|| format!("plan_check: no table in {path}"))?;
    let head: Vec<String> = split_row(lines[pick])
        .into_iter()
        .map(|value| value.to_lowercase())
        .collect();
    let indexes = [
        "id",
        "dur",
        "function",
        "size",
        "angle",
        "side",
        "lens",
        "blocking",
        "expression",
        "move",
        "set",
    ]
    .iter()
    .map(|name| {
        (
            *name,
            head.iter()
                .position(|value| value == name || value.starts_with(name)),
        )
    })
    .collect::<HashMap<_, _>>();
    let missing: Vec<_> = ["id", "function", "size", "angle", "move"]
        .iter()
        .filter(|name| indexes[*name].is_none())
        .copied()
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "plan_check: {path} is not on the template (missing columns: {}). Template: engine/starter/SHOT-PLAN-TEMPLATE.md",
            missing.join(", ")
        ));
    }

    let mut shots = Vec::new();
    for line in &lines[pick + 2..] {
        if !line.starts_with('|') {
            break;
        }
        let cells = split_row(line);
        let mut fields = HashMap::new();
        for (name, index) in &indexes {
            fields.insert(
                (*name).to_string(),
                cells
                    .get(index.unwrap_or(usize::MAX))
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        let size = fields
            .get("size")
            .cloned()
            .unwrap_or_default()
            .to_uppercase();
        let angle = fields
            .get("angle")
            .cloned()
            .unwrap_or_default()
            .to_lowercase();
        let move_text = fields
            .get("move")
            .cloned()
            .unwrap_or_default()
            .to_lowercase();
        let move_kind = move_text
            .split([' ', ':', ';', '(', ','])
            .next()
            .unwrap_or("locked")
            .to_string();
        shots.push(Shot {
            fields,
            size: size.split_whitespace().next().unwrap_or_default().into(),
            angle: angle.split_whitespace().next().unwrap_or_default().into(),
            move_kind,
        });
    }

    let mut fails = Vec::new();
    let mut warns = Vec::new();
    let camera_reason = Regex::new(r"[:(]\s*\S{3,}").unwrap();
    for shot in &shots {
        let id = shot.fields.get("id").map(String::as_str).unwrap_or("?");
        for field in ["function", "size", "angle"] {
            if shot
                .fields
                .get(field)
                .map(|value| value.is_empty() || value == "-")
                .unwrap_or(true)
            {
                fails.push(format!("{id}: no {field}"));
            }
        }
        if !shot.size.is_empty() && !SIZES.contains(&shot.size.as_str()) {
            fails.push(format!(
                "{id}: size '{}' (use {})",
                shot.fields["size"],
                SIZES.join(", ")
            ));
        }
        if !shot.angle.is_empty() && !ANGLES.contains(&shot.angle.as_str()) {
            fails.push(format!(
                "{id}: angle '{}' (use {})",
                shot.fields["angle"],
                ANGLES.join(", ")
            ));
        }
        let move_text = shot
            .fields
            .get("move")
            .map(String::as_str)
            .unwrap_or("locked");
        if !MOVES.contains(&shot.move_kind.as_str()) && !move_text.starts_with("dissolve") {
            fails.push(format!("{id}: move '{move_text}'"));
        }
        if shot.move_kind != "locked"
            && MOVES.contains(&shot.move_kind.as_str())
            && !camera_reason.is_match(move_text)
        {
            fails.push(format!("{id}: camera {} has no reason", shot.move_kind));
        }
    }

    for pair in shots.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let dissolve = b
            .fields
            .get("move")
            .map(|value| value.to_lowercase().contains("dissolve"))
            .unwrap_or(false);
        let same_set = a.fields.get("set") == b.fields.get("set");
        let same = a.size == b.size
            && a.angle == b.angle
            && a.fields.get("side").map(|value| value.to_lowercase())
                == b.fields.get("side").map(|value| value.to_lowercase());
        if !dissolve && same_set && same && a.size != "INSERT" {
            fails.push(format!(
                "{}: same size, angle and side as {}",
                b.fields["id"], a.fields["id"]
            ));
        }
    }

    let expression_re = Regex::new(r"([\w .]+?)\s*:\s*([\w-]+)").unwrap();
    let mut runs: HashMap<String, (String, usize)> = HashMap::new();
    for shot in &shots {
        let expressions: HashMap<String, String> = expression_re
            .captures_iter(
                shot.fields
                    .get("expression")
                    .map(String::as_str)
                    .unwrap_or(""),
            )
            .map(|capture| (capture[1].trim().to_lowercase(), capture[2].to_lowercase()))
            .collect();
        for (who, expression) in &expressions {
            let count = runs
                .get(who)
                .map(|(last, count)| if last == expression { count + 1 } else { 1 })
                .unwrap_or(1);
            runs.insert(who.clone(), (expression.clone(), count));
            if count == 3 {
                fails.push(format!(
                    "{}: {who} has '{expression}' 3 shots in a row",
                    shot.fields["id"]
                ));
            }
        }
        runs.retain(|who, _| expressions.contains_key(who));
    }

    if !durations_empty(&shots) {
        let durations: Vec<f64> = shots
            .iter()
            .filter_map(|shot| shot.fields.get("dur"))
            .filter_map(|value| value.trim().trim_end_matches('s').parse().ok())
            .collect();
        if durations.iter().sum::<f64>() / (durations.len() as f64) < 2.5 {
            warns.push(format!(
                "average shot {:.1} s (target 3-4 s)",
                durations.iter().sum::<f64>() / durations.len() as f64
            ));
        }
    }
    let frontal = shots
        .iter()
        .filter(|shot| {
            shot.angle == "eye"
                && matches!(
                    shot.fields
                        .get("side")
                        .map(|value| value.to_lowercase())
                        .as_deref(),
                    Some("") | Some("front") | Some("frontal") | None
                )
        })
        .count();
    if !shots.is_empty() && frontal as f64 / shots.len() as f64 > 0.45 {
        warns.push(format!("{frontal}/{} shots eye-level frontal", shots.len()));
    }
    let moving = shots
        .iter()
        .filter(|shot| shot.move_kind != "locked")
        .count();
    if !shots.is_empty() && moving as f64 / shots.len() as f64 > 0.25 {
        warns.push(format!("{moving}/{} shots move", shots.len()));
    }

    Ok((shots, warns, fails))
}

fn durations_empty(shots: &[Shot]) -> bool {
    !shots.iter().any(|shot| {
        shot.fields
            .get("dur")
            .is_some_and(|value| !value.is_empty())
    })
}

fn split_row(line: &str) -> Vec<String> {
    line.trim_matches('|')
        .split('|')
        .map(|value| value.trim().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::check_text;

    #[test]
    fn accepts_a_valid_plan() {
        let plan = "| ID | Dur | Function | Size | Angle | Side | Move | Set |\n|---|---|---|---|---|---|---|---|\n| A01 | 3 | establish | WS | eye | three-quarter | locked | room . day |\n";
        let (_, _, fails) = check_text("plan.md", plan).unwrap();
        assert!(fails.is_empty());
    }

    #[test]
    fn rejects_missing_camera_reason() {
        let plan = "| ID | Dur | Function | Size | Angle | Side | Move | Set |\n|---|---|---|---|---|---|---|---|\n| A01 | 3 | establish | WS | eye | front | push | room . day |\n";
        let (_, _, fails) = check_text("plan.md", plan).unwrap();
        assert!(fails.iter().any(|fail| fail.contains("no reason")));
    }
}
