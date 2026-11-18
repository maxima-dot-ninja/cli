use anyhow::Result;
use console::style;
use serde_json::Value;

/// A column or a field: the heading it prints under, and the JSON pointer its value comes from.
pub type Column<'a> = (&'a str, &'a str);

pub fn header() {
    println!();
    println!("  {}  {}", style("ahref").magenta().bold(), style("Ahrefs from the terminal").dim());
    println!();
}

pub fn json_value(value: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

/// A cell as one line: strings bare, everything else compact JSON, long ones cut.
pub fn cell(value: &Value, width: usize) -> String {
    let text = match value {
        Value::Null => "—".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let text = text.replace('\n', " ");
    match text.chars().count() > width {
        true => format!("{}…", text.chars().take(width.saturating_sub(1)).collect::<String>()),
        false => text,
    }
}

/// Columns sized to their content, capped so a long URL does not eat the terminal.
fn grid(heads: &[&str], rows: &[Vec<Value>], max_width: usize) {
    if rows.is_empty() {
        println!("\n  {}\n", style("No rows.").dim());
        return;
    }
    let mut widths: Vec<usize> = heads.iter().map(|head| head.chars().count()).collect();
    for row in rows {
        for (i, value) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell(value, max_width).chars().count());
        }
    }
    for width in widths.iter_mut() {
        *width = (*width).min(max_width);
    }

    println!();
    let head: Vec<String> = heads.iter().zip(&widths).map(|(head, w)| format!("{head:<w$}")).collect();
    println!("  {}", style(head.join("  ")).dim());
    for row in rows {
        let line: Vec<String> =
            row.iter().zip(&widths).map(|(value, w)| format!("{:<w$}", cell(value, max_width))).collect();
        println!("  {}", line.join("  ").trim_end());
    }
    println!();
    println!("  {}", style(format!("{} row{}", rows.len(), if rows.len() == 1 { "" } else { "s" })).dim());
    println!();
}

/// A list from the API as a table, one column per pointer, or the raw list with `--json`.
pub fn table(rows: &[Value], columns: &[Column], json: bool) -> Result<()> {
    if json {
        return json_value(&Value::Array(rows.to_vec()));
    }
    let heads: Vec<&str> = columns.iter().map(|(head, _)| *head).collect();
    let cells: Vec<Vec<Value>> = rows
        .iter()
        .map(|row| columns.iter().map(|(_, at)| row.pointer(at).cloned().unwrap_or(Value::Null)).collect())
        .collect();
    grid(&heads, &cells, 60);
    Ok(())
}

/// One object from the API as labelled lines, or the raw object with `--json`.
pub fn fields(item: &Value, fields: &[Column], json: bool) -> Result<()> {
    if json {
        return json_value(item);
    }
    let width = fields.iter().map(|(label, _)| label.chars().count()).max().unwrap_or(0);
    println!();
    for (label, at) in fields {
        let value = cell(item.pointer(at).unwrap_or(&Value::Null), 100);
        println!("  {:<width$}  {}", style(label).dim(), value);
    }
    println!();
    Ok(())
}
