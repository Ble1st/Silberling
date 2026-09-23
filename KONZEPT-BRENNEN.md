# Silberling – Konzept: Brennen (Phasen 7–9)

Stand: 2026-09-22. Ergänzt `PLAN.md` (dort bisher nur ein Zweizeiler unter „Später“).
Grundhaltung: **Brennen statt Kopieren** – und die Referenzen werden als *Spezifikation* gelesen,
nicht abgeschrieben.

---

## 1. Abgrenzung: warum Brennen und nicht Kopieren

Zwei verschiedene „Kopieren ist grenzwertig“, beide treffen zu:

**Rechtlich (das wichtigere).** Eine gekaufte DVD ist CSS-geschützt. Für eine Kopie müsste der
Schutz umgangen werden; § 95a UrhG verbietet das, und § 53 (Privatkopie) hebt das nicht auf. Die
CSS-Entschlüsselung, die wir für die *Wiedergabe* bauen (flüchtig, im Speicher, nur für die
Bildausgabe), ist etwas anderes als eine dauerhafte entschlüsselte Zweitfassung. Deshalb:

- **Gebrannt wird nur Material, das du selbst einbringst**: eine ISO-Datei, ein VIDEO_TS-Ordner,
  beliebige Dateien. Die App ist der Brenner, nicht die Quelle.
- **Kein Pfad Disc → Disc.** Es gibt in der App keinen Knopf, der eine eingelegte Disc liest und
  auf einen Rohling schreibt. Technisch wäre er ein Dreizeiler (zwei `SectorSource`), genau deshalb
  wird er bewusst nicht gebaut.
- **Ein Riegel im Code, nicht nur in der UI:** `burn::ImageSource` kann per Konstruktion kein
  `Drive` sein (siehe 4.2). Wer das ändern will, muss den Typ ändern – das ist die Hürde, die ich
  will.
- Falls du später doch Disc → ISO für *unverschlüsselte* Discs willst (eigene Aufnahmen, alte
  Selbstbrände, Datendiscs): das ist Phase 10, eigenständig, mit hartem Abbruch, sobald
  `parse_dvd_copyright` CPST ≠ 0 meldet. Entscheidung liegt bei dir, ist hier nicht eingeplant.

**Lizenzrechtlich (entschärft, aber Stilfrage).** libburn und dvdauthor sind GPLv2. Da
libdvdread (ebenfalls GPLv2) bereits in `rust/third_party/` liegt und mitgebaut wird, wäre eine
Übernahme lizenzkompatibel – es entsteht kein *neues* Problem. Trotzdem bleibt es bei der Leitplanke
**Rust statt C**:

- Aus den Referenzen werden **Tatsachen** übernommen: Opcodes, Bitlayouts, Reihenfolgen,
  Laufwerks-Eigenheiten. Das sind keine urheberrechtlich geschützten Formulierungen, und es steht
  ohnehin in MMC-6 (INCITS 468) und ECMA-267/272/349.
- Übernommen wird **keine Codeform**. Wie bei CSS: eigenständige Rust-Umsetzung, die Referenz dient
  als Gegenprobe („macht libburn das auch so?“).
- Das ist nicht nur Hygiene: libburns Schreibpfad ist um 20 Jahre CD-Brenner-Praxis herumgebaut
  (TAO, RAW, CUE-Sheets, BD). Wir brauchen **DVD, eine Session, ein Track** – eine Abschrift würde
  mehr Ballast einschleppen als Erkenntnis.

---

## 2. Referenzlage – was da ist und was fehlt

| Referenz | Zustand | Rolle beim Brennen |
|---|---|---|
| **`referenz/libburn/`** | **geklont am 2026-09-22** als Submodul, libburn 1.5.9, Commit `bfe1401` (2026-08-29) | Die Hauptreferenz für den Schreibpfad. Ausgewertet in Schritt 7.0 → `rust/silberling-core/src/burn/recipe.rs`. |
| `referenz/libisoburn/` | vorhanden, aber **nur die Glue-Schicht** (`libisoburn/burn_wrap.c`, `isoburn.c`) + `xorriso/`. Kein einziger MMC-Opcode darin. | Zeigt die *Abläufe* (Laufwerk öffnen, Medium prüfen, Image schreiben, abschließen) auf API-Ebene. Für die CDBs unbrauchbar. |
| `referenz/dvdauthor/` | vorhanden (`src/dvdauthor.c`, `dvdifo.c`, `dvdpgc.c`, `dvdvob.c`) | Referenz für VIDEO_TS-Authoring: IFO-Aufbau, PGC, Zellen, NAV-Packs. Erst in Phase 9 relevant. |
| `referenz/libaums/` | vorhanden | Gegenprobe für den BOT-OUT-Pfad (schreibt auf USB-Sticks). |
| **`libisofs`** | fehlt – **brauchen wir nicht.** | Image-Bau machen wir mit dem eigenen `udf::writer` (siehe 4.3). |

**Geklont (Schritt 7.0, erledigt):**

```
cd referenz && git clone https://dev.lovelyhq.com/libburnia/libburn.git   # als Submodul registriert
```

Ausgewertet wurden:

- `libburn/mmc.c` – alle Schreibkommandos: `mmc_write`, `mmc_sync_cache`, `mmc_close`,
  `mmc_reserve_track`, `mmc_read_disc_info`, `mmc_read_track_info`, `mmc_format_unit`,
  `mmc_read_buffer_capacity`, `mmc_get_write_performance`. **Die Hauptreferenz.**
- `libburn/spc.c` – MODE SENSE/SELECT Seite 05 (Write Parameters), Sense-Auswertung.
- `libburn/write.c` – die Reihenfolgen je Profil (`burn_dvd_write_sync` und die
  `burn_disc_setup_*`-Funktionen). **Genau hier steht, was die Norm offenlässt.**
- `libburn/options.c`, `drive.c` – Schreibmodus-Wahl, Geschwindigkeits-Deskriptoren.
- `libburn/sg-linux.c` – nur zum Quervergleich, welche Timeouts in der Praxis nötig sind.

In `rust/third_party/` landet davon **nichts**. `referenz/` bleibt Lesestoff, wie bisher.

---

## 3. Was schon steht (und warum Phase 7 kleiner ist, als sie klingt)

Der Schreibpfad ist kein neuer Stack, sondern die Rückrichtung des vorhandenen:

- **Transport fertig.** `usb::bot::DataPhase::Out` existiert und wird benutzt (SEND KEY bei CSS).
  Für WRITE(10) ändert sich am Transport **nichts** – nur größere OUT-Puffer.
- **Kommandoschicht fertig.** `Drive::exec(cdb, DataPhase, timeout, quiet)` nimmt jedes CDB.
  Sense-Dekodierung, UNIT-ATTENTION-Wiederholung und der Abstecke-Riegel (`gone_at_tag`, Phase 6)
  gelten für Schreibkommandos ohne eine Zeile Änderung.
- **Medienerkennung halb fertig.** `parse_configuration` (Profil + Features), `parse_disc_info`
  (leer/appendable/abgeschlossen, löschbar, Sessions) und `parse_capabilities_page`
  (`dvd_r_write`, `dvd_ram_write`) sind da. Es fehlen Track-Info, Format-Kapazitäten,
  Puffer-Füllstand, Schreibgeschwindigkeiten.
