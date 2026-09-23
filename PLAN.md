# Silberling – Umsetzungsplan

Stand: 2026-09-21. Fokus: **zuerst Eject, dann vollständige DVD-Wiedergabe inkl. echter Disc-Menüs (libdvdnav)**. Kopieren und Brennen kommen danach.

## Leitplanken

- **Rust statt C** für alle eigene native Logik (USB-Transport, SCSI/MMC, UDF, CSS, Sektor-Cache, Logging). C nur für integrierte Bestandsprojekte (libdvdread direkt; libdvdnav/libdvdcss laufen innerhalb von libVLC).
- **Logging zuerst und exzessiv.** Es wird vor jeder Funktion gebaut, nicht nachgerüstet.
- **Du testest am Gerät.** Das Laufwerk belegt den USB-Port, per Kabel-adb gibt es also keine Verbindung. Jeder Schritt muss sich allein über die Logs der App auswerten lassen (siehe Test-Workflow).
- **`referenz/` bleibt nur zum Lesen.** C-Quellen, die wir bauen, werden mit festem Stand nach `rust/third_party/` kopiert (inkl. LICENSE, Commit-Hash notiert).
- Jede Phase endet mit einem Build, den ich prüfe (`cargo test`, Gradle-Build/Lint), und einer **Testkarte** für dich: Aktion → erwartetes Verhalten → Log-Zeilen, die vorkommen müssen.

## Architekturentscheidungen

### 1. USB-Transport in Rust über usbdevfs, Kotlin nur für Erkennung und Berechtigung
Kotlin erkennt das Gerät, holt die Berechtigung, ruft `claimInterface()` auf und reicht `UsbDeviceConnection.getFileDescriptor()` an Rust weiter. Rust spricht das Laufwerk dann direkt über usbdevfs-ioctls an (`USBDEVFS_BULK`, `USBDEVFS_CLEAR_HALT`, `USBDEVFS_RESET`). libusb macht es auf Android genauso.
**Warum:** Im Lesepfad gibt es damit keinen einzigen JNI-Aufruf mehr. Genau dort lag vermutlich der Absturz in Connectias (`bridge_read` bricht ab, wenn der aufrufende Thread nicht an der JVM hängt, und libdvdread parst dann einen kaputten Puffer).
**Plan B**, falls die ioctls auf einem Gerät nicht gehen: `bulkTransfer()` in Kotlin, CBW/CSW baut weiter Rust. Phase 1 (Eject) prüft das als Erstes.

### 2. Wiedergabe: VLC betreibt libdvdnav, Rust liefert die Disc als seekbares virtuelles ISO
Rust stellt die (entschlüsselte) Disc Sektor für Sektor bereit. Kotlin öffnet dazu über `StorageManager.openProxyFileDescriptor()` (ab API 26 = unser minSdk) einen seekbaren File-Descriptor, der von diesen Callbacks gespeist wird. Der geht an `Media(libVlc, fd)` mit der Option `:demux=dvd`. Damit übernimmt VLCs eigenes dvdnav-Modul (`DemuxOpen`, Stream-Modus, siehe `referenz/dvdnav-client-references/vlc/dvdnav.c`: Shortcut `"dvd"`, Zeile 109).
Aus erprobtem Code kommen damit: `dvdnav_menu_call`, die Auswertung von HIGHLIGHT, SPU_CLUT_CHANGE und NAV_PACKET, exakt gezeichnete Button-Hervorhebung (SPU mit Farbwechsel, nicht nur ein Rechteck), Standbilder, `HOP_CHANNEL`/PCR-Reset, Kamerawinkel und Spurwechsel.
- **Touch** → `IVLCVout.sendMouseEvent(action, button, x, y)` → `dvdnav_mouse_select` / `dvdnav_mouse_activate` (in libvlcjni bestätigt, `AWindow.java:401`).
- **Steuerkreuz/Fernbedienung** → `MediaPlayer.navigate(Navigate.Up/Down/Left/Right/Activate)`.
- **Menü-Taste** → `setTitle(0)` → `dvdnav_menu_call(DVD_MENU_Root)` (`dvdnav.c`, `DEMUX_SET_TITLE`).

**Warum nicht der Weg von Connectias:** Eine Pipe lässt sich nicht seeken. Jede Navigation hieß „Pipe und VLC-Media neu starten“, mit mehreren Sekunden Pufferlatenz, und ein PCR-Reset lässt sich durch eine Pipe gar nicht übertragen (so steht es im Kommentar von `DvdBlockPump.kt` selbst). Mit Menüs, bei denen jeder Knopfdruck ein Sprung ist, geht das strukturell nicht.
**Warum kein eigener Decoder (MediaCodec):** Ein MPEG-2-Decoder ist nicht auf jedem Gerät garantiert, AC-3 fehlt meistens ganz. Wir bräuchten also ffmpeg, und das wäre mehr C statt weniger.
**Offene Punkte, die Phase 3.1 als Erstes prüft:**
- (a) Liest libVLC den Proxy-FD seekbar?
- (b) Greift `:demux=dvd`?
- (c) Lässt VLCs mitgeliefertes libdvdcss bereits entschlüsselte Sektoren in Ruhe, wenn die Scrambling-Bits gelöscht sind?
- (d) Reicht der Durchsatz über appfuse?

