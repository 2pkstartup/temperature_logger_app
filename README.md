# Temperature Logger – PC aplikace (Rust)

Standalone ovládací aplikace pro Temperature Logger (RP2040 + W25Q64 + 2× AHT10).
Kompiluje se do jednoho `.exe` souboru bez závislostí na interpretru.

## Funkce

| Funkce | Popis |
|--------|-------|
| **Synchronizace času** | Nastaví RTC na zařízení podle UTC času PC |
| **Start / Stop** | Spuštění a zastavení měření (1×/s) |
| **Živý přehled** | Velký displej aktuální teploty + tabulka historie |
| **Skenování flash** | Přehled sektorů s daty ve flash paměti |
| **Stažení dat** | Automaticky naskenuje a stáhne všechna data z flash |
| **Export CSV** | Živá i flash data do `.csv` (středník, UTF-8 BOM pro Excel) |
| **Export Excel** | Flash data do `.xlsx` s formátovanou hlavičkou |

## Prerekvizity

### 1. Rust toolchain

Nainstalujte z [rustup.rs](https://rustup.rs/):

```powershell
winget install Rustlang.Rustup
```

Po instalaci restartujte terminál.

## Sestavení

```powershell
cd pc_app
cargo build --release
```

Výsledný soubor: `target\release\temperature-logger.exe`

Tento `.exe` je **plně standalone** – stačí ho zkopírovat kamkoliv a spustit.

## Spuštění (development)

```powershell
cd pc_app
cargo run --release
```

## Použití

1. Připojte Raspberry Pi Pico přes USB
2. Vyberte COM port a klikněte **Připojit**
3. **Sync čas** – synchronizuje RTC na zařízení s PC (UTC)
4. **▶ Start** – spustí měření, data se zobrazují v záložce *Živá data*
5. **■ Stop** – zastaví měření

### Stažení dat z flash

1. Zastavte měření (pokud běží)
2. Klikněte **Stáhnout data** – automaticky naskenuje a stáhne všechny sektory
3. Záložka *Flash data* zobrazí záznamy s CRC kontrolou
4. Exportujte do CSV nebo Excelu

### Export

- **CSV** – středník jako oddělovač, UTF-8 BOM (kompatibilní s českým Excelem)
- **Excel** – formátovaná hlavička, číselné hodnoty (lze ihned tvořit grafy)

## Struktura projektu

```
pc_app/
├── Cargo.toml          # Závislosti a nastavení
└── src/
    ├── main.rs         # GUI (egui), serial vlákno, hlavní logika
    ├── protocol.rs     # Konstanty, CRC, parsování firmwarového protokolu
    └── export.rs       # CSV a Excel export
```

## Komunikační protokol

| Příkaz | Směr | Popis |
|--------|------|-------|
| `A` | PC → Pico | Spustit měření |
| `Q` | PC → Pico | Zastavit měření |
| `D` + 6B | PC → Pico | Nastavit čas: `[rok-1970, měsíc, den, hodina, minuta, sekunda]` |
| `S` | PC → Pico | Přečíst další sektor (4102 B odpověď) |
| `C` | PC → Pico | Skenovat flash (10 B na platný sektor) |

## Převod raw teploty na °C

```
teplota_°C = (raw_value / 1048576.0) × 200.0 − 50.0
```

## Poznámky

- CSV používá **středník** jako oddělovač (kompatibilní s českým Excelem)
- Všechny časy jsou v **UTC**
- Při zavření okna se automaticky zastaví měření na zařízení
- Starý Python soubor `temperature_logger.py` a `requirements.txt` lze smazat