- **Tempo-Steuerung fertig.** `drive/speed.rs` setzt SET STREAMING / SET CD SPEED – dieselben
  Kommandos regeln die *Schreib*geschwindigkeit (zweites Feld in SET CD SPEED,
  Write-Descriptor bei SET STREAMING).
- **Image-Bau im Ansatz da.** `udf::writer` baut heute schon DVD-Video-ähnliche UDF-1.02-Images
  (VRS, VDS, Anchor 256, FE/EFE, short_ad), `dvdread::ifo_writer` schreibt synthetische IFOs.
  Beides ist als Testinfrastruktur deklariert – und ist trotzdem der richtige Keim.
- **Strom-Überwachung fertig.** `PowerWatch` aus Phase 6 wird zum Gate (4.5).
- **Logging, Foreground-Service, Wakelock, Speicherwächter** – alles aus Phase 6 nutzbar.

Wirklich neu sind: **CDBs + Parser**, **die Reihenfolge je Medienprofil**, **der Image-Generator**
und **die UI**.

---

## 4. Architekturentscheidungen

### 4.1 `drive/write.rs` ist das Spiegelbild von `drive/read.rs`
Gleiche Bauart, gleiche Logik, andere Richtung:

- **Blockgröße:** 32 Sektoren = 64 KiB pro WRITE(10), wie beim Lesen (`MAX_TRANSFER_SECTORS`).
  Das ist ein Vielfaches des **DVD-ECC-Blocks von 16 Sektoren (32 KiB)** – Pflicht, sonst
  verweigern DVD-R/+R den Schreibvorgang oder das Laufwerk padded still.
  **Von libburn bestätigt (7.0):** libburns Vorgabe ist 32 KiB, aber in `write.c` steht die
  Messung dazu – über USB ist das 30 % langsamer als growisofs/cdrecord, mit **64 KiB** dagegen
  20 % *schneller* als beide. Als Ursache wird die Störung zwischen Quell-Lesen und SCSI-Schreiben
  genannt, also genau unsere Lage (usbdevfs + Vorauslese-Thread). 128 KiB ist dort gescheitert.
- **Kein Retry-Karussell.** Beim Lesen ist ein Wiederholversuch harmlos, beim sequenziellen
  Schreiben ist die Position verbraucht. Ein fehlgeschlagener WRITE bricht den Brand ab, sauber,
  mit Klartext-Diagnose. Ausnahme: UNIT ATTENTION / „not ready, format in progress“ (warten und
  erneut), das regelt schon die vorhandene Schicht.
- **Timeouts nach libburns `spc.h`** (7.0, in `burn::timeout` festgeschrieben): WRITE 200 s,
  RESERVE TRACK 200 s, alles Langlaufende (SYNCHRONIZE CACHE, CLOSE, BLANK, FORMAT UNIT) **mit
  `IMMED`-Bit** und 200 s – und danach TEST UNIT READY pollen, bis das Laufwerk fertig ist
  (libburn wartet so bis zu 1 h beim Schließen, 5 h beim Formatieren).
  **Ohne `IMMED` blockiert der Bulk-Transfer minutenlang und ist von einem toten Laufwerk nicht zu
  unterscheiden** – genau das Fehlerbild, gegen das Phase 6 gebaut wurde. Also nie ohne.
  Nebeneffekt: der Sense-Fortschritt beim Pollen gibt uns eine echte Prozentanzeige fürs
  Finalisieren statt eines scheinbaren Hängers.
- **Eigener Fehlertyp `WriteError`** (analog `ReadError`), siehe 7.

### 4.2 Das Image wird gestreamt, nicht zwischengespeichert
Auf dem Handy ist kein Platz für 4,7 GB Zwischendatei, und das Doppelschreiben kostet Zeit und
Flash. Also derselbe Trick wie bei der Wiedergabe, nur rückwärts:

```rust
/// Liefert Sektoren des zu brennenden Images auf Abruf. Bewusst NICHT für `Drive`
/// implementiert – siehe KONZEPT-BRENNEN.md §1.
pub trait ImageSource {
    fn sector_count(&self) -> u32;
    fn read_image(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ImageError>;
    fn describe(&self) -> String;   // fürs Log und die UI
}
```

Implementierungen:
- `image::FileImage` – eine fertige ISO-Datei über einen SAF-fd (analog `source::iso`).
- `image::UdfImage` – baut das Layout **vorher** vollständig (Plan: Sektor → Quelle/Offset), hält
  nur die Metadaten-Sektoren im Speicher und zieht Dateiinhalte beim Schreiben aus dem SAF-fd.
- `image::sim::PatternImage` – deterministisches Muster für Host- und Simulationstests.

`burn::Burner` zieht Sektoren mit einem **Vorauslese-Thread** (wie `playback::DiscStream`), damit
der Laufwerkspuffer nie leerläuft. Warteschlange: 8 MiB, Füllstand geht ins Log.

### 4.3 Eigener UDF-Schreiber statt libisofs
`udf::writer` wird von Testinfrastruktur zu Produktionsqualität ausgebaut:

- Dateien > 2 GiB (mehrere Allocation Descriptors statt eines short_ad) – **Pflicht**, VOBs gehen
  bis 1 GiB, aber die Partition selbst sprengt die Grenzen der jetzigen Annahmen.
- Verzeichnisse mit echten Namen (heute reicht ein flaches `VIDEO_TS`), korrekte Timestamps,
  Unique IDs, Integrity Descriptor „closed“.
- **UDF 1.02**, weil das DVD-Video-Spezifikation ist und Standalone-Player nichts anderes wollen.
- **ISO9660-Brücke:** optional, Stufe 2. Für Standalone-Player nicht nötig, für PCs/alte Geräte
  nett. Wenn, dann ein minimales ISO9660 Level 1 mit denselben Extents (Hybrid-Image, beide
  Dateisysteme zeigen auf dieselben Sektoren) – das ist überschaubar, kein libisofs nötig.
- **Gegenprobe auf dem PC:** `udfinfo`, `7z l`, `xorriso -indev image.iso -toc`. Genau das Muster,
  das beim UDF-*Leser* schon funktioniert hat.

### 4.4 Ein Rezept je Medienprofil, kein Universalpfad
Die Unterschiede sind nicht kosmetisch. Vier getrennte, je für sich getestete Abläufe:

**Stand 7.0 (2026-09-22): aus libburn 1.5.9 (`bfe1401`) ausgelesen und als `burn/recipe.rs`
festgeschrieben, mit Host-Tests auf den Bitmustern.**

**Ergänzt 2026-09-22: CD-R und CD-RW sind gleichberechtigte Brennziele** (Entscheidung des
Nutzers). Für DVD-Video nützen sie nichts, als Datendisc sind sie derselbe Ablauf mit einem
anderen Rezept – und sie sind das Medium, das gerade da ist. Die CD-Zeile unten ist gegen eine
echte GP57ES40 geprüft: das Laufwerk hatte für einen leeren CD-R von sich aus genau diese Seite
geladen (`05 32 41 C4 08`), `burn::recipe::mode_page_5` baut dieselben Bytes.
Folge davon: **1x ist nicht konstant** – 176,4 kB/s auf CD (Rohdaten, 75 × 2352 Byte; korrigiert nach dem ersten Probebrand, vorher stand hier fälschlich 150), 1385 auf DVD. `mmc::one_x_kbps` und
`WriteSpeed::factor_for` rechnen deshalb medienabhängig, und `BlankInfo` reicht den Wert bis in
die UI durch.

