//! Library scanning, settings, RetroArch launching, installs and cover art. No UI code here.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

// Folder ids follow EmuDeck's Emulation/roms/<id> layout so existing setups just work.
const SYSTEMS_JSON: &str = include_str!("../systems.json");

#[derive(Serialize, Deserialize, Clone)]
pub struct System {
    pub id: String,
    pub name: String,
    pub exts: Vec<String>,
    /// RetroArch core; empty for systems that use a standalone emulator.
    #[serde(default)]
    pub core: String,
    /// Standalone emulator id (see EMULATORS); empty means RetroArch.
    #[serde(default)]
    pub standalone: String,
    /// Folder name on thumbnails.libretro.com.
    pub thumbs: String,
    /// BIOS files the core needs, relative to Emulation/bios.
    #[serde(default)]
    pub bios: Vec<String>,
    /// Other cores or standalone emulator ids a game can be set to use instead, on its game page.
    #[serde(default)]
    pub alts: Vec<String>,
    /// TheGamesDB platform id, so art searches only match this system's games; 0 searches every platform.
    #[serde(default)]
    pub tgdb: u32,
    /// LaunchBox Games DB platform name ("Nintendo Game Boy Advance"); empty if LaunchBox has none.
    #[serde(default)]
    pub launchbox: String,
}

impl System {
    /// The core or standalone emulator id games use unless set otherwise.
    pub fn default_emulator(&self) -> &str {
        if self.standalone.is_empty() { &self.core } else { &self.standalone }
    }
}

/// Settings for one game, made on its game page. Saved by the game's scanned path.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct GameOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A core or standalone emulator id instead of the system's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emulator: Option<String>,
    /// PC games: the program to start instead of the one found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

pub fn load_game_options() -> std::collections::HashMap<PathBuf, GameOptions> {
    std::fs::read(config_dir().join("games.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_game_options(options: &std::collections::HashMap<PathBuf, GameOptions>) -> Result<(), String> {
    // Games back at their defaults aren't kept.
    let kept: std::collections::HashMap<_, _> = options.iter().filter(|(_, o)| **o != GameOptions::default()).collect();
    write_atomic(&config_dir().join("games.json"), &serde_json::to_vec_pretty(&kept).unwrap())
}

/// Drops hidden games and uses the names set on game pages.
pub fn apply_game_options(games: &mut Vec<Game>, options: &std::collections::HashMap<PathBuf, GameOptions>) {
    games.retain(|g| !options.get(&g.path).is_some_and(|o| o.hidden));
    for game in games.iter_mut() {
        if let Some(name) = options.get(&game.path).and_then(|o| o.name.clone()) {
            game.name = name;
        }
    }
}

/// The system's BIOS files that aren't in Emulation/bios.
pub fn missing_bios<'a>(cfg: &Config, system: &'a System) -> Vec<&'a str> {
    let bios = emulation_dir(cfg).join("bios");
    system.bios.iter().filter(|f| !bios.join(f).is_file()).map(String::as_str).collect()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    pub roms_dir: PathBuf,
    /// Command that starts RetroArch, e.g. ["retroarch"] or ["flatpak", "run", "org.libretro.RetroArch"].
    pub retroarch_cmd: Vec<String>,
    pub cores_dir: PathBuf,
    /// Optional SteamGridDB API key, used for covers libretro-thumbnails doesn't have.
    #[serde(default)]
    pub steamgriddb_key: String,
    /// Optional TheGamesDB API key: retro box art, backgrounds and logos.
    #[serde(default)]
    pub thegamesdb_key: String,
    /// Standalone emulator programs picked in Settings, by emulator id.
    #[serde(default)]
    pub emulators: std::collections::HashMap<String, PathBuf>,
    /// The update version the user chose to skip; it isn't offered again.
    #[serde(default)]
    pub skipped_update: Option<String>,
    /// Leaves installed Steam games out of PC Games.
    #[serde(default)]
    pub hide_steam: bool,
    /// More folders to scan for PC games, besides roms/pc.
    #[serde(default)]
    pub pc_folders: Vec<PathBuf>,
    /// RomM server address and API token (Settings); empty means no server.
    #[serde(default)]
    pub romm_url: String,
    #[serde(default)]
    pub romm_token: String,
    /// Sync RetroArch saves with RomM (on unless turned off).
    #[serde(default = "yes")]
    pub romm_saves: bool,
    /// Show the running game as Discord Rich Presence (off unless turned on).
    #[serde(default)]
    pub discord: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone)]
pub struct Game {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
}

impl Game {
    /// Whether a lowercase search matches the file name or the cleaned title.
    pub fn matches(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.title().to_lowercase().contains(query)
    }

    /// The version or revision the file name carries, if any: "v0.4.0.3673", "Rev 1", "v1.1".
    pub fn version(&self) -> Option<String> {
        let n = self.name.as_str();
        if !n.contains(' ') {
            // Scene names put it before the site tag: Name.v0.4.0.3673.RexaGames.com, NameV3.2.5.ZeiGames.com.
            let b = n.as_bytes();
            let at = (1..b.len().saturating_sub(1)).find(|&i| b[i + 1].is_ascii_digit() && matches!(b[i], b'v' | b'V') && (b[i - 1].is_ascii_lowercase() || matches!(b[i - 1], b'.' | b'_' | b'-')))?;
            let ver: String = n[at + 1..].split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).next()?.to_owned();
            // The site tag ("ZeiGames.com") follows the digits after a dot; keep only the leading numeric parts.
            let parts: Vec<&str> = ver.split('.').take_while(|p| p.chars().next().is_some_and(|c| c.is_ascii_digit())).collect();
            return (!parts.is_empty()).then(|| format!("v{}", parts.join(".")));
        }
        // No-Intro style tags: "(Rev 1)", "(v1.1)", "[v1.2]".
        n.split(['(', '[']).skip(1).filter_map(|g| g.split([')', ']']).next()).find(|g| g.starts_with("Rev ") || (g.starts_with('v') && g[1..].starts_with(|c: char| c.is_ascii_digit()))).map(str::to_owned)
    }

    /// Display name: scene-release folder names ("AiSocietyV3.2.5.ZeiGames.com") become "Ai Society".
    /// Names with spaces are real titles and stay as they are.
    pub fn title(&self) -> String {
        let n = self.name.as_str();
        if n.contains(' ') {
            return n.to_owned();
        }
        let mut s = n;
        if s.len() > 4 && s.is_char_boundary(s.len() - 4) && s[s.len() - 4..].eq_ignore_ascii_case(".com") {
            s = &s[..s.len() - 4];
            if let Some((head, _)) = s.rsplit_once('.') {
                s = head;
            }
        }
        // Cut at the version: ".v0.4", "_v2" or CamelCase "V3".
        let chars: Vec<(usize, char)> = s.char_indices().collect();
        let cut = (1..chars.len().saturating_sub(1)).find(|&i| {
            let (prev, c, next) = (chars[i - 1].1, chars[i].1, chars[i + 1].1);
            next.is_ascii_digit() && ((c == 'v' && matches!(prev, '.' | '_' | '-')) || (c == 'V' && (prev.is_lowercase() || matches!(prev, '.' | '_' | '-'))))
        });
        if let Some(i) = cut {
            s = &s[..chars[i].0];
        }
        let mut out = String::new();
        let mut prev = ' ';
        for c in s.chars() {
            if matches!(c, '.' | '_') {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            } else {
                if c.is_uppercase() && prev.is_lowercase() {
                    out.push(' ');
                }
                out.push(c);
            }
            prev = c;
        }
        let out = out.trim();
        if out.is_empty() { n.to_owned() } else { out.to_owned() }
    }
}

pub fn systems() -> Vec<System> {
    serde_json::from_str(SYSTEMS_JSON).expect("systems.json is valid")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// Per-user settings folder: %APPDATA%\EmuHub, ~/Library/Application Support/EmuHub, or ~/.config/emuhub.
pub fn config_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("EmuHub")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/EmuHub")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("emuhub")
    }
}

/// Places an existing EmuDeck "Emulation" folder usually lives: home, then every drive (D:\, a Mac's
/// /Volumes/*, the Steam Deck's SD card under /run/media). Home first so a fresh setup stays there.
fn emulation_candidates(home: &Path) -> Vec<PathBuf> {
    let mut places = vec![home.to_path_buf()];
    if cfg!(target_os = "windows") {
        places.extend((b'C'..=b'Z').map(|d| PathBuf::from(format!("{}:\\", d as char))));
    } else {
        let subdirs = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
        places.extend(subdirs(Path::new("/Volumes")));
        // SteamOS mounts the SD card at /run/media/<card> or /run/media/<user>/<card>.
        for dir in subdirs(Path::new("/run/media")) {
            places.extend(subdirs(&dir));
            places.push(dir);
        }
    }
    places
}

/// The roms folder of the first existing Emulation folder, or a new one in home.
fn find_roms_dir(home: &Path, places: &[PathBuf]) -> PathBuf {
    places.iter().map(|p| p.join("Emulation").join("roms")).find(|r| r.is_dir()).unwrap_or_else(|| home.join("Emulation").join("roms"))
}

fn default_config(home: &Path) -> Config {
    let roms_dir = find_roms_dir(home, &emulation_candidates(home));
    let steamgriddb_key = String::new();
    if cfg!(target_os = "windows") {
        let ra = PathBuf::from(r"C:\RetroArch-Win64");
        Config { roms_dir, retroarch_cmd: vec![ra.join("retroarch.exe").display().to_string()], cores_dir: ra.join("cores"), steamgriddb_key, thegamesdb_key: String::new(), emulators: Default::default(), skipped_update: None, hide_steam: false, pc_folders: Vec::new(), romm_url: String::new(), romm_token: String::new(), romm_saves: true, discord: false }
    } else if cfg!(target_os = "macos") {
        Config {
            roms_dir,
            retroarch_cmd: vec!["/Applications/RetroArch.app/Contents/MacOS/RetroArch".into()],
            cores_dir: home.join("Library/Application Support/RetroArch/cores"),
            steamgriddb_key,
            thegamesdb_key: String::new(),
            emulators: Default::default(),
            skipped_update: None,
            hide_steam: false,
            pc_folders: Vec::new(),
            romm_url: String::new(),
            romm_token: String::new(),
            romm_saves: true,
            discord: false,
        }
    } else {
        // SteamOS/EmuDeck installs RetroArch as a Flatpak.
        Config {
            roms_dir,
            retroarch_cmd: vec!["flatpak".into(), "run".into(), "org.libretro.RetroArch".into()],
            cores_dir: home.join(".var/app/org.libretro.RetroArch/config/retroarch/cores"),
            steamgriddb_key,
            thegamesdb_key: String::new(),
            emulators: Default::default(),
            skipped_update: None,
            hide_steam: false,
            pc_folders: Vec::new(),
            romm_url: String::new(),
            romm_token: String::new(),
            romm_saves: true,
            discord: false,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg: Self = std::fs::read(config_dir().join("config.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| default_config(&home()));
        // A saved folder that's gone (an unplugged drive, the old default) gives way to one that exists.
        if !cfg.roms_dir.is_dir() {
            let found = find_roms_dir(&home(), &emulation_candidates(&home()));
            if found.is_dir() {
                cfg.roms_dir = found;
            }
        }
        cfg
    }
    pub fn save(&self) -> Result<(), String> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("config.json"), serde_json::to_vec_pretty(self).unwrap()).map_err(|e| e.to_string())
    }
}

/// Creates EmuDeck's layout: roms/<system>, bios/, plus tools/<emulator> and bios/<emulator> for each
/// standalone emulator. Safe to run again: existing folders and files are left alone.
pub fn create_folders(cfg: &Config) -> Result<(), String> {
    let emulation = emulation_dir(cfg);
    let mut dirs: Vec<PathBuf> = systems().into_iter().map(|s| cfg.roms_dir.join(&s.id)).collect();
    dirs.push(emulation.join("bios"));
    for emu in &EMULATORS {
        dirs.extend([emulator_dir(cfg, emu), emulation.join("bios").join(emu.id)]);
    }
    for dir in dirs {
        std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// The roms folder for a folder picked as the Emulation folder. A folder named "Emulation" or one that
/// already has roms/ is used as is (an existing EmuDeck copy); anything else gets an Emulation folder inside.
pub fn roms_dir_for(picked: &Path) -> PathBuf {
    let is_emulation = picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case("emulation")) || picked.join("roms").is_dir();
    if is_emulation { picked.join("roms") } else { picked.join("Emulation").join("roms") }
}

/// The Emulation folder (parent of roms/), shown in Settings.
pub fn emulation_folder(cfg: &Config) -> PathBuf {
    emulation_dir(cfg)
}

/// Where EmuHub looks for (and suggests unzipping) a standalone emulator: Emulation/tools/<id>.
pub fn emulator_dir(cfg: &Config, emu: &Emulator) -> PathBuf {
    emulation_dir(cfg).join("tools").join(emu.id)
}

/// Shows a folder in Explorer, Finder or the Linux file manager.
/// The .app bundle a macOS program lives in, e.g. /Applications/RetroArch.app for .../Contents/MacOS/RetroArch.
fn app_bundle(exe: &Path) -> Option<&Path> {
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
}

/// A command that starts a program. On macOS a program inside a .app is opened through `open`, like the
/// Finder does, so it comes to the front; started directly it opens behind EmuHub. Add arguments as usual.
fn start(exe: &Path) -> Command {
    match app_bundle(exe).filter(|_| cfg!(target_os = "macos")) {
        Some(bundle) => {
            // -n: a fresh copy, so the game arguments are used even if the app is already open.
            // -W: `open` waits until the app quits, so EmuHub can tell a game is still running.
            let mut command = Command::new("open");
            command.arg("-n").arg("-W").arg("-a").arg(bundle).arg("--args");
            command
        }
        None => Command::new(exe),
    }
}

/// Opens a web page in the default browser.
/// Linux: adds EmuHub to the app menu (Hyprland/wofi/rofi, KDE, GNOME all read ~/.local/share/applications).
/// Points at the AppImage when run from one, so moving the file and relaunching fixes the entry.
pub fn add_to_app_menu() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()) else { return };
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"));
    let icon = data.join("icons/hicolor/512x512/apps/emuhub.png");
    let desktop = data.join("applications/emuhub.desktop");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=EmuHub\nComment=Emulation hub: library, setup and controller navigation\nExec=\"{}\"\nIcon={}\nCategories=Game;Emulator;\nTerminal=false\nStartupWMClass=emuhub\n",
        exe.display(),
        icon.display()
    );
    if !icon.exists() {
        let _ = write_atomic(&icon, include_bytes!("../assets/emuhub.png"));
    }
    if std::fs::read_to_string(&desktop).ok().as_deref() != Some(entry.as_str()) {
        let _ = write_atomic(&desktop, entry.as_bytes());
    }
}

