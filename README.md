<div align="center">

<img src="docs/images/jpm-hero.svg" alt="Jonio Package Manager — applicazioni Linux, al loro posto" width="100%">

<h1>Jonio Package Manager</h1>

<p><strong>Installer grafico per Linux</strong> · <strong>Rust</strong> · <strong>jonioOS</strong></p>

<p><a href="#avvio-rapido">Avvio rapido</a> · <a href="#formati-supportati">Formati</a> · <a href="#come-funziona">Come funziona</a> · <a href="#sviluppo">Sviluppo</a> · <a href="#limiti">Limiti</a></p>

</div>

JPM è un wizard per installare e integrare applicazioni Linux. Apri un pacchetto, scegli l'eseguibile se necessario e trascina l'icona sul monitor: JPM esegue l'operazione e, nei formati supportati, rende disponibile l'applicazione nel menu di sistema.

<div align="center">

<img src="docs/images/jpm-finestra.png" alt="La finestra di Jonio Package Manager, con l'icona dell'app e il monitor di destinazione" width="740">

</div>

## Avvio rapido

JPM richiede Linux con una sessione grafica X11 o Wayland, OpenGL, Rust e Cargo. La finestra di scelta dei file usa i servizi desktop XDG. Per compilare su Debian e derivate:

```sh
sudo apt install build-essential pkg-config libwayland-dev libxkbcommon-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libgl1-mesa-dev
```

Clona il repository ed esegui l'installazione per l'utente corrente:

```sh
git clone https://github.com/jonioos/jonio-package-manager.git
cd jonio-package-manager
./install.sh
```

Lo script installa JPM in `~/.local`, registra il collegamento nel menu e imposta l'applicazione come predefinita per `.deb`, `.AppImage` e `.flatpak`. Le associazioni si possono cambiare dalle impostazioni del desktop. I `.tar.gz` e i `.run` rimangono disponibili tramite **Apri con**.

Per avviare JPM dal terminale e vedere il registro delle operazioni:

```sh
jpm --verbose
jpm -v ~/Scaricati/app.deb
```

## Formati supportati

| Formato | Cosa fa JPM | Requisiti |
| --- | --- | --- |
| **DEB** | Installa il pacchetto e le dipendenze disponibili tramite APT. | Distribuzione con APT, `pkexec` e agente polkit. |
| **AppImage** | Copia il file, lo rende eseguibile e crea un collegamento nel menu. | Eventuali dipendenze richieste dall'AppImage, come FUSE. |
| **Flatpak** | Installa un bundle `.flatpak` tramite Flatpak e ne riconosce l'icona quando disponibile. | `flatpak`, `libflatpak` e, se necessari, runtime e repository configurati. |
| **.run** | Avvia l'installatore in un terminale interattivo, attendendone la conclusione. L'output appare nel terminale dell'installatore. | Un terminale compatibile (Konsole, GNOME Terminal, XFCE Terminal, xterm o `x-terminal-emulator`); `pkexec` per l'esecuzione amministrativa. |
| **tar.gz** | Estrae un'applicazione già compilata e crea un collegamento all'eseguibile scelto. | Un'applicazione pronta all'uso contenuta nell'archivio. |

Le AppImage e gli archivi possono essere installati per l'utente corrente o per tutti gli utenti. I bundle Flatpak possono essere installati per l'utente o a livello di sistema. Le operazioni di sistema richiedono l'autorizzazione amministrativa.

## Come funziona

1. Apri un pacchetto con JPM, selezionalo dalla finestra oppure trascinalo al suo interno.
2. Se il pacchetto contiene più eseguibili, scorri sull'icona per scegliere quello da avviare.
3. Se necessario, seleziona **Installa per tutti gli utenti**, poi trascina l'icona sul monitor.
4. Al termine, fai doppio clic sull'icona dell'app per aprirla. Se un pacchetto non espone un avvio individuabile, usa il menu delle applicazioni.

JPM mostra una schermata di caricamento durante la preparazione e mantiene aperta la finestra mentre l'installazione è in corso. L'icona viene ricercata nel pacchetto; per le AppImage viene usato 7-Zip, se disponibile. Se non è possibile estrarla, viene mostrata un'icona generica.

## Sviluppo

```sh
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
```

I test ordinari non installano applicazioni sul sistema. Alcuni test di integrazione sono ignorati per impostazione predefinita perché richiedono pacchetti locali specifici. Le indicazioni per contribuire sono in [CONTRIBUTING.md](CONTRIBUTING.md).

## Limiti

- I file `.run` sono installatori eseguibili: possono richiedere interazione nel terminale o aprire una propria finestra. JPM segnala il codice di uscita, ma non può sapere quali applicazioni o collegamenti l'installatore abbia creato. Usa solo file attendibili; l'opzione per tutti gli utenti esegue l'intero installatore con privilegi amministrativi.
- Un `.tar.gz` non è un formato di installazione standard: JPM non compila sorgenti e non esegue script di installazione. Accetta file e directory regolari e collegamenti simbolici relativi che puntano all'interno dell'archivio; i file speciali sono rifiutati.
- La scelta automatica dell'eseguibile può richiedere una verifica. I metadati JetBrains, compresi quelli di DataGrip, consentono di riconoscere automaticamente launcher e icona.
- JPM non verifica l'architettura o tutte le dipendenze delle applicazioni. Un'AppImage può richiedere FUSE o librerie aggiuntive; un bundle Flatpak può richiedere un runtime esterno.
- I pacchetti `.deb` vengono installati da APT e possono eseguire script con privilegi amministrativi. Installa pacchetti provenienti da fonti attendibili.
- Aggiornamenti, disinstallazione e sostituzione di applicazioni omonime non sono ancora gestiti da JPM. Il supporto al lettore di schermo dipende da AccessKit e dall'ambiente desktop.

## Riferimenti

- [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry/latest-single/)
- [Documentazione AppImage](https://docs.appimage.org/)
- [Documentazione Flatpak](https://docs.flatpak.org/)