| Profil | Vorbereitung | Schreiben | Abschluss | Simulation? |
|---|---|---|---|---|
| **DVD-R** (0x11), **DVD-RW seq** (0x14) | MODE SENSE(10) Seite 05 (Seitenlänge lernen) → MODE SELECT(10): Write Type 2 (DAO), Track Mode 5, Data Block Type 8, BUFE → READ TRACK INFORMATION (NWA) → **RESERVE TRACK** über die **exakte** Tracklänge | WRITE(10) ab NWA, lückenlos, der letzte WRITE darf kürzer sein | SYNCHRONIZE CACHE → **CLOSE SESSION** (Func 0b010). **Kein CLOSE TRACK** – das gibt es nur beim inkrementellen Schreiben | **ja** (Test-Write-Bit, Page 05 Byte 2 Bit 4) |
| **DVD-RW Restricted Overwrite** (0x13) | FORMAT UNIT „quick grow“ bis zur Schreibposition. **Keine** Mode Page 05 (MMC-5 7.5.2 verbietet sie hier; libburn baut sie, sendet sie aber nicht) | WRITE(10) frei adressierbar | nur SYNCHRONIZE CACHE | ja, aber unnötig – der Rohling ist wiederbeschreibbar |
| **DVD+R** (0x1B) | **Gar keine Mode Page 05** – die Plus-Formate benutzen sie nicht. Nur READ TRACK INFORMATION → RESERVE TRACK über die auf 64 KiB **aufgerundete** Länge | WRITE(10), letzter Chunk mit Nullen aufgefüllt | SYNCHRONIZE CACHE → CLOSE TRACK (Func 0b001) → Finalisieren (Func 0b101, „minimal radius“). Track und Session gehören zusammen: jede Session ist hier ein logischer Track | **nein** – +R hat keinen Simulationsmodus |
| **DVD+RW** (0x1A) | FORMAT UNIT (Background Format, `IMMED`) nur wenn DISC INFORMATION Byte 7 „nie/teilweise formatiert“ meldet | WRITE(10) frei adressierbar, kein Auffüllen | SYNCHRONIZE CACHE, und **nur wenn formatiert wurde** CLOSE SESSION (beendet die Hintergrundformatierung sauber) | **nein** |
| **CD-R** (0x09), **CD-RW** (0x0A) | MODE SELECT(10) Seite 05: Write Type 1 (TAO), Track Mode 4 (Daten), Data Block Type 8, BUFE → READ TRACK INFORMATION (Track 0xFF). CD-RW vorher ggf. BLANK | WRITE(10) ab NWA, **mindestens 300 Sektoren** (4 s; kürzere Tracks mit Nullen aufgefüllt) | SYNCHRONIZE CACHE → CLOSE TRACK (Func 0b001, **Track 0xFF** = der unfertige Track) → CLOSE SESSION (Func 0b010) | **ja** |

Die offene Frage aus dem Erstentwurf („RESERVE TRACK bei DAO ja oder nein?“) ist damit beantwortet:
**ja**, nach dem Setzen der Schreibparameter und nach dem Lesen der NWA
(`write.c: burn_disc_open_track_dvd_minus_r`).

**Korrigiert in 7.3:** Die Reservierung ist bei DVD-R/-RW DAO die **exakte** Tracklänge, nicht die
aufgerundete, wie es hier zuerst stand. libburn rundet nur, wo es den letzten Chunk mit Nullen
auffüllt (`obs_pad`, gesetzt in `write.c: burn_dvd_write_sync`): DVD+R, DVD-R inkrementell und
DVD-RW Restricted Overwrite ja, DVD-R/-RW DAO, DVD+RW und CD nein. Das steht jetzt als
`recipe::pads_last_chunk`/`track_layout` im Code, und der Simulator lässt einen kürzeren letzten
WRITE nur genau am Ende einer Reservierung durch – ein Test prüft damit, dass exakt reserviert
wurde.

**Reihenfolge der Umsetzung:** DVD-RW zuerst (wiederbeschreibbar = Testrohling), dann DVD-R
(das, was du real brennen willst), +R/+RW danach, falls das Laufwerk sie besser mag.

### 4.5 Gebrannt wird nur mit externer Stromversorgung
**Festgelegt 2026-09-22: Beim Brennen hängt das Laufwerk am Netzteil des Hubs, nicht am Akku des
Handys.** Damit ist der Zwischenfall vom 2026-09-22 (Laufwerk fällt von allein vom Bus, Rohling
wäre hin) nicht mehr der wahrscheinliche Fall – aber die App soll die Voraussetzung *prüfen*
statt sie anzunehmen, denn ein versehentlich direkt angestecktes Laufwerk sieht bis zum ersten
Einbruch genauso aus.

- **Die Prüfung ist positiv, nicht negativ.** Ein Hub mit Netzteil speist in aller Regel zurück
  ins Handy: `PowerProbe` meldet dann `plugged` ≠ „Akku“ bzw. `CURRENT_NOW` ≥ 0 (Laden), während
  ein Laufwerk hängt und arbeitet. **Das ist der Nachweis für externe Versorgung**, und es ist
  genau das Gegenteil dessen, was am 2026-09-22 im Ring stand (hoher Entladestrom). Die Messung
  läuft während der ohnehin nötigen Medienprüfung, kostet also keine Extrazeit.
- **Kein Akkustand-Gate.** Die ursprünglich vorgeschlagene 40-%-Schwelle entfällt: Der Akku
  treibt das Laufwerk nicht, und ein Abbruch bei 39 % wäre reine Schikane. Das Handy soll
  während des Brennens trotzdem am Strom hängen – dafür sorgt der Hub von selbst.
- **Warnung statt Verbot**, wenn die Prüfung negativ ausfällt (Entladestrom, obwohl das Laufwerk
  arbeitet): deutlicher Kasten „Das Laufwerk scheint aus dem Handyakku versorgt zu werden –
  Netzteil des Hubs prüfen“, mit der Möglichkeit, trotzdem zu brennen. Verboten wird nur, was
  schon einmal schiefging: **war in dieser Sitzung bereits ein Strom-Verdacht im Log, startet
  kein Brand mehr**, bis das Laufwerk neu angesteckt wurde.
- **Während des Brennens** tastet `PowerWatch` im schnellen Takt (2 s) ab; der Ring landet
  bei jedem Abbruch im Log, wie in Phase 6. Bei externer Versorgung ist er hoffentlich langweilig
  – dann belegt er genau das, und das Protokoll ist die einzige Stelle, an der sich das über
  mehrere Brände hinweg beurteilen lässt.
- Foreground-Service + Wakelock über die volle Dauer, Bildschirm darf aus.
- **BUFE (Buffer Underrun Protection)** in Mode Page 05 einschalten und im Log festhalten, ob das
  Laufwerk es kann (Feature 0x0021 / Page-Bit). Mit BUFE überlebt ein Underrun; ohne ist der
  Rohling hin.
