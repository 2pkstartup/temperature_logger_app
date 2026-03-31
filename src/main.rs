#![windows_subsystem = "windows"]
// main.rs – Temperature Logger: standalone GUI (egui) + serial komunikace
//
// Spuštění:  cargo run --release
// Výstup:    target/release/temperature-logger.exe  (standalone, bez runtime)

mod export;
mod protocol;

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use protocol::*;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

// ═══════════════════════════════════════════════════════════════════════════
//  Konfigurace (uložení korekcí)
// ═══════════════════════════════════════════════════════════════════════════

fn config_path() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("config.json")))
        .unwrap_or_else(|| std::path::PathBuf::from("config.json"))
}

fn load_corrections() -> (String, String) {
    let path = config_path();
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return ("0.00".into(), "0.00".into()),
    };
    // Jednoduchý parser – hledáme "corr1": <číslo> a "corr2": <číslo>
    let c1 = extract_json_f64(&content, "corr1").unwrap_or(0.0);
    let c2 = extract_json_f64(&content, "corr2").unwrap_or(0.0);
    (format!("{:.2}", c1), format!("{:.2}", c2))
}

fn save_corrections(corr1_text: &str, corr2_text: &str) {
    let v1: f64 = corr1_text.trim().replace(',', ".").parse().unwrap_or(0.0);
    let v2: f64 = corr2_text.trim().replace(',', ".").parse().unwrap_or(0.0);
    let json = format!("{{\n  \"corr1\": {:.2},\n  \"corr2\": {:.2}\n}}\n", v1, v2);
    let _ = std::fs::write(config_path(), json);
}

fn extract_json_f64(json: &str, key: &str) -> Option<f64> {
    let pattern = format!("\"{}\"", key);
    let pos = json.find(&pattern)?;
    let after_key = &json[pos + pattern.len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    // Najdi konec čísla (před čárkou, novým řádkem, } nebo koncem)
    let end = after_colon.find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != '+')
        .unwrap_or(after_colon.len());
    after_colon[..end].trim().parse().ok()
}

// ═══════════════════════════════════════════════════════════════════════════
//  Komunikace mezi UI vláknem a serial vláknem
// ═══════════════════════════════════════════════════════════════════════════

enum Cmd {
    SyncTime,
    StartMeasuring,
    StopMeasuring,
    ScanFlash,
    DownloadAll,
    EraseFlash,
    SetCorrections(i16, i16),
    Cancel,
    Disconnect,
}

