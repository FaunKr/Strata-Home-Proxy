//! The code benchmark's judge: after a run's tasks end, the proxy asks an
//! OpenAI-compatible model one chat completion per task. It sees the brief,
//! the reference (one possible solution, for orientation) and the change, and
//! answers a grade and a sentence per criterion. The quality score takes half
//! a point off per warning the change added and points off a change far
//! larger than the reference. The judge's key stays in the proxy; the runner
//! is never told about the judge.

use std::time::Duration;

use serde_json::{Value, json};
use strata_admin_ui::api::{CodeBenchQuality, CodeBenchReason, CodeBenchRun, CodeBenchTask};

use super::{Kind, Suite, Task};
use crate::state::AppState;

/// The rubric's criteria, in the order the answer asks for them.
const CRITERIA: [&str; 5] = [
    "readability",
    "structure",
    "conventions",
    "error handling",
    "scope",
];

/// A judge that takes longer than this is given up on; the run goes on.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Why a task has no quality score.
const NO_JUDGE: &str = "No judge is set. Set its address, key and model under Strata → Connection.";

const RUBRIC: &str = "\
You grade the change a model made for a programming task. Judge only what the \
change shows, against the brief below.

Give each criterion a grade from 0 to 10 and one sentence that says why:
- readability: is the code easy to read and understand?
- structure: does it fit together in clear, sensible pieces?
- conventions: does it follow the conventions of the code it sits in?
- error handling: does it handle the wrong input, failure and edge cases it should?
- scope: does it change just what the task needs, without unrelated rewrites?

The reference is one possible solution, for orientation only; it is not the \
one right answer. A change may be better or worse than it.

