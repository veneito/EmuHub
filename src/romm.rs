//! RomM server: lists its games into the library and downloads them into the roms folder.
use crate::emu::{self, Config, Game};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A game that lives on the RomM server. Cached in romm.json so startup never waits on the network.
#[derive(Serialize, Deserialize, Clone)]
pub struct Remote {
    pub id: u32,
    pub system: String,
    pub name: String,
    pub file: String,
    pub size: u64,
    /// RomM's cover path on the server (/assets/romm/resources/…); empty when the server has none.
    #[serde(default)]
    pub cover: String,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Rom>,
    total: usize,
}

#[derive(Deserialize)]
struct Rom {
    id: u32,
    platform_fs_slug: String,
    fs_name: String,
    #[serde(default)]
    fs_size_bytes: u64,
    #[serde(default)]
    has_simple_single_file: bool,
    path_cover_large: Option<String>,
}

/// Fails fast when the server is away; a read only times out after 15 s of silence, so big downloads are fine.
fn agent() -> ureq::Agent {
    // One agent so connections are reused; a fresh TLS handshake per cover made 10,000 covers crawl.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(5)).timeout_read(std::time::Duration::from_secs(15)).max_idle_connections_per_host(32).build()).clone()
}

fn request(cfg: &Config, path: &str) -> ureq::Request {
    agent().get(&format!("{}{path}", cfg.romm_url.trim_end_matches('/'))).set("Authorization", &format!("Bearer {}", cfg.romm_token))
}

fn cache_file() -> PathBuf {
    emu::config_dir().join("romm.json")
}

/// A file name from the server becomes a path on disk, so it must be a plain name.
fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != ".." && !name.contains(['/', '\\'])
}

/// Fetches every game on the server and caches the list. Returns how many are usable here.
// shortcut: multi-file ROMs (folders, zipped sets) are skipped; add them when a user needs one.
pub fn sync(cfg: &Config) -> Result<usize, String> {
    let known: std::collections::HashSet<String> = emu::systems().into_iter().map(|s| s.id).collect();
    let (mut all, mut offset) = (Vec::new(), 0);
    loop {
        let page: Page = request(cfg, &format!("/api/roms?limit=500&offset={offset}"))
            .call()
            .map_err(|e| format!("RomM: {e}"))?
            .into_json()
            .map_err(|e| format!("RomM: {e}"))?;
        let got = page.items.len();
        offset += got;
        all.extend(page.items.into_iter().filter(|r| r.has_simple_single_file && !r.fs_name.to_lowercase().starts_with("[bios]") && safe_name(&r.fs_name) && known.contains(&r.platform_fs_slug)).map(|r| {
            let name = Path::new(&r.fs_name).file_stem().map_or(r.fs_name.clone(), |s| s.to_string_lossy().into_owned());
            Remote { id: r.id, system: r.platform_fs_slug, name: name, file: r.fs_name, size: r.fs_size_bytes, cover: r.path_cover_large.unwrap_or_default() }
        }));
        if got == 0 || offset >= page.total {
            break;
        }
    }
    emu::write_atomic(&cache_file(), &serde_json::to_vec(&all).unwrap())?;
    // BIOS is best effort: a server without firmware shouldn't fail the sync.
    let _ = fetch_bios(cfg);
    Ok(all.len())
}

/// Downloads the BIOS files the library's systems need and the roms/bios folder lacks, if the server has them.
/// Returns how many it fetched. Names to write come from systems.json, never from the server.
fn fetch_bios(cfg: &Config) -> Result<usize, String> {
    #[derive(Deserialize)]
    struct Firmware {
        id: u32,
        file_name: String,
    }
    let firmware: Vec<Firmware> = request(cfg, "/api/firmware").call().map_err(|e| e.to_string())?.into_json().map_err(|e| e.to_string())?;
    let bios_dir = emu::emulation_dir(cfg).join("bios");
    let mut fetched = 0;
    for system in emu::systems() {
        for rel in emu::missing_bios(cfg, &system) {
            let base = Path::new(rel).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let Some(f) = firmware.iter().find(|f| f.file_name.to_lowercase() == base) else { continue };
            let mut bytes = Vec::new();
            let url = format!("/api/firmware/{}/content/{}", f.id, emu::url_encode(&f.file_name));
            if request(cfg, &url).call().ok().and_then(|r| r.into_reader().read_to_end(&mut bytes).ok()).is_some() && emu::write_atomic(&bios_dir.join(rel), &bytes).is_ok() {
                fetched += 1;
            }
        }
    }
    Ok(fetched)
}