- **Geschwindigkeit konservativ:** Vorgabe **2x** (≈ 2,7 MiB/s). Zur Einordnung: gemessen wurden
  beim Lesen ≈ 2,2 MiB/s ≈ 1,6x über dieselbe USB-Strecke. Die Quelle ist beim Brennen zwar
  interner Flash (schnell), aber die Marge ist klein. 1x/2x/4x/max zur Wahl, Vorgabe 2x, und die
  tatsächliche Rate steht jede Sekunde im Log.

### 4.6 Kein Encoder – die Grenze des Authorings
Eine Video-DVD aus beliebigen Videos zu machen hieße: MPEG-2-Video + AC-3- oder MP2-Audio
erzeugen. Android MediaCodec hat **keinen MPEG-2-Encoder** und kein AC-3. Das liefe auf ffmpeg
hinaus – sehr viel C, direkt gegen die Leitplanke, und ein Handy-CPU-Encode von 90 Minuten MPEG-2
ist ohnehin keine Freude.

Deshalb drei Stufen, und die dritte hört bewusst früh auf:

- **Stufe A (Phase 7):** fertige ISO brennen. Kein Authoring, testet den ganzen Schreibpfad.
- **Stufe B (Phase 8):** Ordner brennen – Datendisc oder ein fertiger `VIDEO_TS`-Ordner (vom PC,
  aus deiner Sammlung). Eigener UDF-Schreiber, gestreamt.
- **Stufe C (Phase 9, optional):** aus **bereits DVD-konformen** MPEG-2-Programmstreams eine
  VIDEO_TS-Struktur bauen (IFO/VOB/NAV), nach dem Muster von `dvdauthor`. Kein Transcoding, nur
  Multiplexen und Strukturieren. `dvdread::ifo_writer` ist der Keim, `dvdauthor/src/dvdifo.c` +
  `dvdpgc.c` die Referenz, und Phase 5 (libdvdread) ist der eingebaute Prüfer: **was wir schreiben,
  muss unser eigener Leser wieder auseinandernehmen können.** Das ist eine ungewöhnlich gute
  Testschleife – die nehmen wir mit.

---

## 5. Struktur

```
rust/silberling-core/src/
  scsi/cdb.rs            + WRITE(10)/(12), SYNCHRONIZE CACHE, CLOSE TRACK/SESSION,
                           RESERVE TRACK, MODE SELECT(10), FORMAT UNIT, BLANK,
                           READ FORMAT CAPACITIES, READ TRACK INFO, READ BUFFER CAPACITY,
                           GET PERFORMANCE, SEND OPC INFORMATION
  scsi/mmc.rs            + parse_track_info, parse_format_capacities, parse_buffer_capacity,
                           parse_write_speeds, WriteParametersPage (lesen UND bauen)
  drive/write.rs         WRITE-Chunks, SYNCHRONIZE CACHE, Close-Kette, Timeouts, WriteError
  drive/medium.rs        Rohling beurteilen: Profil, leer?, Kapazität, Geschwindigkeiten,
                           BUFE-Fähigkeit, Test-Write-Fähigkeit → `BlankInfo`
  burn/mod.rs            Burner: Ablaufsteuerung, Fortschritt, Abbruch, Bilanz
  burn/recipe.rs         die vier Profil-Rezepte aus 4.4
  burn/verify.rs         Zurücklesen + Vergleich (nutzt SectorSource + BadSectors)
  burn/sim.rs            SimWriter: spielt Laufwerk + Rohling, hält die Regeln eines echten
                           Laufwerks ein (NWA, Reservierung, Seite 05), Fehler injizierbar
  image/mod.rs           Trait ImageSource
  image/file.rs          fertige ISO über SAF-fd
  image/udf.rs           Layout-Plan + Sektorgenerator (baut auf udf::writer auf)
  udf/writer.rs          Ausbau auf Produktionsqualität (4.3)
  jni_burn.rs            Handles ab 3_000_001, JSON-Umschläge wie jni_drive
app/src/main/java/de/ble1st/silberling/
  burn/BurnManager.kt    serieller Dispatcher (derselbe wie das Laufwerk), Fortschritts-Flow
  burn/BurnModels.kt     JSON-Parsing
  ui/burn/BurnScreen.kt  Quelle, Rohling, Geschwindigkeit, Simulation, Fortschritt, Bilanz
```

---

## 6. Neue SCSI-Kommandos

| Opcode | Kommando | Wofür | Referenz |
|---|---|---|---|
| 0x2A | WRITE(10) | der eigentliche Brand | `mmc.c: mmc_write` |
| 0xAA | WRITE(12) | nur falls >65535 Blöcke je Kommando nötig (bei 32 Sektoren nie) | — |
| 0x35 | SYNCHRONIZE CACHE | Puffer rausschreiben, vor jedem Close | `mmc.c: mmc_sync_cache` |
| 0x5B | CLOSE TRACK/SESSION | Track/Session/Disc abschließen (Func 1/2/5/6) | `mmc.c: mmc_close` |
| 0x53 | RESERVE TRACK | Tracklänge vorab (DVD-R DAO, DVD+R) | `mmc.c: mmc_reserve_track` |
| 0x52 | READ TRACK INFORMATION | nächste beschreibbare Adresse, freier Platz, Track-Zustand | `mmc.c: mmc_read_track_info` |
| 0x55 / 0x5A | MODE SELECT(10)/SENSE(10) Seite 0x05 | Write Type, Test Write, BUFE, Data Block Type, Packet Size | `spc.c` |
| 0x23 | READ FORMAT CAPACITIES | wahre Kapazität des Rohlings | `mmc.c: mmc_read_format_capacities` |
| 0x04 | FORMAT UNIT | DVD+RW Background Format, DVD-RW Quick Format | `mmc.c: mmc_format_unit` |
| 0xA1 | BLANK | DVD-RW löschen (minimal/voll) | `mmc.c: mmc_erase` |
| 0x5C | READ BUFFER CAPACITY | Puffer-Füllstand fürs Log und die Fortschrittsanzeige | `mmc.c: mmc_read_buffer_capacity` |
| 0xAC | GET PERFORMANCE | unterstützte Schreibgeschwindigkeiten (Write-Descriptoren) | `mmc.c: mmc_get_write_performance` |
| 0x54 | SEND OPC INFORMATION | Leistungskalibrierung anstoßen (nicht alle Laufwerke wollen es) | `mmc.c: mmc_perform_opc` |
| 0xBB / 0xB6 | SET CD SPEED / SET STREAMING | Schreibtempo – **vorhanden**, nur zweites Feld nutzen | `drive/speed.rs` |

**Nicht gebraucht:** CUE Sheet 0x5D, RAW-Modi, Subchannel. Wir brennen eine Session mit einem
Datentrack – auf CD per TAO (Write Type 1), seit CD-R/CD-RW gleichberechtigt sind.

---

## 7. Fehlerbilder in Klartext

`WriteError` mit derselben Klartext-Diagnose wie `CmdError::hint()`:

| Sense (Key/ASC/ASCQ) | Bedeutung | Text in der App |
|---|---|---|
| 5/27/00 | Write Protected | „Der Rohling ist schreibgeschützt oder bereits abgeschlossen.“ |
| 5/30/05 | Cannot write medium – incompatible format | „Dieser Rohling passt nicht zum gewählten Verfahren.“ |
| 5/30/00 | Incompatible medium | „Das Laufwerk kann diesen Rohlingstyp nicht beschreiben.“ |
| 3/0C/09 | Write error – **loss of streaming** | „Die Daten kamen nicht schnell genug – niedrigere Geschwindigkeit wählen.“ (mit BUFE sollte das gar nicht auftreten – wenn doch, ins Log mit Puffer-Verlauf) |
| 3/73/03 | Power calibration area error | „Rohling oder Laufwerk verweigern die Leistungskalibrierung – anderer Rohling.“ |
| 5/21/02 | Invalid address for write | **Unser Fehler**: Schreibposition passt nicht zum sequenziellen Modus. Abbruch + Layout-Dump. |
| 2/04/07, 2/04/04 | Not ready – operation/format in progress | kein Fehler: warten, Fortschritt pollen |
| 5/72/03 | Session fixation error | „Das Abschließen der Disc ist fehlgeschlagen.“ |
| 3/09/xx | Track following / servo | „Das Laufwerk konnte der Spur nicht folgen – Erschütterung oder schlechter Rohling.“ |

Jeder Abbruch schreibt eine **Brennbilanz**: Profil, Rohling, Modus, Geschwindigkeit,
geschriebene Sektoren, Dauer, mittlere und minimale Rate, Puffer-Tiefstand, Stromverlauf.

---

## 8. Logging (wie immer: zuerst)

- Jedes WRITE auf DEBUG: LBA, Anzahl, Dauer µs. Auf TRACE zusätzlich die ersten 64 Byte.
- **Jede Sekunde** eine Brennzeile: `LBA x/y (z %), MiB/s momentan/mittel, Puffer n %, Akku …`.
- Mode Page 05 **vor und nach** MODE SELECT als Hexdump – das ist der Punkt, an dem Laufwerke
  eigenwillig werden (sie akzeptieren die Seite und tun etwas anderes).
- Der komplette Medienbericht vor dem Start: Profil, Features, Disc Info, Track Info,
  Format Capacities, Schreibgeschwindigkeiten – ein Block, greppbar.
- Die Close-Kette einzeln mit Dauer (das Finalisieren dauert Minuten; ohne Log sieht das aus wie
  ein Hänger).

---

## 9. Testbarkeit (du testest am Gerät, ich nicht)

Drei Stufen, absteigendes Risiko für deine Rohlinge:

1. **Host-Tests (`cargo test`)** – `burn::sim::SimWriter` nimmt WRITE-Kommandos entgegen und legt
   sie in einer Datei ab. Der Test brennt ein `UdfImage` in die Simulation und liest das Ergebnis
   mit dem **eigenen UDF-Leser und libdvdread** zurück. Schließt die Schleife komplett ohne Hardware.
2. **Simulationsbrennen am Gerät (Test-Write-Bit)** – echter Ablauf, echtes Laufwerk, echter
   Rohling, **Laser schreibt nicht**. Funktioniert bei DVD-R/-RW. Damit sind Transport,
   Geschwindigkeit, Puffer, Stromaufnahme und Timing real geprüft, bevor ein Rohling draufgeht.
3. **Echter Brand** – zuerst DVD-RW (wiederbeschreibbar), dann DVD-R.

**Einkaufsliste:** ein paar **DVD-RW** oder **DVD+RW** (5er-Spindel reicht) für die Testphase.
Ohne die kostet jeder Fehlversuch einen Rohling.

---

## 10. Phasen

### Phase 7 – Schreibpfad: eine fertige ISO brennen
- 7.0 **✅ erledigt 2026-09-22.** libburn 1.5.9 (`bfe1401`) als Submodul in `referenz/libburn/`.
  Abläufe je Profil aus `write.c`/`mmc.c`/`spc.c` ausgelesen und in `burn/recipe.rs` festgeschrieben
  – nicht als Kommentar, sondern als Datentyp (`Profile`, `WriteType`, `Step`, `recipe()`) plus
  Mode-Page-05-Bau, mit 12 Host-Tests auf den exakten Bitmustern. `burn::timeout` hält die
  Zeitgrenzen aus libburns `spc.h`. Nichts davon spricht mit einem Laufwerk – reine Daten, damit
  die Reihenfolgen ohne Hardware prüfbar bleiben.
- 7.1 **✅ erledigt 2026-09-22.** CDBs in `scsi/cdb.rs` (WRITE(10)/(12), SYNCHRONIZE CACHE,
  CLOSE TRACK/SESSION, RESERVE TRACK, READ TRACK INFORMATION, MODE SELECT(10), FORMAT UNIT +
  Parameterliste, BLANK, READ FORMAT CAPACITIES, READ BUFFER CAPACITY, GET PERFORMANCE,
  SEND OPC INFORMATION) und Parser in `scsi/mmc.rs` (`TrackInfo`, `FormatCapacities`,
  `BufferCapacity`, `WriteSpeed`, `WriteParametersPage`). 16 Host-Tests, darunter einer, der die
  **IMMED-Bitposition jedes einzelnen Kommandos** festnagelt – die sitzt nämlich überall woanders
  (Bit 1 / Bit 0 / Bit 4 / in der Parameterliste), und ein falsch gesetztes IMMED ist genau der
  blockierende Bulk-Transfer, den Phase 6 nicht mehr sehen will.
- 7.2 **✅ erledigt 2026-09-22, am Gerät getestet:** CD-R als „bereit zum Brennen“ erkannt,
  Simulation möglich.
  `drive/medium.rs` → `BlankInfo`: Profil, Schreib-Features des Laufwerks (BUF/TestWrite aus
  Feature 0x002F – das Laufwerk sagt es selbst, statt dass wir es aus dem Medium raten),
  Disc-Zustand, Schreibposition (NWA), Kapazität, Schreibgeschwindigkeiten, Länge der
  Write-Parameters-Seite, dazu ein Urteil in einem deutschen Satz. Bis in die UI verdrahtet:
  `nativeDriveInspectMedium` → `DriveManager.inspectMedium()` → Knopf **„Rohling prüfen"** mit
  Rohlingskarte im Laufwerk-Screen.
  **Sieben Kommandos, alle nur lesend** – ein Test hält das fest, indem er nach dem Durchlauf
  jedes gesendete Opcode prüft: taucht WRITE/MODE SELECT/FORMAT/BLANK/RESERVE/CLOSE auf, schlägt
  er fehl. Der Knopf ist damit auch mit einer gekauften DVD im Laufwerk gefahrlos.