#[allow(clippy::large_enum_variant)]
enum Evt {
    LiveData(LiveRecord),
    MeasuringState(bool),
    ScanComplete(Vec<ScanEntry>),
    SectorData(ParsedSector),
    DownloadProgress {
        collected: usize,
        total_valid: usize,
        sectors_read: usize,
    },
    DownloadComplete(#[allow(dead_code)] usize),
    Status(String),
    Error(String),
}

// ═══════════════════════════════════════════════════════════════════════════
//  Serial vlákno
// ═══════════════════════════════════════════════════════════════════════════

fn send_evt(tx: &mpsc::Sender<Evt>, ctx: &egui::Context, evt: Evt) {
    let _ = tx.send(evt);
    ctx.request_repaint();
}

/// Čte data ze serial portu dokud nepřijdou nová data po `idle` dobu (nebo vyprší `max`).
fn read_until_idle(
    port: &mut Box<dyn serialport::SerialPort>,
    max: Duration,
    idle: Duration,
) -> Vec<u8> {
    let start = Instant::now();
    let mut last_rx = Instant::now();
    let mut data = Vec::new();
    let mut buf = [0u8; 1024];

    loop {
        if start.elapsed() > max {
            break;
        }
        if !data.is_empty() && last_rx.elapsed() > idle {
            break;
        }
        match port.read(&mut buf) {
            Ok(n) if n > 0 => {
                data.extend_from_slice(&buf[..n]);
                last_rx = Instant::now();
            }
            _ => {}
        }
    }
    data
}

/// Přečte přesně `buf.len()` bajtů s absolutním deadlinem.
fn read_exact_deadline(
    port: &mut Box<dyn serialport::SerialPort>,
    buf: &mut [u8],
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut filled = 0;
    while filled < buf.len() {
        if Instant::now() > deadline {
            return Err(format!(
                "Timeout (přečteno {}/{})",
                filled,
                buf.len()
            ));
        }
        match port.read(&mut buf[filled..]) {
            Ok(n) => filled += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn serial_thread_fn(
    port_name: String,
    cmd_rx: mpsc::Receiver<Cmd>,
    evt_tx: mpsc::Sender<Evt>,
    ctx: egui::Context,
) {
    // Otevři port
    let mut port = match serialport::new(&port_name, BAUD_RATE)
        .timeout(Duration::from_millis(100))
        .open()
    {
        Ok(p) => p,
        Err(e) => {
            send_evt(&evt_tx, &ctx, Evt::Error(format!("Nelze otevřít port: {e}")));
            return;
        }
    };
    let _ = port.clear(serialport::ClearBuffer::All);
    send_evt(&evt_tx, &ctx, Evt::Status("Připojeno".into()));

    let mut measuring = false;
    let mut buf: Vec<u8> = Vec::new();

    // Dotaz na stav měření po připojení
    let _ = port.write_all(b"?");
    thread::sleep(Duration::from_millis(200));
    let mut status_buf = [0u8; 1];
    match port.read(&mut status_buf) {
        Ok(1) => {
            measuring = status_buf[0] & 0x01 != 0;
            send_evt(&evt_tx, &ctx, Evt::MeasuringState(measuring));
            if measuring {
                send_evt(&evt_tx, &ctx, Evt::Status("Připojeno – měření běží".into()));
            }
        }
        _ => {}
    }
    let _ = port.clear(serialport::ClearBuffer::Input);

    // Automatická synchronizace času po připojení
    let time_bytes = make_time_sync_bytes();
    match port.write_all(&time_bytes) {
        Ok(_) => send_evt(&evt_tx, &ctx, Evt::Status(
            if measuring { "Připojeno – měření běží, čas synchronizován".into() }
            else { "Připojeno, čas synchronizován".into() }
        )),
        Err(_) => {}
    }

    loop {
        // ── Příkazy ──
        match cmd_rx.try_recv() {
            Ok(Cmd::Disconnect) => {
                break;
            }
            Ok(Cmd::SyncTime) => {
                let bytes = make_time_sync_bytes();
                match port.write_all(&bytes) {
                    Ok(_) => send_evt(&evt_tx, &ctx, Evt::Status("Čas synchronizován (Europe/Prague)".into())),
                    Err(e) => send_evt(&evt_tx, &ctx, Evt::Error(e.to_string())),
                }
            }
            Ok(Cmd::StartMeasuring) => {
                let _ = port.clear(serialport::ClearBuffer::Input);
                buf.clear();
                match port.write_all(b"A") {
                    Ok(_) => {
                        measuring = true;
                        send_evt(&evt_tx, &ctx, Evt::Status("Měření spuštěno".into()));
                    }
                    Err(e) => send_evt(&evt_tx, &ctx, Evt::Error(e.to_string())),
                }
            }
            Ok(Cmd::StopMeasuring) => {
                let _ = port.write_all(b"Q");
                measuring = false;
                thread::sleep(Duration::from_millis(200));
                let _ = port.clear(serialport::ClearBuffer::Input);
                buf.clear();
                send_evt(&evt_tx, &ctx, Evt::Status("Měření zastaveno".into()));
            }
            Ok(Cmd::ScanFlash) => {
                do_scan(&mut port, &evt_tx, &ctx);
            }
            Ok(Cmd::DownloadAll) => {
                do_download(&mut port, &cmd_rx, &evt_tx, &ctx, measuring);
                if measuring {
                    // měření bylo obnoveno uvnitř do_download
                }
            }
            Ok(Cmd::EraseFlash) => {
                send_evt(&evt_tx, &ctx, Evt::Status("Mazání flash...".into()));
                match port.write_all(b"E") {
                    Ok(_) => {
                        // Chip erase může trvat několik sekund
                        thread::sleep(Duration::from_secs(30));
                        let _ = port.clear(serialport::ClearBuffer::Input);
                        send_evt(&evt_tx, &ctx, Evt::Status("Flash vymazán".into()));
                    }
                    Err(e) => send_evt(&evt_tx, &ctx, Evt::Error(format!("Chyba mazání: {e}"))),
                }
            }
            Ok(Cmd::SetCorrections(c1, c2)) => {
                let bytes = make_correction_bytes(c1, c2);
                match port.write_all(&bytes) {
                    Ok(_) => send_evt(&evt_tx, &ctx, Evt::Status(
                        format!("Korekce nastaveny: S1={:+.2}°C S2={:+.2}°C", c1 as f64 / 100.0, c2 as f64 / 100.0)
                    )),
                    Err(e) => send_evt(&evt_tx, &ctx, Evt::Error(format!("Chyba korekce: {e}"))),
                }
            }
            Ok(Cmd::Cancel) => {} // zpracovává se uvnitř do_download
            Err(mpsc::TryRecvError::Disconnected) => break,
            Err(mpsc::TryRecvError::Empty) => {}
        }

        // ── Živá data ──
        if measuring {
            let mut rb = [0u8; 512];
            match port.read(&mut rb) {
                Ok(n) if n > 0 => {
                    buf.extend_from_slice(&rb[..n]);
                    while buf.len() >= LIVE_PACKET_SIZE {
                        let mut pkt = [0u8; LIVE_PACKET_SIZE];
                        pkt.copy_from_slice(&buf[..LIVE_PACKET_SIZE]);
                        let rec = parse_live_packet(&pkt);
                        if rec.crc_ok {
                            send_evt(&evt_tx, &ctx, Evt::LiveData(rec));
                            buf.drain(..LIVE_PACKET_SIZE);
                        } else {
                            // CRC nesedí → posun o 1 byte (resynchronizace)
                            buf.drain(..1);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    send_evt(&evt_tx, &ctx, Evt::Error(format!("Chyba čtení: {e}")));
                    break;
                }
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

// ── Skenování flash ('C') ──
fn do_scan(
    port: &mut Box<dyn serialport::SerialPort>,
    evt_tx: &mpsc::Sender<Evt>,
    ctx: &egui::Context,
) {
    send_evt(evt_tx, ctx, Evt::Status("Skenuji flash paměť...".into()));
    let _ = port.clear(serialport::ClearBuffer::Input);
    if port.write_all(b"C").is_err() {
        send_evt(evt_tx, ctx, Evt::Error("Chyba odesílání příkazu C".into()));
        return;
    }

    let data = read_until_idle(port, Duration::from_secs(60), Duration::from_secs(3));

    let mut entries = Vec::new();
    let mut off = 0;
    while off + C_ENTRY_SIZE <= data.len() {
        let sn = u16::from_le_bytes([data[off], data[off + 1]]);
        let ep = u32::from_le_bytes([data[off + 2], data[off + 3], data[off + 4], data[off + 5]]);
        entries.push(ScanEntry {
            sector_num: sn,
            first_epoch: ep,
            first_datetime: epoch_to_string(ep),
        });
        off += C_ENTRY_SIZE;
    }

    let count = entries.len();
    send_evt(evt_tx, ctx, Evt::ScanComplete(entries));
    send_evt(
        evt_tx,
        ctx,
        Evt::Status(format!("Skenování hotovo – {count} sektorů s daty")),
    );
}

// ── Stažení dat ('S' opakovaně) ──
fn do_download(
    port: &mut Box<dyn serialport::SerialPort>,
    cmd_rx: &mpsc::Receiver<Cmd>,
    evt_tx: &mpsc::Sender<Evt>,
    ctx: &egui::Context,
    was_measuring: bool,
) {
    // Pokud běží měření, pozastavit
    if was_measuring {
        let _ = port.write_all(b"Q");
        thread::sleep(Duration::from_millis(300));
        let _ = port.clear(serialport::ClearBuffer::Input);
        send_evt(evt_tx, ctx, Evt::Status("Měření pozastaveno pro stahování...".into()));
    }

    // 1. Nejprve naskenuj
    send_evt(evt_tx, ctx, Evt::Status("Stahování: skenuji flash...".into()));
    let _ = port.clear(serialport::ClearBuffer::Input);
    if port.write_all(b"C").is_err() {
        send_evt(evt_tx, ctx, Evt::Error("Chyba odesílání C".into()));
        return;
    }
    let scan_data = read_until_idle(port, Duration::from_secs(60), Duration::from_secs(3));

    let mut valid_set: HashSet<u16> = HashSet::new();
    let mut scan_entries = Vec::new();
    let mut off = 0;
    while off + C_ENTRY_SIZE <= scan_data.len() {
        let sn = u16::from_le_bytes([scan_data[off], scan_data[off + 1]]);
        let ep = u32::from_le_bytes([scan_data[off + 2], scan_data[off + 3], scan_data[off + 4], scan_data[off + 5]]);
        valid_set.insert(sn);
        scan_entries.push(ScanEntry {
            sector_num: sn,
            first_epoch: ep,
            first_datetime: epoch_to_string(ep),
        });
        off += C_ENTRY_SIZE;
    }
    send_evt(evt_tx, ctx, Evt::ScanComplete(scan_entries));

    let total_valid = valid_set.len();
    if total_valid == 0 {
        send_evt(evt_tx, ctx, Evt::DownloadComplete(0));
        send_evt(evt_tx, ctx, Evt::Status("Flash paměť je prázdná".into()));
        return;
    }

    // 2. Stahuj sektory příkazem 'S'
    let mut collected: HashSet<u16> = HashSet::new();

    for i in 0..MAX_SECTORS {
        // Kontrola zrušení
        if let Ok(Cmd::Cancel | Cmd::Disconnect) = cmd_rx.try_recv() {
            send_evt(evt_tx, ctx, Evt::Status("Stahování zrušeno".into()));
            break;
        }

        if port.write_all(b"S").is_err() {
            break;
        }

        let mut resp = vec![0u8; S_RESPONSE_SIZE];
        if read_exact_deadline(port, &mut resp, Duration::from_secs(10)).is_err() {
            continue;
        }

        // Parsuj odpověď: [0D 0A] [index_u16] [0D 0A] [4096B data]
        let sector_idx = u16::from_le_bytes([resp[2], resp[3]]);

        if valid_set.contains(&sector_idx) && !collected.contains(&sector_idx) {
            if let Some(parsed) = parse_sector(&resp[6..6 + SECTOR_SIZE]) {
                send_evt(evt_tx, ctx, Evt::SectorData(parsed));
                collected.insert(sector_idx);
            }
        }

        send_evt(
            evt_tx,
            ctx,
            Evt::DownloadProgress {
                collected: collected.len(),
                total_valid,
                sectors_read: i + 1,
            },
        );

        if collected.len() == total_valid {
            break;
        }
    }

    let n = collected.len();
    send_evt(evt_tx, ctx, Evt::DownloadComplete(n));
    send_evt(
        evt_tx,
        ctx,
        Evt::Status(format!("Staženo {n} sektorů, {} záznamů", n * RECORDS_PER_SECTOR)),
    );

    // Obnovit měření pokud běželo před stahováním
    if was_measuring {
        let _ = port.clear(serialport::ClearBuffer::Input);
        if port.write_all(b"A").is_ok() {
            send_evt(evt_tx, ctx, Evt::MeasuringState(true));
            send_evt(evt_tx, ctx, Evt::Status(
                format!("Staženo {n} sektorů – měření obnoveno")
            ));
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  GUI aplikace
// ═══════════════════════════════════════════════════════════════════════════

#[derive(PartialEq)]
enum Tab {
    Live,
    Flash,
    Scan,
}

struct App {
    // Připojení
    ports: Vec<serialport::SerialPortInfo>,
    selected_port: usize,
    connected: bool,

    // Serial vlákno
    cmd_tx: Option<mpsc::Sender<Cmd>>,
    evt_rx: Option<mpsc::Receiver<Evt>>,
    serial_handle: Option<thread::JoinHandle<()>>,

    // Stav
    measuring: bool,
    downloading: bool,
    status: String,
    tab: Tab,

    // Živá data
    live_records: Vec<LiveRecord>,

    // Flash data
    flash_records: Vec<FlashRecord>,
    scan_entries: Vec<ScanEntry>,

    // Progress
    dl_collected: usize,
    dl_total: usize,
    dl_sectors_read: usize,

    // Dialogy
    erase_confirm: bool,

    // Korekce senzorů (v setinách °C)
    corr1_text: String,
    corr2_text: String,
}

impl App {
    fn new() -> Self {
        let ports: Vec<serialport::SerialPortInfo> = serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| matches!(
                &p.port_type,
                serialport::SerialPortType::UsbPort(usb) if usb.vid == PICO_USB_VID
            ))
            .collect();
        let (corr1_text, corr2_text) = load_corrections();
        Self {
            ports,
            selected_port: 0,
            connected: false,
            cmd_tx: None,
            evt_rx: None,
            serial_handle: None,
            measuring: false,
            downloading: false,
            status: "Připraveno".into(),
            tab: Tab::Live,
            live_records: Vec::new(),
            flash_records: Vec::new(),
            scan_entries: Vec::new(),
            dl_collected: 0,
            dl_total: 0,
            dl_sectors_read: 0,
            erase_confirm: false,
            corr1_text,
            corr2_text,
        }
    }

    fn refresh_ports(&mut self) {
        self.ports = serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| matches!(
                &p.port_type,
                serialport::SerialPortType::UsbPort(usb) if usb.vid == PICO_USB_VID
            ))
            .collect();
        if self.selected_port >= self.ports.len() {
            self.selected_port = 0;
        }
    }

    fn port_display(info: &serialport::SerialPortInfo) -> String {
        match &info.port_type {
            serialport::SerialPortType::UsbPort(usb) => {
                let product = usb.product.as_deref().unwrap_or("Pico");
                format!("{} – {} [{:04X}:{:04X}]", info.port_name, product, usb.vid, usb.pid)
            }
            _ => info.port_name.clone(),
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        if self.ports.is_empty() {
            self.status = "Žádné Pico zařízení nenalezeno – připojte Temperature Logger".into();
            return;
        }
        let port_name = self.ports[self.selected_port].port_name.clone();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let ctx2 = ctx.clone();

        let handle = thread::spawn(move || serial_thread_fn(port_name, cmd_rx, evt_tx, ctx2));

        self.cmd_tx = Some(cmd_tx);
        self.evt_rx = Some(evt_rx);
        self.serial_handle = Some(handle);
        self.connected = true;
    }

    fn disconnect(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(Cmd::Disconnect);
        }
        if let Some(h) = self.serial_handle.take() {
            let _ = h.join();
        }
        self.evt_rx = None;
        self.connected = false;
        self.measuring = false;
        self.downloading = false;
        self.status = "Odpojeno".into();
    }

    fn send_cmd(&self, cmd: Cmd) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }

    fn process_events(&mut self) {
        let rx = match self.evt_rx.take() {
            Some(r) => r,
            None => return,
        };
        let mut had_error = false;
        while let Ok(evt) = rx.try_recv() {
            match evt {
                Evt::LiveData(rec) => self.live_records.push(rec),
                Evt::MeasuringState(m) => self.measuring = m,
                Evt::ScanComplete(entries) => self.scan_entries = entries,
                Evt::SectorData(sector) => self.flash_records.extend(sector.records),
                Evt::DownloadProgress { collected, total_valid, sectors_read } => {
                    self.dl_collected = collected;
                    self.dl_total = total_valid;
                    self.dl_sectors_read = sectors_read;
                }
                Evt::DownloadComplete(_) => {
                    self.downloading = false;
                }
                Evt::Status(s) => self.status = s,
                Evt::Error(e) => {
                    self.status = format!("CHYBA: {e}");
                    self.connected = false;
                    self.measuring = false;
                    self.downloading = false;
                    self.cmd_tx = None;
                    self.serial_handle = None;
                    had_error = true;
                }
            }
        }
        if !had_error {
            self.evt_rx = Some(rx);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events();

        // Pokud běží měření nebo stahování, obnovuj UI
        if self.measuring || self.downloading {
            ctx.request_repaint();
        }

        // ── Horní panel: připojení ──
        egui::TopBottomPanel::top("connection").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Port:");
                let current = if self.ports.is_empty() {
                    "žádný".to_string()
                } else {
                    Self::port_display(&self.ports[self.selected_port])
                };
                egui::ComboBox::from_id_source("port_combo")
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        for (i, p) in self.ports.iter().enumerate() {
                            ui.selectable_value(&mut self.selected_port, i, Self::port_display(p));
                        }
                    });

                if ui.button("\u{21BB}").on_hover_text("Obnovit seznam portů").clicked() {
                    self.refresh_ports();
                }

                ui.separator();

                if self.connected {
                    if ui.button("Odpojit").clicked() {
                        self.disconnect();
                    }
                    if self.measuring {
                        ui.colored_label(egui::Color32::from_rgb(0, 180, 0), "\u{25CF} Připojeno");
                        ui.colored_label(egui::Color32::from_rgb(255, 100, 0), "\u{23FA} Měření běží");
                    } else {
                        ui.colored_label(egui::Color32::from_rgb(0, 180, 0), "\u{25CF} Připojeno");
                    }
                } else {
                    if ui.button("Připojit").clicked() {
                        self.connect(ctx);
                    }
                    ui.colored_label(egui::Color32::from_rgb(200, 0, 0), "\u{25CF} Odpojeno");
                }
            });
        });

        // ── Spodní panel: status ──
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if self.downloading {
                    ui.separator();
                    let frac = if self.dl_total > 0 {
                        self.dl_collected as f32 / self.dl_total as f32
                    } else {
                        0.0
                    };
                    ui.add(
                        egui::ProgressBar::new(frac).text(format!(
                            "{}/{} sektorů (čtení {}/{})",
                            self.dl_collected, self.dl_total, self.dl_sectors_read, MAX_SECTORS
                        )),
                    );
                }
            });
        });

        // ── Ovládací panel ──
        egui::TopBottomPanel::top("controls").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let en = self.connected && !self.downloading;

                if ui.add_enabled(en && !self.measuring, egui::Button::new("Sync cas")).on_hover_text("Synchronizovat RTC z PC (Europe/Prague)").clicked() {
                    self.send_cmd(Cmd::SyncTime);
                }

                ui.separator();

                if ui.add_enabled(en && !self.measuring, egui::Button::new("\u{25B6} Start")).on_hover_text("Spustit měření").clicked() {
                    self.send_cmd(Cmd::StartMeasuring);
                    self.measuring = true;
                }
                if ui.add_enabled(en && self.measuring, egui::Button::new("\u{25A0} Stop")).on_hover_text("Zastavit měření").clicked() {
                    self.send_cmd(Cmd::StopMeasuring);
                    self.measuring = false;
                }

                ui.separator();

                if ui.add_enabled(en && !self.measuring, egui::Button::new("Skenovat flash")).on_hover_text("Najít sektory s daty").clicked() {
                    self.send_cmd(Cmd::ScanFlash);
                    self.tab = Tab::Scan;
                }
                if ui.add_enabled(en, egui::Button::new("Stahnout data")).on_hover_text("Stáhnout všechna data z flash (auto-pozastaví měření)").clicked() {
                    self.flash_records.clear();
                    self.dl_collected = 0;
                    self.dl_total = 0;
                    self.dl_sectors_read = 0;
                    self.downloading = true;
                    self.send_cmd(Cmd::DownloadAll);
                    self.tab = Tab::Flash;
                }
                if ui.add_enabled(self.downloading, egui::Button::new("Zrusit")).on_hover_text("Zrušit stahování").clicked() {
                    self.send_cmd(Cmd::Cancel);
                }

                ui.separator();

                if ui.add_enabled(en && !self.measuring, egui::Button::new("Vymazat flash")).on_hover_text("Smazat všechna data z flash paměti").clicked() {
                    self.erase_confirm = true;
                }

                ui.separator();

                ui.label("Korekce [°C]:");
                ui.add(egui::TextEdit::singleline(&mut self.corr1_text).desired_width(50.0)).on_hover_text("Korekce senzoru 1");
                ui.add(egui::TextEdit::singleline(&mut self.corr2_text).desired_width(50.0)).on_hover_text("Korekce senzoru 2");
                if ui.add_enabled(en && !self.measuring, egui::Button::new("Nastavit korekce")).on_hover_text("Odeslat korekce do zařízení").clicked() {
                    match (self.corr1_text.trim().replace(',', ".").parse::<f64>(),
                           self.corr2_text.trim().replace(',', ".").parse::<f64>()) {
                        (Ok(v1), Ok(v2)) => {
                            let c1 = (v1 * 100.0).round() as i16;
                            let c2 = (v2 * 100.0).round() as i16;
                            self.send_cmd(Cmd::SetCorrections(c1, c2));
                            save_corrections(&self.corr1_text, &self.corr2_text);
                        }
                        _ => self.status = "Neplatná hodnota korekce (zadejte číslo, např. 1.50 nebo -0.75)".into(),
                    }
                }
            });
        });

        // ── Centrální panel se záložkami ──
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Live, "Ziva data");
                ui.selectable_value(&mut self.tab, Tab::Flash, "Flash data");
                ui.selectable_value(&mut self.tab, Tab::Scan, "Skenovani");
            });
            ui.separator();

            match self.tab {
                Tab::Live => self.render_live_tab(ui),
                Tab::Flash => self.render_flash_tab(ui),
                Tab::Scan => self.render_scan_tab(ui),
            }
        });

        // ── Potvrzovací dialog: Vymazat flash ──
        if self.erase_confirm {
            egui::Window::new("Potvrzení")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Opravdu chcete vymazat celou flash paměť?");
                    ui.label("Tato operace je nevratná!");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Ano, vymazat").clicked() {
                            self.send_cmd(Cmd::EraseFlash);
                            self.flash_records.clear();
                            self.scan_entries.clear();
                            self.erase_confirm = false;
                        }
                        if ui.button("Zrušit").clicked() {
                            self.erase_confirm = false;
                        }
                    });
                });
        }
    }
}

