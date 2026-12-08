mod flatpak_bundle;
use eframe::egui::{self, Color32, RichText, Sense};
use flate2::read::GzDecoder;
use std::{
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
struct Package {
    stage: PathBuf,
    name: String,
    candidates: Vec<PathBuf>,
    icon: Option<PathBuf>,
    kind: Kind,
    source: PathBuf,
    flatpak: Option<flatpak_bundle::BundleInfo>,
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    AppImage,
    Tar,
    Deb,
    Flatpak,
    Run,
}
#[derive(Clone)]
enum LaunchTarget {
    Executable(PathBuf),
    Desktop(PathBuf),
    Flatpak(flatpak_bundle::BundleInfo),
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::AppImage => "AppImage",
            Self::Tar => "tar.gz",
            Self::Deb => "deb",
            Self::Flatpak => "Flatpak",
            Self::Run => ".run",
        }
    }
    fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".appimage") {
            Some(Self::AppImage)
        } else if name.ends_with(".tar.gz") {
            Some(Self::Tar)
        } else if name.ends_with(".deb") {
            Some(Self::Deb)
        } else if name.ends_with(".flatpak") {
            Some(Self::Flatpak)
        } else if name.ends_with(".run") {
            Some(Self::Run)
        } else {
            None
        }
    }
}
enum Event {
    Log(String),
    Prepared(Result<Package, String>),
    Installed(Result<Option<LaunchTarget>, String>),
}
struct App {
    tx: Sender<Event>,
    rx: Receiver<Event>,
    pkg: Option<Package>,
    selected: usize,
    system: bool,
    busy: bool,
    dragging: bool,
    verbose: bool,
    monitor: egui::TextureHandle,
    status: String,
    installing: bool,
    finished_at: Option<f64>,
    launch_target: Option<LaunchTarget>,
    display_name: String,
    display_kind: Option<Kind>,
    texture: Option<egui::TextureHandle>,
    last_scroll: f64,
    scroll_animation: f64,
    previous_selected: Option<usize>,
    scroll_direction: f32,
    show_details: bool,
}
fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}
fn name(path: &Path) -> String {
    let s = path.file_name().unwrap_or_default().to_string_lossy();
    let l = s.to_lowercase();
    let n = if l.ends_with(".tar.gz") {
        &s[..s.len() - 7]
    } else if l.ends_with(".appimage") {
        &s[..s.len() - 9]
    } else if l.ends_with(".deb") {
        &s[..s.len() - 4]
    } else if l.ends_with(".flatpak") {
        &s[..s.len() - 8]
    } else if l.ends_with(".run") {
        &s[..s.len() - 4]
    } else {
        &s
    };
    n.replace(['_', '-'], " ")
}
fn slug(s: &str) -> String {
    let a: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(80)
        .collect();
    let a = a.trim_matches('-');
    if a.is_empty() {
        "app".into()
    } else {
        a.into()
    }
}
fn prepare(path: PathBuf, tx: &Sender<Event>) -> Result<Package, String> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let mut n = name(&path);
    let kind =
        Kind::from_path(&path).ok_or("Scegli un file .AppImage, .tar.gz, .deb, .flatpak o .run")?;
    if !path.is_file() {
        return Err("File non accessibile".into());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let stage = env::temp_dir().join(format!("jpm-{}-{stamp}", std::process::id()));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let _ = tx.send(Event::Log(format!("Analisi: {}", path.display())));
    let result = (|| -> Result<Package, String> {
        let mut candidates = Vec::new();
        let mut icons = Vec::new();
        let mut flatpak = None;
        match kind {
            Kind::Run => {
                let dest = stage.join("installer.run");
                fs::copy(&path, &dest).map_err(|e| e.to_string())?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
            }
            Kind::Flatpak => {
                let info = flatpak_bundle::read(&path)?;
                if let Some(icon) = &info.icon {
                    let rel = PathBuf::from("flatpak-icon.png");
                    fs::write(stage.join(&rel), icon).map_err(|e| e.to_string())?;
                    icons.push(rel);
                }
                flatpak = Some(info);
            }
            Kind::Deb => {
                let (found, icon) = deb_preview(&path, &stage, tx);
                candidates = found;
                if let Some(icon) = icon {
                    icons.push(icon);
                }
            }
            Kind::AppImage => {
                let dest = stage.join("application.AppImage");
                fs::copy(&path, &dest).map_err(|e| e.to_string())?;
                fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
                candidates.push(PathBuf::from("application.AppImage"));
                if let Some(icon) = appimage_icon(&path, &stage) {
                    icons.push(icon);
                }
            }
            Kind::Tar => {
                let mut ar = tar::Archive::new(GzDecoder::new(
                    fs::File::open(&path).map_err(|e| e.to_string())?,
                ));
                let (mut total, mut count) = (0u64, 0);
                let mut links = Vec::new();
                for e in ar.entries().map_err(|e| e.to_string())? {
                    let mut e = e.map_err(|e| e.to_string())?;
                    count += 1;
                    if count > 100_000 {
                        return Err("Troppi file nell'archivio".into());
                    }
                    let p = e.path().map_err(|e| e.to_string())?.into_owned();
                    if p.components()
                        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
                    {
                        return Err("Percorso non sicuro nell'archivio".into());
                    }
                    let t = e.header().entry_type();
                    if t.is_symlink() {
                        let target = e
                            .link_name()
                            .map_err(|e| e.to_string())?
                            .ok_or("Collegamento senza destinazione")?
                            .into_owned();
                        links.push((p, target));
                        continue;
                    }
                    if !(t.is_file() || t.is_dir()) {
                        return Err(format!("File speciale non supportato: {}", p.display()));
                    }
                    total = total
                        .checked_add(e.size())
                        .ok_or("Archivio troppo grande")?;
                    if total > 4 * 1024 * 1024 * 1024 {
                        return Err("Archivio oltre il limite di 4 GiB".into());
                    }
                    if !e.unpack_in(&stage).map_err(|e| e.to_string())? {
                        return Err("Percorso non sicuro nell'archivio".into());
                    }
                }
                for (link, target) in links {
                    let parent = stage.join(link.parent().ok_or("Collegamento non valido")?);
                    let real_parent = fs::canonicalize(&parent).map_err(|e| e.to_string())?;
                    let real_target = fs::canonicalize(parent.join(&target))
                        .map_err(|e| format!("Collegamento non valido: {e}"))?;
                    if target.is_absolute()
                        || !real_parent.starts_with(&stage)
                        || !real_target.starts_with(&stage)
                    {
                        return Err(format!(
                            "Collegamento esterno non consentito: {}",
                            link.display()
                        ));
                    }
                    std::os::unix::fs::symlink(&target, stage.join(&link))
                        .map_err(|e| e.to_string())?;
                }
                scan(&stage, &stage, &mut candidates, &mut icons)?;
                candidates.sort();
                icons.sort();
                if let Some((product_name, launcher, icon)) = jetbrains_metadata(&stage) {
                    n = product_name;
                    if let Some(index) = candidates.iter().position(|p| *p == launcher) {
                        candidates.swap(0, index);
                    }
                    if let Some(icon) = icon {
                        icons.retain(|p| *p != icon);
                        icons.insert(0, icon);
                    }
                }
                if candidates.is_empty() {
                    return Err("Nessun eseguibile trovato: l'archivio potrebbe contenere sorgenti o richiedere un installatore dedicato.".into());
                }
            }
        }
        Ok(Package {
            stage: stage.clone(),
            name: n,
            candidates,
            icon: icons.into_iter().next(),
            kind,
            source: path,
            flatpak,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}
// Type 2 AppImages contain SquashFS; use 7-Zip if available without executing the application.
fn appimage_icon(source: &Path, stage: &Path) -> Option<PathBuf> {
    use std::{io::Read, process::Stdio};
    let mut child = Command::new("7z")
        .args(["x", "-so", "-tSquashFS"])
        .arg(source)
        .arg(".DirIcon")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut data);
    if result.is_err() || data.len() > 8 * 1024 * 1024 {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let _ = child.wait();
    let extension = match image::guess_format(&data).ok() {
        Some(image::ImageFormat::Png) => "png",
        Some(image::ImageFormat::Jpeg) => "jpg",
        _ if data.starts_with(b"<svg") || data.starts_with(b"<?xml") => "svg",
        _ => return None,
    };
    let relative = PathBuf::from(format!("appimage-icon.{extension}"));
    fs::write(stage.join(&relative), data).ok()?;
    Some(relative)
}
// Read the Debian data archive without running package scripts.
fn deb_preview(path: &Path, stage: &Path, tx: &Sender<Event>) -> (Vec<PathBuf>, Option<PathBuf>) {
    use std::{io::Read, process::Stdio};
    let mut child = match Command::new("dpkg-deb")
        .arg("--fsys-tarfile")
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return (Vec::new(), None),
    };
    let mut found = Vec::new();
    let mut images: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut icon_name = String::new();
    let mut desktop_exec = String::new();
    let mut icon_bytes = 0u64;
    if let Some(stdout) = child.stdout.take() {
        let mut archive = tar::Archive::new(stdout);
        if let Ok(entries) = archive.entries() {
            for mut entry in entries.flatten() {
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let Ok(path) = entry.path().map(|p| p.into_owned()) else {
                    continue;
                };
                let clean: PathBuf = path
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(x) => Some(x),
                        _ => None,
                    })
                    .collect();
                if entry.header().mode().unwrap_or(0) & 0o111 != 0
                    && (clean.starts_with("usr/bin")
                        || clean.starts_with("usr/local/bin")
                        || clean.starts_with("opt"))
                    && found.len() < 500
                {
                    found.push(Path::new("/").join(&clean));
                }
                if clean.starts_with("usr/share/applications")
                    && clean.extension().is_some_and(|x| x == "desktop")
                    && entry.size() < 256 * 1024
                    && icon_name.is_empty()
                {
                    let mut text = String::new();
                    if entry.read_to_string(&mut text).is_ok() {
                        for line in text.lines() {
                            if let Some(v) = line.strip_prefix("Icon=") {
                                icon_name = v.trim().to_owned();
                            }
                            if let Some(v) = line.strip_prefix("Exec=") {
                                desktop_exec = v
                                    .split_whitespace()
                                    .next()
                                    .unwrap_or("")
                                    .trim_matches('"')
                                    .to_owned();
                            }
                        }
                    }
                } else if (clean.starts_with("usr/share/icons")
                    || clean.starts_with("usr/share/pixmaps"))
                    && clean.extension().is_some_and(|x| x == "png" || x == "svg")
                    && entry.size() <= 2 * 1024 * 1024
                    && images.len() < 150
                    && icon_bytes + entry.size() < 32 * 1024 * 1024
                {
                    let mut data = Vec::new();
                    if entry.read_to_end(&mut data).is_ok() {
                        icon_bytes += data.len() as u64;
                        images.push((clean, data));
                    }
                }
            }
        }
    }
    let _ = child.wait();
    found.sort();
    let exec_name = Path::new(&desktop_exec).file_name();
    if let Some(i) = found
        .iter()
        .position(|p| p.file_name() == exec_name && exec_name.is_some())
    {
        found.swap(0, i);
    }
    let icon_file = Path::new(&icon_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let wanted = icon_file
        .strip_suffix(".png")
        .or_else(|| icon_file.strip_suffix(".svg"))
        .unwrap_or(icon_file);
    let icon = if wanted.is_empty() {
        None
    } else {
        images
            .into_iter()
            .find(|(p, _)| p.file_stem().and_then(|s| s.to_str()) == Some(wanted))
            .and_then(|(p, data)| {
                let dest =
                    PathBuf::from(format!("package-icon.{}", p.extension()?.to_string_lossy()));
                fs::write(stage.join(&dest), data).ok()?;
                Some(dest)
            })
    };
    let _ = tx.send(Event::Log(format!(
        "{} eseguibili trovati nel pacchetto Debian",
        found.len()
    )));
    (found, icon)
}

fn deb_desktop(path: &Path) -> Option<PathBuf> {
    let package = Command::new("dpkg-deb")
        .args(["-f"])
        .arg(path)
        .arg("Package")
        .output()
        .ok()?;
    if !package.status.success() {
        return None;
    }
    let name = String::from_utf8(package.stdout).ok()?;
    let list = Command::new("dpkg-query")
        .arg("-L")
        .arg(name.trim())
        .output()
        .ok()?;
    if !list.status.success() {
        return None;
    }
    String::from_utf8_lossy(&list.stdout)
        .lines()
        .map(PathBuf::from)
        .find(|p| {
            p.starts_with("/usr/share/applications")
                && p.extension().is_some_and(|x| x == "desktop")
                && p.is_file()
        })
}
fn scan(
    root: &Path,
    dir: &Path,
    execs: &mut Vec<PathBuf>,
    icons: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let p = e.path();
        let ft = e.file_type().map_err(|e| e.to_string())?;
        if ft.is_symlink() {
            continue;
        }
        let m = e.metadata().map_err(|e| e.to_string())?;
        if m.is_dir() {
            scan(root, &p, execs, icons)?
        } else if m.is_file() {
            let rel = p.strip_prefix(root).unwrap().to_path_buf();
            let l = p.to_string_lossy().to_lowercase();
            if m.permissions().mode() & 0o111 != 0 {
                execs.push(rel.clone())
            }
            if l.ends_with(".png") || l.ends_with(".svg") {
                icons.push(rel)
            }
        }
    }
    Ok(())
}
fn jetbrains_metadata(stage: &Path) -> Option<(String, PathBuf, Option<PathBuf>)> {
    let roots = fs::read_dir(stage).ok()?;
    for entry in roots.flatten() {
        if !entry.file_type().ok()?.is_dir() {
            continue;
        }
        let root = entry.path();
        let Ok(raw) = fs::read(root.join("product-info.json")) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            continue;
        };
        let name = v.get("name")?.as_str()?.to_owned();
        let arch = match env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "aarch64",
            _ => return None,
        };
        let launch = v.get("launch")?.as_array()?.iter().find(|x| {
            x.get("os").and_then(|v| v.as_str()) == Some("Linux")
                && x.get("arch").and_then(|v| v.as_str()) == Some(arch)
        })?;
        let rel = Path::new(launch.get("launcherPath")?.as_str()?);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let prefix = root.strip_prefix(stage).ok()?;
        let launcher = prefix.join(rel);
        if !stage.join(&launcher).is_file() {
            return None;
        }
        let icon = v.get("svgIconPath").and_then(|v| v.as_str()).and_then(|p| {
            let rel = Path::new(p);
            if rel.components().all(|c| matches!(c, Component::Normal(_))) {
                let result = prefix.join(rel);
                if stage.join(&result).is_file() {
                    Some(result)
                } else {
                    None
                }
            } else {
                None
            }
        });
        return Some((name, launcher, icon));
    }
    None
}
fn run(c: &mut Command, tx: &Sender<Event>) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let _ = tx.send(Event::Log(format!("Esecuzione: {c:?}")));
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let a = tx.clone();
    let out = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = a.send(Event::Log(line));
        }
    });
    let b = tx.clone();
    let err = thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = b.send(Event::Log(line));
        }
    });
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = out.join();
    let _ = err.join();
    if status.success() {
        Ok(())
    } else {
        Err(format!("Operazione non riuscita ({status})"))
    }
}
fn quote(p: &Path) -> String {
    format!(
        "\"{}\"",
        p.to_string_lossy()
            .replace('%', "%%")
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('`', "\\`")
            .replace('$', "\\$")
    )
}
fn value(s: &str) -> String {
    s.replace('\\', "\\\\").replace(['\n', '\r'], " ")
}
fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let d = dst.join(e.file_name());
        let kind = e.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&p)?, &d)?;
        } else if kind.is_dir() {
            copy_tree(&p, &d)?
        } else {
            fs::copy(&p, &d)?;
            fs::set_permissions(&d, fs::metadata(&p)?.permissions())?
        }
    }
    Ok(())
}
fn flatpak_install_command(path: &Path, system: bool) -> Command {
    let mut command = Command::new("flatpak");
    command
        .arg("install")
        .arg(if system { "--system" } else { "--user" })
        .args(["--noninteractive", "--bundle", "--"])
        .arg(path);
    command
}
// Use a waiting terminal so interactive installers retain stdin and JPM can track their exit.
fn terminal_command() -> Result<(PathBuf, &'static [&'static str]), String> {
    let choices: &[(&str, &[&str])] = &[
        ("konsole", &["--nofork", "-e"]),
        ("gnome-terminal", &["--wait", "--"]),
        ("xfce4-terminal", &["--disable-server", "-x"]),
        ("xterm", &["-e"]),
        ("x-terminal-emulator", &["-e"]),
    ];
    let paths = env::var_os("PATH").unwrap_or_default();
    for (name, args) in choices {
        for dir in env::split_paths(&paths) {
            let path = dir.join(name);
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                return Ok((path, args));
            }
        }
    }
    Err("Nessun terminale compatibile trovato: installa Konsole, GNOME Terminal, XFCE Terminal o xterm.".into())
}
fn run_installer_command(
    p: &Package,
    system: bool,
    terminal: &Path,
    terminal_args: &[&str],
) -> Command {
    let mut command = Command::new(terminal);
    command.args(terminal_args).args(["/bin/sh", "-c", "result=$1; shift; \"$@\"; code=$?; printf '%s\\n' \"$code\" > \"$result\"; exit \"$code\"", "jpm-run"])
        .arg(p.stage.join("installer-status"));
    if system {
        command.arg("pkexec");
    }
    command.arg(p.stage.join("installer.run"));
    if let Some(parent) = p.source.parent() {
        command.current_dir(parent);
    }
    command
}
fn run_installer(
    p: &Package,
    system: bool,
    terminal: &Path,
    terminal_args: &[&str],
    tx: &Sender<Event>,
) -> Result<(), String> {
    match fs::remove_file(p.stage.join("installer-status")) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "Impossibile preparare il risultato dell'installatore: {e}"
            ))
        }
    }
    let mut command = run_installer_command(p, system, terminal, terminal_args);
    let _ = tx.send(Event::Log(
        "Avvio dell'installatore .run in un terminale separato".into(),
    ));
    let status = command
        .status()
        .map_err(|e| format!("Impossibile aprire il terminale: {e}"))?;
    let result = fs::read_to_string(p.stage.join("installer-status")).map_err(|_| format!("L'installatore è stato interrotto o il terminale si è chiuso senza comunicare il risultato ({status})."))?;
    let code: i32 = result
        .trim()
        .parse()
        .map_err(|_| "Risultato dell'installatore non valido".to_owned())?;
    if code == 0 {
        Ok(())
    } else {
        Err(format!("L'installatore è terminato con codice {code}"))
    }
}
fn install(
    p: &Package,
    selected: usize,
    system: bool,
    tx: &Sender<Event>,
) -> Result<Option<LaunchTarget>, String> {
    if p.kind == Kind::Run {
        let (terminal, args) = terminal_command()?;
        run_installer(p, system, &terminal, args, tx)?;
        return Ok(None);
    }
    if p.kind == Kind::Flatpak {
        let info = p
            .flatpak
            .clone()
            .ok_or("Metadati Flatpak non disponibili")?;
        let mut command = flatpak_install_command(&p.source, system);
        run(&mut command, tx)?;
        return Ok(if info.is_app {
            Some(LaunchTarget::Flatpak(info))
        } else {
            None
        });
    }
    if p.kind == Kind::Deb {
        let _=tx.send(Event::Log("APT: installazione e risoluzione delle dipendenze. È richiesta l'autorizzazione amministratore.".into()));
        run(
            Command::new("pkexec")
                .arg("apt-get")
                .arg("install")
                .arg("-y")
                .arg("--")
                .arg(&p.source),
            tx,
        )?;
        let executable = p.candidates.get(selected).filter(|p| p.is_file()).cloned();
        let desktop = deb_desktop(&p.source).map(LaunchTarget::Desktop);
        return Ok(if selected == 0 {
            desktop.or_else(|| executable.map(LaunchTarget::Executable))
        } else {
            executable.map(LaunchTarget::Executable).or(desktop)
        });
    }
    let base = if system {
        PathBuf::from("/opt/jonio-apps")
    } else {
        home().join(".local/share/jonio-apps")
    };
    let apps = if system {
        PathBuf::from("/usr/local/share/applications")
    } else {
        home().join(".local/share/applications")
    };
    let id = format!("jonio-{}", slug(&p.name));
    let dest = base.join(&id);
    let desktop = apps.join(format!("{id}.desktop"));
    if dest.exists() || desktop.exists() {
        return Err("Esiste già un'app con questo nome; rimuovila prima di reinstallarla.".into());
    }
    let icon = p
        .icon
        .as_ref()
        .map(|i| dest.join(i).to_string_lossy().into_owned())
        .unwrap_or_else(|| "application-x-executable".into());
    let entry=format!("[Desktop Entry]\nType=Application\nName={}\nExec={}\nIcon={}\nTerminal=false\nCategories=Utility;\n",value(&p.name),quote(&dest.join(&p.candidates[selected])),value(&icon));
    let tmp = p.stage.join(".jonio-generated.desktop");
    fs::write(&tmp, entry).map_err(|e| e.to_string())?;
    let _ = tx.send(Event::Log(format!("Copia in {}", dest.display())));
    if system {
        let _ = tx.send(Event::Log(
            "Richiesta autorizzazione amministratore tramite polkit…".into(),
        ));
        run(Command::new("pkexec").arg("sh").arg("-c").arg("set -eu; mkdir -p -- \"$1\" \"$2\"; test ! -e \"$3\"; test ! -e \"$4\"; cp -R --no-dereference -- \"$5\" \"$3\"; install -m 644 -- \"$6\" \"$4\" || { rm -rf -- \"$3\"; exit 1; }").arg("jpm-install").arg(&base).arg(&apps).arg(&dest).arg(&desktop).arg(&p.stage).arg(&tmp),tx)?
    } else {
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        if let Err(e) = copy_tree(&p.stage, &dest) {
            let _ = fs::remove_dir_all(&dest);
            return Err(e.to_string());
        }
        if let Err(e) = fs::write(&desktop, fs::read(&tmp).map_err(|e| e.to_string())?) {
            let _ = fs::remove_dir_all(&dest);
            return Err(e.to_string());
        }
    }
    let _ = Command::new("update-desktop-database").arg(&apps).output();
    let _ = tx.send(Event::Log(format!(
        "Collegamento creato: {}",
        desktop.display()
    )));
    Ok(Some(LaunchTarget::Desktop(desktop)))
}
fn icon_texture(ctx: &egui::Context, p: &Package) -> Option<egui::TextureHandle> {
    let path = p.stage.join(p.icon.as_ref()?);
    let bytes = fs::read(&path).ok()?;
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    let (size, rgba) = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
    {
        let fonts = resvg::usvg::fontdb::Database::new();
        let tree =
            resvg::usvg::Tree::from_data(&bytes, &resvg::usvg::Options::default(), &fonts).ok()?;
        let sz = tree.size();
        let scale = (192.0 / sz.width().max(sz.height())).min(4.0);
        let w = (sz.width() * scale).round().clamp(1.0, 512.0) as u32;
        let h = (sz.height() * scale).round().clamp(1.0, 512.0) as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        ([w as usize, h as usize], pixmap.take())
    } else {
        let img = image::load_from_memory(&bytes)
            .ok()?
            .thumbnail(256, 256)
            .to_rgba8();
        (
            [img.width() as usize, img.height() as usize],
            img.into_raw(),
        )
    };
    let color = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
    Some(ctx.load_texture("package-icon", color, egui::TextureOptions::LINEAR))
}
fn label(p: &egui::Painter, pos: egui::Pos2, text: &str, size: f32, color: Color32) {
    p.text(
        pos,
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(size),
        color,
    );
}
fn paint_app_frame(p: &egui::Painter, r: egui::Rect, alpha: f32) {
    let alpha = alpha.clamp(0., 1.);
    p.rect_filled(
        r,
        22.,
        Color32::from_rgba_unmultiplied(83, 83, 145, (alpha * 255.) as u8),
    );
    p.rect_stroke(
        r,
        22.,
        egui::Stroke::new(
            1.5,
            Color32::from_rgba_unmultiplied(158, 158, 231, (alpha * 180.) as u8),
        ),
    );
}
fn paint_app_content(
    p: &egui::Painter,
    r: egui::Rect,
    texture: Option<&egui::TextureHandle>,
    alpha: f32,
) {
    let alpha = alpha.clamp(0., 1.);
    let tint = Color32::from_white_alpha((alpha * 255.) as u8);
    if let Some(texture) = texture {
        let size = texture.size_vec2();
        let scale = (r.width() * 0.72 / size.x).min(r.height() * 0.72 / size.y);
        let image_rect = egui::Rect::from_center_size(r.center(), size * scale);
        p.image(
            texture.id(),
            image_rect,
            egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
            tint,
        );
    } else {
        let c = r.center();
        let s = r.width() * 0.23;
        let color = Color32::from_white_alpha((240. * alpha) as u8);
        let top = c + egui::vec2(0., -s);
        let left = c + egui::vec2(-s, -s * 0.48);
        let right = c + egui::vec2(s, -s * 0.48);
        let mid = c + egui::vec2(0., 0.);
        let bl = c + egui::vec2(-s, s * 0.53);
        let br = c + egui::vec2(s, s * 0.53);
        let bottom = c + egui::vec2(0., s);
        for (a, b) in [
            (top, left),
            (top, right),
            (left, mid),
            (right, mid),
            (left, bl),
            (right, br),
            (bl, bottom),
            (br, bottom),
            (mid, bottom),
        ] {
            p.line_segment([a, b], egui::Stroke::new(4., color));
        }
    }
}
fn paint_app(p: &egui::Painter, r: egui::Rect, texture: Option<&egui::TextureHandle>, alpha: f32) {
    paint_app_frame(p, r, alpha);
    paint_app_content(p, r, texture, alpha);
}
// Clip the moving artwork in horizontal bands to soften both edges of the scroll.
fn paint_faded_scroll(
    p: &egui::Painter,
    window: egui::Rect,
    content: egui::Rect,
    texture: Option<&egui::TextureHandle>,
    alpha: f32,
) {
    let bands = 32;
    for i in 0..bands {
        let y0 = window.top() + window.height() * i as f32 / bands as f32;
        let y1 = window.top() + window.height() * (i + 1) as f32 / bands as f32;
        let middle = (i as f32 + 0.5) / bands as f32;
        let fade = (middle.min(1. - middle) / 0.18).clamp(0., 1.);
        let clipped = p.with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(window.left(), y0),
            egui::pos2(window.right(), y1),
        ));
        paint_app_content(&clipped, content, texture, alpha * fade);
    }
}
fn candidate_label(package: &Package, index: usize) -> Option<String> {
    let kind = package.kind.label();
    if package.candidates.len() <= 1 {
        return Some(kind.into());
    }
    let value = package
        .candidates
        .get(index)?
        .file_name()?
        .to_string_lossy();
    let value = if value.chars().count() > 22 {
        format!("{}…", value.chars().take(21).collect::<String>())
    } else {
        value.into_owned()
    };
    Some(format!("{kind} · {value}"))
}
fn monitor_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let svg = include_bytes!("../assets/jonio-monitor.svg");
    let fonts = resvg::usvg::fontdb::Database::new();
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default(), &fonts)
        .expect("Il monitor incorporato deve essere un SVG valido");
    let size = tree.size();
    let scale = 256. / size.width().max(size.height());
    let width = (size.width() * scale).round().max(1.) as u32;
    let height = (size.height() * scale).round().max(1.) as u32;
    let mut pixmap =
        resvg::tiny_skia::Pixmap::new(width, height).expect("dimensioni del monitor valide");
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let image =
        egui::ColorImage::from_rgba_premultiplied([width as usize, height as usize], pixmap.data());
    ctx.load_texture("jonio-monitor", image, egui::TextureOptions::LINEAR)
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>, verbose: bool, path: Option<PathBuf>) -> Self {
        let mut s = (*cc.egui_ctx.style()).clone();
        s.visuals = egui::Visuals::dark();
        s.visuals.panel_fill = Color32::from_rgb(20, 23, 29);
        s.visuals.window_fill = s.visuals.panel_fill;
        s.visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(34, 38, 47);
        s.visuals.widgets.inactive.bg_fill = Color32::from_rgb(39, 43, 53);
        s.visuals.widgets.hovered.bg_fill = Color32::from_rgb(64, 68, 88);
        s.spacing.item_spacing = egui::vec2(10., 10.);
        s.animation_time = 0.3;
        cc.egui_ctx.set_style(s);
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            tx,
            rx,
            pkg: None,
            selected: 0,
            system: false,
            busy: false,
            dragging: false,
            verbose,
            monitor: monitor_texture(&cc.egui_ctx),
            status: "Scegli un'applicazione per iniziare".into(),
            installing: false,
            finished_at: None,
            launch_target: None,
            display_name: String::new(),
            display_kind: None,
            texture: None,
            last_scroll: 0.,
            scroll_animation: -1.,
            previous_selected: None,
            scroll_direction: 1.,
            show_details: false,
        };
        if let Some(path) = path {
            app.load(path.into());
        }
        app
    }
    fn trace(&self, message: &str) {
        if self.verbose {
            use std::io::Write;
            let _ = writeln!(std::io::stdout().lock(), "{message}");
        }
    }
    fn load(&mut self, path: PathBuf) {
        if self.busy {
            return;
        }
        if let Some(p) = self.pkg.take() {
            let _ = fs::remove_dir_all(p.stage);
        }
        self.texture = None;
        self.display_name.clear();
        self.display_kind = Kind::from_path(&path);
        self.previous_selected = None;
        self.finished_at = None;
        self.launch_target = None;
        self.installing = false;
        self.show_details = false;
        self.busy = true;
        self.status = "Preparo la tua applicazione…".into();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let r = prepare(path, &tx);
            let _ = tx.send(Event::Prepared(r));
        });
    }
    fn start(&mut self) {
        if self.busy {
            return;
        }
        if let Some(p) = self.pkg.take() {
            self.busy = true;
            self.installing = true;
            self.finished_at = None;
            self.status = "Installazione in corso…".into();
            self.display_name = p.name.clone();
            let tx = self.tx.clone();
            let (selected, system) = (self.selected, self.system);
            thread::spawn(move || {
                let r = install(&p, selected, system, &tx);
                let _ = fs::remove_dir_all(&p.stage);
                let _ = tx.send(Event::Installed(r));
            });
        }
    }
    fn open(&mut self) {
        if let Some(target) = &self.launch_target {
            let result = match target {
                LaunchTarget::Desktop(path) => Command::new("gio").arg("launch").arg(path).spawn(),
                LaunchTarget::Executable(path) => Command::new(path).spawn(),
                LaunchTarget::Flatpak(info) => Command::new("flatpak")
                    .arg("run")
                    .arg(format!("--arch={}", info.arch))
                    .arg(format!("--branch={}", info.branch))
                    .arg(&info.name)
                    .spawn(),
            };
            if let Err(e) = result {
                self.status = format!("Impossibile aprire l'app: {e}");
                self.trace(&self.status);
                self.show_details = true;
            }
        }
    }
    fn choose(&mut self) {
        if !self.busy {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter(
                    "Applicazioni",
                    &["AppImage", "appimage", "gz", "deb", "flatpak", "run", "RUN"],
                )
                .pick_file()
            {
                self.load(p);
            }
        }
    }
    fn step(&mut self, delta: isize, now: f64) {
        if let Some(p) = &self.pkg {
            let count = p.candidates.len();
            if count > 1 {
                self.previous_selected = Some(self.selected);
                self.scroll_direction = if delta >= 0 { 1. } else { -1. };
                self.selected =
                    (self.selected as isize + delta).rem_euclid(count as isize) as usize;
                self.scroll_animation = now;
            }
        }
    }
}
impl Drop for App {
    fn drop(&mut self) {
        if let Some(p) = self.pkg.take() {
            let _ = fs::remove_dir_all(p.stage);
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Log(s) => self.trace(&s),
                Event::Prepared(r) => {
                    self.busy = false;
                    match r {
                        Ok(p) => {
                            self.selected = 0;
                            self.display_name = p.name.clone();
                            self.display_kind = Some(p.kind);
                            self.texture = icon_texture(ctx, &p);
                            self.status = "Trascina per installare".into();
                            self.pkg = Some(p)
                        }
                        Err(e) => {
                            self.status = format!("Impossibile preparare il pacchetto: {e}");
                            self.trace(&self.status);
                            self.show_details = true;
                        }
                    }
                }
                Event::Installed(r) => {
                    self.busy = false;
                    self.installing = false;
                    match r {
                        Ok(launch) => {
                            self.launch_target = launch;
                            self.finished_at = Some(now);
                            self.status = if self.display_kind == Some(Kind::Run) {
                                "Installatore terminato correttamente".into()
                            } else {
                                "Installazione completata".into()
                            };
                            self.trace(&self.status);
                            self.show_details = false;
                        }
                        Err(e) => {
                            self.status = format!("Installazione non riuscita: {e}");
                            self.trace(&self.status);
                            self.show_details = true;
                        }
                    }
                }
            }
        }
        if self.busy
            || self.finished_at.is_some_and(|t| now - t < 3.)
            || now - self.scroll_animation < 0.55
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(p) = dropped.first().and_then(|f| f.path.clone()) {
            self.load(p)
        }
        if self.busy && !self.installing {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered_justified(|ui| {
                    ui.add_space(ui.available_height() * 0.35);
                    ui.spinner();
                    ui.label(
                        RichText::new("Caricamento…")
                            .size(15.)
                            .color(Color32::from_gray(157)),
                    );
                });
            });
            return;
        }
        let done = self.finished_at.is_some();
        let progress = self
            .finished_at
            .map(|t| ((now - t - 0.8) / 0.8).clamp(0., 1.) as f32)
            .unwrap_or(0.);
        let ease = progress * progress * (3. - 2. * progress);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(8.);
            let width = ui.available_width();
            let scene_h = 250.;
            let (scene, _) = ui.allocate_exact_size(egui::vec2(width, scene_h), Sense::hover());
            let size = (width * 0.18).clamp(100., 140.);
            let center_y = scene.center().y - 12.;
            let app_center = egui::pos2(scene.left() + width * 0.28, center_y);
            let folder_center = egui::pos2(scene.left() + width * 0.72, center_y);
            let app_rect = egui::Rect::from_center_size(app_center, egui::vec2(size, size));
            let folder_rect =
                egui::Rect::from_center_size(folder_center, egui::vec2(size * 1.72, size * 1.30));
            let available = self.pkg.is_some() && !self.busy;
            let app_response =
                ui.interact(app_rect, ui.id().with("app_card"), Sense::click_and_drag());
            let folder_response = ui.interact(folder_rect, ui.id().with("folder"), Sense::click());
            if self.pkg.is_none() && !self.busy && app_response.clicked() {
                self.choose();
            }
            if available && app_response.drag_started() {
                self.dragging = true;
            }
            if self.dragging && ctx.input(|i| i.pointer.any_released()) {
                let hit = ctx
                    .input(|i| i.pointer.interact_pos())
                    .is_some_and(|p| folder_rect.contains(p));
                self.dragging = false;
                if hit {
                    self.start();
                }
            }
            if available && app_response.hovered() {
                let scroll = ctx.input(|i| i.smooth_scroll_delta.y);
                if scroll.abs() > 1. && now - self.last_scroll > 0.16 {
                    self.step(if scroll < 0. { 1 } else { -1 }, now);
                    self.last_scroll = now;
                }
            }
            if done && self.launch_target.is_some() && folder_response.double_clicked() {
                self.open();
            }
            let painter = ui.painter();
            let scroll_t = if self.previous_selected.is_some() && self.pkg.is_some() {
                ((now - self.scroll_animation) / 0.48).clamp(0., 1.) as f32
            } else {
                1.
            };
            let travel = 1. - (1. - scroll_t).powi(3);
            let alpha = 1. - ease * 0.45;
            paint_app_frame(painter, app_rect, alpha);
            if scroll_t < 1. {
                let distance = size * 0.78;
                let old_offset = -self.scroll_direction * distance * travel;
                let new_offset = self.scroll_direction * distance * (1. - travel);
                paint_faded_scroll(
                    painter,
                    app_rect,
                    app_rect.translate(egui::vec2(0., old_offset)),
                    self.texture.as_ref(),
                    alpha * (1. - scroll_t),
                );
                paint_faded_scroll(
                    painter,
                    app_rect,
                    app_rect.translate(egui::vec2(0., new_offset)),
                    self.texture.as_ref(),
                    alpha * (0.25 + scroll_t * 0.75),
                );
            } else {
                paint_app_content(painter, app_rect, self.texture.as_ref(), alpha);
            }
            let empty = self.pkg.is_none() && !self.busy && !done;
            if !empty {
                let text = if self.display_name.is_empty() {
                    "La tua app"
                } else {
                    self.display_name.as_str()
                };
                label(
                    painter,
                    egui::pos2(app_center.x, app_rect.bottom() + 23.),
                    text,
                    19.,
                    Color32::from_gray(239),
                );
            }
            let sub = self
                .pkg
                .as_ref()
                .and_then(|p| candidate_label(p, self.selected))
                .or_else(|| self.display_kind.map(|kind| kind.label().to_owned()))
                .unwrap_or_else(|| "AppImage · tar.gz · deb · Flatpak · run".into());
            let sub_pos = egui::pos2(
                app_center.x,
                app_rect.bottom() + if empty { 65. } else { 46. },
            );
            if scroll_t < 1. {
                let clip = egui::Rect::from_center_size(sub_pos, egui::vec2(size * 1.5, 23.));
                let text_painter = painter.with_clip_rect(clip);
                if let Some(old) = self
                    .previous_selected
                    .and_then(|i| self.pkg.as_ref().and_then(|p| candidate_label(p, i)))
                {
                    label(
                        &text_painter,
                        sub_pos + egui::vec2(0., -self.scroll_direction * 18. * travel),
                        &old,
                        14.,
                        Color32::from_white_alpha(((1. - scroll_t) * 145.) as u8),
                    );
                }
                label(
                    &text_painter,
                    sub_pos + egui::vec2(0., self.scroll_direction * 18. * (1. - travel)),
                    &sub,
                    14.,
                    Color32::from_white_alpha((scroll_t * 145.) as u8),
                );
            } else {
                label(painter, sub_pos, &sub, 14., Color32::from_gray(145));
            }
            let arrow_y = center_y;
            let arrow_left = app_rect.right() + 35.;
            let arrow_right = folder_rect.left() - 32.;
            let a = Color32::from_gray(200);
            if arrow_right > arrow_left {
                painter.line_segment(
                    [
                        egui::pos2(arrow_left, arrow_y),
                        egui::pos2(arrow_right, arrow_y),
                    ],
                    egui::Stroke::new(3., a),
                );
                painter.line_segment(
                    [
                        egui::pos2(arrow_right - 11., arrow_y - 10.),
                        egui::pos2(arrow_right, arrow_y),
                    ],
                    egui::Stroke::new(3., a),
                );
                painter.line_segment(
                    [
                        egui::pos2(arrow_right - 11., arrow_y + 10.),
                        egui::pos2(arrow_right, arrow_y),
                    ],
                    egui::Stroke::new(3., a),
                );
            }
            let hovered = self.dragging
                && ctx
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| folder_rect.contains(p));
            let hover = ctx.animate_bool(ui.id().with("hover-folder"), hovered);
            let monitor_size = size * (1.32 + hover * 0.04);
            let monitor_rect =
                egui::Rect::from_center_size(folder_center, egui::vec2(monitor_size, monitor_size));
            painter.image(
                self.monitor.id(),
                monitor_rect,
                egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                Color32::from_white_alpha(((1. - ease) * 255.) as u8),
            );
            if ease < 0.9 {
                label(
                    painter,
                    egui::pos2(folder_center.x, folder_rect.bottom() + 8.),
                    "Installa in jonioOS",
                    18.,
                    Color32::from_white_alpha(((1. - ease) * 235.) as u8),
                );
            }
            if done {
                let icon = egui::Rect::from_center_size(folder_center, egui::vec2(size, size));
                paint_app(painter, icon, self.texture.as_ref(), ease);
                let check = folder_center + egui::vec2(size * 0.46, -size * 0.44);
                painter.circle_filled(check, 17. * ease, Color32::from_rgb(93, 201, 155));
                if ease > 0.4 {
                    painter.line_segment(
                        [check + egui::vec2(-7., 0.), check + egui::vec2(-2., 5.)],
                        egui::Stroke::new(2.5, Color32::WHITE),
                    );
                    painter.line_segment(
                        [check + egui::vec2(-2., 5.), check + egui::vec2(8., -6.)],
                        egui::Stroke::new(2.5, Color32::WHITE),
                    );
                }
            }
            if self.dragging {
                if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                    let dragged =
                        egui::Rect::from_center_size(pos, egui::vec2(size * 0.72, size * 0.72));
                    paint_app(painter, dragged, self.texture.as_ref(), 0.82);
                    if hover > 0.01 {
                        let badge = dragged.right_bottom() - egui::vec2(4., 4.);
                        painter.circle_filled(badge, 16. * hover, Color32::from_rgb(63, 193, 113));
                        if hover > 0.3 {
                            let span = 7. * hover;
                            painter.line_segment(
                                [badge + egui::vec2(-span, 0.), badge + egui::vec2(span, 0.)],
                                egui::Stroke::new(2.8, Color32::WHITE),
                            );
                            painter.line_segment(
                                [badge + egui::vec2(0., -span), badge + egui::vec2(0., span)],
                                egui::Stroke::new(2.8, Color32::WHITE),
                            );
                        }
                    }
                }
            }
            if empty {
                let select_rect = egui::Rect::from_center_size(
                    egui::pos2(app_center.x, app_rect.bottom() + 27.),
                    egui::vec2(150., 34.),
                );
                if ui
                    .put(
                        select_rect,
                        egui::Button::new(RichText::new("Scegli un file…").size(14.)),
                    )
                    .clicked()
                {
                    self.choose();
                }
            }
            if !done && !self.busy {
                let scope_text = "Installa per tutti gli utenti";
                let font = egui::TextStyle::Button.resolve(ui.style());
                let text_width = ui.fonts(|fonts| {
                    fonts
                        .layout_no_wrap(scope_text.to_owned(), font, Color32::WHITE)
                        .size()
                        .x
                });
                let control_width =
                    text_width + ui.spacing().icon_width + ui.spacing().icon_spacing;
                let title_height = ui.fonts(|fonts| {
                    fonts
                        .layout_no_wrap(
                            "Installa in jonioOS".to_owned(),
                            egui::FontId::proportional(18.),
                            Color32::WHITE,
                        )
                        .size()
                        .y
                });
                let row_height = ui.spacing().interact_size.y.max(ui.spacing().icon_width);
                let row_top = folder_rect.bottom() + 8. + title_height * 0.5 + 6.;
                // Leave spare width on the right so rounding never wraps the label.
                let scope_rect = egui::Rect::from_min_size(
                    egui::pos2(folder_center.x - control_width * 0.5, row_top),
                    egui::vec2(control_width + 16., row_height),
                );
                if self.pkg.as_ref().is_some_and(|p| p.kind == Kind::Deb) {
                    let mut required = true;
                    ui.allocate_ui_at_rect(scope_rect, |ui| {
                        ui.add_enabled(
                            false,
                            egui::Checkbox::new(&mut required, "Installa per tutti gli utenti"),
                        )
                    })
                    .inner;
                } else {
                    ui.put(
                        scope_rect,
                        egui::Checkbox::new(&mut self.system, "Installa per tutti gli utenti"),
                    )
                    .on_hover_text("Richiede l'autorizzazione amministratore");
                }
            }
            if app_response.has_focus() && available {
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.step(1, now);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.step(-1, now);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.start();
                }
            }
            if folder_response.has_focus() && done && ctx.input(|i| i.key_pressed(egui::Key::Enter))
            {
                self.open();
            }
            if !self.installing && !self.show_details {
                ui.add_space(if done { 15. } else { 45. });
            }
            ui.vertical_centered(|ui| {
                let message = if self.show_details {
                    self.status.as_str()
                } else if done {
                    if self.display_kind == Some(Kind::Run) {
                        "Installatore terminato · Controlla il menu applicazioni"
                    } else if self.launch_target.is_some() {
                        "Installazione completata · Fai doppio clic sull'app per aprirla"
                    } else {
                        "Installazione completata · Apri l'app dal menu applicazioni"
                    }
                } else {
                    self.status.as_str()
                };
                ui.label(RichText::new(message).size(16.).color(if done {
                    Color32::from_rgb(133, 222, 178)
                } else {
                    Color32::from_gray(157)
                }));
                if self.pkg.as_ref().is_some_and(|p| p.kind == Kind::Run) {
                    ui.label(
                        RichText::new("Si apre l'installatore in un terminale")
                            .size(12.)
                            .color(Color32::from_gray(150)),
                    );
                }
                if let Some(p) = &self.pkg {
                    if p.candidates.len() > 1 {
                        ui.label(
                            RichText::new(format!(
                                "Scorri sull'icona per scegliere l'eseguibile  ·  {} / {}",
                                self.selected + 1,
                                p.candidates.len()
                            ))
                            .size(12.)
                            .color(Color32::from_gray(132)),
                        );
                    }
                }
                if done {
                    ui.add_space(10.);
                    if ui.button("Scegli un'altra app…").clicked() {
                        self.choose();
                    }
                }
            });
        });
        if self.installing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = "Installazione in corso… Attendi prima di chiudere.".into();
            self.trace(&self.status);
        }
    }
}
fn window_icon() -> Option<egui::IconData> {
    let svg = include_bytes!("../assets/io.github.jonio.PackageManager.svg");
    let fonts = resvg::usvg::fontdb::Database::new();
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default(), &fonts).ok()?;
    let scale = 256. / tree.size().width().max(tree.size().height());
    let width = (tree.size().width() * scale).round().max(1.) as u32;
    let height = (tree.size().height() * scale).round().max(1.) as u32;
    let mut image = resvg::tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut image.as_mut(),
    );
    let mut rgba = image.take();
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 0 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}
fn parse_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<(bool, Option<PathBuf>), String> {
    let mut verbose = false;
    let mut path = None;
    let mut positional_only = false;
    for arg in args {
        if !positional_only && arg == "--" {
            positional_only = true;
            continue;
        }
        if !positional_only && (arg == "-v" || arg == "--verbose") {
            verbose = true;
            continue;
        }
        if !positional_only && arg.to_string_lossy().starts_with('-') {
            return Err(format!(
                "Opzione non riconosciuta: {}",
                arg.to_string_lossy()
            ));
        }
        if path.is_some() {
            return Err("Specifica un solo pacchetto alla volta".into());
        }
        path = Some(PathBuf::from(arg));
    }
    Ok((verbose, path))
}
fn main() -> eframe::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h")
    {
        println!("Uso: jpm [-v|--verbose] [pacchetto]\nMostra i dettagli nel terminale con -v o --verbose.");
        return Ok(());
    }
    let (verbose, path) = match parse_args(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\nUso: jpm [-v|--verbose] [pacchetto]");
            std::process::exit(2);
        }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("io.github.jonio.PackageManager")
        .with_inner_size([740., 370.])
        .with_resizable(false)
        .with_maximize_button(false);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let opts = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Jonio Package Manager",
        opts,
        Box::new(move |cc| Box::new(App::new(cc, verbose, path))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verbose_flag_and_package_can_appear_in_either_order() {
        let values = |items: &[&str]| {
            items
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        for args in [
            values(&["-v", "app.deb"]),
            values(&["app.deb", "--verbose"]),
        ] {
            let (verbose, path) = parse_args(args).unwrap();
            assert!(verbose);
            assert_eq!(path, Some(PathBuf::from("app.deb")));
        }
        assert_eq!(
            parse_args(values(&["--", "-v"])).unwrap().1,
            Some(PathBuf::from("-v"))
        );
        assert!(parse_args(values(&["--bad-option"])).is_err());
        assert!(parse_args(values(&["a.deb", "b.deb"])).is_err());
    }
    #[test]
    fn flatpak_install_command_respects_scope_and_bundle_path() {
        let path = Path::new("/tmp/app with spaces.flatpak");
        for (system, expected) in [(false, "--user"), (true, "--system")] {
            let command = flatpak_install_command(path, system);
            let args = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert_eq!(
                args,
                [
                    "install",
                    expected,
                    "--noninteractive",
                    "--bundle",
                    "--",
                    "/tmp/app with spaces.flatpak"
                ]
            );
        }
    }
    #[test]
    fn run_installer_tracks_success_failure_and_preserves_original_permissions() {
        let root = env::temp_dir().join(format!(
            "jpm run test {} {}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let terminal = root.join("fake terminal");
        fs::write(&terminal, "#!/bin/sh\nshift\nexec \"$@\"\n").unwrap();
        fs::set_permissions(&terminal, fs::Permissions::from_mode(0o755)).unwrap();
        let source = root.join("my installer.run");
        fs::write(&source, "#!/bin/sh\nprintf done > result.txt\nexit 0\n").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
        let (tx, _) = mpsc::channel();
        let package = prepare(source.clone(), &tx).unwrap();
        assert_eq!(package.kind.label(), ".run");
        assert_eq!(
            fs::metadata(&source).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert!(run_installer(&package, false, &terminal, &["-e"], &tx).is_ok());
        assert_eq!(fs::read_to_string(root.join("result.txt")).unwrap(), "done");
        let command = run_installer_command(&package, true, &terminal, &["-e"]);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[args.len() - 2], std::ffi::OsStr::new("pkexec"));
        fs::write(package.stage.join("installer.run"), "#!/bin/sh\nexit 17\n").unwrap();
        let error = run_installer(&package, false, &terminal, &["-e"], &tx).unwrap_err();
        assert!(error.contains("17"), "{error}");
        fs::remove_dir_all(&package.stage).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn run_installer_requires_exit_status_from_terminal() {
        let root = env::temp_dir().join(format!(
            "jpm-no-status-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let (tx, _) = mpsc::channel();
        let p = Package {
            stage: root.clone(),
            name: "test".into(),
            candidates: Vec::new(),
            icon: None,
            kind: Kind::Run,
            source: root.join("test.run"),
            flatpak: None,
        };
        assert!(run_installer(&p, false, Path::new("/bin/true"), &[], &tx).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn package_labels_match_the_actual_format() {
        for (filename, kind, expected) in [
            ("test.deb", Kind::Deb, "deb"),
            ("test.tar.gz", Kind::Tar, "tar.gz"),
            ("test.AppImage", Kind::AppImage, "AppImage"),
            ("test.flatpak", Kind::Flatpak, "Flatpak"),
            ("test.run", Kind::Run, ".run"),
        ] {
            assert_eq!(
                Kind::from_path(Path::new(filename)).unwrap().label(),
                expected
            );
            let package = Package {
                stage: PathBuf::new(),
                name: "test".into(),
                candidates: Vec::new(),
                icon: None,
                kind,
                source: PathBuf::from(filename),
                flatpak: None,
            };
            assert_eq!(candidate_label(&package, 0).as_deref(), Some(expected));
        }
        assert!(Kind::from_path(Path::new("test.zip")).is_none());
        assert!(window_icon().is_some_and(|icon| icon.width == 256
            && icon.height == 256
            && icon.rgba.iter().any(|&v| v != 0)));
    }
    #[test]
    fn desktop_exec_escapes_special_characters() {
        assert_eq!(quote(Path::new("/tmp/a b%\"$")), "\"/tmp/a b%%\\\"\\$\"");
    }
    #[test]
    fn appimage_is_prepared_without_running_it() {
        let dir = env::temp_dir().join(format!("jpm-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Test.AppImage");
        fs::write(&path, b"sample").unwrap();
        let (tx, _) = mpsc::channel();
        let p = prepare(path, &tx).unwrap();
        assert_eq!(p.candidates, vec![PathBuf::from("application.AppImage")]);
        assert_ne!(
            fs::metadata(p.stage.join(&p.candidates[0]))
                .unwrap()
                .permissions()
                .mode()
                & 0o111,
            0
        );
        fs::remove_dir_all(p.stage).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod datagrip_test {
    use super::*;
    #[test]
    #[ignore = "Richiede il pacchetto DataGrip scaricato localmente"]
    fn installs_real_datagrip_to_isolated_home() {
        let source = env::var_os("JPM_TEST_DATAGRIP").expect("JPM_TEST_DATAGRIP");
        let test_home = env::temp_dir().join(format!("jpm-datagrip-home-{}", std::process::id()));
        fs::create_dir_all(&test_home).unwrap();
        env::set_var("HOME", &test_home);
        let (tx, _) = mpsc::channel();
        let p = prepare(PathBuf::from(source), &tx).unwrap();
        assert_eq!(p.name, "DataGrip");
        assert!(p.candidates[0].ends_with("bin/datagrip"));
        assert!(p.icon.as_ref().unwrap().ends_with("bin/datagrip.svg"));
        install(&p, 0, false, &tx).unwrap();
        let dest = test_home.join(".local/share/jonio-apps/jonio-datagrip");
        assert!(dest.join(&p.candidates[0]).is_file());
        assert!(fs::read_to_string(
            test_home.join(".local/share/applications/jonio-datagrip.desktop")
        )
        .unwrap()
        .contains("bin/datagrip"));
        let jbr = fs::read_dir(dest.join("DataGrip-2026.3.0.1/jbr/legal/java.desktop")).unwrap();
        assert!(jbr.flatten().any(|e| e.file_type().unwrap().is_symlink()));
        fs::remove_dir_all(&p.stage).unwrap();
        fs::remove_dir_all(test_home).unwrap();
    }
}

#[cfg(test)]
mod local_package_tests {
    use super::*;
    #[test]
    #[ignore = "Richiede un bundle Flatpak locale"]
    fn reads_real_flatpak_bundle_without_installing() {
        let source = env::var_os("JPM_TEST_FLATPAK").expect("JPM_TEST_FLATPAK");
        let (tx, _) = mpsc::channel();
        let package = prepare(PathBuf::from(source), &tx).unwrap();
        assert_eq!(package.kind.label(), "Flatpak");
        let info = package.flatpak.as_ref().unwrap();
        assert_eq!(info.name, "io.podman_desktop.PodmanDesktop");
        assert!(info.is_app);
        assert!(package.icon.is_some());
        assert!(icon_texture(&egui::Context::default(), &package).is_some());
        fs::remove_dir_all(package.stage).unwrap();
    }
    #[test]
    #[ignore = "Richiede file di esempio locali"]
    fn detects_real_appimage_icon_and_deb_executables() {
        let (tx, _) = mpsc::channel();
        let image = prepare(
            PathBuf::from(env::var_os("JPM_TEST_APPIMAGE").unwrap()),
            &tx,
        )
        .unwrap();
        assert!(image.icon.is_some(), "icona AppImage non trovata");
        assert!(icon_texture(&egui::Context::default(), &image).is_some());
        fs::remove_dir_all(image.stage).unwrap();
        let deb = prepare(PathBuf::from(env::var_os("JPM_TEST_DEB").unwrap()), &tx).unwrap();
        assert!(!deb.candidates.is_empty(), "eseguibili Debian non trovati");
        assert!(deb.icon.is_some(), "icona Debian non trovata");
        fs::remove_dir_all(deb.stage).unwrap();
    }
}
