//! cronnext: cron expressions, their next runs in a zone, and their fields.

mod expression;
mod schedule;
mod tzif;

use std::process::ExitCode;

use expression::{Expression, Field};
use tzif::Zone;

const USAGE: &str = "usage: cronnext next --expr EXPR --from TIME [--count N] [--tz ZONE]\n       cronnext explain --expr EXPR";

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if (other as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", other as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn values(field: &Field) -> String {
    field
        .values
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn explain(expression: &Expression) -> String {
    format!(
        concat!(
            "{{\"expression\":{},\"fields\":{{",
            "\"minute\":{{\"text\":{},\"values\":[{}]}},",
            "\"hour\":{{\"text\":{},\"values\":[{}]}},",
            "\"day_of_month\":{{\"text\":{},\"values\":[{}]}},",
            "\"month\":{{\"text\":{},\"values\":[{}]}},",
            "\"day_of_week\":{{\"text\":{},\"values\":[{}]}}",
            "}}}}"
        ),
        quote(&expression.text),
        quote(&expression.minute.text),
        values(&expression.minute),
        quote(&expression.hour.text),
        values(&expression.hour),
        quote(&expression.day_of_month.text),
        values(&expression.day_of_month),
        quote(&expression.month.text),
        values(&expression.month),
        quote(&expression.day_of_week.text),
        values(&expression.day_of_week),
    )
}

struct Options {
    expression: String,
    from: Option<String>,
    count: usize,
    zone: String,
}

fn options(args: &[String], command: &str) -> Result<Options, String> {
    let mut expression = None;
    let mut from = None;
    let mut count = 1;
    let mut zone = String::from("UTC");
    let mut index = 0;
    while index < args.len() {
        let name = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("{name} needs a value"))?;
        match name {
            "--expr" => expression = Some(value.clone()),
            "--from" if command == "next" => from = Some(value.clone()),
            "--count" if command == "next" => {
                count = value
                    .parse()
                    .map_err(|_| format!("{value:?} is not a count"))?;
                if !(1..=100).contains(&count) {
                    return Err(format!("a count of {count} is not 1 to 100"));
                }
            }
            "--tz" if command == "next" => zone = value.clone(),
            other => return Err(format!("unknown option {other:?}")),
        }
        index += 2;
    }
    let expression = expression.ok_or("--expr is missing")?;
    if command == "next" && from.is_none() {
        return Err("--from is missing".into());
    }
    Ok(Options {
        expression,
        from,
        count,
        zone,
    })
}

fn run() -> Result<(), (u8, String)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().ok_or((2, USAGE.to_string()))?;
    if command != "next" && command != "explain" {
        return Err((2, format!("unknown command {command:?}\n{USAGE}")));
    }
    let options = options(&args[1..], command).map_err(|why| (2, why))?;
    let expression = Expression::parse(&options.expression).map_err(|why| (2, why))?;
    if command == "explain" {
        println!("{}", explain(&expression));
        return Ok(());
    }
    let from =
        schedule::parse_instant(options.from.as_deref().unwrap_or("")).map_err(|why| (2, why))?;
    let zone = Zone::load(&options.zone).map_err(|why| (2, why))?;
    let runs =
        schedule::next_runs(&expression, &zone, from, options.count).map_err(|why| (1, why))?;
    let listed = runs
        .iter()
        .map(|run| quote(run))
        .collect::<Vec<_>>()
        .join(",");
    println!("{{\"runs\":[{listed}]}}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, why)) => {
            eprintln!("cronnext: {why}");
            ExitCode::from(code)
        }
    }
}