**Fallback**, falls (a) oder (b) scheitern: ein Loopback-HTTP-Server mit Range-Requests, der dasselbe virtuelle ISO ausliefert.

### 3. CSS in Rust statt gepatchtem libdvdcss
Connectias hat ein **gepatchtes libdvdcss nur als Binärdatei** eingebunden (`.a` + Header, kein Build-Rezept, Funktion `dvdcss_set_stream_titlekey_cb`). Das lässt sich nicht reproduzieren.
Neu: Die Bus-Authentisierung, den Disc-Key, die Title-Keys (per REPORT KEY vom Laufwerk) und die Entschlüsselung macht Rust, direkt beim Ausliefern der Sektoren. Grundlage ist ein Port von `Connectias-dvd/css/`; `referenz/libdvdcss/src/css.c` und `ioctl.c` dienen als Spezifikation und Gegenprobe. Welcher Title-Key für welchen Sektorbereich gilt, ergibt sich aus den VOB-Extents im UDF.

### 4. libdvdread als C, eingebunden in Rust
Gebaut aus gepinnten Quellen mit dem Crate `cc`, **ohne** libdvdcss. Geprüft in `libdvdread/src/dvd_input.c`: Ohne libdvdcss fällt es auf `file_open` mit `stream_cb` zurück und liest dann einfach unsere schon entschlüsselten Sektoren. Die Stream-Callbacks sind reines Rust. Wofür wir es brauchen: Disc-Analyse (Titel, Kapitel, Laufzeiten, Sprachen), einen vollständigen IFO-Dump ins Log und später das Kopieren. Ein eigenes libdvdnav brauchen wir nicht, das läuft in VLC.

### Struktur
```
rust/                         Cargo-Workspace
  silberling-core/            cdylib (JNI-Einstieg über das Crate `jni`)
    src/log/                  Log-Sink, Rotation, Panic-Hook, stderr-Mitschnitt
    src/usb/                  usbdevfs-ioctls, Bulk-Only Transport (CBW/CSW, Recovery)
    src/scsi/                 CDB-Builder, Sense-Decoder (Key/ASC/ASCQ als Klartext)
    src/drive/                High-Level: Inquiry, Profil, Tray-Status, Eject/Laden, Lesen
    src/source/               Trait SectorSource: UsbDrive, IsoFile; Cache/Vorauslesen; Entschlüsselung
    src/udf/                  UDF-Parser (Port aus Connectias)
    src/css/                  CSS (vorgezogen in Phase 3)
    src/playback/             DiscStream für den Proxy-FD (Vorlesen, Entschlüsselung)
    src/dvdread/              FFI zu libdvdread (Phase 5)
  third_party/libdvdread/     gepinnte C-Quellen (Phase 5)
app/src/main/java/de/ble1st/silberling/
  log/  usb/  drive/  player/  ui/(drive, player, logs)  NativeBridge.kt
```
Gradle ruft vor dem Merge der JNI-Libs `cargo ndk -t arm64-v8a -t x86_64 … build` auf. x86_64 ist für den Emulator gedacht, zum Testen des ISO-Pfads. `ndkVersion` wird fest gepinnt, libVLC `org.videolan.android:libvlc-all:4.0.0-eap29` (seit 2026-09-21, siehe Phase 3; vorher 3.7.6).

## Logging-Konzept (Phase 0, das Fundament)