impl App {
    // ── Záložka: Živá data ──
    fn render_live_tab(&mut self, ui: &mut egui::Ui) {
        // Aktuální teplota
        if let Some(last) = self.live_records.last() {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label("Senzor 1");
                    ui.heading(
                        egui::RichText::new(celsius_str(last.temp1_c))
                            .color(egui::Color32::from_rgb(33, 150, 243))
                            .size(28.0),
                    );
                });
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    ui.label("Senzor 2");
                    ui.heading(
                        egui::RichText::new(celsius_str(last.temp2_c))
                            .color(egui::Color32::from_rgb(255, 87, 34))
                            .size(28.0),
                    );
                });
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    ui.label("Čas");
                    ui.heading(&last.datetime);
                });
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    ui.label("CRC");
                    let (txt, col) = if last.crc_ok {
                        ("OK", egui::Color32::from_rgb(0, 180, 0))
                    } else {
                        ("CHYBA", egui::Color32::from_rgb(200, 0, 0))
                    };
                    ui.heading(egui::RichText::new(txt).color(col));
                });
            });
            ui.separator();
        }

        // Tlačítka
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.live_records.is_empty(), egui::Button::new("Export CSV"))
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Uložit živá data jako CSV")
                    .set_file_name(&format!(
                        "live_{}.csv",
                        chrono::Utc::now().format("%Y%m%d_%H%M%S")
                    ))
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    match export::export_live_csv(&path, &self.live_records) {
                        Ok(_) => self.status = format!("CSV uložen: {}", path.display()),
                        Err(e) => self.status = format!("Chyba exportu: {e}"),
                    }
                }
            }
            if ui.button("Vymazat").clicked() {
                self.live_records.clear();
            }
            ui.label(format!("Záznamů: {}", self.live_records.len()));
        });
        ui.separator();

        // Tabulka
        let row_h = 18.0;
        let n = self.live_records.len();
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .column(Column::auto().at_least(160.0)) // Čas
            .column(Column::auto().at_least(110.0)) // Senzor 1
            .column(Column::auto().at_least(110.0)) // Senzor 2
            .column(Column::remainder().at_least(60.0)) // CRC
            .header(20.0, |mut header| {
                header.col(|ui| { ui.strong("Čas"); });
                header.col(|ui| { ui.strong("Senzor 1 [°C]"); });
                header.col(|ui| { ui.strong("Senzor 2 [°C]"); });
                header.col(|ui| { ui.strong("CRC"); });
            })
            .body(|body| {
                body.rows(row_h, n, |mut row| {
                    // Zobraz nejnovější nahoře
                    let idx = n - 1 - row.index();
                    let r = &self.live_records[idx];
                    row.col(|ui| { ui.label(&r.datetime); });
                    row.col(|ui| { ui.label(r.temp1_c.map_or("CHYBA".into(), |t| format!("{t:.2}"))); });
                    row.col(|ui| { ui.label(r.temp2_c.map_or("CHYBA".into(), |t| format!("{t:.2}"))); });
                    row.col(|ui| {
                        let (txt, col) = if r.crc_ok {
                            ("OK", egui::Color32::from_rgb(0, 160, 0))
                        } else {
                            ("CHYBA", egui::Color32::from_rgb(200, 0, 0))
                        };
                        ui.colored_label(col, txt);
                    });
                });
            });
    }

    // ── Záložka: Flash data ──
    fn render_flash_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.flash_records.is_empty(), egui::Button::new("Export CSV"))
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Uložit flash data jako CSV")
                    .set_file_name(&format!(
                        "teploty_{}.csv",
                        chrono::Utc::now().format("%Y%m%d_%H%M%S")
                    ))
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    match export::export_flash_csv(&path, &self.flash_records) {
                        Ok(_) => self.status = format!("CSV uložen: {}", path.display()),
                        Err(e) => self.status = format!("Chyba exportu: {e}"),
                    }
                }
            }
            if ui
                .add_enabled(!self.flash_records.is_empty(), egui::Button::new("Export Excel"))
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Uložit flash data jako Excel")
                    .set_file_name(&format!(
                        "teploty_{}.xlsx",
                        chrono::Utc::now().format("%Y%m%d_%H%M%S")
                    ))
                    .add_filter("Excel", &["xlsx"])
                    .save_file()
                {
                    match export::export_flash_xlsx(&path, &self.flash_records) {
                        Ok(_) => self.status = format!("Excel uložen: {}", path.display()),
                        Err(e) => self.status = format!("Chyba exportu: {e}"),
                    }
                }
            }
            ui.label(format!("Záznamů: {}", self.flash_records.len()));
        });
        ui.separator();

        let row_h = 18.0;
        let n = self.flash_records.len();
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .column(Column::auto().at_least(65.0))   // Sektor
            .column(Column::auto().at_least(160.0))  // Čas
            .column(Column::auto().at_least(110.0))  // Senzor 1
            .column(Column::auto().at_least(110.0))  // Senzor 2
            .column(Column::remainder().at_least(60.0)) // CRC
            .header(20.0, |mut header| {
                header.col(|ui| { ui.strong("Sektor"); });
                header.col(|ui| { ui.strong("Čas"); });
                header.col(|ui| { ui.strong("Senzor 1 [°C]"); });
                header.col(|ui| { ui.strong("Senzor 2 [°C]"); });
                header.col(|ui| { ui.strong("CRC"); });
            })
            .body(|body| {
                body.rows(row_h, n, |mut row| {
                    let r = &self.flash_records[row.index()];
                    row.col(|ui| { ui.label(r.sector_index.to_string()); });
                    row.col(|ui| { ui.label(&r.datetime); });
                    row.col(|ui| { ui.label(r.temp1_c.map_or("CHYBA".into(), |t| format!("{t:.2}"))); });
                    row.col(|ui| { ui.label(r.temp2_c.map_or("CHYBA".into(), |t| format!("{t:.2}"))); });
                    row.col(|ui| {
                        let (txt, col) = if r.crc_valid {
                            ("OK", egui::Color32::from_rgb(0, 160, 0))
                        } else {
                            ("CHYBA", egui::Color32::from_rgb(200, 0, 0))
                        };
                        ui.colored_label(col, txt);
                    });
                });
            });
    }

    // ── Záložka: Skenování ──
    fn render_scan_tab(&self, ui: &mut egui::Ui) {
        ui.label(format!("Nalezeno sektorů: {}", self.scan_entries.len()));
        ui.separator();

        let row_h = 18.0;
        let n = self.scan_entries.len();
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .column(Column::auto().at_least(90.0))
            .column(Column::auto().at_least(180.0))
            .column(Column::remainder().at_least(120.0))
            .header(20.0, |mut header| {
                header.col(|ui| { ui.strong("Sektor č."); });
                header.col(|ui| { ui.strong("První záznam"); });
                header.col(|ui| { ui.strong("Epoch"); });
            })
            .body(|body| {
                body.rows(row_h, n, |mut row| {
                    let e = &self.scan_entries[row.index()];
                    row.col(|ui| { ui.label(e.sector_num.to_string()); });
                    row.col(|ui| { ui.label(&e.first_datetime); });
                    row.col(|ui| { ui.label(e.first_epoch.to_string()); });
                });
            });
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.disconnect();
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  main
// ═══════════════════════════════════════════════════════════════════════════

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1024.0, 720.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Temperature Logger",
        options,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    )
}