pub fn open_url(url: &str) -> Result<(), String> {
    open_folder(Path::new(url))
}

pub fn open_folder(dir: &Path) -> Result<(), String> {
    let opener = if cfg!(target_os = "windows") { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    Command::new(opener).arg(dir).spawn().map(|_| ()).map_err(|e| format!("Could not open {}: {e}", dir.display()))
}

pub fn scan(roms_dir: &Path, systems: &[System]) -> Vec<Game> {
    let mut games = Vec::new();
    for s in systems {
        scan_dir(&roms_dir.join(&s.id), s, &mut games);
    }
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    games
}

/// Walks a system folder and its subfolders. A folder with an .m3u playlist is one multi-disc
/// game, so its .cue/.chd discs aren't listed separately.
fn scan_dir(dir: &Path, system: &System, games: &mut Vec<Game>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    let ext_of = |p: &Path| p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let has_playlist = paths.iter().any(|p| ext_of(p) == "m3u");
    for path in paths {
        if path.is_dir() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            if !["dlc", "updates", "update"].contains(&name.as_str()) {
                scan_dir(&path, system, games);
            }
            continue;
        }
        let ext = ext_of(&path);
        if path.is_file() && system.exts.contains(&ext) && (!has_playlist || ext == "m3u") {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            // No-Intro sets include BIOS dumps named "[BIOS] ..."; they aren't games.
            if name.to_lowercase().starts_with("[bios]") {
                continue;
            }
            games.push(Game { system: system.id.clone(), name, path });
        }
    }
}

fn core_file(core: &str) -> String {
    let suffix = if cfg!(target_os = "windows") { "dll" } else if cfg!(target_os = "macos") { "dylib" } else { "so" };
    format!("{core}_libretro.{suffix}")
}

/// A running emulator, so EmuHub can tell when it's still open and close it on Share+Options.
pub struct Running {
    child: std::process::Child,
    /// Standalone emulators are closed by EmuHub; RetroArch handles the combo itself (and saves first).
    close_on_combo: bool,
    /// The game being played, for its play time; None when RetroArch was opened on its own.
    game: Option<PathBuf>,
    started: std::time::Instant,
    /// PC games: the game counts as open while any program from this folder runs, like Playnite's
    /// folder tracking. Covers launchers and shortcuts that exit once the real game starts.
    folder: Option<PathBuf>,
    /// When the folder was last checked and whether a program from it was running.
    folder_check: Option<(std::time::Instant, bool)>,
}

/// Whether any running program's file is inside `folder`.
fn program_running_in(folder: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
    system.processes().values().any(|p| p.exe().is_some_and(|exe| exe.starts_with(folder)))
}

/// A folder narrow enough to stand for one game: not a drive root or a top-level folder like C:\Games.
fn game_folder(program: &Path) -> Option<PathBuf> {
    let dir = program.parent()?;
    (dir.components().count() >= 3).then(|| dir.to_path_buf())
}

/// How long a launcher gets to start the game before the folder check can end the session.
const LAUNCH_GRACE: std::time::Duration = std::time::Duration::from_secs(30);
/// Listing every process takes tens of milliseconds, so the folder is checked this often at most.
const FOLDER_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

impl Running {
    fn new(child: std::process::Child, close_on_combo: bool, game: Option<PathBuf>) -> Self {
        Running { child, close_on_combo, game, started: std::time::Instant::now(), folder: None, folder_check: None }
    }

    pub fn is_open(&mut self) -> bool {
        if matches!(self.child.try_wait(), Ok(None)) {
            return true;
        }
        let Some(folder) = &self.folder else { return false };
        if self.started.elapsed() < LAUNCH_GRACE {
            return true;
        }
        match self.folder_check {
            Some((at, running)) if at.elapsed() < FOLDER_CHECK_EVERY => running,
            _ => {
                let running = program_running_in(folder);
                self.folder_check = Some((std::time::Instant::now(), running));
                running
            }
        }
    }

    pub fn game(&self) -> Option<&Path> {
        self.game.as_deref()
    }

    /// Adds this session to the game's play time. Call once, after the emulator closed.
    pub fn record_playtime(&self) {
        if let Some(game) = &self.game {
            let mut times = load_playtime();
            *times.entry(game.clone()).or_default() += self.started.elapsed().as_secs();
            // Best effort, like the history: a failed write only loses this session.
            let _ = write_atomic(&config_dir().join("playtime.json"), &serde_json::to_vec(&times).unwrap());
        }
    }

    /// Asks the emulator to close, like clicking its window's X (not a force-quit, so it can save).
    pub fn close(&self) {
        if !self.close_on_combo {
            return;
        }
        let pid = self.child.id().to_string();
        let _ = if cfg!(target_os = "windows") {
            Command::new("taskkill").args(["/PID", &pid]).output()
        } else {
            Command::new("kill").args(["-TERM", &pid]).output()
        };
    }
}

/// NES light-gun games. They run in FCEUmm instead of the system's core: it draws a crosshair
/// for the Zapper (Mesen shows nothing to aim with), and port 2 is set to the Zapper.
const ZAPPER_GAMES: &[&str] = &[
    "duck hunt", "hogan's alley", "wild gunman", "gumshoe", "freedom force", "operation wolf",
    "the adventures of bayou billy", "baby boomer", "barker bill's trick shooting", "chiller",
    "mechanized attack", "shooting range", "to the earth", "lone ranger", "laser invasion", "track & field ii",
];
const ZAPPER_CORE: &str = "fceumm";
/// FCEUmm's Zapper device: RETRO_DEVICE_SUBCLASS(RETRO_DEVICE_MOUSE, 0).
const ZAPPER_DEVICE: &str = "258";

fn zapper_game(game: &Game) -> bool {
    let name = game.name.to_lowercase();
    game.system == "nes" && ZAPPER_GAMES.iter().any(|z| name.starts_with(z))
}

/// Starts a game in RetroArch or its standalone emulator.
pub fn launch(cfg: &Config, game: &Game) -> Result<Running, String> {
    let options = load_game_options().remove(&game.path).unwrap_or_default();
    if game.system == PC {
        return if steam_appid(game).is_some() { launch_steam(game) } else { launch_pc(game, options.program.as_deref()) };
    }
    let sys = systems().into_iter().find(|s| s.id == game.system).ok_or("unknown system")?;
    let choice = options.emulator.clone().unwrap_or_else(|| sys.default_emulator().to_owned());
    if let Some(emu) = emulator(&choice) {
        let mut running = launch_standalone(cfg, emu, game)?;
        running.game = Some(game.path.clone());
        record_play(game);
        return Ok(running);
    }
    if choice == "melondsds" {
        for dir in retroarch_save_dirs(cfg) {
            // Best effort: a failed copy only means the game starts without its old save.
            let _ = move_melonds_save(&dir, game);
        }
    }
    // A core picked on the game page wins over the Zapper core.
    let zapper = options.emulator.is_none() && zapper_game(game);
    let core = cfg.cores_dir.join(core_file(if zapper { ZAPPER_CORE } else { &choice }));
    if !core.exists() {
        return Err(format!("Core not found: {}. Use Settings → Install cores.", core.display()));
    }
    let child = retroarch(cfg, zapper)?.arg("-L").arg(core).arg(&game.path).spawn().map_err(|e| format!("Could not start RetroArch: {e}"))?;
    record_play(game);
    Ok(Running::new(child, false, Some(game.path.clone())))
}

