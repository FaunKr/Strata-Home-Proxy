//! A five-field cron expression: parsing it and its day rule.

pub struct Field {
    pub text: String,
    pub values: Vec<u32>,
    pub star: bool,
}

impl Field {
    pub fn contains(&self, value: u32) -> bool {
        self.values.binary_search(&value).is_ok()
    }
}

pub struct Expression {
    pub text: String,
    pub minute: Field,
    pub hour: Field,
    pub day_of_month: Field,
    pub month: Field,
    pub day_of_week: Field,
}

const MONTHS: [(&str, u32); 12] = [
    ("JAN", 1),
    ("FEB", 2),
    ("MAR", 3),
    ("APR", 4),
    ("MAY", 5),
    ("JUN", 6),
    ("JUL", 7),
    ("AUG", 8),
    ("SEP", 9),
    ("OCT", 10),
    ("NOV", 11),
    ("DEC", 12),
];

const WEEKDAYS: [(&str, u32); 7] = [
    ("SUN", 0),
    ("MON", 1),
    ("TUE", 2),
    ("WED", 3),
    ("THU", 4),
    ("FRI", 5),
    ("SAT", 6),
];

fn value(token: &str, min: u32, max: u32, names: &[(&str, u32)]) -> Result<u32, String> {
    for (name, number) in names {
        if token.eq_ignore_ascii_case(name) {
            return Ok(*number);
        }
    }
    let number: u32 = token
        .parse()
        .map_err(|_| format!("{token:?} is not a number or a name"))?;
    if number < min || number > max {
        return Err(format!("{number} is outside {min}-{max}"));
    }
    Ok(number)
}

fn field(text: &str, min: u32, max: u32, names: &[(&str, u32)]) -> Result<Field, String> {
    let mut values = Vec::new();
    for item in text.split(',') {
        if item.is_empty() {
            return Err("an empty list item".into());
        }
        if item == "*" {
            values.extend(min..=max);
            continue;
        }
        if let Some(step_text) = item.strip_prefix("*/") {
            let step = step(step_text)?;
            values.extend((min..=max).step_by(step));
            continue;
        }
        let (base, step) = match item.split_once('/') {
            Some((base, step_text)) => (base, Some(step(step_text)?)),
            None => (item, None),
        };
        let step = step.unwrap_or(1);
        match base.split_once('-') {
            Some((start, end)) => {
                let start = value(start, min, max, names)?;
                let end = value(end, min, max, names)?;
                if start > end {
                    return Err(format!("{start}-{end} runs backwards"));
                }
                values.extend((start..=end).step_by(step));
            }
            None => {
                let single = value(base, min, max, names)?;
                if step == 1 {
                    values.push(single);
                } else {
                    values.extend((single..=max).step_by(step));
                }
            }
        }
    }
    values.sort_unstable();
    values.dedup();
    Ok(Field {
        text: text.to_string(),
        values,
        star: text == "*",
    })
}

fn step(text: &str) -> Result<usize, String> {
    let step: usize = text
        .parse()
        .map_err(|_| format!("{text:?} is not a step"))?;
    if step == 0 {
        return Err("a step of 0".into());
    }
    Ok(step)
}

impl Expression {
    pub fn parse(text: &str) -> Result<Self, String> {
        let parts: Vec<&str> = text.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!("{} fields, not 5", parts.len()));
        }
        let mut day_of_week = field(parts[4], 0, 7, &WEEKDAYS)?;
        for day in &mut day_of_week.values {
            if *day == 7 {
                *day = 0;
            }
        }
        day_of_week.values.sort_unstable();
        day_of_week.values.dedup();
        Ok(Expression {
            text: text.to_string(),
            minute: field(parts[0], 0, 59, &[])?,
            hour: field(parts[1], 0, 23, &[])?,
            day_of_month: field(parts[2], 1, 31, &[])?,
            month: field(parts[3], 1, 12, &MONTHS)?,
            day_of_week,
        })
    }

    /// A day matches when both day fields allow it, or when the restricted
    /// one of them allows it.
    pub fn day_matches(&self, day_of_month: u32, day_of_week: u32) -> bool {
        let month_day = self.day_of_month.contains(day_of_month);
        let weekday = self.day_of_week.contains(day_of_week);
        match (self.day_of_month.star, self.day_of_week.star) {
            (true, true) => true,
            (true, false) => weekday,
            (false, true) => month_day,
            (false, false) => month_day || weekday,
        }
    }
}
