# Hinweise zu Drittanbieter-Software

Dieses Projekt enthaelt Software und Bestandteile Dritter. Die folgenden
Einrichtungen sind Bestandteile der ausgelieferten Artefakte (App/APK,
Container-Image, Binary), sofern nicht anders gekennzeichnet.
Vollstaendige Lizenztexte sind ueber die jeweiligen Links abrufbar.

Die komplette App wird unter GPL-3.0-or-later verbreitet (siehe LICENSE).
Eingebettete Drittanbieter-Bestandteile:

- **libdvdread** (GPL-2.0-or-later, gepinnt unter `rust/third_party/libdvdread`,
  siehe dortiges `PINNED.md` und `COPYING`): wird als statische Bibliothek in
  `silberling-core` uebersetzt und ist Teil der App. Die App ist deshalb als
  Ganzes unter GPL-3.0-or-later auszuliefern – Apache-2.0 waere mit GPL-2.0
  unvereinbar.
- **libVLC** (LGPL-2.1): Hinweispflichten – libVLC als LGPL-2.1-Teil kennzeichnen,
  LGPL-Text beilegen, Quellcode-Verweis auf code.videolan.org (verwendete
  Version siehe Gradle-Katalog) sowie Aenderungen an der Bibliothek nennen
  (keine: unveraendert verwendet).

## In ausgelieferten Artefakten enthalten

| Bibliothek | Version | Lizenz | Urheber/Quelle |
|---|---|---|---|
| `androidx.activity:activity-compose` | 1.13.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.material3:material3` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.material:material-icons-extended` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.ui:ui` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.ui:ui-graphics` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.ui:ui-tooling` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose.ui:ui-tooling-preview` | – | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.compose:compose-bom` | 2026.09.00 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.core:core-ktx` | 1.19.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.lifecycle:lifecycle-runtime-compose` | 2.11.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.lifecycle:lifecycle-runtime-ktx` | 2.11.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.lifecycle:lifecycle-viewmodel-compose` | 2.11.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.navigation:navigation-compose` | 2.10.1 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.test.espresso:espresso-core` | 3.7.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `androidx.test.ext:junit` | 1.3.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://developer.android.com/jetpack/androidx |
| `bytes` | 1.12.1 | [MIT](https://opensource.org/license/mit/) | https://crates.io/crates/bytes |
| `cc` | 1.4.7 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/cc |
| `cesu8` | 1.1.0 | [Apache-2.0 oder MIT](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/cesu8 |
| `cfg-if` | 1.0.5 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/cfg-if |
| `com.google.android.material:material` | 1.14.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://github.com/material-components/material-components-android |
| `combine` | 4.6.8 | [MIT](https://opensource.org/license/mit/) | https://crates.io/crates/combine |
| `find-msvc-tools` | 0.1.13 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/find-msvc-tools |
| `itoa` | 1.0.18 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/itoa |
| `jni` | 0.21.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/jni |
| `jni-sys` | 0.3.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/jni-sys |
| `jni-sys` | 0.4.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/jni-sys |
| `jni-sys-macros` | 0.4.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/jni-sys-macros |
| `libc` | 0.2.189 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/libc |
| `libdvdread (rust/third_party/libdvdread, Pin siehe PINNED.md)` | 0f30df5 (gepinnt) | [GPL-2.0-or-later (in GPLv3 eingebettet)](https://www.gnu.org/licenses/old-licenses/gpl-2.0.html) | https://code.videolan.org/videolan/libdvdread |
| `log` | 0.4.34 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/log |
| `memchr` | 2.8.3 | [Unlicense oder MIT](https://opensource.org/license/mit/) | https://crates.io/crates/memchr |
| `org.jetbrains.kotlinx:kotlinx-coroutines-android` | 1.11.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://github.com/Kotlin/kotlinx |
| `org.videolan.android:libvlc-all` | 4.0.0-eap29 | [LGPL-2.1 (nur diese Bibliothek)](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt) | https://code.videolan.org/videolan/vlc-android |
| `proc-macro2` | 1.0.107 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/proc-macro2 |
| `quote` | 1.0.47 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/quote |
| `same-file` | 1.0.6 | [Unlicense oder MIT](https://opensource.org/license/mit/) | https://crates.io/crates/same-file |
| `serde` | 1.0.229 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/serde |
| `serde_core` | 1.0.229 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/serde_core |
| `serde_derive` | 1.0.229 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/serde_derive |
| `serde_json` | 1.0.151 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/serde_json |
| `shlex` | 2.0.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/shlex |
| `syn` | 2.0.119 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/syn |
| `syn` | 3.0.6 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/syn |
| `thiserror` | 1.0.69 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/thiserror |
| `thiserror-impl` | 1.0.69 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/thiserror-impl |
| `unicode-ident` | 1.0.26 | [(MIT oder Apache-2.0) AND Unicode-3.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/unicode-ident |
| `walkdir` | 2.5.0 | [Unlicense oder MIT](https://opensource.org/license/mit/) | https://crates.io/crates/walkdir |
| `winapi-util` | 0.1.11 | [Unlicense oder MIT](https://opensource.org/license/mit/) | https://crates.io/crates/winapi-util |
| `windows-link` | 0.2.1 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows-link |
| `windows-sys` | 0.45.0 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows-sys |
| `windows-sys` | 0.61.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows-sys |
| `windows-targets` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows-targets |
| `windows_aarch64_gnullvm` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_aarch64_gnullvm |
| `windows_aarch64_msvc` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_aarch64_msvc |
| `windows_i686_gnu` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_i686_gnu |
| `windows_i686_msvc` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_i686_msvc |
| `windows_x86_64_gnu` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_x86_64_gnu |
| `windows_x86_64_gnullvm` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_x86_64_gnullvm |
| `windows_x86_64_msvc` | 0.42.2 | [MIT oder Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://crates.io/crates/windows_x86_64_msvc |
| `zmij` | 1.0.23 | [MIT](https://opensource.org/license/mit/) | https://crates.io/crates/zmij |

## Nur fuer Build und Tests (nicht ausgeliefert)

| Bibliothek | Version | Lizenz | Urheber/Quelle |
|---|---|---|---|
| `junit:junit` | 4.13.2 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | https://github.com/junit-team/junit4 |

## Besondere Hinweispflichten

- **org.videolan.android:libvlc-all** (LGPL-2.1 (nur diese Bibliothek)): siehe Lizenztext unter https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt; Urheberhinweis und Quellenangabe sind bei Auslieferung beizubehalten.
- **libdvdread (rust/third_party/libdvdread, Pin siehe PINNED.md)** (GPL-2.0-or-later (in GPLv3 eingebettet)): siehe Lizenztext unter https://www.gnu.org/licenses/old-licenses/gpl-2.0.html; Urheberhinweis und Quellenangabe sind bei Auslieferung beizubehalten.