/// Folders RetroArch may keep saves in: EmuDeck's (retroarch_overrides points there when it exists),
/// then RetroArch's default next to its config.
// shortcut: a savefile_directory changed in RetroArch's own settings isn't read; parse retroarch.cfg if people hit that.
pub(crate) fn retroarch_save_dirs(cfg: &Config) -> Vec<PathBuf> {
    let mut dirs = vec![emulation_dir(cfg).join("saves/retroarch/saves")];
    if let Some(exe) = cfg.retroarch_cmd.first().map(Path::new).filter(|p| p.is_absolute()) {
        dirs.extend(exe.parent().map(|d| d.join("saves")));
    }
    dirs.push(home().join(".var/app/org.libretro.RetroArch/config/retroarch/saves"));
    dirs.push(home().join(".config/retroarch/saves"));
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

/// The old melonDS core saved to melonDS/<game>.sav; melonDS DS reads melonDS DS/<game>.srm. Both are raw
/// DS save data, so the old save is copied over once. Never overwrites a melonDS DS save.
fn move_melonds_save(saves: &Path, game: &Game) -> Result<(), String> {
    let stem = game.path.file_stem().unwrap_or_default().to_string_lossy();
    let (old, new) = (saves.join("melonDS").join(format!("{stem}.sav")), saves.join("melonDS DS").join(format!("{stem}.srm")));
    if old.is_file() && !new.exists() {
        std::fs::create_dir_all(new.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::copy(&old, &new).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// RetroArch, fullscreen, with EmuHub's settings for this run (see retroarch_overrides).
fn retroarch(cfg: &Config, zapper: bool) -> Result<Command, String> {
    let (exe, args) = cfg.retroarch_cmd.split_first().ok_or("RetroArch command is empty")?;
    let file = config_dir().join("retroarch-overrides.cfg");
    // Always set port 2: RetroArch saves it on exit, and the Zapper's id means something else to other cores.
    let mut port2 = format!("input_libretro_device_p2 = \"{}\"
", if zapper { ZAPPER_DEVICE } else { "1" });
    if zapper {
        // Player 2 reads the trigger from mouse 1 by default, which doesn't exist with one mouse.
        port2 += "input_player2_mouse_index = \"0\"
input_player2_gun_trigger_mbtn = \"1\"
";
    }
    write_atomic(&file, (retroarch_overrides(&cfg.roms_dir) + &port2).as_bytes())?;
    let mut command = start(Path::new(exe));
    command.args(args).arg("--fullscreen").arg("--appendconfig").arg(file);
    Ok(command)
}

// ---- Steam -----------------------------------------------------------------

/// The systems.json id for PC games: installed Steam games (their path is the game's appmanifest_<appid>.acf),
/// plus programs and shortcuts in roms/pc and the folders picked in Settings.
pub const PC: &str = "pc";

/// Files that are a PC game on their own.
const PC_EXTS: [&str; 5] = ["exe", "lnk", "url", "desktop", "appimage"];

/// Steam's own folder, holding steamapps/libraryfolders.vdf.
fn steam_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        // shortcut: Steam's default folder only; read HKCU\Software\Valve\Steam\SteamPath if people install it elsewhere.
        PathBuf::from(r"C:\Program Files (x86)\Steam")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Steam")
    } else {
        home().join(".local/share/Steam")
    }
}

/// Every value of `key` in a Valve KeyValues (.vdf/.acf) file, e.g. each library's "path".
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.trim().split('"').collect();
            // A key-value line splits into ["", key, gap, value, ""].
            (parts.len() == 5 && parts[1] == key).then(|| parts[3].replace(r"\\", r"\"))
        })
        .collect()
}

/// Installed Steam games from every Steam library, without Steam's own tools (Proton, runtimes, redistributables).
pub fn steam_games() -> Vec<Game> {
    let Ok(folders) = std::fs::read_to_string(steam_dir().join("steamapps/libraryfolders.vdf")) else { return Vec::new() };
    let mut games = Vec::new();
    for library in vdf_values(&folders, "path") {
        let Ok(entries) = std::fs::read_dir(Path::new(&library).join("steamapps")) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            if !(file.starts_with("appmanifest_") && file.ends_with(".acf")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Some(name) = vdf_values(&text, "name").into_iter().next() else { continue };
            if ["Proton", "Steam Linux Runtime", "Steamworks"].iter().any(|tool| name.starts_with(tool)) {
                continue;
            }
            games.push(Game { system: PC.to_owned(), name, path });
        }
    }
    games
}

/// Every PC game: Steam's (unless hidden), then roms/pc and the picked folders. In those folders a loose
/// program or shortcut is a game, and so is each subfolder (a copied game), started by its main .exe.
pub fn pc_games(cfg: &Config) -> Vec<Game> {
    let mut games = if cfg.hide_steam { Vec::new() } else { steam_games() };
    let cache_file = config_dir().join("pc_exes.json");
    let mut cached: std::collections::HashMap<PathBuf, PathBuf> = std::fs::read(&cache_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut changed = false;
    for folder in std::iter::once(cfg.roms_dir.join(PC)).chain(cfg.pc_folders.iter().cloned()) {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if path.is_dir() {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                // Walking a big game folder for its .exe takes seconds, so the answer is remembered.
                // shortcut: a cached .exe is kept while it exists; delete pc_exes.json to look again.
                let found = cached.get(&path).filter(|e| e.is_file()).cloned().or_else(|| main_exe(&path));
                if let Some(exe) = &found {
                    changed |= cached.insert(path.clone(), exe.clone()).as_ref() != Some(exe);
                }
                if let Some(exe) = found {
                    games.push(Game { system: PC.to_owned(), name, path: exe });
                }
            } else if PC_EXTS.contains(&ext.as_str()) {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                games.push(Game { system: PC.to_owned(), name, path });
            }
        }
    }
    if changed {
        let _ = write_atomic(&cache_file, &serde_json::to_vec(&cached).unwrap());
    }
    games
}

/// A game folder's main program: .exe files up to two folders deep, minus installers and helpers;
/// one named like the folder wins, else the biggest.
// shortcut: Windows .exe only; Linux-native game folders need a shortcut in roms/pc.
fn main_exe(dir: &Path) -> Option<PathBuf> {
    const SKIP: [&str; 12] = ["unins", "setup", "install", "redist", "vc_", "dxsetup", "crash", "prereq", "dotnet", "directx", "helper", "update"];
    let squash = |s: &str| s.to_lowercase().replace([' ', '-', '_'], "");
    let folder = squash(&dir.file_name()?.to_string_lossy());
    let mut exes = Vec::new();
    let mut dirs = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = dirs.pop() {
        for path in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.is_dir() && depth < 2 {
                dirs.push((path, depth + 1));
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
                if !SKIP.iter().any(|s| stem.contains(s)) {
                    let size = path.metadata().map_or(0, |m| m.len());
                    exes.push((squash(&stem) == folder, size, path));
                }
            }
        }
    }
    exes.into_iter().max_by_key(|(named, size, _)| (*named, *size)).map(|(_, _, path)| path)
}

/// Starts a PC game: a program directly (from its own folder, so it finds its files), anything else with the system opener.
/// `chosen` is a program picked on the game page instead of the one found. A .lnk shortcut to a program
/// starts that program directly, so it's tracked like one.
fn launch_pc(game: &Game, chosen: Option<&Path>) -> Result<Running, String> {
    let path = chosen.unwrap_or(&game.path);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let shortcut = (ext == "lnk").then(|| std::fs::read(path).ok().and_then(|b| parse_lnk(&b))).flatten();
    let (program, args, dir) = match shortcut {
        Some(link) => (Some(link.target), link.args, link.dir),
        None if (cfg!(target_os = "windows") && ext == "exe") || ext == "appimage" => (Some(path.to_path_buf()), String::new(), None),
        None => (None, String::new(), None),
    };
    let child = match &program {
        Some(program) => {
            let mut command = Command::new(program);
            command.current_dir(dir.as_deref().or(program.parent()).unwrap_or(Path::new(".")));
            // A shortcut's arguments are one Windows command line; passed as-is so its quoting survives.
            #[cfg(windows)]
            std::os::windows::process::CommandExt::raw_arg(&mut command, &args);
            #[cfg(not(windows))]
            command.args(args.split_whitespace());
            command.spawn()
        }
        None => {
            let opener = if cfg!(target_os = "windows") { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            Command::new(opener).arg(path).spawn()
        }
    }
    .map_err(|e| format!("Could not start {}: {e}", game.name))?;
    record_play(game);
    // shortcut: .url and other links have no folder to watch, so their play time isn't tracked.
    let mut running = Running::new(child, program.is_some(), program.is_some().then(|| game.path.clone()));
    running.folder = program.as_deref().and_then(game_folder);
    Ok(running)
}

/// What a Windows .lnk shortcut starts.
#[derive(Debug, PartialEq)]
struct Link {
    target: PathBuf,
    args: String,
    dir: Option<PathBuf>,
}

/// Reads a .lnk file (MS-SHLLINK): the target from LinkInfo's local path, then the working folder and
/// arguments from the string section. None for links without a local path (shell folders, URLs).
fn parse_lnk(bytes: &[u8]) -> Option<Link> {
    let u16_at = |i: usize| bytes.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if u32_at(0)? != 0x4c {
        return None;
    }
    let flags = u32_at(0x14)?;
    let unicode = flags & 0x80 != 0;
    let mut pos = 0x4c;
    if flags & 0x1 != 0 {
        pos += 2 + u16_at(pos)?; // LinkTargetIDList
    }
    if flags & 0x2 == 0 {
        return None;
    }
    let info = pos;
    let info_size = u32_at(info)?;
    let header_size = u32_at(info + 4)?;
    // Unicode path when the header has one (size >= 0x24), else the ANSI one.
    let target = if header_size >= 0x24 {
        utf16_z(bytes, info + u32_at(info + 0x1c)?)?
    } else {
        let start = info + u32_at(info + 0x10)?;
        let end = start + bytes.get(start..)?.iter().position(|&b| b == 0)?;
        String::from_utf8_lossy(&bytes[start..end]).into_owned()
    };
    pos = info + info_size;
    // StringData, in this order: NAME, RELATIVE_PATH, WORKING_DIR, ARGUMENTS.
    let mut strings = [None, None, None, None];
    for (i, flag) in [0x4, 0x8, 0x10, 0x20].into_iter().enumerate() {
        if flags & flag == 0 {
            continue;
        }
        let count = u16_at(pos)?;
        pos += 2;
        let len = if unicode { count * 2 } else { count };
        let raw = bytes.get(pos..pos + len)?;
        strings[i] = Some(if unicode {
            String::from_utf16_lossy(&raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
        } else {
            String::from_utf8_lossy(raw).into_owned()
        });
        pos += len;
    }
    let [_, _, dir, args] = strings;
    (!target.is_empty()).then(|| Link { target: PathBuf::from(target), args: args.unwrap_or_default(), dir: dir.filter(|d| !d.is_empty()).map(PathBuf::from) })
}

/// A NUL-terminated UTF-16 string starting at `start`.
fn utf16_z(bytes: &[u8], start: usize) -> Option<String> {
    let units: Vec<u16> = bytes.get(start..)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    Some(String::from_utf16_lossy(&units))
}

/// The Steam app id from a Steam game's path (appmanifest_413150.acf → 413150).
pub fn steam_appid(game: &Game) -> Option<String> {
    if !game.path.extension().is_some_and(|e| e == "acf") {
        return None;
    }
    let stem = game.path.file_stem()?.to_str()?;
    stem.strip_prefix("appmanifest_").map(str::to_owned)
}

/// Asks Steam to start the game. Steam keeps its own play time (see steam_play_stats), so EmuHub only
/// watches the game's install folder to know it's still running.
fn launch_steam(game: &Game) -> Result<Running, String> {
    let appid = steam_appid(game).ok_or("Not a Steam game")?;
    let opener = if cfg!(target_os = "windows") { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let child = Command::new(opener).arg(format!("steam://rungameid/{appid}")).spawn().map_err(|e| format!("Could not start Steam: {e}"))?;
    record_play(game);
    let mut running = Running::new(child, false, None);
    // appmanifest_<id>.acf sits in steamapps/; the game is in steamapps/common/<installdir>.
    let installdir = std::fs::read_to_string(&game.path).ok().and_then(|t| vdf_values(&t, "installdir").into_iter().next());
    running.folder = installdir.and_then(|d| Some(game.path.parent()?.join("common").join(d)));
    Ok(running)
}

/// Steam's own play time and last played time per app id, in seconds and unix seconds, from every
/// account's localconfig.vdf (the account that played it last wins).
pub fn steam_play_stats() -> std::collections::HashMap<String, (u64, u64)> {
    let mut stats: std::collections::HashMap<String, (u64, u64)> = std::collections::HashMap::new();
    for user in std::fs::read_dir(steam_dir().join("userdata")).into_iter().flatten().flatten() {
        let Ok(text) = std::fs::read_to_string(user.path().join("config/localconfig.vdf")) else { continue };
        for (appid, minutes, last) in parse_steam_play(&text) {
            let entry = stats.entry(appid).or_default();
            if last >= entry.1 {
                *entry = (minutes * 60, last);
            }
        }
    }
    stats
}

/// (app id, minutes played, last played) from localconfig.vdf: an app's block starts with a line holding just
/// its quoted id, and holds "playtime" and "LastPlayed" values.
fn parse_steam_play(text: &str) -> Vec<(String, u64, u64)> {
    let mut found: Vec<(String, u64, u64)> = Vec::new();
    let mut app: Option<String> = None;
    for line in text.lines() {
        let parts: Vec<&str> = line.trim().split('"').collect();
        match parts.as_slice() {
            ["", id, ""] if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => app = Some(id.to_string()),
            ["", key, _, value, ""] => {
                let Some(id) = &app else { continue };
                let Ok(value) = value.parse::<u64>() else { continue };
                if found.last().is_none_or(|(last, _, _)| last != id) {
                    found.push((id.clone(), 0, 0));
                }
                let entry = found.last_mut().unwrap();
                if key.eq_ignore_ascii_case("playtime") {
                    entry.1 = value;
                } else if key.eq_ignore_ascii_case("LastPlayed") {
                    entry.2 = value;
                }
            }
            _ => {}
        }
    }
    found.retain(|(_, minutes, last)| *minutes > 0 || *last > 0);
    found
}

// ---- standalone emulators --------------------------------------------------

/// An emulator that runs on its own instead of as a RetroArch core (systems.json "standalone").
pub struct Emulator {
    pub id: &'static str,
    pub name: &'static str,
    /// Official site, opened from Settings. EmuHub doesn't download these: some face takedowns,
    /// and unofficial mirrors aren't safe to fetch automatically.
    pub site: &'static str,
    exe: &'static str,
    /// Arguments before the game path.
    args: &'static [&'static str],
}

pub const EMULATORS: [Emulator; 8] = [
    Emulator { id: "eden", name: "Eden", site: "https://eden-emu.dev", exe: "eden", args: &["-f", "-g"] },
    Emulator { id: "pcsx2", name: "PCSX2", site: "https://pcsx2.net", exe: "pcsx2-qt", args: &["-batch", "-fullscreen", "--"] },
    Emulator { id: "dolphin", name: "Dolphin", site: "https://dolphin-emu.org", exe: "Dolphin", args: &["-b", "-e"] },
    Emulator { id: "ppsspp", name: "PPSSPP", site: "https://www.ppsspp.org", exe: if cfg!(target_os = "windows") { "PPSSPPWindows64" } else { "PPSSPPSDL" }, args: &["--fullscreen"] },
    Emulator { id: "cemu", name: "Cemu", site: "https://cemu.info", exe: "Cemu", args: &["-f", "-g"] },
    Emulator { id: "azahar", name: "Azahar", site: "https://azahar-emu.org", exe: "azahar", args: &["-f"] },
    Emulator { id: "xemu", name: "xemu", site: "https://xemu.app", exe: "xemu", args: &["-full-screen", "-dvd_path"] },
    // shortcut: only .iso games; installed folder games (PS3_GAME/USRDIR/EBOOT.BIN) need their own scan case.
    Emulator { id: "rpcs3", name: "RPCS3", site: "https://rpcs3.net", exe: "rpcs3", args: &["--no-gui"] },
];

pub fn emulator(id: &str) -> Option<&'static Emulator> {
    EMULATORS.iter().find(|e| e.id == id)
}

/// The folder holding roms/, bios/, tools/ (EmuDeck's "Emulation" folder).
pub(crate) fn emulation_dir(cfg: &Config) -> PathBuf {
    cfg.roms_dir.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// The emulator's program: the one picked in Settings, else the usual install places, else PATH.
pub fn find_emulator(cfg: &Config, emu: &Emulator) -> Option<PathBuf> {
    if let Some(picked) = cfg.emulators.get(emu.id).filter(|p| p.is_file()) {
        return Some(picked.clone());
    }
    let exe = if cfg!(target_os = "windows") { format!("{}.exe", emu.exe) } else { emu.exe.to_owned() };
    let mut places = vec![emulator_dir(cfg, emu).join(&exe)];
    if cfg!(target_os = "windows") {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            places.push(PathBuf::from(local).join("Programs").join(emu.id).join(&exe));
        }
    } else if cfg!(target_os = "macos") {
        // The program inside the bundle isn't always named like the Windows exe (PCSX2.app has "PCSX2").
        let macos = PathBuf::from(format!("/Applications/{}.app/Contents/MacOS", emu.name));
        places.extend(std::fs::read_dir(macos).into_iter().flatten().flatten().map(|e| e.path()));
    } else if let Ok(entries) = std::fs::read_dir(home().join("Applications")) {
        // EmuDeck keeps AppImages like ~/Applications/Eden-x86_64.AppImage.
        places.extend(entries.flatten().map(|e| e.path()).filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            name.starts_with(emu.id) && name.ends_with(".appimage")
        }));
    }
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).map(|dir| dir.join(&exe)));
    }
    places.into_iter().find(|p| p.is_file())
}