- **Ein einziger Schreiber in Rust**, Einträge im Format: Wanduhrzeit (ms), monotone Zeit, Thread-Name/-ID, Level (TRACE…ERROR), Modul, Nachricht. Maschinenlesbar, damit ich die Logs per grep auswerten kann. Kotlin loggt über JNI in denselben Sink. Scheitert das Laden der nativen Lib, fällt Kotlin auf eine eigene Datei zurück.
- **Jede Zeile wird sofort geschrieben** (flush pro Zeile, fsync ab WARN und periodisch), damit bei einem nativen Absturz nichts verloren geht.
- **Sitzungsdateien** unter `files/logs/session-<Zeitstempel>.log`, die letzten N Sitzungen bleiben erhalten, mit Größenlimit und Rotation.
- **Sitzungskopf:** App-Version und Build-Zeit, Gerät, Android-Version, ABI, USB-Host-Feature, libVLC-Version.
- **Abstürze:** Rust-Panic-Hook, Java-`UncaughtExceptionHandler`. Beim nächsten Start werden `ApplicationExitInfo` der vorigen Sitzung ausgelesen (Grund, Beschreibung, nativer Tombstone ab API 31) und ins neue Log geschrieben.
- **Fremde Logs:** Die App liest die logcat-Ausgabe des eigenen Prozesses mit (`logcat --pid`, separate Datei). Das erfasst libVLC, gestartet mit `-vvv`. libdvdread liefert über seinen Logger-Callback ins Log, stderr/stdout gehen per Pipe in den Log-Thread.
- **USB/SCSI:** Kompletter Deskriptor-Dump. Für **jedes** Kommando: CBW als Hex, Richtung und Länge der Datenphase, CSW (Status, Residue), Sense-Daten dekodiert, Dauer in µs. Sektordaten nur auszugsweise auf TRACE. Dazu jede Sekunde eine Statistik zu Durchsatz, Cache-Trefferquote und Wiederholungen.
- **In der App:** Log-Viewer (Filter nach Level und Modul, Suche, Live-Modus), Log-Level zur Laufzeit umschaltbar (Debug-Build: TRACE), Button **„Marker setzen“** (schreibt `USER MARK: <Text>` ins Log, damit du Testschritte markieren kannst) und **„Logs teilen“** (ZIP mit Sitzungen + logcat-Mitschnitt über FileProvider).

## Test-Workflow (Laufwerk und Kabel-adb gehen nicht gleichzeitig)

1. **Empfehlung: Drahtloses Debugging** (Android 11+, Entwickleroptionen → „Wireless debugging“, `adb pair` / `adb connect`). Damit gehen Live-logcat und die Installation per WLAN, während das Laufwerk am OTG-Port hängt. Der Plan setzt es aber nicht voraus.
2. **Log-Export:** „Logs teilen“ → ZIP nach `Silberling/logs/` legen (steht in .gitignore) → ich werte aus.
3. **ISO-Quelle:** Alles oberhalb der USB-Schicht (Dateisystem, Wiedergabe, Menüs) läuft auch mit einer ISO-Datei. Das lässt sich mit Kabel-adb oder im Emulator testen, bevor das Laufwerk ins Spiel kommt.
4. **Testmedien:** Eine selbst erstellte, **unverschlüsselte Menü-Test-DVD**, am PC gebaut mit dvdauthor + ffmpeg + xorriso (die Werkzeuge liegen in `referenz/`). Sie ist reproduzierbar, bekommt ein Hauptmenü, ein Kapitelmenü, zwei Tonspuren, Untertitel und ein Standbild. Ich schreibe dafür ein Skript. Einmal als ISO nutzen, einmal gebrannt. Dazu eine eigene gekaufte DVD für Phase 4. **Stand 2026-09-21: entfällt, Basis ist die gekaufte CSS-DVD (siehe Phase 3).**

## Phasen

### Phase 0 – Fundament (ohne Laufwerk) — ✅ umgesetzt 2026-09-21, Rauchtest auf SM-A156B (Android 16) ok; Absturz-Tests stehen noch aus
- 0.1 Rust-Workspace, cargo-ndk-Anbindung an Gradle, `NativeBridge.init(logDir)`, Versionsabfrage.
- 0.2 Logging vollständig, wie oben beschrieben.
- 0.3 UI-Gerüst: Navigation zwischen Laufwerk, Player und Logs; Log-Viewer, Marker, Teilen, Level-Umschalter; Debug-Menü mit Test-Absturz (Kotlin, Rust-Panic, nativer Signal-Absturz).
- **Test:** App starten, Marker setzen, Logs teilen. Jeden Test-Absturz einmal auslösen, danach müssen Grund und Stack im Log der nächsten Sitzung stehen.

### Phase 1 – Laufwerk erkennen & Eject (erster Test mit Laufwerk) — ✅ umgesetzt 2026-09-21 (Rust `usb/` `scsi/` `drive/`, Kotlin `usb/DriveManager`), am Gerät getestet 2026-09-21 (Eject ok, Slimline kann nicht einziehen)
- 1.1 `device_filter.xml` (Klasse 8 = Mass Storage), Attach-Intent, Berechtigung, Deskriptor-Dump, Interface wählen (Bulk-Only, Subclass 06/02/05), `claimInterface`, FD an Rust.
- 1.2 Rust: usbdevfs + Bulk-Only Transport. Tags, Residue, Phase-Error, Recovery nach Spezifikation (Clear Halt → Mass Storage Reset → Reset Recovery), Timeouts je Kommando.
  - Referenzen: `Connectias-dvd/usb/`, `libaums` (BOT und Recovery), `libisoburn` (libburn: Timeouts, Retry-Strategien).