/// Cached server games with the path they have, or will download to, in the roms folder.
// shortcut: matches by system and file name, so a local ROM in a subfolder or renamed isn't matched; use /api/roms/by-hash if that matters.
pub fn cached(cfg: &Config) -> Vec<(Game, Remote)> {
    let list: Vec<Remote> = std::fs::read(cache_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    list.into_iter()
        .map(|r| (Game { system: r.system.clone(), name: r.name.clone(), path: cfg.roms_dir.join(&r.system).join(&r.file) }, r))
        .collect()
}

/// Saves RomM's own cover as the game's cover, so the library matches the server. False if it has none.
pub fn fetch_cover(cfg: &Config, remote: &Remote, game: &Game) -> bool {
    if remote.cover.is_empty() || emu::cover_path(game).exists() {
        return false;
    }
    let path = remote.cover.split('?').next().unwrap_or_default();
    let url = format!("/{}", path.trim_start_matches('/'));
    let mut bytes = Vec::new();
    request(cfg, &url).call().ok().and_then(|r| r.into_reader().read_to_end(&mut bytes).ok()).is_some()
        && emu::write_atomic(&emu::default_cover(game), &emu::shrink_cover(&bytes)).is_ok()
}

/// Streams the ROM to `<path>.part` (resuming one left by an earlier try), then renames it into place.
pub fn download(cfg: &Config, remote: &Remote, dest: &Path, done: &AtomicU64) -> Result<(), String> {
    if !safe_name(&remote.file) {
        return Err("RomM sent an unsafe file name.".into());
    }
    std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
    let part = PathBuf::from(format!("{}.part", dest.display()));
    let have = std::fs::metadata(&part).map_or(0, |m| m.len());
    let mut req = request(cfg, &format!("/api/roms/{}/content/{}", remote.id, emu::url_encode(&remote.file)));
    if have > 0 {
        req = req.set("Range", &format!("bytes={have}-"));
    }
    let resp = match req.call() {
        Ok(r) => r,
        // The .part was already complete.
        Err(ureq::Error::Status(416, _)) => {
            let _ = std::fs::remove_file(&part);
            return download(cfg, remote, dest, done);
        }
        Err(e) => return Err(format!("RomM: {e}")),
    };
    let resumed = resp.status() == 206;
    let mut file = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part).map_err(|e| e.to_string())?;
    done.store(if resumed { have } else { 0 }, Ordering::Relaxed);
    let (mut reader, mut buf) = (resp.into_reader(), vec![0u8; 256 * 1024]);
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Download stopped: {e} (try again to resume)"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    drop(file);
    if remote.size > 0 && std::fs::metadata(&part).map_or(0, |m| m.len()) != remote.size {
        return Err("Download incomplete (try again to resume).".into());
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// The RetroArch save (`<game>.srm`) and the core folder it's in ("" when saves aren't sorted by core).
fn find_save(cfg: &Config, game: &Game) -> Option<(PathBuf, String)> {
    let name = format!("{}.srm", game.path.file_stem()?.to_string_lossy());
    let mut found = Vec::new();
    for dir in emu::retroarch_save_dirs(cfg) {
        found.push((dir.join(&name), String::new()));
        for sub in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
            found.push((sub.path().join(&name), sub.file_name().to_string_lossy().into_owned()));
        }
    }
    found.into_iter().filter(|(p, _)| p.is_file()).max_by_key(|(p, _)| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Backs the game's RetroArch save up to RomM. Call after the game closed; does nothing without a save.
// shortcut: states and non-RetroArch emulators' saves aren't synced; add /api/states when wanted.
pub fn upload_save(cfg: &Config, remote: &Remote, game: &Game) -> Result<(), String> {
    let Some((path, core)) = find_save(cfg, game) else { return Ok(()) };
    let data = std::fs::read(&path).map_err(|e| e.to_string())?;
    let boundary = "----emuhub7d3f1c";
    let name = path.file_name().unwrap().to_string_lossy();
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"saveFile\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    // The core folder rides in `emulator`, so a restore knows where RetroArch looks for the file.
    let url = format!("/api/saves?rom_id={}&emulator={}&overwrite=true", remote.id, emu::url_encode(&core));
    agent().post(&format!("{}{url}", cfg.romm_url.trim_end_matches('/')))
        .set("Authorization", &format!("Bearer {}", cfg.romm_token))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body)
        .map(|_| ())
        .map_err(|e| match e {
            ureq::Error::Status(code, r) => format!("RomM save upload: {code} {}", r.into_string().unwrap_or_default()),
            e => format!("RomM save upload: {e}"),
        })
}

/// Before launch: if this PC has no save for the game but RomM does, puts RomM's newest where RetroArch reads it.
/// Never replaces a local save.
pub fn restore_save(cfg: &Config, remote: &Remote, game: &Game) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Save {
        id: u32,
        #[serde(default)]
        emulator: Option<String>,
        updated_at: String,
    }
    if find_save(cfg, game).is_some() {
        return Ok(false);
    }
    let mut saves: Vec<Save> = request(cfg, &format!("/api/saves?rom_id={}", remote.id)).call().map_err(|e| e.to_string())?.into_json().map_err(|e| e.to_string())?;
    saves.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
    let Some(save) = saves.pop() else { return Ok(false) };
    let (Some(dir), Some(stem)) = (emu::retroarch_save_dirs(cfg).into_iter().next(), game.path.file_stem()) else { return Ok(false) };
    // The core folder came from this app's own upload; it's a plain name or the file isn't ours.
    let core = save.emulator.unwrap_or_default();
    if !(core.is_empty() || safe_name(&core)) {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    request(cfg, &format!("/api/saves/{}/content", save.id)).call().map_err(|e| e.to_string())?.into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    emu::write_atomic(&dir.join(core).join(format!("{}.srm", stem.to_string_lossy())), &bytes)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn safe_names() {
        assert!(super::safe_name("Sonic.md"));
        for bad in ["", "..", "../x", "a/b", "a\\b"] {
            assert!(!super::safe_name(bad), "{bad}");
        }
    }
}