- 7.3 **✅ umgesetzt 2026-09-23, Host-Tests grün, noch nicht aus der App erreichbar.**
  - `burn::BurnDevice` – die Kommandos eines Brands, roh (Bytes rein/raus), damit Laufwerk und
    Simulator durch denselben Parser laufen. `drive/write.rs` implementiert es für `Drive`:
    ein SCSI-Kommando je Methode, **ohne Wiederholung** (ein fehlgeschlagener WRITE hat seine
    Position verbraucht), SYNCHRONIZE CACHE/CLOSE/FORMAT immer mit IMMED.
  - `burn::Burner` führt das Rezept aus: DISC INFORMATION → (Formatieren) → Seite 05
    MODE SENSE/SELECT/SENSE → NWA → RESERVE → WRITE-Schleife mit **Vorauslese-Thread** (8 MiB
    Warteschlange) → SYNCHRONIZE CACHE → Close-Kette. Nach jedem IMMED-Kommando TEST UNIT READY
    wie `spc_wait_unit_attention` (2/04/xx weiter, Fortschritt aus den Sense-Daten, 04/00 nach
    11 Abfragen als fertig, 6/28 weiter, alles andere Fehler). Jede Sekunde eine Brennzeile,
    am Ende immer eine **Brennbilanz**, auch bei Fehler oder Abbruch.
  - **Simulationsschutz:** nach MODE SELECT wird Seite 05 zurückgelesen. Hat das Laufwerk das
    Test-Write-Bit nicht übernommen, bricht der Brand **vor dem ersten WRITE** ab
    (`simulation_abgelehnt`). Umgekehrt ebenso (Simulation statt echt).
  - Abbruch: SYNCHRONIZE CACHE, aber kein Close. Schreibfehler/Trennung: sofort Schluss, kein
    weiteres Kommando.
  - `WriteError` mit den Klartexten aus §7, `image::ImageSource` + `PatternImage`,
    `Sense::progress` (Fortschrittsanzeige aus SKS-Bytes, festes und Deskriptor-Format).
  - Nebenbei korrigiert: DAO-Reservierung exakt (s. 4.4), CD-Mindestlänge 300 Sektoren,
    DVD+RW schließt die Session nach einer Formatierung, FORMAT-UNIT-Parameterliste ohne FOV
    (wie libburn).
  - 50 Host-Tests unter `burn::`, u. a. je Profil ein kompletter Brand in den Simulator mit
    Byte-Vergleich, und ein Laufwerk, das Test-Write verschluckt.
- 7.4 **✅ erledigt 2026-09-23, am Gerät getestet** (`logs/device-20260923`). Probebrand
  (Simulation) aus der App:
  - Schreibtempo wie libburns `mmc_set_speed`: DVD per SET STREAMING (Lese- und Schreibrate
    getrennt, End-LBA aus dem Geschwindigkeits-Deskriptor des Laufwerks), CD per SET CD SPEED,
    auch als Rückfall. Ablehnung ist kein Fehler, nur eine Warnung im Log.
  - `burn::plan::test_pattern` (bis 7.4 `test_burn::plan`) prüft die Anfrage gegen einen **frischen** Medienbericht
    (`inspect_medium` direkt vor dem Brand) und **lehnt alles außer Simulation ab** – ein
    Testmuster echt zu brennen, wäre nur ein verschwendeter Rohling.
  - JNI `nativeBurnTest` (blockiert auf dem Laufwerks-Dispatcher), `nativeBurnProgress` und
    `nativeBurnCancel` (ohne Laufwerkssperre, von einem zweiten Thread).
  - UI: Knopf **„Probebrand (Simulation) …"** unter der Rohlingskarte, Dialog mit Größe
    (50/200/650 MiB) und Tempo (Vorgabe: das langsamste angebotene), Fortschrittskarte mit
    Abbrechen, danach die Brennbilanz. Stromprüfung nach 4.5 vor dem Start und nach 5 s
    Schreiben (Warnkasten, kein Verbot). Bildschirm bleibt an, solange die Karte sichtbar ist –
    Foreground-Service für den echten Brand folgt mit 7.5.
  - **Ergebnis am Gerät (CD-R, GP57ES40, Hub mit Netzteil):** 50 MiB simuliert in 73 s, Test-Write
    übernommen (Seite 05 zurückgelesen: `51 04 08`), 800 WRITEs ohne Fehler, konstant 1,50 MiB/s,
    Laufwerkspuffer 99 %, Warteschlange voll, bis der Vorausleser fertig war. SYNC 0,5 s, CLOSE
    TRACK 0,5 s, CLOSE SESSION 29,9 s (die Sense-Fortschrittsanzeige blieb dabei auf 0 % – das
    Laufwerk setzt SKSV, zählt aber nicht hoch). Einmaliger Anlauf: ein WRITE bei LBA 224 dauerte
    7,8 s, weil das Laufwerk erst den Puffer füllt, dann hochdreht und kalibriert.
  - **Daraus korrigiert:** CD-1x ist 176,4 kB/s, nicht 150 – die angebotenen Tempi sind
    10x/16x/24x (die App zeigte 11,8x/18,8x/28,2x); 1,50 MiB/s Nutzdaten sind genau 10x. Die
    Mindest-Rate der Bilanz zählt den Anlauf (erste 2 MiB) nicht mehr mit, ein WRITE über 1 s
    bekommt eine eigene Logzeile, der Stromprüfungs-Text nennt das Kriterium, das gegriffen hat.
- 7.5 **✅ erledigt 2026-09-23, Simulation am Gerät getestet** (`logs/device-20260923b`: 6,7-MiB-UDF-ISO
  auf CD-R, 10x, sauber durch; Vordergrund-Dienst + Wakelock liefen). ISO-Datei brennen:
  - `image::file::FileImage`: positionsgenaues Lesen auf dem von Kotlin abgegebenen SAF-fd, keine
    Kopie; ein letzter angebrochener Sektor wird mit Nullen aufgefüllt. `probe()` sucht ISO 9660
    (PVD „CD001“ in Sektor 16, Volume-ID) und UDF (BEA01 + NSR02/03 in Sektor 16–31).
  - `burn::plan::image` prüft gegen den frischen Medienbericht: **echt nur mit erkanntem
    ISO 9660/UDF** (eine umbenannte Urlaubsfoto-Datei kostet sonst einen Rohling), Simulation
    geht immer, wo das Medium sie kann. Ein Image, das nicht passt, wird abgelehnt statt
    abgeschnitten – und zwar samt Auffüllung (DVD+R rundet auf 16 Sektoren, CD auf mindestens 300).
  - JNI `nativeImageProbe(fd, name)` und `nativeBurnImage(handle, fd, name, {write_kbps, simulate})`;
    Rust besitzt den fd ab dem Aufruf und prüft die Datei vor dem Brand noch einmal.
  - `BurnService`: Foreground-Service (Typ connectedDevice), Fortschritts-Benachrichtigung,
    Wakelock (max. 3 h), protokolliert Bildschirm an/aus; am Ende eine Ergebnis-Benachrichtigung.
    Verweigert Android den Vordergrund, läuft der Brand trotzdem weiter (Log-Zeile, Bildschirm an lassen).
  - UI: neuer Tab **„Brennen“**: Image-Datei wählen (Datei, Größe, Dateisystem, Volume), Rohling
    prüfen, Tempo, Schalter **Simulation** (Vorgabe an, wo möglich), roter Knopf „Brennen …“ nur mit
    Bestätigungsdialog. Fortschritt und Bilanz in derselben Karte wie beim Probebrand.
  - Host-Test: eine echte Datei (1000,5 Sektoren) durch den Brenner in den Simulator, Byte-Vergleich
    samt genullter Auffüllung.