- 1.3 SCSI/MMC-Grundlagen:
  - INQUIRY
  - TEST UNIT READY (UNIT ATTENTION richtig abarbeiten)
  - REQUEST SENSE (Klartext)
  - GET CONFIGURATION (aktuelles Profil: DVD-ROM/±R/±RW, Features)
  - GET EVENT STATUS NOTIFICATION (Tray offen/zu, Medium vorhanden)
  - MECHANISM STATUS
  - CDBs aus `Connectias-dvd/usb/ScsiCommands.kt`, Semantik aus `libisoburn` (libburn `mmc.c`).
- 1.4 Eject/Laden:
  - Auswerfen: PREVENT ALLOW MEDIUM REMOVAL (allow) → START STOP UNIT (LoEj=1, Start=0).
  - Laden: START STOP UNIT (LoEj=1, Start=1). Slimline-Laufwerke ohne Einzugsmotor liefern hier einen Fehler, der sauber behandelt und erklärt wird.
  - Der Tray-Status wird laufend abgefragt und live angezeigt.
- 1.5 Laufwerk-Screen: Hersteller/Modell/Firmware, Profil, Tray und Medium, Knöpfe Auswerfen/Laden, „Diagnose-Dump“.
- **Test:** Laufwerk anstecken → Berechtigung → Infos → Auswerfen → Laden, jeweils mit und ohne Disc. Außerdem Abstecken im laufenden Betrieb und wieder Anstecken. Auf die Stromversorgung achten, bei Bedarf Y-Kabel oder Hub mit Netzteil.

### Phase 2 – Disc lesen — ✅ umgesetzt 2026-09-21 (Rust `drive/read.rs` `source/` `udf/` `dvd/`, Kotlin `IsoManager` + Dateiliste/Lesetest im Laufwerk-Screen), am Gerät getestet 2026-09-21 (Dateiliste ok, ≈2,2 MiB/s, CSS-Sektoren werden mit 5/6F/03 verweigert). SET STREAMING / SET CD SPEED umgesetzt 2026-09-22 (`drive/speed.rs`: 4x beim Öffnen des Wiedergabe-Streams, Maximum danach), am Gerät noch nicht getestet. Test-ISO: `cargo run --example make_test_image -- out.iso`.
- 2.1 READ CAPACITY, READ(10)/(12). Vorauslesen mit 32–64 Sektoren pro Transfer, Wiederholungen mit Backoff, optional SET CD SPEED / SET STREAMING (leiser, stabiler). Durchsatz-Statistik ins Log.
- 2.2 `SectorSource`: `UsbDriveSource` und `IsoFileSource` (Datei-FD über SAF). Alle Schichten darüber wissen nicht, woher die Sektoren kommen.
- 2.3 UDF-Parser in Rust (Port von `Connectias-dvd/udf/`, Host-Tests gegen das Test-ISO) und Auflistung von VIDEO_TS mit Extents.
- **Test:** Disc einlegen → Dateiliste von VIDEO_TS erscheint. Test-ISO wählen → gleiche Liste (geht mit Kabel-adb).

### Phase 3 – Wiedergabe mit vollständiger Menü-Navigation — ✅ umgesetzt und am Gerät getestet 2026-09-21 (Menüs, Film, Vollbild, Sprünge, Seek, PiP, Fortsetzen)
**Geändert gegenüber dem ursprünglichen Plan:** Die Testdisc ist eine CSS-verschlüsselte gekaufte DVD, deshalb ist CSS (bisher Phase 4) vorgezogen und die Basis von Phase 3. Eine unverschlüsselte Menü-Test-DVD wird nicht gebaut.
Umgesetzt:
- Rust: `css/` (Bus-Authentisierung, Disc-Key, Title-Keys, Descramble, geprüft gegen Vektoren aus dem Original-`css.c`) und `source/css.rs`.
- Rust: `playback/` (`DiscStream` mit Vorlese-Thread, 32-Sektor-Blöcke, CSS-Entschlüsselung beim Lesen) und `jni_stream.rs`.
- Kotlin: `player/DiscProxyFd` (Proxy-FD) und `player/PlaybackManager` (anfangs libVLC 3.7.6, jetzt 4.0.0-eap29, `:demux=dvd`, Events, Touch, Steuerkreuz, Menü, Spuren).
- Lesetest mit CSS-Anzeige.
- Touch: Surface-Pixel gehen unverändert an `sendMouseEvent`, VLC rechnet selbst in Videokoordinaten um. Der Button-Wert wird nicht umgesetzt: 0 = links. Nur „links loslassen“ löst `dvdnav_mouse_activate` aus.
- Gerätetest 1 (2026-09-21):
  - Funktioniert: Menü, Steuerkreuz, Titel/Spuren, flüssiger Film (Vorrat voll, keine Aussetzer).
  - Taps gingen als Button 1 (Mitte) raus und haben nichts ausgelöst → jetzt 0.
  - Start bis zum Menü ≈21 s wegen `initAllCSSKeys` → jetzt `DVDREAD_NOKEYS=1`.
