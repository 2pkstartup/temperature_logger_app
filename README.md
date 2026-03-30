# Temperature Logger – PC aplikace (Rust)

Standalone ovládací aplikace pro Temperature Logger (RP2040 + W25Q64 + 2× AHT10).
Kompiluje se do jednoho spustitelného souboru bez závislostí na interpretru.

---

## Přehled funkcí

| Funkce | Popis |
|--------|-------|
| **Synchronizace času** | Nastaví RTC na zařízení podle pražského času PC (Europe/Prague) |
| **Start / Stop** | Spuštění a zastavení měření (1×/s) |
| **Detekce stavu** | Po připojení automaticky zjistí, zda měření již běží |
| **Živý přehled** | Velký displej aktuální teploty + tabulka historie |
| **Skenování flash** | Přehled sektorů s daty ve flash paměti |
| **Stažení dat** | Automaticky naskenuje a stáhne všechna data z flash (i za běhu měření) |
| **Vymazání flash** | Smazání celé flash paměti (s potvrzovacím dialogem) |
| **Korekce senzorů** | Nastavení teplotních korekcí pro oba senzory (ukládá se do config.json) |
| **Export CSV** | Živá i flash data do `.csv` (středník, UTF-8 BOM pro český Excel) |
| **Export Excel** | Flash data do `.xlsx` s formátovanou hlavičkou |

---

## Prerekvizity

### Rust toolchain

Nainstalujte z [rustup.rs](https://rustup.rs/):

```bash
# Linux
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Windows
winget install Rustlang.Rustup
```

Po instalaci restartujte terminál.

### Linux – systémové balíčky (pro sériový port a GUI)

```bash
sudo apt install libudev-dev pkg-config libgtk-3-dev
```

---

## Sestavení

```bash
cargo build --release
```

Výsledný soubor:
- Linux: `target/release/temperature-logger`
- Windows: `target/release/temperature-logger.exe`

Spustitelný soubor je **plně standalone** – stačí ho zkopírovat kamkoliv a spustit.

## Spuštění (development)

```bash
cargo run --release
```

---

## Použití

### Připojení k zařízení

1. Připojte Raspberry Pi Pico přes USB
2. Aplikace automaticky filtruje porty s USB VID `0x2E8A` (Raspberry Pi Foundation)
3. Vyberte COM port a klikněte **Připojit**
4. Po připojení se automaticky dotáže zařízení na stav – pokud měření běží, zobrazí se oranžový indikátor **⏺ Měření běží**

### Měření v reálném čase

1. Klikněte **Sync čas** – synchronizuje RTC s PC (časové pásmo Europe/Prague)
2. **▶ Start** – spustí měření, data se zobrazují v záložce *Živá data*
3. **■ Stop** – zastaví měření

Záložka *Živá data* zobrazuje:
- Velký displej s aktuální teplotou obou senzorů
- Čas posledního měření
- CRC status (OK / CHYBA)
- Historickou tabulku (nejnovější nahoře)

### Stažení dat z flash

1. Klikněte **Stáhnout data** – funguje i za běhu měření (automaticky pozastaví a po stažení obnoví)
2. Záložka *Flash data* zobrazí stažené záznamy s CRC kontrolou
3. Exportujte do CSV nebo Excelu

### Skenování flash

Klikněte **Skenovat flash** pro zobrazení přehledu sektorů s daty (bez stahování obsahu).

### Vymazání flash paměti

1. Klikněte **Vymazat flash**
2. Potvrďte v dialogu – operace je nevratná
3. Vymazání trvá cca 30 sekund

### Korekce senzorů

Korekce kompenzují systematickou odchylku senzorů:

1. Do políček **Korekce [°C]** zadejte hodnotu v °C (např. `1.50` nebo `-0.75`)
   - Podporuje desetinnou tečku i čárku
   - Hodnoty se přenáší v setinách °C: `1.50` → 150, `-0.75` → -75
2. Klikněte **Nastavit korekce** – hodnoty se odešlou do zařízení a uloží do `config.json`
3. Korekce se automaticky načtou při dalším spuštění aplikace

### Export dat

| Formát | Živá data | Flash data | Popis |
|--------|-----------|------------|-------|
| **CSV** | ✅ | ✅ | Středník jako oddělovač, UTF-8 BOM pro český Excel |
| **Excel (.xlsx)** | – | ✅ | Formátovaná hlavička, číselné hodnoty (lze ihned tvořit grafy) |

### Odpojení

Kliknutí na **Odpojit** uzavře sériové spojení, ale **nezastaví měření** na zařízení – to běží dál autonomně. Při opětovném připojení aplikace stav detekuje.

---

## Struktura projektu

```
├── Cargo.toml          # Závislosti a nastavení
├── README.md
└── src/
    ├── main.rs         # GUI (egui), serial vlákno, hlavní logika
    ├── protocol.rs     # Konstanty, CRC, parsování firmwarového protokolu
    └── export.rs       # CSV a Excel export
```

---

## Konfigurace

Soubor `config.json` se vytváří vedle spustitelného souboru:

```json
{
  "corr1": -0.16,
  "corr2": 0.00
}
```

| Klíč | Popis |
|------|-------|
| `corr1` | Korekce senzoru 1 v °C |
| `corr2` | Korekce senzoru 2 v °C |

---

## Komunikační protokol

### Příkazy

| Příkaz | Bajty | Směr | Popis |
|--------|-------|------|-------|
| `A` | 1 | PC → Pico | Spustit měření (1×/s) |
| `Q` | 1 | PC → Pico | Zastavit měření |
| `D` + 6B | 7 | PC → Pico | Nastavit čas: `[rok-1970, měsíc, den, hod, min, sec]` |
| `S` | 1 | PC → Pico | Přečíst další sektor (odpověď: CR/LF + index_u16 + CR/LF + 4096B) |
| `C` | 1 | PC → Pico | Skenovat flash (odpověď: 10B na platný sektor) |
| `E` | 1 | PC → Pico | Vymazat celou flash paměť (chip erase) |
| `K` + 4B | 5 | PC → Pico | Nastavit korekce: `[corr1_i16 LE, corr2_i16 LE]` (setiny °C) |
| `?` | 1 | PC → Pico | Dotaz na stav (odpověď: 1B, bit 0 = měření běží) |

### Živý paket (14B, little-endian)

```
[epoch:4B] [temp1_raw:4B] [temp2_raw:4B] [crc16:2B]
```

- **CRC-16-CCITT** (polynom `0x1021`, init `0xFFFF`) přes prvních 12 bajtů
- Aplikace provádí CRC synchronizaci – při nesouhlasu CRC posune buffer o 1 byte

### Převod raw teploty na °C

```
teplota_°C = (raw_value / 1048576.0) × 200.0 − 50.0
```

Hodnota `0xFFFFFFFF` = chyba čtení senzoru.

### Formát sektoru flash (4096B)

```
Offset    Velikost   Obsah
0         4          Magic header: 0xCAFEBABE
4         2          Index sektoru
6         2          Rezerva
8–4087    4080       340 záznamů (12B každý)
4088      2          CRC-16-CCITT (přes záznamy)
4090      6          Padding
```

---

## Poznámky

- Všechny časy se zobrazují v **Europe/Prague** (CET/CEST automaticky dle data)
- RTC na zařízení používá **UTC** – konverze probíhá v aplikaci
- Odpojení aplikace **nezastaví** měření na zařízení
- Starý Python soubor `temperature_logger.py` a `requirements.txt` lze smazat