/// Eden's data folder: "user" next to the program in portable mode, else the per-user folder.
fn eden_user_dir(exe: &Path) -> PathBuf {
    let portable = exe.parent().unwrap_or(Path::new("")).join("user");
    if portable.is_dir() {
        portable
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("eden")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/eden")
    } else {
        home().join(".local/share/eden")
    }
}

/// Like EmuDeck: copies the user's own keys and firmware from Emulation/bios/eden into Eden if it has none yet.
fn prepare_eden(cfg: &Config, exe: &Path) -> Result<(), String> {
    let bios = emulation_dir(cfg).join("bios").join("eden");
    let user = eden_user_dir(exe);
    for keys in ["prod.keys", "title.keys"] {
        let (from, to) = (bios.join(keys), user.join("keys").join(keys));
        if from.is_file() && !to.exists() {
            std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::copy(&from, &to).map_err(|e| format!("Could not copy {keys}: {e}"))?;
        }
    }
    let registered = user.join("nand/system/Contents/registered");
    let has_firmware = std::fs::read_dir(&registered).is_ok_and(|mut d| d.next().is_some());
    let mut zips: Vec<PathBuf> = std::fs::read_dir(&bios)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase().starts_with("firmware") && p.extension().is_some_and(|e| e == "zip"))
        .collect();
    zips.sort(); // shortcut: picks the last by name, which is the newest for EmuDeck's "Firmware.X.Y.Z.zip" names
    if let (false, Some(zip)) = (has_firmware, zips.last()) {
        let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&registered).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            // Keep only the file name so nothing in the archive can write outside the firmware folder.
            let Some(name) = Path::new(entry.name()).file_name().map(|n| n.to_owned()) else { continue };
            if entry.is_dir() {
                continue;
            }
            let mut out = std::fs::File::create(registered.join(name)).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn launch_standalone(cfg: &Config, emu: &Emulator, game: &Game) -> Result<Running, String> {
    let exe = find_emulator(cfg, emu).ok_or_else(|| format!("{} isn't installed. Get it in Settings → Emulators, then choose its program.", emu.name))?;
    if emu.id == "eden" {
        prepare_eden(cfg, &exe)?;
    }
    let child = start(&exe).args(emu.args).arg(&game.path).spawn().map_err(|e| format!("Could not start {}: {e}", emu.name))?;
    // On macOS the child is `open -W` (it waits for the app), so closing it wouldn't close the emulator.
    // shortcut: the combo doesn't close macOS standalone emulators; quit the app by bundle id if needed.
    let mac_app = cfg!(target_os = "macos") && app_bundle(&exe).is_some();
    Ok(Running::new(child, !mac_app, None))
}