- Gerätetest 2 (2026-09-21):
  - Menü nach 8,2 s, Taps lösen aus.
  - Das Menü hing aber ≈26 s nach einem Sprung Menü→Menü, der nur als `CELL_CHANGE` ohne `HOP_CHANNEL` kam.
  - Ursache: VLC 3.0.x dvdnav setzt bei einem Zellwechsel die Uhr (PCR) nicht zurück, der Zeitstempelsprung wird als 26 s Vorrat gewertet.
  - Lösung: **Wechsel auf libVLC 4.0.0-eap29**. Dort gibt es `ES_OUT_RESET_PCR` bei jedem `CELL_CHANGE` und Zeitstempel pro Zelle.
  - Die Spur-API ist jetzt String-basiert (`getTracks`, `selectTrack`).
- Gerätetest 3 (2026-09-21, VLC 4):
  - Menü→Menü-Sprünge sind flüssig (`ES_OUT_RESET_PCR` bei jedem `CELL_CHANGE`, Puffer stets 3 s).
  - Untertitel übers DVD-Menü (Deutsch) werden gesetzt.
  - USB-Reset: `USBDEVFS_RESET` ok, danach `EBUSY`, weil der Kernel usb-storage neu ans Interface bindet. → Reset übernimmt das Interface jetzt neu (`GETDRIVER` loggen, `DISCONNECT_CLAIM` bzw. `DISCONNECT` + `CLAIMINTERFACE`).
- Player für den Alltag (2026-09-21, am Gerät noch nicht getestet):
  - Die Wiedergabe läuft beim Tab-Wechsel und im Hintergrund weiter: `detachLayout` schaltet nur die Videospur ab.
  - Hintergrund: `PlaybackService` ist ein Vordergrund-Dienst (mediaPlayback) mit MediaSession, Benachrichtigung (Kapitel ±, Play/Pause, Stopp) und Partial-Wakelock.
  - Audiofokus und BECOMING_NOISY (Kopfhörer ab → Pause).
  - Bild im Bild über `onUserLeaveHint`.
  - Vollbild per Knopf oder Querformat, mit einblendbarer Steuerung (Auto-Ausblenden nach 4 s). In Menüs nur eine schmale Leiste, damit Taps an die Menüknöpfe gehen.
  - Suchleiste, −10 s/+30 s, Kapitelliste (`getChapters`).
  - Fortsetzen pro Disc (`PlayerPrefs`, Schlüssel Volume-ID|Größe).
  - Bevorzugte Sprachen (`:audio-/sub-/menu-language`).
  - Tasten (`MainActivity.onKeyDown` → `PlaybackManager.onKey`).
  - Nachgezogen 2026-09-22 (am Gerät noch nicht getestet):
    - CSS-Schlüssel-Cache pro Disc (`css/keycache.rs`).
    - PiP per `setAutoEnterEnabled` ab Android 12.
    - Direktstart eines Titels aus der Titelübersicht (`play(source, startTitle)`).
- Punkt (c): VLCs libdvdcss sieht im Stream-Modus keine Scrambling-Bits mehr (sie werden gelöscht) → knackt nichts, setzt Null-Key, lässt die Daten in Ruhe. Das kostet ≈2000 Blöcke Scan pro Titelstart; das Log (`DVDCSS_VERBOSE=2`) zeigt es.

Ursprüngliche Schritte:
- 3.1 **Probe mit ISO-Datei:** `SectorSource` → Proxy-FD → libVLC mit `:demux=dvd`. Erscheint das Disc-Menü? Punkte (a)–(d) aus Entscheidung 2 prüfen und loggen. **Hier wird entschieden:** Proxy-FD oder Loopback-HTTP.
- 3.2 Player-Screen: `VLCVideoLayout`, Touch-Koordinaten von der Anzeige in Videokoordinaten umrechnen (Letterbox, 4:3/16:9, 720×480/576). Bewegen → `sendMouseEvent` (Auswahl), Tippen → Aktivieren. Dazu ein einblendbares Steuerkreuz, Hardware- und Bluetooth-Fernbedienung → `navigate()`, Menü-Taste → `setTitle(0)`.
- 3.3 Titel/Kapitel, Audio- und Untertitelspuren, Seek, Pause (in einem Standbild heißt Pause „weiter“, wie in VLC), Rückkehr ins Menü.
- 3.4 Proxy-FD auf die USB-Quelle umstellen. Latenz pro Lese-Callback, Durchsatz und Pufferstände loggen, Vorlese-Strategie abstimmen.
- **Test:** Menü-Test-DVD erst als ISO (adb), dann im Laufwerk (Log-Export):
  - Hauptmenü erscheint.
  - Knöpfe per Touch und per Steuerkreuz hervorheben und auslösen.
  - Kapitelmenü → zurück, Spurwechsel, Seek.
  - Das Standbild bleibt stehen, bis ein Knopf gedrückt wird.

