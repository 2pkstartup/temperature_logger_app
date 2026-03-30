// export.rs – Export dat do CSV a Excel (.xlsx)

use crate::protocol::{FlashRecord, LiveRecord};
use std::path::Path;

/// Export flash záznamů do CSV (středník jako oddělovač, UTF-8 BOM pro český Excel).
pub fn export_flash_csv(path: &Path, records: &[FlashRecord]) -> Result<(), Box<dyn std::error::Error>> {
    let mut wtr = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_path(path)?;

    // BOM pro UTF-8 (Excel ho potřebuje pro správné kódování)
    {
        use std::io::Write;
        wtr.get_ref().write_all(&[0xEF, 0xBB, 0xBF])?;
    }

    wtr.write_record([
        "Sektor",
        "Datum a čas",
        "Senzor 1 [°C]",
        "Senzor 2 [°C]",
        "Senzor 1 raw",
        "Senzor 2 raw",
        "CRC OK",
    ])?;

    for r in records {
        wtr.write_record([
            r.sector_index.to_string(),
            r.datetime.clone(),
            r.temp1_c.map_or("CHYBA".into(), |t| format!("{:.2}", t)),
            r.temp2_c.map_or("CHYBA".into(), |t| format!("{:.2}", t)),
            r.temp1_raw.to_string(),
            r.temp2_raw.to_string(),
            if r.crc_valid { "ANO" } else { "NE" }.into(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

/// Export živých záznamů do CSV.
pub fn export_live_csv(path: &Path, records: &[LiveRecord]) -> Result<(), Box<dyn std::error::Error>> {
    let mut wtr = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_path(path)?;

    {
        use std::io::Write;
        wtr.get_ref().write_all(&[0xEF, 0xBB, 0xBF])?;
    }

    wtr.write_record([
        "Datum a čas",
        "Senzor 1 [°C]",
        "Senzor 2 [°C]",
        "Senzor 1 raw",
        "Senzor 2 raw",
        "CRC OK",
    ])?;

    for r in records {
        wtr.write_record([
            r.datetime.clone(),
            r.temp1_c.map_or("CHYBA".into(), |t| format!("{:.2}", t)),
            r.temp2_c.map_or("CHYBA".into(), |t| format!("{:.2}", t)),
            r.temp1_raw.to_string(),
            r.temp2_raw.to_string(),
            if r.crc_ok { "ANO" } else { "NE" }.into(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}

/// Export flash záznamů do Excel (.xlsx) s formátovanou hlavičkou.
pub fn export_flash_xlsx(path: &Path, records: &[FlashRecord]) -> Result<(), Box<dyn std::error::Error>> {
    use rust_xlsxwriter::*;

    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Teploty")?;

    // Formát hlavičky
    let hdr_fmt = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x4472C4));

    let headers = [
        "Sektor",
        "Datum a čas",
        "Senzor 1 [°C]",
        "Senzor 2 [°C]",
        "Senzor 1 raw",
        "Senzor 2 raw",
        "CRC OK",
    ];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *h, &hdr_fmt)?;
    }

    // Šířky sloupců
    ws.set_column_width(0, 8)?;
    ws.set_column_width(1, 22)?;
    for c in 2..=5u16 {
        ws.set_column_width(c, 16)?;
    }
    ws.set_column_width(6, 8)?;

    // Data
    for (i, r) in records.iter().enumerate() {
        let row = (i + 1) as u32;
        ws.write_number(row, 0, r.sector_index as f64)?;
        ws.write_string(row, 1, &r.datetime)?;
        match r.temp1_c {
            Some(t) => { ws.write_number(row, 2, t)?; }
            None => { ws.write_string(row, 2, "CHYBA")?; }
        }
        match r.temp2_c {
            Some(t) => { ws.write_number(row, 3, t)?; }
            None => { ws.write_string(row, 3, "CHYBA")?; }
        }
        ws.write_number(row, 4, r.temp1_raw as f64)?;
        ws.write_number(row, 5, r.temp2_raw as f64)?;
        ws.write_string(row, 6, if r.crc_valid { "ANO" } else { "NE" })?;
    }

    wb.save(path.to_str().unwrap_or("output.xlsx"))?;
    Ok(())
}
