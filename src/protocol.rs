// protocol.rs – Konstanty a parsování odpovídající firmwaru Temperature Logger
//
// Firmware protocol:
//   A       → start measuring (1×/s)
//   Q       → stop measuring
//   D + 6B  → set RTC [year-1970, month, day, hour, min, sec]
//   S       → read next sector (response: CR/LF + index_u16 + CR/LF + 4096B)
//   C       → scan flash (response: 10B per valid sector)
//   E       → erase flash (chip erase)
//   K + 4B  → set corrections [corr1_i16 LE, corr2_i16 LE] (hundredths °C)
//   ?       → query status (response: 1B, bit0 = measuring)
//
// Live packet (14B, little-endian):
//   [epoch:4] [temp1:4] [temp2:4] [crc16:2]

use chrono::{Datelike, TimeZone, Timelike, Utc};
use chrono_tz::Europe::Prague;

// ─── Konstanty ───

pub const MAGIC_HEADER: u32 = 0xCAFE_BABE;
pub const TEMP_READ_ERROR: u32 = 0xFFFF_FFFF;
pub const SECTOR_SIZE: usize = 4096;
pub const SECTOR_HEADER_SIZE: usize = 8;
pub const SECTOR_FOOTER_SIZE: usize = 8;
pub const RECORD_SIZE: usize = 12;
pub const RECORDS_PER_SECTOR: usize =
    (SECTOR_SIZE - SECTOR_HEADER_SIZE - SECTOR_FOOTER_SIZE) / RECORD_SIZE; // 340
pub const LIVE_PACKET_SIZE: usize = 14;
pub const FLASH_TOTAL_SIZE: usize = 8 * 1024 * 1024;
pub const MAX_SECTORS: usize = FLASH_TOTAL_SIZE / SECTOR_SIZE; // 2048
pub const BAUD_RATE: u32 = 115_200;
pub const S_RESPONSE_SIZE: usize = 2 + 2 + 2 + SECTOR_SIZE; // 4102
pub const C_ENTRY_SIZE: usize = 10;
pub const PICO_USB_VID: u16 = 0x2E8A; // Raspberry Pi Foundation USB Vendor ID

// ─── Datové struktury ───

#[derive(Clone, Debug)]
pub struct LiveRecord {
    #[allow(dead_code)]
    pub epoch: u32,
    pub datetime: String,
    pub temp1_raw: u32,
    pub temp2_raw: u32,
    pub temp1_c: Option<f64>,
    pub temp2_c: Option<f64>,
    pub crc_ok: bool,
}

#[derive(Clone, Debug)]
pub struct FlashRecord {
    pub sector_index: u16,
    #[allow(dead_code)]
    pub epoch: u32,
    pub datetime: String,
    pub temp1_raw: u32,
    pub temp2_raw: u32,
    pub temp1_c: Option<f64>,
    pub temp2_c: Option<f64>,
    pub crc_valid: bool,
}

#[derive(Clone, Debug)]
pub struct ScanEntry {
    pub sector_num: u16,
    pub first_epoch: u32,
    pub first_datetime: String,
}

#[derive(Clone, Debug)]
pub struct ParsedSector {
    #[allow(dead_code)]
    pub index: u16,
    pub records: Vec<FlashRecord>,
    #[allow(dead_code)]
    pub crc_valid: bool,
}

// ─── Pomocné funkce ───

/// Převod raw AHT10 hodnoty na °C.  Vrací None pro TEMP_READ_ERROR.
pub fn raw_to_celsius(raw: u32) -> Option<f64> {
    if raw == TEMP_READ_ERROR {
        return None;
    }
    Some((raw as f64 / 1_048_576.0) * 200.0 - 50.0)
}

/// Formátování teploty pro zobrazení.
pub fn celsius_str(temp: Option<f64>) -> String {
    match temp {
        Some(t) => format!("{:.2} °C", t),
        None => "CHYBA".into(),
    }
}

/// Epoch timestamp → "YYYY-MM-DD HH:MM:SS" (Europe/Prague).
pub fn epoch_to_string(epoch: u32) -> String {
    match Utc.timestamp_opt(epoch as i64, 0) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Prague).format("%Y-%m-%d %H:%M:%S").to_string(),
        _ => format!("epoch={epoch}"),
    }
}

/// CRC-16-CCITT shodné s firmwarem.
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Parsuje 14B živý paket z firmwaru.
pub fn parse_live_packet(data: &[u8; LIVE_PACKET_SIZE]) -> LiveRecord {
    let epoch = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let temp1 = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let temp2 = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    let crc_recv = u16::from_le_bytes([data[12], data[13]]);
    let crc_calc = crc16_ccitt(&data[..12]);

    LiveRecord {
        epoch,
        datetime: epoch_to_string(epoch),
        temp1_raw: temp1,
        temp2_raw: temp2,
        temp1_c: raw_to_celsius(temp1),
        temp2_c: raw_to_celsius(temp2),
        crc_ok: crc_recv == crc_calc,
    }
}

/// Parsuje 4096B sektor z flash (hlavička + záznamy + patička s CRC).
pub fn parse_sector(data: &[u8]) -> Option<ParsedSector> {
    if data.len() != SECTOR_SIZE {
        return None;
    }

    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if magic != MAGIC_HEADER {
        return None;
    }

    let index = u16::from_le_bytes([data[4], data[5]]);

    // Záznamy
    let mut records = Vec::new();
    let mut offset = SECTOR_HEADER_SIZE;
    for _ in 0..RECORDS_PER_SECTOR {
        let epoch = u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]);
        let temp1 = u32::from_le_bytes([data[offset + 4], data[offset + 5], data[offset + 6], data[offset + 7]]);
        let temp2 = u32::from_le_bytes([data[offset + 8], data[offset + 9], data[offset + 10], data[offset + 11]]);

        if epoch != 0xFFFF_FFFF {
            records.push(FlashRecord {
                sector_index: index,
                epoch,
                datetime: epoch_to_string(epoch),
                temp1_raw: temp1,
                temp2_raw: temp2,
                temp1_c: raw_to_celsius(temp1),
                temp2_c: raw_to_celsius(temp2),
                crc_valid: false, // nastavíme níže
            });
        }
        offset += RECORD_SIZE;
    }

    // CRC patičky
    let footer_off = SECTOR_HEADER_SIZE + RECORDS_PER_SECTOR * RECORD_SIZE;
    let crc_stored = u16::from_le_bytes([data[footer_off], data[footer_off + 1]]);
    let crc_calc = crc16_ccitt(&data[SECTOR_HEADER_SIZE..footer_off]);
    let crc_valid = crc_stored == crc_calc;

    for r in &mut records {
        r.crc_valid = crc_valid;
    }

    Some(ParsedSector { index, records, crc_valid })
}

/// Sestaví 7B příkaz 'D' pro synchronizaci času (UTC → RTC).
pub fn make_time_sync_bytes() -> [u8; 7] {
    let now = Utc::now();
    [
        b'D',
        (now.year() - 1970) as u8,
        now.month() as u8,
        now.day() as u8,
        now.hour() as u8,
        now.minute() as u8,
        now.second() as u8,
    ]
}

/// Sestaví 5B příkaz 'K' pro nastavení korekcí senzorů.
/// `corr1` a `corr2` jsou v setinách °C (signed i16).
pub fn make_correction_bytes(corr1: i16, corr2: i16) -> [u8; 5] {
    let c1 = corr1.to_le_bytes();
    let c2 = corr2.to_le_bytes();
    [b'K', c1[0], c1[1], c2[0], c2[1]]
}