### Phase 4 – CSS (gekaufte DVDs) — ✅ in Phase 3 vorgezogen, am Gerät mit der verschlüsselten Testdisc getestet 2026-09-21 (4.3 bestätigt); 4.4 vervollständigt 2026-09-22
- 4.4 umgesetzt:
  - Regionsfehler: Gemeldet wird `CssError::RegionMismatch` (Disc- und Laufwerksregion, verbleibende Änderungen), wenn eines davon eintritt:
    - Sense 6F/04 oder 6F/05 beim Disc-Key.
    - ASF=0 bei nicht passender Region.
    - Alle Title-Keys werden verweigert.
  - `DriveRegionUnset`: RPC-II-Laufwerk ohne gesetzte Region.
  - `TitleKeysRefused`.
  - SimDrive-Tests für alle Fälle.
- Schlüssel-Cache (`css/keycache.rs`, `files/css-keys/`):
  - Schlüssel ist Disc-Key + FNV-Fingerabdruck des VOB-Layouts.
  - Bei einem Treffer entfallen die Title-Key-Anmeldungen (≈2,8 s bei 22 VOBs). Nur die Anmeldung für den Disc-Key bleibt, weil sie die Sektoren freischaltet (ASF).
  - Gespeichert wird nur ein vollständiger Satz.
- 4.1 Rust-Port: Bus-Authentisierung (AGID, Challenge, KEY1/KEY2), Disc-Key, Title-Keys per REPORT KEY, RPC-/Regionsstatus auslesen und loggen.
- 4.2 Entschlüsselnde `SectorSource`: Title-Key je VOB-Extent (aus UDF), Scrambling-Bits prüfen und nach dem Entschlüsseln löschen.
- 4.3 Prüfen, dass VLCs libdvdcss nicht dazwischenfunkt (Punkt (c)). Falls doch: gegensteuern.
- 4.4 Fehlerfälle mit klarer Meldung: falsche Region, AGID belegt (INVALIDATE AGID, erneuter Versuch), Laufwerk verweigert.
- **Test:** eigene gekaufte DVD mit Menü und Film. Im Log muss der Schlüsselaustausch Schritt für Schritt stehen.
- Hinweis: Nur für eigene Discs gedacht. Die rechtliche Einordnung (Umgehung nach §95a UrhG) liegt bei dir.

### Phase 5 – Disc-Analyse mit libdvdread — ✅ umgesetzt 2026-09-22, am Gerät getestet 2026-09-22 (`logs/device-20260922b/`, Analyse zweimal vollständig)
- libdvdread 7.1.1 (0f30df5) liegt in `rust/third_party/libdvdread`.
  - Build mit `cc` in `build.rs`, mit `-fvisibility=hidden`: kein Symbolkonflikt mit dem libdvdread in libVLC.
  - Ohne libdvdcss: `DVDREAD_NOKEYS`-Weg, weil unser Stream schon entschlüsselt liefert.
- Rust `dvdread/`:
  - `DVDOpenStream2` mit Rust-Callbacks über `CachedSource`; der Logger geht per `vsnprintf` ins Log.
  - `model.rs` baut `DiscInfo`: Titel, Laufzeiten aus den Zellen, Kapitel, Ton- und UT-Spuren, Menüs mit Knopfanzahl aus dem ersten NAV-Pack, Regionen, Haupttitel.
  - `ifo_print` schreibt den vollständigen IFO-Dump über die stdout-Umleitung ins Log.
  - Bindings mit `tools/gen_dvdread_ffi.sh` (bindgen + NDK-libclang), eingecheckt als `ffi.rs`.
  - Host-Test gegen eine synthetische Disc aus `ifo_writer.rs`.
- Kotlin:
  - Die Analyse läuft automatisch nach der Dateiliste (Laufwerk und ISO).
  - `TitleViews.kt` zeigt die Titelübersicht: Laufzeiten, Kapitel, Sprachen, Menüs, Stern für den Haupttitel, ▶ je Titel.
  - Im Player gibt es den Knopf „Haupttitel direkt“.
- 5.1 libdvdread gepinnt nach `rust/third_party`, eigenes `config.h`, Build mit `cc`, FFI und Stream-Callbacks in Rust, Logger-Callback → Log.
- 5.2 Beim Einlegen einen vollständigen IFO-Dump ins Log schreiben: VMG/VTS, PGCs, Zellen, Menüs, Anzahl der Buttons, Audio-/SPU-Attribute. Das ist die Grundlage, um Menüprobleme zu diagnostizieren.
- 5.3 Eigene Titelübersicht zusätzlich zum Disc-Menü (die Idee aus Connectias: Bonus-Titel direkt anwählbar), mit Laufzeiten.

