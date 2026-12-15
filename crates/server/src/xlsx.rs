//! Minimal pure-Rust OpenXML (.xlsx) workbook writer using `zip`.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Text(String),
    Number(f64),
    Blank,
}

impl Cell {
    pub fn cents(cents: i64) -> Self {
        Self::Number(cents as f64 / 100.0)
    }
}

pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

pub fn csv_cell(s: &str) -> String {
    let safe = if s.starts_with(['\t', '\r']) || s.trim_start().starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_owned()
    };
    format!("\"{}\"", safe.replace('"', "\"\""))
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch < ' ' && !matches!(ch, '\t' | '\n' | '\r') {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn col_name(mut idx: usize) -> String {
    let mut name = String::new();
    loop {
        name.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    name.chars().rev().collect()
}

fn clean_sheet_names(sheets: &[Sheet]) -> Vec<String> {
    let mut used = HashSet::new();
    sheets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut base: String = s
                .name
                .chars()
                .filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
                .take(31)
                .collect();
            base = base.trim().to_owned();
            if base.is_empty() {
                base = format!("Sheet{}", i + 1);
            }
            let mut candidate = base.clone();
            let mut suffix = 2;
            while !used.insert(candidate.to_lowercase()) {
                let tag = format!(" ({suffix})");
                let keep = 31usize.saturating_sub(tag.chars().count());
                let stem: String = base.chars().take(keep).collect();
                candidate = format!("{stem}{tag}");
                suffix += 1;
            }
            candidate
        })
        .collect()
}

fn render_sheet(rows: &[Vec<Cell>]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
         <sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews>\
         <sheetData>",
    );
    for (r_idx, row) in rows.iter().enumerate() {
        let r_num = r_idx + 1;
        let style = if r_idx == 0 { " s=\"1\"" } else { "" };
        let _ = write!(xml, "<row r=\"{r_num}\">");
        for (c_idx, cell) in row.iter().enumerate() {
            let coord = format!("{}{}", col_name(c_idx), r_num);
            match cell {
                Cell::Blank => {}
                Cell::Number(v) if v.is_finite() => {
                    let _ = write!(xml, "<c r=\"{coord}\"{style} t=\"n\"><v>{v}</v></c>");
                }
                Cell::Number(v) => {
                    let escaped = xml_escape(&v.to_string());
                    let _ = write!(xml, "<c r=\"{coord}\"{style} t=\"inlineStr\"><is><t>{escaped}</t></is></c>");
                }
                Cell::Text(t) => {
                    let escaped = xml_escape(t);
                    let _ = write!(
                        xml,
                        "<c r=\"{coord}\"{style} t=\"inlineStr\"><is><t xml:space=\"preserve\">{escaped}</t></is></c>"
                    );
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

pub fn build_workbook(sheets: &[Sheet]) -> Result<Vec<u8>, String> {
    if sheets.is_empty() {
        return Err("Workbook requires at least one sheet.".into());
    }
    let names = clean_sheet_names(sheets);
    let mut cursor = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    for idx in 1..=sheets.len() {
        let _ = write!(
            content_types,
            "<Override PartName=\"/xl/worksheets/sheet{idx}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        );
    }
    content_types.push_str("</Types>");

    zip.start_file("[Content_Types].xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(content_types.as_bytes()).map_err(|e| e.to_string())?;

    zip.start_file("_rels/.rels", opts).map_err(|e| e.to_string())?;
    zip.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
          <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
          <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
          </Relationships>",
    )
    .map_err(|e| e.to_string())?;

    let mut wb_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    let mut wb_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    for (idx, name) in names.iter().enumerate() {
        let num = idx + 1;
        let _ = write!(
            wb_rels,
            "<Relationship Id=\"rId{num}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{num}.xml\"/>"
        );
        let _ = write!(
            wb_xml,
            "<sheet name=\"{}\" sheetId=\"{num}\" r:id=\"rId{num}\"/>",
            xml_escape(name)
        );
    }
    let styles_rid = sheets.len() + 1;
    let _ = write!(
        wb_rels,
        "<Relationship Id=\"rId{styles_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
         </Relationships>"
    );
    wb_xml.push_str("</sheets></workbook>");

    zip.start_file("xl/_rels/workbook.xml.rels", opts).map_err(|e| e.to_string())?;
    zip.write_all(wb_rels.as_bytes()).map_err(|e| e.to_string())?;

    zip.start_file("xl/workbook.xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(wb_xml.as_bytes()).map_err(|e| e.to_string())?;

    zip.start_file("xl/styles.xml", opts).map_err(|e| e.to_string())?;
    zip.write_all(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
          <styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
          <fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
          <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
          <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
          <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
          <cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/><xf numFmtId=\"0\" fontId=\"1\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyFont=\"1\"/></cellXfs>\
          </styleSheet>",
    )
    .map_err(|e| e.to_string())?;

    for (idx, sheet) in sheets.iter().enumerate() {
        let path = format!("xl/worksheets/sheet{}.xml", idx + 1);
        zip.start_file(&path, opts).map_err(|e| e.to_string())?;
        let sheet_xml = render_sheet(&sheet.rows);
        zip.write_all(sheet_xml.as_bytes()).map_err(|e| e.to_string())?;
    }

    zip.finish().map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Data, Reader, Xlsx};

    #[test]
    fn builds_valid_multi_sheet_xlsx_readable_by_calamine() {
        let bytes = build_workbook(&[
            Sheet {
                name: "Transactions / Spend?".into(),
                rows: vec![
                    vec![Cell::Text("Date".into()), Cell::Text("Description".into()), Cell::Text("Amount".into())],
                    vec![Cell::Text("2025-03-04".into()), Cell::Text("METRO #12 & Café <Test>".into()), Cell::cents(-10050)],
                ],
            },
            Sheet {
                name: "Budgets".into(),
                rows: vec![
                    vec![Cell::Text("Category".into()), Cell::Text("Target".into())],
                    vec![Cell::Text("Groceries".into()), Cell::cents(60000)],
                ],
            },
        ])
        .unwrap();
        let mut wb = Xlsx::new(Cursor::new(bytes)).unwrap();
        assert_eq!(wb.sheet_names(), &["Transactions  Spend", "Budgets"]);
        let tx = wb.worksheet_range("Transactions  Spend").unwrap();
        assert_eq!(tx.get((1, 1)), Some(&Data::String("METRO #12 & Café <Test>".into())));
        assert_eq!(tx.get((1, 2)), Some(&Data::Float(-100.5)));
    }
}