- **Nachbesserungen aus `logs/device-20260923b`:**
  - **Scheinspur nach Simulation:** Das GP57ES40 meldete die unberührte CD-R später als CD-ROM
    mit 25602 Sektoren (= simulierte 25600 + 2 Auslaufblöcke), bis es einmal stromlos war. Die
    Dateiliste mahlte darauf ~60 s durch L-EC-Fehler (3/11/05). Jetzt: `source::budget::ErrorBudget`
    lässt das UDF-Öffnen nach 2 Medienfehlern aufgeben, solange noch *kein* Sektor lesbar war (eine
    zerkratzte Disc, die überhaupt etwas liefert, bekommt weiter die volle Behandlung); die App merkt
    sich die letzte Simulation (`SimulationMemory`) und nennt sie in der Fehlermeldung; die
    Brennbilanz einer Simulation weist auf die Scheinspur hin.
  - „Rohling prüfen“ direkt nach dem Einlegen meldete „kein Medium“: `inspect_medium` wartet jetzt
    bis 30 s, solange das Laufwerk ohne Profil antwortet und „wird bereit“ meldet.
  - Brennbilanz: Anlaufzeit und Rate *nach* dem Anlauf getrennt (bei 6,7 MiB stand da „mittel
    543 kB/s“ für konstante 1,5 MiB/s).
  - Stromurteil: Wird das Telefon beim Trennen geladen, hängt der Hub am Netzteil – dann kein
    „Verdacht auf Strommangel“ mehr (das war ein Fehlalarm beim Abziehen von Hand).
- 7.6 **✅ gebaut 2026-09-23, am Gerät noch ungetestet.** Die Close-Kette stand schon seit 7.3 (je
  Profil im Rezept). Neu ist das Prüfen:
  - `burn::verify::verify` liest nach einem **echten** Brand die Disc ab der Start-LBA zurück und
    vergleicht Sektor für Sektor mit dem Image (nur die Image-Sektoren – Auffüllung und die
    TAO-Auslaufblöcke nicht). Ein Stück, das nicht am Stück lesbar ist, wird einzeln gelesen;
    unlesbare und abweichende Sektoren landen als Bereiche im `VerifyReport`, die ersten zehn
    Abweichungen mit erstem abweichendem Byte im Log. Trennung/Abbruch beenden die Prüfung mit
    Begründung, nie mit Absturz.
  - Davor: `Drive::forget_medium` (die gemerkte Kapazität gehört zum Rohling),
    `Drive::wait_ready` (bis 60 s), Lesetempo gedeckelt wie überall (≈4x DVD).
  - Schalter „Danach prüfen“ (Vorgabe an), Fortschritt „Prüfen“ in Karte und Benachrichtigung,
    Ergebnis grün/rot in der Bilanz. Nach einem echten Brand liest die App gleich die Dateiliste.
  - Host-Tests: Prüfen gegen Speicher-Disc (identisch, verschoben, abweichend, unlesbar, getrennt,
    abgebrochen) und Brennen in den Simulator + Zurücklesen mit einem gekippten Bit.

**Testkarte Phase 7**

| # | Aktion | Erwartet | Log-Zeilen |
|---|---|---|---|
| 1 | DVD-RW-Rohling einlegen, Laufwerk-Screen | Rohlingskarte: Profil, „leer“, Kapazität, Geschwindigkeiten, BUFE ja/nein | `Rohling: DVD-RW (sequentiell), leer, 2295104 Sektoren`, `Schreibgeschwindigkeiten: 1x 2x 4x`, `Buffer Underrun Protection: unterstützt` |
| 2 | Fertige DVD einlegen (keinen Rohling) | „Kein beschreibbares Medium“, Brennen-Knopf grau | `Rohling: DVD-ROM → nicht beschreibbar` |
| 3a | **CD-R** einlegen, „Rohling prüfen“, „Probebrand“ 50 MiB, langsamstes Tempo (7.4) ✅ 2026-09-23 | Läuft durch, Karte: „Probebrand durchgelaufen – der Rohling ist weiterhin leer.“ Danach „Rohling prüfen“: weiterhin leer | `Schreibtempo gesetzt: 10.0x (1764 kB/s)`, `Seite 05 nachher: …`, `Test-Write aktiv`, jede Sekunde `LBA …/25600`, `CLOSE TRACK … ok`, `BRENNBILANZ: erfolgreich` |
| 3 | Tab „Brennen“, ISO wählen, **Simulation** starten (7.5) | Läuft komplett durch, Rohling danach noch leer | `Brennquelle „…“ geprüft: ISO 9660 …`, `Brennplan: … SIMULATION`, `Test-Write aktiv`, jede Sekunde `LBA …`, am Ende `BRENNBILANZ` |
| 3b | Beliebige Nicht-ISO-Datei wählen (7.5) | „Kein Disc-Image erkannt“, Simulationsschalter gesperrt an, kein roter Knopf | `Brennquelle „…“ geprüft: kein ISO 9660 und kein UDF erkannt` |
| 4 | Simulation mit **1x** statt 2x | Rate ≈ 1,35 MiB/s, Puffer bleibt voll | `Schreibtempo gesetzt: 1x (1385 kB/s)` |
| 5 | Echter Brand (7.6), z. B. kleine ISO auf CD-R, „Danach prüfen“ an | Bilanz grün „Disc geprüft: alle … Sektoren … identisch“, danach Dateiliste der gebrannten Disc | `CLOSE TRACK (Func 1) … ok nach … s`, `CLOSE SESSION (Func 2) … ok nach … s`, `Verifikation: 2295104 Sektoren, 0 Abweichungen` |
| 6 | Während des Brennens **Kabel abziehen** | Sofortiger Abbruch mit Klartext, kein Nachzügler | `Riegel zu` genau einmal, `Brand abgebrochen bei LBA …`, `Stromverlauf vor dem Trennen` |
| 7 | Brennen **ohne Hub-Netzteil** versuchen (Laufwerk direkt am Handy) | Warnkasten „scheint aus dem Handyakku versorgt zu werden“, Brennen bleibt möglich | `Stromprüfung: Entladung … während Medienprüfung → externe Versorgung nicht nachgewiesen` |
| 7b | Brennen **mit Hub-Netzteil** (der Normalfall) | Kein Warnkasten | `Stromprüfung: Quelle USB, CURRENT_NOW ≥ 0 → externe Versorgung bestätigt` |
| 8 | Brennen, **Bildschirm aus**, bis fertig | Läuft durch | `Bildschirm aus: Brand läuft, Wakelock true`, danach `Brennbilanz` |

### Phase 8 – Ordner brennen (eigener UDF-Schreiber)
- 8.1 `udf::writer` auf Produktionsqualität (große Dateien, echte Verzeichnisse, Timestamps).
- 8.2 `image::UdfImage`: Layout-Plan + Sektorgenerator, Vorauslese-Thread.
- 8.3 Ordnerauswahl über SAF, Größenprüfung gegen die Rohlingskapazität, Vorschau der Struktur.
- 8.4 VIDEO_TS-Sonderweg: Erkennen, korrekte Reihenfolge (VIDEO_TS.IFO zuerst), UDF 1.02 erzwingen.
- 8.5 Optional ISO9660-Brücke.