### Phase 6 – Härtung — 🔧 umgesetzt 2026-09-22 (Host-Tests grün), am Gerät noch nicht getestet
Ausgangspunkt ist der Gerätetest vom 2026-09-22 (`logs/device-20260922b/`): mitten in der Disc-Analyse
verschwand das Laufwerk vom Bus (JMS583 und Laufwerk gleichzeitig getrennt, kein Handgriff am Kabel),
danach liefen noch reihenweise Kommandos ins Leere und 12 s später fragte der Status-Poll ein totes
Gerät ab. Genau diese fünf Punkte:

- 6.1 **Abstecken** – ein einziger Riegel statt vieler Fehlversuche.
  - Rust `Bot`: Riegel `gone`. Sobald ein Transfer `Disconnected` meldet, schlägt jedes weitere
    Kommando sofort fehl, ohne den fd noch einmal anzufassen; geloggt wird das einmal mit der
    Nummer des Kommandos, das den Riegel gesetzt hat, danach nur noch auf Trace.
  - Kotlin `DriveManager`: die Sitzung wird beim Abziehen sofort als tot markiert, damit schon
    eingereihte Aufträge auf dem seriellen Dispatcher gar nicht mehr loslaufen.
  - Wiedergabe: Fortsetzen-Punkt wird vor dem Abbau von VLC geschrieben, die Meldung nennt den
    Grund und den Sektor, an dem es aufhörte.
- 6.2 **Strommangel** – der wahrscheinlichste Grund fürs Abstecken ohne Handgriff.
  - `PowerWatch` tastet `PowerProbe` regelmäßig ab (Ruhe 15 s, während Laufwerksarbeit 2 s) und
    hält die letzten 90 Messwerte im Ring.
  - Beim unerwarteten Trennen wird der Ring ins Log geschrieben und eingeordnet: Trennung während
    Lesen/Schubladenbewegung + hoher Entladestrom ⇒ „Verdacht auf Strommangel“.
  - Zähler je Sitzung; ab dem zweiten Mal steht der Hinweis auf den aktiven USB-Hub dauerhaft im
    Laufwerk-Screen.
- 6.3 **Lesefehler bei zerkratzten Discs** – Leiter statt Abbruch.
  - `drive::read`: Sektorleiter – direkt, Wiederholung mit Backoff, dann einmal weit weg lesen
    (Kopf neu positionieren) und erneut versuchen. Erst danach gilt ein Sektor als verloren.
  - `BadSectors` sammelt verlorene Sektoren zu Bereichen, wandert in `ReadStats`/`StreamStats`
    und ins Log.
  - `DiscStream` füllt weiter mit Nullen, aber gezählt und benannt; der Player zeigt die Zahl an.
- 6.4 **Fortsetzen** – überlebt jetzt auch Abziehen und Prozesstod (Speichern bei `onStop`,
  beim Trennen und weiterhin periodisch).
- 6.5 **Hintergrund und Bildschirm aus** – Bildschirm-An/Aus wird geloggt, der Vordergrunddienst
  überwacht sich selbst (Wachhund meldet Dienst ohne Wiedergabe) und gibt den Wakelock sicher frei.
- 6.6 **Speicherverbrauch** – regelmäßige Speicherzeile (Java-Heap, Native-Heap, RSS, Blockcache),
  und `onTrimMemory` schrumpft den Blockcache des Streams über `nativeStreamTrim`. Weil Androids
  Trim-Stufen seit API 34 abgekündigt sind und ein modernes Android praktisch nur noch
  `UI_HIDDEN` schickt, fragt die Wiedergabe zusätzlich alle 30 s selbst nach (`underPressure`).

**Testkarte Phase 6** (Host-Tests laufen: `cargo test`, 83 grün; Gradle-Build und Lint ohne neue Funde)