// ---- play history ----------------------------------------------------------

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// When each game was last played (unix seconds), keyed by its file path.
pub fn load_history() -> std::collections::HashMap<PathBuf, u64> {
    std::fs::read(config_dir().join("history.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn record_play(game: &Game) {
    let mut history = load_history();
    history.insert(game.path.clone(), now());
    // Best effort: a failed write only loses the "Continue Playing" order.
    let _ = write_atomic(&config_dir().join("history.json"), &serde_json::to_vec(&history).unwrap());
}

/// Seconds played per game, keyed by its file path.
pub fn load_playtime() -> std::collections::HashMap<PathBuf, u64> {
    std::fs::read(config_dir().join("playtime.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// "2h 15m played", "40m played", "Under 1m played", or None if never played.
pub fn playtime_text(secs: u64) -> Option<String> {
    match (secs / 3600, secs / 60 % 60) {
        _ if secs == 0 => None,
        (0, 0) => Some("Under 1m played".into()),
        (0, m) => Some(format!("{m}m played")),
        (h, m) => Some(format!("{h}h {m}m played")),
    }
}

/// Favorite games, by file path.
pub fn load_favorites() -> std::collections::HashSet<PathBuf> {
    std::fs::read(config_dir().join("favorites.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_favorites(favorites: &std::collections::HashSet<PathBuf>) -> Result<(), String> {
    write_atomic(&config_dir().join("favorites.json"), &serde_json::to_vec(favorites).unwrap())
}

/// "35 seconds ago", "5 days ago".
pub fn ago(when: u64) -> String {
    let secs = now().saturating_sub(when);
    let (n, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        86400..2_592_000 => (secs / 86400, "day"),
        2_592_000..31_536_000 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// RetroArch settings for this launch only: use EmuDeck's bios and save folders next to roms/ when they exist,
/// so BIOS files and saves copied from a Steam Deck work without moving anything.
fn retroarch_overrides(roms_dir: &Path) -> String {
    // Share+Options (Select+Start) quits right away; RetroArch then writes saves before closing.
    // 4 is RetroArch's "Start + Select" combo.
    let mut text = String::from("input_quit_gamepad_combo = \"4\"\nquit_press_twice = \"false\"\n");
    // Intel Macs stutter on Vulkan (MoltenVK) and on RetroArch's Metal driver; glcore ran smoothly on a 2017 MacBook.
    // Threaded video stays off: macOS OpenGL must draw on the main thread, and RetroArch crashed with it on.
    if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        text += "video_driver = \"glcore\"\nvideo_threaded = \"false\"\n";
    }
    let Some(emulation) = roms_dir.parent() else { return text };
    for (key, rel) in [
        ("system_directory", "bios"),
        ("savefile_directory", "saves/retroarch/saves"),
        ("savestate_directory", "saves/retroarch/states"),
    ] {
        let dir = emulation.join(rel);
        if dir.is_dir() {
            text += &format!("{key} = \"{}\"\n", dir.display());
        }
    }
    text
}

/// Path on buildbot.libretro.com for this OS and CPU.
fn buildbot_platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => "windows/x86_64",
        ("macos", "aarch64") => "apple/osx/arm64",
        ("macos", _) => "apple/osx/x86_64",
        // shortcut: ARM Linux (e.g. Raspberry Pi) not handled; add its buildbot path if needed.
        _ => "linux/x86_64",
    }
}

pub(crate) fn download(url: &str, auth: Option<&str>) -> Result<Vec<u8>, String> {
    // One shared agent keeps connections open between covers, saving a TLS handshake each.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let mut req = AGENT.get_or_init(ureq::Agent::new).get(url);
    if let Some(auth) = auth {
        req = req.set("Authorization", auth);
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut req.call().map_err(|e| e.to_string())?.into_reader(), &mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Writes through a temp file so a failed download never leaves a half-written file behind.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Every core systems.json lists, alternates included, for the Cores list.
pub fn all_cores() -> Vec<String> {
    let mut cores = needed_cores();
    cores.extend(systems().into_iter().flat_map(|s| s.alts).filter(|a| emulator(a).is_none()));
    cores.sort();
    cores.dedup();
    cores
}

/// Every core systems.json needs, without duplicates.
pub fn needed_cores() -> Vec<String> {
    let mut cores: Vec<String> = systems().into_iter().map(|s| s.core).filter(|c| !c.is_empty()).collect();
    cores.push(ZAPPER_CORE.to_owned());
    cores.sort();
    cores.dedup();
    cores
}

/// Returns (missing, total) core counts for the Settings page.
pub fn core_status(cfg: &Config) -> (usize, usize) {
    let cores = needed_cores();
    let missing = cores.iter().filter(|c| !core_installed(cfg, c)).count();
    (missing, cores.len())
}

pub fn core_installed(cfg: &Config, core: &str) -> bool {
    cfg.cores_dir.join(core_file(core)).exists()
}

/// Whether the configured RetroArch command points at something installed.
pub fn retroarch_installed(cfg: &Config) -> bool {
    match cfg.retroarch_cmd.first().map(String::as_str) {
        Some("flatpak") => [home().join(".local/share/flatpak/app/org.libretro.RetroArch"), PathBuf::from("/var/lib/flatpak/app/org.libretro.RetroArch")]
            .iter()
            .any(|p| p.is_dir()),
        Some(exe) if Path::new(exe).is_absolute() => Path::new(exe).exists(),
        // shortcut: a bare command like "retroarch" is assumed to be on PATH; check PATH if that misleads people.
        Some(_) => true,
        None => false,
    }
}

/// RetroArch 1.21.0 for Macs: 1.22.x lags everywhere (menus too) on Intel Macs; 1.21.0 runs smoothly.
pub const RETROARCH_INTEL_MAC_URL: &str = "https://buildbot.libretro.com/stable/1.21.0/apple/osx/universal/";

/// Intel Mac only: a warning when the installed RetroArch is a 1.22 release (read from its Info.plist).
pub fn retroarch_version_warning(cfg: &Config) -> Option<String> {
    if !cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        return None;
    }
    // .../RetroArch.app/Contents/MacOS/RetroArch → .../RetroArch.app/Contents/Info.plist
    let plist = Path::new(cfg.retroarch_cmd.first()?).parent()?.parent()?.join("Info.plist");
    let version = plist_version(&std::fs::read_to_string(plist).ok()?)?;
    version.starts_with("1.22").then(|| format!("RetroArch {version} lags on Intel Macs. Install 1.21.0 over it (Download)."))
}

/// CFBundleShortVersionString from an XML Info.plist.
fn plist_version(plist: &str) -> Option<String> {
    let after = plist.split("<key>CFBundleShortVersionString</key>").nth(1)?;
    Some(after.split("<string>").nth(1)?.split("</string>").next()?.trim().to_owned())
}

/// Starts RetroArch on its own, e.g. to change its settings.
pub fn open_retroarch(cfg: &Config) -> Result<Running, String> {
    let child = retroarch(cfg, false)?.spawn().map_err(|e| format!("Could not start RetroArch: {e}"))?;
    Ok(Running::new(child, false, None))
}

/// Downloads every core systems.json needs that isn't already in cores_dir. Returns how many were installed.
pub fn install_cores(cfg: &Config) -> Result<usize, String> {
    let mut installed = 0;
    for core in needed_cores() {
        if !core_installed(cfg, &core) {
            install_core(cfg, &core)?;
            installed += 1;
        }
    }
    Ok(installed)
}

/// Downloads one core from the libretro buildbot, replacing any copy already there.
pub fn install_core(cfg: &Config, core: &str) -> Result<(), String> {
    let file = core_file(core);
    let url = format!("https://buildbot.libretro.com/nightly/{}/latest/{file}.zip", buildbot_platform());
    let bytes = download(&url, None).map_err(|e| format!("{core}: {e}"))?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("{core}: {e}"))?;
    // Only extract the expected core file, never paths from inside the archive.
    let mut entry = zip.by_name(&file).map_err(|e| format!("{core}: {e}"))?;
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut entry, &mut data).map_err(|e| e.to_string())?;
    write_atomic(&cfg.cores_dir.join(&file), &data)
}

/// Installs RetroArch with the OS package manager; each lands where default_config expects it.
pub fn install_retroarch() -> Result<(), String> {
    let (exe, args): (&str, &[&str]) = if cfg!(target_os = "windows") {
        ("winget", &["install", "--exact", "--id", "Libretro.RetroArch", "--silent", "--accept-package-agreements", "--accept-source-agreements"])
    } else if cfg!(target_os = "macos") {
        // Homebrew's own folders (Intel, Apple Silicon) often aren't on the PATH an app starts with.
        // Homebrew no longer supports Intel Macs, so only suggest it on Apple Silicon.
        let missing = if cfg!(target_arch = "aarch64") {
            "Homebrew isn't installed. Get RetroArch from retroarch.com (drag it into Applications), or install Homebrew from brew.sh."
        } else {
            "Get RetroArch 1.21.0 from buildbot.libretro.com/stable/1.21.0/apple/osx/universal and drag it into Applications. Avoid 1.22, which lags on Intel Macs."
        };
        let brew = ["/usr/local/bin/brew", "/opt/homebrew/bin/brew"].into_iter().find(|p| Path::new(p).is_file()).ok_or(missing)?;
        (brew, &["install", "--cask", "retroarch"])
    } else {
        ("flatpak", &["install", "--user", "-y", "flathub", "org.libretro.RetroArch"])
    };
    let out = Command::new(exe).args(args).output().map_err(|e| format!("Could not run {exe}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{exe} failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

// ---- LaunchBox Games DB ----------------------------------------------------------
//
// LaunchBox publishes its whole games database as one zip (no API, no key). EmuHub downloads it once from
// Settings, keeps only the art file names for the platforms in systems.json (one small index per platform),
// and deletes the zip. Images then come straight from images.launchbox-app.com.

const LAUNCHBOX_ZIP: &str = "https://gamesdb.launchbox-app.com/Metadata.zip";
const LAUNCHBOX_IMAGES: &str = "https://images.launchbox-app.com/";
/// Images kept per kind per game: enough choices on the game page without a big index.
const LAUNCHBOX_PER_KIND: usize = 6;

fn launchbox_dir() -> PathBuf {
    config_dir().join("launchbox")
}

/// One platform's games: names (and alternate names) squashed by `match_key`, and each game's art file names.
#[derive(Serialize, Deserialize, Default)]
struct LaunchBoxIndex {
    names: std::collections::HashMap<String, u64>,
    covers: std::collections::HashMap<u64, Vec<String>>,
    logos: std::collections::HashMap<u64, Vec<String>>,
    heroes: std::collections::HashMap<u64, Vec<String>>,
}

/// A name for matching: region tags dropped, lowercase letters and digits only ("Advance Wars (USA)" -> "advancewars").
fn match_key(name: &str) -> String {
    search_title(name).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// When the LaunchBox index was built (unix seconds), or None if it was never downloaded.
pub fn launchbox_updated() -> Option<u64> {
    std::fs::read_to_string(launchbox_dir().join("updated")).ok()?.trim().parse().ok()
}

/// Downloads LaunchBox's database and rebuilds the per-platform indexes. Takes a minute or two; run it in the background.
pub fn update_launchbox() -> Result<usize, String> {
    let dir = launchbox_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Streamed to disk: the zip is ~110 MB, too big to hold in memory.
    let zip_path = dir.join("Metadata.zip.part");
    let response = ureq::get(LAUNCHBOX_ZIP).call().map_err(|e| format!("Could not download the LaunchBox database: {e}"))?;
    let mut file = std::fs::File::create(&zip_path).map_err(|e| e.to_string())?;
    std::io::copy(&mut response.into_reader(), &mut file).map_err(|e| format!("Could not download the LaunchBox database: {e}"))?;
    drop(file);
    let result = (|| {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let xml = archive.by_name("Metadata.xml").map_err(|e| e.to_string())?;
        let platforms: Vec<String> = systems().into_iter().map(|s| s.launchbox).filter(|p| !p.is_empty()).collect();
        let indexes = read_launchbox(std::io::BufReader::new(xml), &platforms);
        let count = indexes.values().map(|i| i.covers.len()).sum();
        for (platform, index) in indexes {
            write_atomic(&dir.join(format!("{}.json", thumb_name(&platform))), &serde_json::to_vec(&index).unwrap())?;
        }
        write_atomic(&dir.join("updated"), now().to_string().as_bytes())?;
        Ok(count)
    })();
    let _ = std::fs::remove_file(&zip_path);
    // Old indexes held in memory are stale now.
    LAUNCHBOX_CACHE.lock().unwrap().clear();
    result
}

/// Reads Metadata.xml line by line: games come first (name, id, platform), then alternate names, then images.
// shortcut: relies on LaunchBox writing one element per line, as Metadata.xml always has; use an XML parser if that changes.
fn read_launchbox(xml: impl std::io::BufRead, platforms: &[String]) -> std::collections::HashMap<String, LaunchBoxIndex> {
    let mut indexes: std::collections::HashMap<String, LaunchBoxIndex> = platforms.iter().map(|p| (p.clone(), LaunchBoxIndex::default())).collect();
    // Which platform each wanted game is on.
    let mut platform_of: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    let (mut name, mut alt, mut id, mut platform, mut file, mut kind) = (String::new(), String::new(), 0u64, String::new(), String::new(), String::new());
    for line in xml.lines().map_while(Result::ok) {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('<') else { continue };
        match rest {
            // A new element: nothing carries over from the last one.
            "Game>" | "GameAlternateName>" | "GameImage>" => (name, alt, id, platform, file, kind) = Default::default(),
            "/Game>" => {
                if indexes.contains_key(&platform) {
                    indexes.get_mut(&platform).unwrap().names.entry(match_key(&name)).or_insert(id);
                    platform_of.insert(id, platform.clone());
                }
            }
            "/GameAlternateName>" => {
                if let Some(index) = platform_of.get(&id).and_then(|p| indexes.get_mut(p)) {
                    index.names.entry(match_key(&alt)).or_insert(id);
                }
            }
            "/GameImage>" => {
                if let Some(index) = platform_of.get(&id).and_then(|p| indexes.get_mut(p)) {
                    let list = match kind.as_str() {
                        "Box - Front" | "Box - Front - Reconstructed" => Some(&mut index.covers),
                        "Clear Logo" => Some(&mut index.logos),
                        "Fanart - Background" => Some(&mut index.heroes),
                        _ => None,
                    };
                    if let Some(files) = list.map(|l| l.entry(id).or_default()).filter(|f| f.len() < LAUNCHBOX_PER_KIND) {
                        files.push(file.clone());
                    }
                }
            }
            _ => {
                let Some((tag, value)) = rest.split_once('>').and_then(|(tag, rest)| Some((tag, rest.strip_suffix(&format!("</{tag}>"))?))) else { continue };
                let value = xml_unescape(value);
                match tag {
                    "Name" => name = value,
                    "AlternateName" => alt = value,
                    "DatabaseID" => id = value.parse().unwrap_or(0),
                    "Platform" => platform = value,
                    "FileName" => file = value,
                    "Type" => kind = value,
                    _ => {}
                }
            }
        }
    }
    indexes
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Indexes loaded so far, by platform: read once from disk, then shared by every lookup.
static LAUNCHBOX_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<LaunchBoxIndex>>>> =
    std::sync::LazyLock::new(Default::default);

fn launchbox_index(platform: &str) -> Option<std::sync::Arc<LaunchBoxIndex>> {
    if platform.is_empty() {
        return None;
    }
    let mut cache = LAUNCHBOX_CACHE.lock().unwrap();
    if let Some(index) = cache.get(platform) {
        return Some(index.clone());
    }
    let bytes = std::fs::read(launchbox_dir().join(format!("{}.json", thumb_name(platform)))).ok()?;
    let index = std::sync::Arc::new(serde_json::from_slice::<LaunchBoxIndex>(&bytes).ok()?);
    cache.insert(platform.to_owned(), index.clone());
    Some(index)
}

/// Full image URLs of LaunchBox's art of one kind for the game (LaunchBox has no icons).
fn launchbox_art(game: &Game, sys: &System, kind: Art) -> Vec<String> {
    let Some(index) = launchbox_index(&sys.launchbox) else { return vec![] };
    let Some(id) = index.names.get(&match_key(&game.name)) else { return vec![] };
    let files = match kind {
        Art::Cover => index.covers.get(id),
        Art::Logo => index.logos.get(id),
        Art::Hero => index.heroes.get(id),
        Art::Icon => None,
    };
    files.into_iter().flatten().map(|f| format!("{LAUNCHBOX_IMAGES}{f}")).collect()
}

// ---- cover art ------------------------------------------------------------

/// EmuHub's own banner as a file, written once: images load reliably from files, like the covers.
pub fn banner_path() -> PathBuf {
    let path = config_dir().join("banner.png");
    if !path.exists() {
        // Best effort: without it the page just shows its plain background.
        let _ = write_atomic(&path, include_bytes!("../assets/banner.png"));
    }
    path
}

/// The kinds of game art, named like SteamGridDB's: grids (covers), heroes (wide banners), logos and icons.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Art {
    Cover,
    Hero,
    Logo,
    Icon,
}

impl Art {
    pub const ALL: [Art; 4] = [Art::Cover, Art::Hero, Art::Logo, Art::Icon];

    fn id(self) -> &'static str {
        match self {
            Art::Cover => "cover",
            Art::Hero => "hero",
            Art::Logo => "logo",
            Art::Icon => "icon",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Art::Cover => "Cover",
            Art::Hero => "Background",
            Art::Logo => "Logo",
            Art::Icon => "Icon",
        }
    }

    /// The largest size it's drawn at, so cached files stay small.
    fn max_size(self) -> (u32, u32) {
        match self {
            Art::Cover => (COVER_WIDTH, COVER_WIDTH * 3 / 2),
            Art::Hero => (1600, 900),
            Art::Logo => (640, 320),
            Art::Icon => (128, 128),
        }
    }
}

/// The automatically downloaded hero, logo or icon.
fn default_art(game: &Game, kind: Art) -> PathBuf {
    cover_dir(game).join(format!("{}.{}.png", thumb_name(&game.name), kind.id()))
}

/// Where one kind of a game's art is on disk (it may not exist yet). Picked art is recorded in a ".choice" file, like covers.
pub fn art_path(game: &Game, kind: Art) -> PathBuf {
    if kind == Art::Cover {
        return cover_path(game);
    }
    let default = default_art(game, kind);
    match std::fs::read_to_string(default.with_extension("choice")) {
        Ok(file) if !file.trim().is_empty() => cover_dir(game).join(file.trim()),
        _ => default,
    }
}

/// Scaled down to fit the kind's largest size, as PNG (logos and icons keep their transparency).
fn shrink_art(bytes: &[u8], kind: Art) -> Vec<u8> {
    let Ok(img) = image::load_from_memory(bytes) else { return bytes.to_vec() };
    let (w, h) = kind.max_size();
    if img.width() <= w && img.height() <= h {
        return bytes.to_vec();
    }
    let mut out = std::io::Cursor::new(Vec::new());
    match img.resize(w, h, image::imageops::FilterType::Triangle).write_to(&mut out, image::ImageFormat::Png) {
        Ok(()) => out.into_inner(),
        Err(_) => bytes.to_vec(),
    }
}

/// Steam's own art for a Steam game.
fn steam_art_url(game: &Game, kind: Art) -> Option<String> {
    let appid = steam_appid(game)?;
    let file = match kind {
        Art::Cover => "library_600x900.jpg",
        Art::Hero => "library_hero.jpg",
        Art::Logo => "logo.png",
        Art::Icon => return None,
    };
    Some(format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/{file}"))
}

/// Downloads a game's hero, logo or icon from the first source that has one: Steam's own, LaunchBox, TheGamesDB,
/// then SteamGridDB. Returns true if it now exists. A miss is remembered so it's only tried once.
pub fn fetch_art(game: &Game, kind: Art, steamgriddb_key: &str, thegamesdb_key: &str) -> bool {
    if art_path(game, kind).exists() {
        return true;
    }
    let miss = default_art(game, kind).with_extension("noart");
    if miss.exists() {
        return false;
    }
    let Some(sys) = systems().into_iter().find(|s| s.id == game.system) else { return false };
    let mut bytes = steam_art_url(game, kind).and_then(|url| download(&url, None).ok());
    if bytes.is_none() {
        bytes = launchbox_art(game, &sys, kind).first().and_then(|url| download(url, None).ok());
    }
    if bytes.is_none() && !thegamesdb_key.is_empty() {
        match tgdb_art(thegamesdb_key, game, &sys, kind) {
            Ok(found) => bytes = found.first().and_then(|(_, url)| download(url, None).ok()),
            Err(_) => return false, // network/API error: retry next time
        }
    }
    if bytes.is_none() && !steamgriddb_key.is_empty() {
        match steamgrid_art(steamgriddb_key, &game.name, kind) {
            Ok(found) => bytes = found.first().and_then(|(_, url)| download(url, None).ok()),
            Err(_) => return false,
        }
    }
    match bytes {
        Some(bytes) => write_atomic(&default_art(game, kind), &shrink_art(&bytes, kind)).is_ok(),
        None => {
            let _ = write_atomic(&miss, b"");
            false
        }
    }
}

/// Forgets which games had no hero, logo or icon, so they're looked up again (e.g. with a new API key).
pub fn forget_art_misses() {
    for system in std::fs::read_dir(config_dir().join("covers")).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(system.path()).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|e| e == "noart" || e == "nocover") {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// (thumbnail, full image) URLs of TheGamesDB's art of one kind for the best name match on the game's platform.
/// TheGamesDB has no icons.
fn tgdb_art(key: &str, game: &Game, sys: &System, kind: Art) -> Result<Vec<(String, String)>, String> {
    let wanted = match kind {
        Art::Cover => "boxart",
        Art::Hero => "fanart",
        Art::Logo => "clearlogo",
        Art::Icon => return Ok(vec![]),
    };
    let get = |url: &str| -> Result<serde_json::Value, String> { serde_json::from_slice(&download(url, None)?).map_err(|e| e.to_string()) };
    let platform = if sys.tgdb == 0 { String::new() } else { format!("&filter%5Bplatform%5D={}", sys.tgdb) };
    let found = get(&format!("https://api.thegamesdb.net/v1.1/Games/ByGameName?apikey={key}&name={}{platform}", url_encode(search_title(&game.name))))?;
    let Some(id) = found["data"]["games"][0]["id"].as_u64() else { return Ok(vec![]) };
    let images = get(&format!("https://api.thegamesdb.net/v1/Games/Images?apikey={key}&games_id={id}"))?;
    Ok(tgdb_image_urls(&images, id, wanted))
}

/// The (thumbnail, original) URLs of one image type in a TheGamesDB Games/Images reply; box art front sides only.
fn tgdb_image_urls(images: &serde_json::Value, id: u64, wanted: &str) -> Vec<(String, String)> {
    let base = &images["data"]["base_url"];
    let (Some(thumb), Some(original)) = (base["thumb"].as_str(), base["original"].as_str()) else { return vec![] };
    images["data"]["images"][id.to_string()]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["type"] == wanted && (wanted != "boxart" || i["side"] == "front"))
        .filter_map(|i| i["filename"].as_str())
        .map(|file| (format!("{thumb}{file}"), format!("{original}{file}")))
        .collect()
}

/// libretro-thumbnails replaces these characters with "_" in its file names.
fn thumb_name(name: &str) -> String {
    name.chars().map(|c| if "&*/:`<>?\\|\"".contains(c) { '_' } else { c }).collect()
}

pub(crate) fn url_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// "Super Mario World (USA) (Rev 1)" -> "Super Mario World", so the search matches SteamGridDB titles.
fn search_title(name: &str) -> &str {
    name.split(" (").next().unwrap_or(name).split(" [").next().unwrap_or(name).trim()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn cover_dir(game: &Game) -> PathBuf {
    config_dir().join("covers").join(&game.system)
}

/// The automatically downloaded cover.
pub(crate) fn default_cover(game: &Game) -> PathBuf {
    cover_dir(game).join(format!("{}.png", thumb_name(&game.name)))
}

/// Where a game's cover is on disk. A cover picked in the details window is saved under a new file name
/// (GPUI caches images by path, so overwriting wouldn't show) and recorded in a ".cover" file.
pub fn cover_path(game: &Game) -> PathBuf {
    let default = default_cover(game);
    match std::fs::read_to_string(default.with_extension("cover")) {
        Ok(file) if !file.trim().is_empty() => cover_dir(game).join(file.trim()),
        _ => default,
    }
}

fn libretro_url(sys: &System, name: &str) -> String {
    libretro_media(sys, "Named_Boxarts", name)
}

/// A libretro-thumbnails image: "Named_Boxarts" (covers) or "Named_Snaps" (in-game screenshots).
fn libretro_media(sys: &System, folder: &str, name: &str) -> String {
    format!("https://thumbnails.libretro.com/{}/{folder}/{}.png", url_encode(&sys.thumbs), url_encode(name))
}

/// Every box-art name libretro has for a system, cached on disk because the listing is about 2 MB.
fn libretro_names(sys: &System) -> Vec<String> {
    // Parallel cover jobs would each download the same 2 MB listing; one goes first, the rest read its cache.
    static FETCHING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    let cache = config_dir().join("listings").join(format!("{}.txt", sys.id));
    // shortcut: the listing is cached forever; delete the listings folder to pick up newly added libretro art.
    let text = match std::fs::read_to_string(&cache) {
        Ok(text) => text,
        Err(_) => {
            let Ok(html) = download(&format!("https://thumbnails.libretro.com/{}/Named_Boxarts/", url_encode(&sys.thumbs)), None) else {
                return vec![];
            };
            let text = parse_listing(&String::from_utf8_lossy(&html)).join("\n");
            let _ = write_atomic(&cache, text.as_bytes());
            text
        }
    };
    text.lines().map(String::from).collect()
}

/// Pulls the .png names out of libretro's directory listing page.
fn parse_listing(html: &str) -> Vec<String> {
    html.split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter_map(|href| href.strip_suffix(".png"))
        .map(percent_decode)
        .collect()
}

/// libretro names for the same title, best first: USA, then World/Europe, then other regions; demos and betas last.
fn libretro_matches(game: &Game, names: &[String]) -> Vec<String> {
    let title = search_title(&thumb_name(&game.name)).to_lowercase();
    let mut found: Vec<&String> = names.iter().filter(|n| search_title(n).to_lowercase() == title).collect();
    found.sort_by_key(|n| {
        let n = n.to_lowercase();
        let junk = ["demo", "beta", "proto", "kiosk", "sample"].iter().any(|w| n.contains(w));
        (junk, !n.contains("usa"), !(n.contains("world") || n.contains("europe")))
    });
    found.into_iter().cloned().collect()
}

/// (preview, full image) URL pairs from SteamGridDB for the game's title, portrait grids only.
fn steamgrid_grids(key: &str, name: &str) -> Result<Vec<(String, String)>, String> {
    steamgrid_art(key, name, Art::Cover)
}

/// (thumbnail, full image) URLs of SteamGridDB's art of one kind for the best name match.
fn steamgrid_art(key: &str, name: &str, kind: Art) -> Result<Vec<(String, String)>, String> {
    let auth = format!("Bearer {key}");
    let get = |url: &str| -> Result<serde_json::Value, String> {
        serde_json::from_slice(&download(url, Some(&auth))?).map_err(|e| e.to_string())
    };
    let found = get(&format!("https://www.steamgriddb.com/api/v2/search/autocomplete/{}", url_encode(search_title(name))))?;
    let Some(id) = found["data"][0]["id"].as_u64() else { return Ok(vec![]) };
    let path = match kind {
        Art::Cover => "grids/game/{id}?dimensions=600x900",
        Art::Hero => "heroes/game/{id}",
        Art::Logo => "logos/game/{id}",
        Art::Icon => "icons/game/{id}",
    }
    .replace("{id}", &id.to_string());
    let grids = get(&format!("https://www.steamgriddb.com/api/v2/{path}"))?;
    Ok(grids["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| Some((g["thumb"].as_str()?.to_owned(), g["url"].as_str()?.to_owned())))
        .collect())
}

/// Asks SteamGridDB whether the key works, with a message fit to show the user if it doesn't.
pub fn check_steamgriddb_key(key: &str) -> Result<(), String> {
    match ureq::get("https://www.steamgriddb.com/api/v2/search/autocomplete/mario").set("Authorization", &format!("Bearer {key}")).call() {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(401, _)) => Err("SteamGridDB says this API key is invalid. Copy it again from steamgriddb.com → Preferences → API.".into()),
        Err(error) => Err(format!("Could not reach SteamGridDB: {error}")),
    }
}

/// Forgets which games had no cover, so they're looked up again (e.g. with a new SteamGridDB key).
pub fn forget_cover_misses() {
    for system in std::fs::read_dir(config_dir().join("covers")).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(system.path()).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|e| e == "nocover") {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// Downloads a cover into the cache: libretro by exact name, then libretro's closest name, then SteamGridDB
/// if a key is set. Returns true if a cover now exists. A miss is remembered so it's only tried once.
pub fn fetch_cover(game: &Game, steamgriddb_key: &str, thegamesdb_key: &str) -> bool {
    if cover_path(game).exists() {
        return true;
    }
    // Earlier versions wrote ".miss" before fuzzy matching existed; those are ignored so the game gets another try.
    let miss = default_cover(game).with_extension("nocover");
    if miss.exists() {
        return false;
    }
    let Some(sys) = systems().into_iter().find(|s| s.id == game.system) else { return false };
    if let Some(appid) = steam_appid(game) {
        // Steam's own portrait cover; SteamGridDB below if a game has none.
        if let Ok(bytes) = download(&format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/library_600x900.jpg"), None) {
            return write_atomic(&default_cover(game), &shrink_cover(&bytes)).is_ok();
        }
    }
    let mut bytes = if sys.thumbs.is_empty() { None } else { download(&libretro_url(&sys, &thumb_name(&game.name)), None).ok() };
    if bytes.is_none() && !sys.thumbs.is_empty() {
        if let Some(best) = libretro_matches(game, &libretro_names(&sys)).first() {
            bytes = download(&libretro_url(&sys, best), None).ok();
        }
    }
    if bytes.is_none() {
        bytes = launchbox_art(game, &sys, Art::Cover).first().and_then(|url| download(url, None).ok());
    }
    if bytes.is_none() && !thegamesdb_key.is_empty() {
        match tgdb_art(thegamesdb_key, game, &sys, Art::Cover) {
            Ok(found) => bytes = found.first().and_then(|(_, url)| download(url, None).ok()),
            Err(_) => return false, // network/API error: don't record a miss, retry next launch
        }
    }
    if bytes.is_none() && !steamgriddb_key.is_empty() {
        match steamgrid_grids(steamgriddb_key, &game.name) {
            Ok(grids) => bytes = grids.first().and_then(|(_, url)| download(url, None).ok()),
            Err(_) => return false, // network/API error: don't record a miss, retry next launch
        }
    }
    match bytes {
        Some(bytes) => write_atomic(&default_cover(game), &shrink_cover(&bytes)).is_ok(),
        None => {
            let _ = write_atomic(&miss, b"");
            false
        }
    }
}

/// A cover the user can pick in the details window.
#[derive(Clone)]
pub struct Candidate {
    pub preview: PathBuf,
    pub url: String,
    /// Region for libretro choices ("USA, Australia"), or "SteamGridDB".
    pub label: String,
}

/// Downloads previews of every option for one kind of art. Covers: libretro's matching regions, Steam's own,
/// TheGamesDB's, then SteamGridDB's. Heroes, logos and icons: Steam's own, TheGamesDB's, then SteamGridDB's.
pub fn art_candidates(game: &Game, kind: Art, steamgriddb_key: &str, thegamesdb_key: &str) -> Vec<Candidate> {
    use std::hash::{Hash, Hasher};
    let Some(sys) = systems().into_iter().find(|s| s.id == game.system) else { return vec![] };
    let mut options: Vec<(String, String, String)> = Vec::new();
    if kind == Art::Cover {
        options.extend(libretro_matches(game, &libretro_names(&sys)).into_iter().take(8).map(|name| {
            let url = libretro_url(&sys, &name);
            let region = name.get(search_title(&name).len()..).unwrap_or("").trim().replace(") (", ", ");
            (url.clone(), url, region.trim_matches(['(', ')']).to_owned())
        }));
    }
    if let Some(url) = steam_art_url(game, kind) {
        options.push((url.clone(), url, "Steam".to_owned()));
    }
    options.extend(launchbox_art(game, &sys, kind).into_iter().map(|url| (url.clone(), url, "LaunchBox".to_owned())));
    if !thegamesdb_key.is_empty() {
        let found = tgdb_art(thegamesdb_key, game, &sys, kind).unwrap_or_default();
        options.extend(found.into_iter().take(12).map(|(thumb, url)| (thumb, url, "TheGamesDB".to_owned())));
    }
    if !steamgriddb_key.is_empty() {
        let found = steamgrid_art(steamgriddb_key, &game.name, kind).unwrap_or_default();
        options.extend(found.into_iter().take(12).map(|(thumb, url)| (thumb, url, "SteamGridDB".to_owned())));
    }
    let dir = config_dir().join("previews");
    options
        .into_iter()
        .filter_map(|(preview_url, url, label)| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            preview_url.hash(&mut hasher);
            let preview = dir.join(format!("{:016x}.img", hasher.finish()));
            if !preview.exists() {
                write_atomic(&preview, &download(&preview_url, None).ok()?).ok()?;
            }
            Some(Candidate { preview, url, label })
        })
        .collect()
}

/// Downloads the chosen cover and makes it the game's cover.
/// Covers are drawn at most ~240px wide, so 360px stays sharp on high-DPI screens. libretro's
/// full-size box art is 5-10x bigger, which made every scroll decode megabytes per card.
const COVER_WIDTH: u32 = 360;

/// Whether a cover of this size isn't 2:3 (within 1%), the shape of every cover box.
fn off_shape(w: u32, h: u32) -> bool {
    (w as f32 * 1.5 - h as f32).abs() > h as f32 * 0.01
}

/// The image center-cropped to 2:3 and scaled down to COVER_WIDTH as PNG, or the original bytes if it
/// already fits or is not an image. Cropped here because GPUI rounds an image's corners on its fitted
/// size, so art that overflows its box would show square corners.
pub(crate) fn shrink_cover(bytes: &[u8]) -> Vec<u8> {
    let Ok(mut img) = image::load_from_memory(bytes) else { return bytes.to_vec() };
    let (w, h) = (img.width(), img.height());
    if w <= COVER_WIDTH && !off_shape(w, h) {
        return bytes.to_vec();
    }
    if off_shape(w, h) {
        let (cw, ch) = if h * 2 > w * 3 { (w, w * 3 / 2) } else { (h * 2 / 3, h) };
        img = img.crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch);
    }
    let small = if img.width() > COVER_WIDTH { img.resize(COVER_WIDTH, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    match small.write_to(&mut out, image::ImageFormat::Png) {
        Ok(()) => out.into_inner(),
        Err(_) => bytes.to_vec(),
    }
}

/// The cover's most colorful shade as 0xRRGGBB, for the ambient background: saturated pixels count more
/// so a red logo beats a grey sky.
pub fn cover_color(path: &Path) -> Option<u32> {
    let small = image::open(path).ok()?.thumbnail(24, 36).to_rgb8();
    let (mut sum, mut weight) = ([0f32; 3], 0f32);
    for p in small.pixels() {
        let [r, g, b] = p.0.map(f32::from);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let w = (max - min) / 255. * (max / 255.) + 0.01;
        sum = [sum[0] + r * w, sum[1] + g * w, sum[2] + b * w];
        weight += w;
    }
    let [r, g, b] = sum.map(|c| (c / weight) as u32);
    Some(r << 16 | g << 8 | b)
}

/// Shrinks a cover saved by an older EmuHub in place. Cheap when it's already small: only the file size
/// and image header are read, so this doesn't decode every big-but-narrow cover on each launch.
pub fn shrink_cached_cover(path: &Path) {
    if image::image_dimensions(path).is_ok_and(|(w, h)| w > COVER_WIDTH || off_shape(w, h)) {
        if let Ok(bytes) = std::fs::read(path) {
            let fixed = shrink_cover(&bytes);
            if fixed != bytes {
                let _ = write_atomic(path, &fixed);
            }
        }
    }
}

pub fn set_art(game: &Game, kind: Art, url: &str) -> Result<(), String> {
    save_art(game, kind, &download(url, None)?)
}

/// Uses an image file from disk as one of the game's art.
pub fn set_art_file(game: &Game, kind: Art, file: &Path) -> Result<(), String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    image::load_from_memory(&bytes).map_err(|_| format!("{} isn't an image EmuHub can read (PNG, JPEG or WebP).", file.display()))?;
    save_art(game, kind, &bytes)
}

fn save_art(game: &Game, kind: Art, bytes: &[u8]) -> Result<(), String> {
    if kind == Art::Cover {
        return save_cover(game, bytes);
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let file = format!("{}.{}.{stamp}.png", thumb_name(&game.name), kind.id());
    write_atomic(&cover_dir(game).join(&file), &shrink_art(bytes, kind))?;
    write_atomic(&default_art(game, kind).with_extension("choice"), file.as_bytes())
}

fn save_cover(game: &Game, bytes: &[u8]) -> Result<(), String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let file = format!("{}.{stamp}.png", thumb_name(&game.name));
    write_atomic(&cover_dir(game).join(&file), &shrink_cover(bytes))?;
    write_atomic(&default_cover(game).with_extension("cover"), file.as_bytes())
}

/// Where a game's in-game screenshot (used for the Home hero image) is cached.
pub fn snap_path(game: &Game) -> PathBuf {
    cover_dir(game).join(format!("{}.snap.png", thumb_name(&game.name)))
}

/// Downloads a game's screenshot from libretro, by exact name then by closest name. Returns true if one exists.
pub fn fetch_snap(game: &Game) -> bool {
    let path = snap_path(game);
    let miss = path.with_extension("nosnap");
    if path.exists() {
        return true;
    }
    if miss.exists() {
        return false;
    }
    let Some(sys) = systems().into_iter().find(|s| s.id == game.system).filter(|s| !s.thumbs.is_empty()) else { return false };
    let mut bytes = download(&libretro_media(&sys, "Named_Snaps", &thumb_name(&game.name)), None).ok();
    if bytes.is_none() {
        if let Some(best) = libretro_matches(game, &libretro_names(&sys)).first() {
            bytes = download(&libretro_media(&sys, "Named_Snaps", best), None).ok();
        }
    }
    match bytes {
        Some(bytes) => write_atomic(&path, &bytes).is_ok(),
        None => {
            let _ = write_atomic(&miss, b"");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_versions() {
        let v = |name: &str| Game { system: "pc".into(), name: name.into(), path: PathBuf::new() }.version();
        assert_eq!(v("AlchemyFactory.v0.4.0.3673.RexaGames.com").as_deref(), Some("v0.4.0.3673"));
        assert_eq!(v("AiSocietyV3.2.5.ZeiGames.com").as_deref(), Some("v3.2.5"));
        assert_eq!(v("Advance Wars (USA) (Rev 1)").as_deref(), Some("Rev 1"));
        assert_eq!(v("Game (v1.1)").as_deref(), Some("v1.1"));
        assert_eq!(v("Duck Hunt (World)"), None);
        assert_eq!(v("Blender"), None);
    }

    #[test]
    fn cleans_release_titles() {
        let t = |n: &str| super::Game { system: String::new(), name: n.into(), path: Default::default() }.title();
        assert_eq!(t("AiSocietyV3.2.5.ZeiGames.com"), "Ai Society");
        assert_eq!(t("AlchemyFactory.v0.4.0.3673.RexaGames.com"), "Alchemy Factory");
        assert_eq!(t("ancientkingdoms.v0.9.5.4.RexaGames.com"), "ancientkingdoms");
        assert_eq!(t("Paralives.v0.1.6b.ZeiGames.com"), "Paralives");
        assert_eq!(t("Proyecto Reloaded The Last Beta"), "Proyecto Reloaded The Last Beta");
        assert_eq!(t("Duck Hunt (World)"), "Duck Hunt (World)");
        assert_eq!(t("Advance Wars (USA) (Rev 1)"), "Advance Wars (USA) (Rev 1)");
        assert_eq!(t("Dev2"), "Dev2");
    }

    #[test]
    fn copies_old_melonds_save_once() {
        let dir = std::env::temp_dir().join("emuhub_melonds_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("melonDS")).unwrap();
        std::fs::write(dir.join("melonDS/Fire Emblem.sav"), b"old").unwrap();
        let game = super::Game { system: "nds".into(), name: "Fire Emblem".into(), path: "roms/nds/Fire Emblem.nds".into() };
        super::move_melonds_save(&dir, &game).unwrap();
        assert_eq!(std::fs::read(dir.join("melonDS DS/Fire Emblem.srm")).unwrap(), b"old");
        // A newer melonDS DS save is kept.
        std::fs::write(dir.join("melonDS DS/Fire Emblem.srm"), b"new").unwrap();
        super::move_melonds_save(&dir, &game).unwrap();
        assert_eq!(std::fs::read(dir.join("melonDS DS/Fire Emblem.srm")).unwrap(), b"new");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn picks_a_game_folders_main_exe() {
        let dir = std::env::temp_dir().join("emuhub_pc_test").join("Hollow Knight");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        std::fs::create_dir_all(dir.join("_redist")).unwrap();
        std::fs::write(dir.join("unins000.exe"), vec![0; 900]).unwrap();
        std::fs::write(dir.join("UnityCrashHandler64.exe"), vec![0; 800]).unwrap();
        std::fs::write(dir.join("_redist/vcredist_x64.exe"), vec![0; 700]).unwrap();
        std::fs::write(dir.join("big_tool.exe"), vec![0; 500]).unwrap();
        std::fs::write(dir.join("hollow_knight.exe"), vec![0; 100]).unwrap();
        assert_eq!(super::main_exe(&dir), Some(dir.join("hollow_knight.exe")));
        std::fs::remove_file(dir.join("hollow_knight.exe")).unwrap();
        assert_eq!(super::main_exe(&dir), Some(dir.join("big_tool.exe")));
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn game_options_hide_and_rename() {
        let game = |name: &str| super::Game { system: "gba".into(), name: name.into(), path: format!("roms/gba/{name}.gba").into() };
        let mut games = vec![game("Advance Wars"), game("Golden Sun"), game("Tool")];
        let mut options = std::collections::HashMap::new();
        options.insert(PathBuf::from("roms/gba/Tool.gba"), super::GameOptions { hidden: true, ..Default::default() });
        options.insert(PathBuf::from("roms/gba/Golden Sun.gba"), super::GameOptions { name: Some("Golden Sun (EN)".into()), ..Default::default() });
        super::apply_game_options(&mut games, &options);
        assert_eq!(games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Advance Wars", "Golden Sun (EN)"]);
    }

    #[test]
    fn reads_steam_play_time() {
        let vdf = "\t\t\t\t\t\"apps\"\n\t\t\t\t\t{\n\t\t\t\t\t\"413150\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1768955742\"\n\t\t\t\t\t\t\"playtime\"\t\t\"5890\"\n\t\t\t\t\t\t\"cloud\"\n\t\t\t\t\t\t{\n\t\t\t\t\t\t\t\"last_sync_state\"\t\t\"synchronized\"\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n";
        assert_eq!(super::parse_steam_play(vdf), [("413150".to_owned(), 5890, 1768955742)]);
    }

    #[test]
    fn reads_lnk_target_and_arguments() {
        // A minimal shortcut: header, LinkInfo with an ANSI local path, then working folder and arguments in UTF-16.
        let target = b"C:\\Games\\Celeste\\Celeste.exe\0";
        let mut lnk = vec![0u8; 0x4c];
        lnk[0] = 0x4c;
        lnk[0x14] = 0x2 | 0x10 | 0x20 | 0x80; // HasLinkInfo, HasWorkingDir, HasArguments, IsUnicode
        let info_size = 0x1c + target.len();
        let mut info = vec![0u8; 0x1c];
        info[0..4].copy_from_slice(&(info_size as u32).to_le_bytes());
        info[4..8].copy_from_slice(&0x1cu32.to_le_bytes());
        info[0x10..0x14].copy_from_slice(&0x1cu32.to_le_bytes());
        lnk.extend(info);
        lnk.extend(target);
        for text in ["C:\\Games\\Celeste", "-windowed \"save 1\""] {
            let units: Vec<u16> = text.encode_utf16().collect();
            lnk.extend((units.len() as u16).to_le_bytes());
            lnk.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        }
        let link = super::parse_lnk(&lnk).unwrap();
        assert_eq!(link.target, PathBuf::from("C:\\Games\\Celeste\\Celeste.exe"));
        assert_eq!(link.args, "-windowed \"save 1\"");
        assert_eq!(link.dir, Some(PathBuf::from("C:\\Games\\Celeste")));
        assert_eq!(super::parse_lnk(b"not a shortcut"), None);
    }

    #[test]
    fn reads_thegamesdb_image_urls() {
        let reply = serde_json::json!({ "data": {
            "base_url": { "thumb": "https://cdn.thegamesdb.net/images/thumb/", "original": "https://cdn.thegamesdb.net/images/original/" },
            "images": { "140": [
                { "type": "boxart", "side": "back", "filename": "boxart/back/140-1.jpg" },
                { "type": "boxart", "side": "front", "filename": "boxart/front/140-1.jpg" },
                { "type": "clearlogo", "filename": "clearlogo/140.png" }
            ] }
        } });
        assert_eq!(
            super::tgdb_image_urls(&reply, 140, "boxart"),
            [("https://cdn.thegamesdb.net/images/thumb/boxart/front/140-1.jpg".to_owned(), "https://cdn.thegamesdb.net/images/original/boxart/front/140-1.jpg".to_owned())]
        );
        assert_eq!(super::tgdb_image_urls(&reply, 140, "clearlogo").len(), 1);
        assert!(super::tgdb_image_urls(&reply, 140, "fanart").is_empty());
    }

    #[test]
    fn reads_launchbox_metadata() {
        let xml = r#"<?xml version="1.0" standalone="yes"?>
<LaunchBox>
  <Game>
    <Name>Advance Wars</Name>
    <Overview>Two lines
of text.</Overview>
    <DatabaseID>140</DatabaseID>
    <Platform>Nintendo Game Boy Advance</Platform>
  </Game>
  <Game>
    <Name>Halo: Combat Evolved</Name>
    <DatabaseID>1</DatabaseID>
    <Platform>Microsoft Xbox</Platform>
  </Game>
  <GameAlternateName>
    <AlternateName>Advance Wars &amp; Friends</AlternateName>
    <DatabaseID>140</DatabaseID>
  </GameAlternateName>
  <GameImage>
    <DatabaseID>140</DatabaseID>
    <FileName>a.jpg</FileName>
    <Type>Box - Front</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>140</DatabaseID>
    <FileName>b.png</FileName>
    <Type>Clear Logo</Type>
  </GameImage>
  <GameImage>
    <DatabaseID>1</DatabaseID>
    <FileName>c.jpg</FileName>
    <Type>Box - Front</Type>
  </GameImage>
</LaunchBox>"#;
        let indexes = super::read_launchbox(std::io::Cursor::new(xml), &["Nintendo Game Boy Advance".to_owned()]);
        let gba = &indexes["Nintendo Game Boy Advance"];
        assert_eq!(gba.names.get(&super::match_key("Advance Wars (USA) (Rev 1)")), Some(&140));
        assert_eq!(gba.names.get("advancewarsfriends"), Some(&140));
        assert_eq!(gba.covers[&140], ["a.jpg"]);
        assert_eq!(gba.logos[&140], ["b.png"]);
        // Xbox wasn't asked for, so its game and image are skipped.
        assert_eq!(gba.covers.len(), 1);
        assert!(!indexes.contains_key("Microsoft Xbox"));
    }

    #[test]
    fn reads_vdf_values() {
        let vdf = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
}"#;
        assert_eq!(super::vdf_values(vdf, "path"), [r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
        let game = super::Game { system: "pc".into(), name: "Stardew Valley".into(), path: "x/appmanifest_413150.acf".into() };
        assert_eq!(super::steam_appid(&game).as_deref(), Some("413150"));
    }

    use super::*;

    #[test]
    fn cover_color_prefers_the_colorful_part() {
        let path = std::env::temp_dir().join("emuhub-color-test.png");
        let img = image::RgbImage::from_fn(10, 10, |x, _| if x < 7 { image::Rgb([128, 128, 128]) } else { image::Rgb([230, 20, 20]) });
        img.save(&path).unwrap();
        let color = cover_color(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(color >> 16 > (color >> 8 & 0xff) + 60, "{color:06x} should be reddish");
    }

    #[test]
    fn playtime_reads_in_hours_and_minutes() {
        assert_eq!(playtime_text(0), None);
        assert_eq!(playtime_text(19), Some("Under 1m played".into()));
        assert_eq!(playtime_text(40 * 60), Some("40m played".into()));
        assert_eq!(playtime_text(2 * 3600 + 15 * 60 + 30), Some("2h 15m played".into()));
    }

    #[test]
    fn scan_matches_extensions_per_system() {
        let dir = std::env::temp_dir().join("emuhub_scan_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("snes")).unwrap();
        std::fs::write(dir.join("snes/Zelda.SFC"), b"").unwrap();
        std::fs::write(dir.join("snes/readme.txt"), b"").unwrap();
        std::fs::write(dir.join("snes/[BIOS] Super Game Boy (USA).sfc"), b"").unwrap();
        let games = scan(&dir, &systems());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Zelda");
        assert_eq!(games[0].system, "snes");
    }

    #[test]
    fn scan_finds_subfolders_and_prefers_playlists() {
        let dir = std::env::temp_dir().join("emuhub_scan_sub_test");
        let _ = std::fs::remove_dir_all(&dir);
        let ff7 = dir.join("psx/Final Fantasy VII");
        std::fs::create_dir_all(&ff7).unwrap();
        for f in ["Final Fantasy VII.m3u", "Disc 1.chd", "Disc 2.chd"] {
            std::fs::write(ff7.join(f), b"").unwrap();
        }
        std::fs::write(dir.join("psx/Crash.chd"), b"").unwrap();
        let names: Vec<String> = scan(&dir, &systems()).into_iter().map(|g| g.name).collect();
        assert_eq!(names, ["Crash", "Final Fantasy VII"]);
    }

    #[test]
    fn zapper_games_are_nes_light_gun_titles() {
        let game = |name: &str, system: &str| Game { name: name.into(), system: system.into(), path: PathBuf::new() };
        assert!(zapper_game(&game("Duck Hunt (World)", "nes")));
        assert!(!zapper_game(&game("Duck Hunt (World)", "snes")));
        assert!(!zapper_game(&game("Super Mario Bros. (World)", "nes")));
        assert!(needed_cores().contains(&ZAPPER_CORE.to_owned()));
    }

    #[test]
    fn retroarch_overrides_point_at_emudeck_folders() {
        let dir = std::env::temp_dir().join("emuhub_override_test/Emulation");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bios")).unwrap();
        let text = retroarch_overrides(&dir.join("roms"));
        assert!(text.contains("system_directory") && !text.contains("savefile_directory"));
        assert!(text.contains("input_quit_gamepad_combo = \"4\""));
    }

    #[test]
    fn plist_version_is_read() {
        let plist = "<dict>
	<key>CFBundleShortVersionString</key>
	<string>1.22.2</string>
</dict>";
        assert_eq!(plist_version(plist).as_deref(), Some("1.22.2"));
        assert_eq!(plist_version("<dict></dict>"), None);
    }

    #[test]
    fn big_covers_are_shrunk() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(800, 1200).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let small = image::load_from_memory(&shrink_cover(png.get_ref())).unwrap();
        assert_eq!((small.width(), small.height()), (360, 540));
        assert_eq!(shrink_cover(b"not an image"), b"not an image");
        // Square art is cropped to the 2:3 cover shape.
        let mut square = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(300, 300).write_to(&mut square, image::ImageFormat::Png).unwrap();
        let cropped = image::load_from_memory(&shrink_cover(square.get_ref())).unwrap();
        assert_eq!((cropped.width(), cropped.height()), (200, 300));
    }

    #[test]
    fn existing_emulation_folder_is_found() {
        let root = std::env::temp_dir().join("emuhub_find_test");
        let _ = std::fs::remove_dir_all(&root);
        let (home, drive) = (root.join("home"), root.join("D"));
        std::fs::create_dir_all(drive.join("Emulation/roms")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(find_roms_dir(&home, &[home.clone(), drive.clone()]), drive.join("Emulation/roms"));
        assert_eq!(find_roms_dir(&home, &[home.clone()]), home.join("Emulation/roms"));
    }

    #[test]
    fn names_are_cleaned_for_lookups() {
        assert_eq!(search_title("Super Mario World (USA) (Rev 1)"), "Super Mario World");
        assert_eq!(search_title("Sonic [!]"), "Sonic");
        assert_eq!(thumb_name("Q*bert: Arcade"), "Q_bert_ Arcade");
        assert_eq!(url_encode("A B(1)"), "A%20B%281%29");
        assert_eq!(percent_decode("Mario%20Kart%20DS%20(USA,%20Australia)"), "Mario Kart DS (USA, Australia)");
    }

    #[test]
    fn eden_gets_keys_and_firmware_from_the_backup() {
        let root = std::env::temp_dir().join("emuhub_eden_test");
        let _ = std::fs::remove_dir_all(&root);
        let bios = root.join("Emulation/bios/eden");
        std::fs::create_dir_all(&bios).unwrap();
        std::fs::write(bios.join("prod.keys"), b"keys").unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(bios.join("Firmware.21.1.0.zip")).unwrap());
        // "../evil.nca" checks that archive paths can't escape the firmware folder.
        for name in ["a.nca", "sub/b.nca", "../evil.nca"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, b"x").unwrap();
        }
        zip.finish().unwrap();
        let exe = root.join("eden/eden.exe");
        std::fs::create_dir_all(root.join("eden/user")).unwrap(); // portable mode
        let cfg = Config { roms_dir: root.join("Emulation/roms"), ..default_config(&root) };
        prepare_eden(&cfg, &exe).unwrap();
        let user = root.join("eden/user");
        assert_eq!(std::fs::read(user.join("keys/prod.keys")).unwrap(), b"keys");
        let registered = user.join("nand/system/Contents/registered");
        let mut files: Vec<String> = std::fs::read_dir(&registered).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
        files.sort();
        assert_eq!(files, ["a.nca", "b.nca", "evil.nca"]);
        assert!(!root.join("eden/user/nand/system/Contents/evil.nca").exists());
    }

    #[test]
    fn create_folders_builds_the_emudeck_layout_and_keeps_files() {
        let root = std::env::temp_dir().join("emuhub_folders_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Emulation/bios/eden")).unwrap();
        std::fs::write(root.join("Emulation/bios/eden/prod.keys"), b"keys").unwrap();
        let cfg = Config { roms_dir: root.join("Emulation/roms"), ..default_config(&root) };
        create_folders(&cfg).unwrap();
        create_folders(&cfg).unwrap(); // running twice is fine
        assert!(root.join("Emulation/roms/switch").is_dir());
        assert!(root.join("Emulation/tools/eden").is_dir());
        assert_eq!(std::fs::read(root.join("Emulation/bios/eden/prod.keys")).unwrap(), b"keys");
    }

    #[test]
    fn picked_folders_become_an_emulation_folder() {
        let root = std::env::temp_dir().join("emuhub_pick_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Backup/roms")).unwrap();
        assert_eq!(roms_dir_for(&root.join("Backup")), root.join("Backup/roms")); // existing copy
        assert_eq!(roms_dir_for(&root.join("Emulation")), root.join("Emulation/roms"));
        assert_eq!(roms_dir_for(&root.join("Games")), root.join("Games/Emulation/roms")); // new install spot
    }

    #[test]
    fn switch_dlc_and_updates_are_not_games() {
        let dir = std::env::temp_dir().join("emuhub_switch_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("switch/dlc")).unwrap();
        std::fs::create_dir_all(dir.join("switch/updates")).unwrap();
        std::fs::write(dir.join("switch/Kirby.xci"), b"").unwrap();
        std::fs::write(dir.join("switch/dlc/Kirby DLC.nsp"), b"").unwrap();
        std::fs::write(dir.join("switch/updates/Kirby v1.nsp"), b"").unwrap();
        let names: Vec<String> = scan(&dir, &systems()).into_iter().map(|g| g.name).collect();
        assert_eq!(names, ["Kirby"]);
    }

    #[test]
    fn mac_programs_are_found_inside_their_app_bundle() {
        let exe = Path::new("/Applications/RetroArch.app/Contents/MacOS/RetroArch");
        assert_eq!(app_bundle(exe), Some(Path::new("/Applications/RetroArch.app")));
        assert_eq!(app_bundle(Path::new("/usr/bin/retroarch")), None);
    }

    #[test]
    fn ago_reads_naturally() {
        assert_eq!(ago(now() - 35), "35 seconds ago");
        assert_eq!(ago(now() - 3600), "1 hour ago");
        assert_eq!(ago(now() - 5 * 86400), "5 days ago");
    }

    #[test]
    fn short_names_find_the_best_libretro_region() {
        let html = r#"<a href="Mario%20Kart%20DS%20(Japan).png">x</a><a href="Mario%20Kart%20DS%20(Europe)%20(Demo).png">x</a>
            <a href="Mario%20Kart%20DS%20(USA,%20Australia).png">x</a><a href="Mario%20Party%20DS%20(USA).png">x</a>"#;
        let names = parse_listing(html);
        let game = Game { system: "nds".into(), name: "Mario Kart DS".into(), path: PathBuf::new() };
        assert_eq!(libretro_matches(&game, &names), ["Mario Kart DS (USA, Australia)", "Mario Kart DS (Japan)", "Mario Kart DS (Europe) (Demo)"]);
    }
}