**Stand 2026-09-23: 8.1–8.5 umgesetzt.**

**8.5 – ISO-9660-Brücke** (`iso9660::bridge`, am Gerät noch nicht getestet):
- Jeder Ordner-Brand bekommt neben UDF einen ISO-9660- und einen Joliet-Baum auf dieselben Dateidaten.
  - PVD bei 16, Joliet-SVD bei 17, Terminator bei 18.
  - UDF-VRS bei 19–21.
  - Pfadtabellen und Verzeichnisse liegen in der UDF-Partition vor den Dateidaten.
- Namen im ISO-Baum: Level 2, große Buchstaben, bei Kollision `~1`.
  - Joliet und UDF behalten die Originalnamen.
  - Bei VIDEO_TS ändert sich kein Name.
- Dateien ab 4 GiB bekommen Multi-Extent-Einträge.
- PC-Gegenprobe:
  - `udfinfo`: `VRS start=16, blocks=6`, closed.
  - `7z x -tiso` und `7z x -tudf` liefern beide den Ausgangsordner byte-gleich.
  - `file` meldet „ISO 9660 CD-ROM filesystem“, `blkid` meldet UDF.

**Am Gerät getestet** (15:27, `logs/device-20260923d`), Testkarte Zeile 1 (Ordner mit gemischten Dateien):
- Brand: DCIM (4 Dateien, 6,7 MiB, 3680 Sektoren) echt auf CD-R, Tempo nach Wahl des Laufwerks.
  - Anlauf 18,9 s, danach 1623 kB/s.
  - Prüfen: 0 Abweichungen in 5,3 s.
- Danach im Tab „Dateien“: Export per „Speichern unter“ und „Öffnen“ vollständig.
- Am PC:
  - `udfinfo`: UDF 1.02, closed, readonly, 4 Dateien.
  - `7z x` plus `diff -r` gegen die Originale vom Handy: gleich.
  - Das exportierte `valid (1).pdf` hat dieselbe md5 wie das Original.

- **8.1 – `udf::build`** (neu; `udf::writer` bleibt der Testbild-Schreiber).
  - `plan(volume, entries, now)` baut das Layout. Nur die Metadaten liegen im Speicher, ein Sektor pro File Entry.
  - VRS; Haupt- und Reserve-VDS mit PVD, IUVD, PD, LVD, USD und TD.
  - LVID „closed“ mit Datei- und Ordnerzahl.
  - AVDP bei 256 und im letzten Sektor. Die Gesamtgröße ist auf 16 Sektoren gerundet.
  - Namen in CS0: Latin-1 oder UTF-16. Zeitstempel in UTC. Dateien über 1 GiB bekommen mehrere short_ads.
  - PC-Gegenprobe `cargo run --example make_folder_image -- ORDNER out.udf NAME`:
    - `udfinfo` meldet `udfrev=1.02`, `integrity=closed`, `accesstype=readonly`.
    - `7z x` und `diff -r` gegen den Ausgangsordner: gleich.
- **8.2 – `image::folder::FolderImage`**.
  - Die Metadaten kommen aus dem Layout, die Dateidaten aus den Quelldateien.
  - Die Dateien öffnet der `FileOpener`, auf Android per JNI-Rückruf `FolderSource.openFd(index)` vom Vorauslese-Thread des Brenners aus.
  - Ist eine Datei kürzer geworden oder fehlt sie, stoppt der Brand mit ihrem Namen.
  - Es gibt keinen eigenen Thread: Der Brenner liest schon voraus.
- **8.3 – Kotlin `burn/FolderSource`**.
  - `OpenDocumentTree`, Scan über `DocumentsContract`, Layout-Vorschau über `nativeFolderPlan` im Tab „Brennen“ → „Ordner“.
  - Der Disc-Name ist änderbar.
  - Größen- und Rohlingsprüfung wie bei einer ISO (`burn::plan::folder_probe` → `plan::image`), also vor dem ersten WRITE.
- **8.4 – VIDEO_TS**.
  - Wird im Wurzelordner erkannt. Wählt man VIDEO_TS selbst, landet es als `VIDEO_TS/` auf der Disc.
  - Namen in Großbuchstaben; ein fehlendes `AUDIO_TS` wird ergänzt.
  - Reihenfolge: VIDEO_TS.IFO/VOB/BUP, dann je Titelsatz IFO, Menü-VOB, Titel-VOBs, BUP. Zusammenhängend, ohne Lücken.
  - Warnung bei fehlendem VIDEO_TS.IFO, bei fremden Dateien und bei Größen, die kein Vielfaches von 2048 sind.

**Testkarte Phase 8**

| # | Aktion | Erwartet | Log-Zeilen |
|---|---|---|---|
| 1 | Ordner mit gemischten Dateien brennen | Disc liest sich in der App **und** am PC | `Layout: 412 Dateien, 3812 MiB, 1953024 Sektoren` |
| 2 | Datei > 2 GiB im Ordner | Wird korrekt geschrieben (mehrere ADs) | `große Datei: 3 Allocation Descriptors` |
| 3 | `VIDEO_TS`-Ordner brennen | Standalone-Player und die eigene Wiedergabe spielen die Disc | `VIDEO_TS erkannt: UDF 1.02, 14 Dateien`, danach Phase-5-Analyse mit Titeln |
| 4 | Ordner größer als der Rohling | Abbruch **vor** dem ersten WRITE | `Passt nicht: 5120 MiB benötigt, 4482 MiB frei` |
| 5 | Gebrannte Disc am PC prüfen | `udfinfo`/`7z l` ohne Beanstandung | (PC-seitig) |

### Phase 9 – VIDEO_TS aus DVD-konformem Material (optional)
Nur wenn Phase 8 steht und du es willst. Kein Transcoding (§4.6): Eingang sind MPEG-2-Programm-
streams, die schon DVD-konform sind. `dvdauthor` als Referenz, `dvdread::ifo_writer` als Keim,
Phase 5 als eingebauter Prüfer.

### Phase 10 – Disc → ISO, nur unverschlüsselt (bewusst offen)
Nicht eingeplant, siehe §1. Falls doch: harter Abbruch bei CPST ≠ 0, eigener Screen, eigener
Log-Marker, und **kein** direkter Weg zum Brenner (erst Datei, dann bewusst brennen).

---

## 11. Was ich von dir brauche

1. **Rohlinge:** DVD-RW/+RW für die Testphase (Punkt 9). Womit soll ich rechnen – hast du −R, +R,
   RW da?
2. **Reihenfolge:** Phase 7 (ISO brennen) zuerst ist für mich gesetzt. Soll Phase 8
   (Ordner/VIDEO_TS) direkt hinterher, oder ist Phase 6 erst noch am Gerät zu bestätigen?
   (Phase 5 und 6 sind gebaut, aber **noch nicht am Gerät getestet** – das ist die ehrlichere
   nächste Aufgabe.)
3. **Phase 10 (Disc → ISO für unverschlüsselte Discs):** will ich nicht ungefragt bauen. Deine
   Entscheidung, jederzeit nachrüstbar.