| # | Aktion | Erwartet | Log-Zeilen |
|---|---|---|---|
| 1 | Während die Disc analysiert wird oder ein Film läuft: **Kabel abziehen** | App meldet sofort „Laufwerk wurde getrennt“, keine Hängepartie, kein Nachzügler-Poll 12 s später | `Riegel zu: alle weiteren Kommandos schlagen sofort fehl` (genau **einmal**), danach `übersprungen: Gerät seit #… weg` nur noch auf Trace; `Stromverlauf vor dem Trennen`; **kein** `READ … endgültig fehlgeschlagen` im Dutzend |
| 2 | Dasselbe, aber das Laufwerk fällt **von allein** weg (Strommangel, wie am 2026-09-22) | Roter Kasten „Stromversorgung“ oben im Laufwerk-Screen mit Hinweis auf den Hub | `Verdacht auf Strommangel (1. Mal)`, davor die 90 Messwerte mit `Last: Disc analysieren` bzw. `Last: Wiedergabe` |
| 3 | Kabel abziehen, **während nichts läuft** (Laufwerk im Leerlauf) | Kein Strom-Kasten – das war ersichtlich die Hand am Kabel | `Kein Stromverdacht: das Laufwerk hatte nichts zu tun` |
| 4 | **Zerkratzte/verschmutzte DVD** abspielen (notfalls eine mit Fingerabdrücken) | Film läuft weiter, stockt nur kurz; unter der Statuszeile steht „N Sektoren waren nicht lesbar“ | `Kopf neu positionieren und erneut versuchen`, dann entweder `im Anlauf 1 nach Neupositionierung doch noch gelesen` (gerettet) oder `endgültig verloren`; `verlorene Sektoren 12 Sektoren: 5000–5011` |
| 5 | Film starten, **Bildschirm ausschalten**, 5 min warten, wieder an | Ton läuft durch, Bild kommt zurück | `Bildschirm aus: Wiedergabe PLAYING, … Wakelock true`, danach `Bildschirm an`; dazwischen `Speicher (Wiedergabe läuft seit …)` mit gleichbleibendem RSS |
| 6 | Film starten, **App in den Hintergrund**, andere Apps öffnen bis Android Speicher braucht | Wiedergabe läuft weiter | `onTrimMemory(level=…)` bzw. `System meldet Speichernot`, dann `Blockcache verkleinert (…): Grenze 256 → … Blöcke` – und **keine** neuen Aussetzer in der Wiedergabezeile |
| 7 | Film schauen, **App verlassen**, Wiedergabe beenden, Disc neu einlegen | „Fortsetzen?“ mit der Stelle von vorhin | `Fortsetzen-Punkt (App im Hintergrund): Titel …` |
| 8 | Wiedergabe beenden, **Benachrichtigung prüfen** | Benachrichtigung und Wakelock verschwinden | `Wakelock freigegeben`; falls der Dienst doch hängen bleibt: `Wachhund: Dienst läuft, aber Wiedergabe ist IDLE` |

### Phase 7/8 – Brennen — siehe `KONZEPT-BRENNEN.md`
Phase 7 (ISO brennen, Prüfen) ist am Gerät getestet, erster echter Brand am 2026-09-23. Phase 8
(Ordner als UDF 1.02 brennen) ist umgesetzt am 2026-09-23 und am Gerät getestet: erster Ordner-Brand plus Prüfung bestanden, am PC byte-gleich. 8.5 (ISO-9660/Joliet-Brücke) ist umgesetzt am selben Tag, noch nicht am Gerät getestet.

### Datei-Explorer (Tab „Dateien“) — ✅ umgesetzt 2026-09-23, am Gerät getestet am selben Tag mit UDF-CD-R, Auflisten, Speichern und Öffnen (`logs/device-20260923d`). CSS-Sperre und ISO-9660/Joliet-CD am Gerät noch offen.
- Durchsucht Daten-CDs und -DVDs im Laufwerk oder eine geöffnete ISO-Datei.
- Rust:
  - `iso9660/`: ISO 9660 und Joliet; `iso9660::writer` für Testbilder.
  - `discfs/`: Sicht über UDF und ISO 9660. Mit NSR gewinnt UDF, sonst ISO 9660.
  - `jni_fs.rs`.
- Export einzelner Dateien:
  - „Speichern unter …“ über SAF, „Öffnen“ über eine Cache-Kopie und FileProvider.
  - Kratzer werden zu Nullen und im Bericht genannt.
- Gelesen wird **roh**, nie über die CSS-Entschlüsselung. Eine CSS-geschützte Datei (vom Laufwerk
  verweigert oder mit gesetzten Scrambling-Bits) bricht den Export mit Klartext ab.
- PC-Gegenprobe: `cargo run --example explore -- disc.iso [PFAD ziel]`.

### Später (nicht im aktuellen Fokus)
- **Brennen (Phasen 7–9):** ausführliches Konzept in **`KONZEPT-BRENNEN.md`** (2026-09-22). Kurz: WRITE(10), SYNCHRONIZE CACHE, CLOSE TRACK/SESSION in Rust, ein Rezept je Medienprofil, Image wird gestreamt statt zwischengespeichert (eigener `udf::writer` statt libisofs), Simulationsbrennen als Testweg. Referenz ist **libburn** – das fehlt in `referenz/` noch, `libisoburn/` enthält nur die Glue-Schicht ohne MMC-Opcodes. VIDEO_TS-Authoring nach dem Muster von `dvdauthor`, aber ohne Encoder (kein MPEG-2/AC-3 auf Android).
- **Kopieren:** bewusst **nicht** eingeplant, siehe `KONZEPT-BRENNEN.md` §1. In Deutschland deckt §53 UrhG (Privatkopie) keine Kopie, für die CSS umgangen werden muss (§95a). Ein Pfad Disc → ISO für *unverschlüsselte* Discs wäre Phase 10, mit hartem Abbruch bei gesetztem CSS-Flag – die Entscheidung liegt bei dir.