Answer with JSON only, exactly in this shape, with one entry per criterion:
{\"readability\": {\"grade\": 0, \"reason\": \"one sentence\"}, \
\"structure\": {\"grade\": 0, \"reason\": \"one sentence\"}, \
\"conventions\": {\"grade\": 0, \"reason\": \"one sentence\"}, \
\"error handling\": {\"grade\": 0, \"reason\": \"one sentence\"}, \
\"scope\": {\"grade\": 0, \"reason\": \"one sentence\"}}";

/// Grades every finished task of `run` that has no grade yet, with the judge
/// the settings name; `run.judge_model` records who graded. A task the judge
/// cannot grade keeps the reason and the run goes on.
pub async fn grade(state: &AppState, suite: Suite, run: &mut CodeBenchRun) {
    let cfg = state.cfg();
    let model = cfg.code_bench_judge_model.clone();
    let url = cfg.code_bench_judge_url.clone();
    let (Some(model), Some(url)) = (model, url) else {
        for task in finished(run) {
            task.quality_error
                .get_or_insert_with(|| NO_JUDGE.to_string());
        }
        return;
    };
    run.judge_model = Some(model.clone());
    let client = match reqwest::Client::builder()
        .connect_timeout(TIMEOUT)
        .timeout(TIMEOUT)
        .build()
    {
        Ok(client) => client,
        Err(e) => {
            let why = format!("The judge could not be called: {e}");
            for task in finished(run) {
                task.quality_error.get_or_insert(why.clone());
            }
            return;
        }
    };
    for task in finished(run) {
        if task.quality.is_some() || task.quality_error.is_some() {
            continue;
        }
        match ask(
            &client,
            &url,
            cfg.code_bench_judge_key.as_deref(),
            &model,
            suite,
            task,
        )
        .await
        {
            Ok(quality) => task.quality = Some(quality),
            Err(why) => task.quality_error = Some(why),
        }
    }
}

/// The tasks whose work ended, also at the time limit; a cancelled task
/// keeps no grade.
fn finished(run: &mut CodeBenchRun) -> impl Iterator<Item = &mut CodeBenchTask> {
    run.tasks
        .iter_mut()
        .filter(|t| t.state == "done" || t.timed_out)
}

/// One chat completion for `task`, turned into its quality block.
async fn ask(
    client: &reqwest::Client,
    url: &str,
    key: Option<&str>,
    model: &str,
    suite: Suite,
    task: &CodeBenchTask,
) -> Result<CodeBenchQuality, String> {
    let request = client.post(format!("{url}/v1/chat/completions"));
    let request = match key {
        Some(key) => request.bearer_auth(key),
        None => request,
    };
    let resp = request
        .json(&json!({
            "model": model,
            "temperature": 0,
            "messages": [{"role": "system", "content": prompt(suite, task)}],
        }))
        .send()
        .await
        .map_err(|e| format!("The judge does not answer: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("The judge answered {status}."));
    }
    let answer: Value = resp
        .json()
        .await
        .map_err(|e| format!("The judge's answer could not be read: {e}"))?;
    let content = answer["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| "The judge's answer could not be read: it has no message.".to_string())?;
    let (grade, reasons) = parse_answer(content)?;
    let (score, size_ratio) = score(
        grade,
        task.warnings_added.len(),
        task.lines_changed,
        task.reference_lines_changed,
    );
    Ok(CodeBenchQuality {
        grade,
        reasons,
        warnings_added: task.warnings_added.clone(),
        size_ratio,
        score,
    })
}

/// What the judge is shown: the fixed rubric, the brief, the reference and the
/// change; a new-repo task's whole project instead of only its change.
fn prompt(suite: Suite, task: &CodeBenchTask) -> String {
    let definition = suite.tasks().iter().find(|t| t.name == task.name);
    let brief = definition.map_or("", |t| t.task);
    let reference = definition
        .and_then(reference_text)
        .or_else(|| {
            task.reference_diff
                .clone()
                .filter(|text| !text.trim().is_empty())
        })
        .unwrap_or_else(|| "No reference is available.".to_string());
    let change = if task.kind == "new-repo" && !task.files.is_empty() {
        let mut text = String::from("# The project the model left\n");
        for (path, content) in &task.files {
            text.push_str(&format!("\n## {path}\n\n{content}\n"));
        }
        text
    } else {
        format!(
            "# The change\n\n{}",
            task.diff
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or("The model left no change.")
        )
    };
    format!("{RUBRIC}\n\n# The brief\n\n{brief}\n\n# The reference\n\n{reference}\n\n{change}")
}

/// A task's reference solution as text, by path.
fn reference_text(task: &Task) -> Option<String> {
    let files: super::Reference = match task.kind {
        Kind::Files { reference, .. } | Kind::NewRepo { reference } => reference,
        Kind::Repo => return None,
    };
    let mut text = String::new();
    for (path, content) in files {
        text.push_str(&format!("\n## {path}\n\n{content}\n"));
    }
    Some(text)
}

/// The mean of the criteria's grades and their sentences, one decimal.
fn parse_answer(content: &str) -> Result<(f64, Vec<CodeBenchReason>), String> {
    let text = content.trim();
    let text = match text.strip_prefix("```") {
        Some(rest) => {
            let rest = rest.split_once('\n').map_or("", |(_, body)| body);
            rest.strip_suffix("```").unwrap_or(rest).trim()
        }
        None => text,
    };
    let answer: Value = serde_json::from_str(text)
        .map_err(|e| format!("The judge's answer could not be read: {e}"))?;
    let mut reasons = Vec::new();
    for criterion in CRITERIA {
        let entry = answer
            .get(criterion)
            .ok_or_else(|| format!("The judge's answer has no \"{criterion}\"."))?;
        let grade = entry["grade"]
            .as_f64()
            .filter(|g| (0.0..=10.0).contains(g))
            .ok_or_else(|| format!("The judge's answer has no grade for \"{criterion}\"."))?;
        let reason = entry["reason"]
            .as_str()
            .filter(|r| !r.trim().is_empty())
            .ok_or_else(|| format!("The judge's answer has no reason for \"{criterion}\"."))?;
        reasons.push(CodeBenchReason {
            criterion: criterion.to_string(),
            grade: tenth(grade),
            reason: reason.trim().to_string(),
        });
    }
    let mean = reasons.iter().map(|r| r.grade).sum::<f64>() / reasons.len() as f64;
    Ok((tenth(mean), reasons))
}

/// The quality score and the change's size against the reference: half a
/// point off per warning, at most 3; one point off over twice the reference's
/// size, two over three times; never below 0. The size part is skipped while
/// the reference has no counted line.
pub fn score(grade: f64, warnings: usize, lines: u64, reference_lines: u64) -> (f64, Option<f64>) {
    let warnings = (0.5 * warnings as f64).min(3.0);
    let ratio = (reference_lines > 0).then(|| lines as f64 / reference_lines as f64);
    let size = match ratio {
        Some(ratio) if ratio > 3.0 => 2.0,
        Some(ratio) if ratio > 2.0 => 1.0,
        _ => 0.0,
    };
    let score = (grade - warnings - size).max(0.0);
    (tenth(score), ratio.map(tenth))
}

/// A number as the tables show it.
fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// The model ids the judge's service lists; why not if it cannot be asked.
pub async fn models(state: &AppState) -> Result<Vec<String>, String> {
    let cfg = state.cfg();
    let url = cfg
        .code_bench_judge_url
        .clone()
        .ok_or_else(|| "No judge address is set.".to_string())?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let request = client.get(format!("{url}/v1/models"));
    let request = match cfg.code_bench_judge_key.as_deref() {
        Some(key) => request.bearer_auth(key),
        None => request,
    };
    let resp = request
        .send()
        .await
        .map_err(|e| format!("The judge does not answer: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("The judge answered {}.", resp.status()));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("The judge's list of models could not be read: {e}"))?;
    let models = body["data"]
        .as_array()
        .map(|data| {
            data.iter()
                .filter_map(|m| m["id"].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grade_is_the_mean_of_the_criteria() {
        let answer = json!({
            "readability": {"grade": 8, "reason": "clear"},
            "structure": {"grade": 9, "reason": "small pieces"},
            "conventions": {"grade": 7, "reason": "fits"},
            "error handling": {"grade": 8, "reason": "checked"},
            "scope": {"grade": 8, "reason": "narrow"},
        });
        let (grade, reasons) = parse_answer(&answer.to_string()).unwrap();
        assert_eq!(grade, 8.0);
        assert_eq!(reasons.len(), 5);
    }

    #[test]
    fn a_fenced_answer_is_read() {
        let answer = "```json\n{\"readability\": {\"grade\": 6, \"reason\": \"ok\"}, \
             \"structure\": {\"grade\": 6, \"reason\": \"ok\"}, \
             \"conventions\": {\"grade\": 6, \"reason\": \"ok\"}, \
             \"error handling\": {\"grade\": 6, \"reason\": \"ok\"}, \
             \"scope\": {\"grade\": 6, \"reason\": \"ok\"}}\n```";
        assert_eq!(parse_answer(answer).unwrap().0, 6.0);
    }

    #[test]
    fn an_answer_without_a_criterion_cannot_be_read() {
        assert!(parse_answer("{\"readability\": {\"grade\": 8, \"reason\": \"x\"}}").is_err());
        assert!(parse_answer("not json").is_err());
        assert!(
            parse_answer(
                "{\"readability\": {\"grade\": 11, \"reason\": \"x\"}, \
                 \"structure\": {\"grade\": 8, \"reason\": \"x\"}, \
                 \"conventions\": {\"grade\": 8, \"reason\": \"x\"}, \
                 \"error handling\": {\"grade\": 8, \"reason\": \"x\"}, \
                 \"scope\": {\"grade\": 8, \"reason\": \"x\"}}"
            )
            .is_err()
        );
    }

    #[test]
    fn warnings_take_half_a_point_off_each_up_to_three() {
        assert_eq!(score(8.0, 2, 5, 10), (7.0, Some(0.5)));
        assert_eq!(score(8.0, 8, 5, 10), (5.0, Some(0.5)));
    }

    #[test]
    fn a_change_far_larger_than_the_reference_loses_points() {
        assert_eq!(score(8.0, 0, 20, 10), (8.0, Some(2.0)));
        assert_eq!(score(8.0, 0, 21, 10), (7.0, Some(2.1)));
        assert_eq!(score(8.0, 0, 31, 10), (6.0, Some(3.1)));
        assert_eq!(score(8.0, 0, 5, 10), (8.0, Some(0.5)));
        assert_eq!(score(8.0, 0, 5, 0), (8.0, None));
    }

    #[test]
    fn the_quality_score_never_goes_below_zero() {
        assert_eq!(score(1.0, 10, 31, 10), (0.0, Some(3.1)));
    }
}
