//! Free asset libraries, searched and downloaded from inside the editor: Poly Haven and
//! ambientCG, whose models, textures and skies are all CC0.
//!
//! This module is the part that talks to them, with no interface: a search returns
//! [`LibraryAsset`]s, a download puts an asset's files in a per-user cache, and
//! [`import_download`] brings a downloaded asset into a project through the same pipeline as
//! any other file — a model through [`crate::import`], a texture set through
//! [`crate::texture_set`], a sky copied as its `.hdr`. Every import says where it came from,
//! so the editor can write the `LICENSES.md` line itself.
//!
//! Network access goes through [`Fetch`], so the editor's is real and the tests' is a
//! recording: no test reaches the internet, and nothing here does until someone searches.
//!
//! **Terms.** The assets are CC0 on both sites and need no credit. Poly Haven's API terms
//! (read 2026-09-23) ask two things of software built on the live API: requests carry a
//! User-Agent naming the software ([`USER_AGENT`]), and the interface makes it clear the
//! content comes from Poly Haven — the editor's library tab names each source on its own
//! toggle and on every result. ambientCG asks for nothing beyond reasonable use, and says
//! plainly that its API is one person's work, so results are cached and requests are few.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::ImportError;

/// What every request says it is, as Poly Haven's terms ask.
pub const USER_AGENT: &str =
    "AckeeEngineEditor/0.1 (+https://github.com/Ackee-Game-Engine/Ackee-Game-Engine)";

/// Downloads larger than this are refused before they start: an 8K PNG set is about half a
/// gigabyte, and anything past this is a mistake in the resolution picked.
pub const MAX_DOWNLOAD: u64 = 2 << 30;

/// Where the assets come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    PolyHaven,
    AmbientCg,
}

impl Source {
    pub const ALL: [Source; 2] = [Source::PolyHaven, Source::AmbientCg];

    /// The name the interface shows, which is also the credit Poly Haven's terms ask for.
    pub fn label(self) -> &'static str {
        match self {
            Self::PolyHaven => "Poly Haven",
            Self::AmbientCg => "ambientCG",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::PolyHaven => "polyhaven",
            Self::AmbientCg => "ambientcg",
        }
    }
}

/// The kinds of asset the libraries hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Model,
    /// A set of PBR maps that becomes a material.
    Texture,
    /// An equirectangular sky that becomes the environment.
    Hdri,
}

impl AssetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Model => "Models",
            Self::Texture => "Textures",
            Self::Hdri => "HDRIs",
        }
    }
}

/// One search result.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryAsset {
    pub source: Source,
    /// The site's own id (`aerial_asphalt_01`, `Bricks105`).
    pub id: String,
    pub name: String,
    pub kind: AssetKind,
    pub authors: Vec<String>,
    /// A small preview image.
    pub thumbnail: Option<String>,
    /// The asset's page, for the licence line and for a person to look at.
    pub page: String,
    /// The resolutions it comes in, smallest first (`1k`, `2k`, ...).
    pub resolutions: Vec<String>,
}

impl LibraryAsset {
    /// The SPDX licence of everything both libraries publish.
    pub const LICENCE: &'static str = "CC0-1.0";

    /// The credit a `LICENSES.md` line gives: who made it and where it came from.
    pub fn credit(&self) -> String {
        let by = if self.authors.is_empty() {
            String::new()
        } else {
            format!(" by {}", self.authors.join(", "))
        };
        format!(
            "{}{by}, {} ({}), {}",
            self.name,
            self.source.label(),
            self.page,
            Self::LICENCE
        )
    }
}

/// Something that fetches a URL: the network in the editor, a recording in the tests.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// A search.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub source: Source,
    pub kind: AssetKind,
    /// Words to look for; empty lists the most popular.
    pub text: String,
    pub limit: usize,
}

/// Searches one library.
pub fn search(fetch: &dyn Fetch, query: &Query) -> Result<Vec<LibraryAsset>, String> {
    match query.source {
        Source::PolyHaven => poly_haven::search(fetch, query),
        Source::AmbientCg => ambient_cg::search(fetch, query),
    }
}

/// An asset's files, downloaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Downloaded {
    pub asset: LibraryAsset,
    pub resolution: String,
    /// The folder the files are in.
    pub dir: PathBuf,
    /// Every file, relative to `dir`, sorted.
    pub files: Vec<PathBuf>,
}

/// Downloads an asset at `resolution` into `cache/<source>/<id>/<resolution>/`, or finds it
/// there from an earlier download. Poly Haven's files are checked against the MD5 its API
/// lists for each.
pub fn download(
    fetch: &dyn Fetch,
    asset: &LibraryAsset,
    resolution: &str,
    cache: &Path,
) -> Result<Downloaded, String> {
    let dir = cache
        .join(asset.source.key())
        .join(safe_component(&asset.id)?)
        .join(safe_component(resolution)?);
    let done = dir.join(".complete");
    if !done.is_file() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        match asset.source {
            Source::PolyHaven => poly_haven::download(fetch, asset, resolution, &dir)?,
            Source::AmbientCg => ambient_cg::download(fetch, asset, resolution, &dir)?,
        }
        std::fs::write(&done, b"").map_err(|e| format!("{}: {e}", done.display()))?;
    }
    let mut files = Vec::new();
    list_files(&dir, &dir, &mut files);
    files.retain(|f| f.as_os_str() != ".complete");
    files.sort();
    Ok(Downloaded {
        asset: asset.clone(),
        resolution: resolution.to_owned(),
        dir,
        files,
    })
}

fn list_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            list_files(root, &path, out);
        } else if let Ok(relative) = path.strip_prefix(root) {
            out.push(relative.to_owned());
        }
    }
}

/// A path component from a site's data: no separators, no `..`, nothing a malicious
/// response could use to write outside the cache.
fn safe_component(text: &str) -> Result<&str, String> {
    let ok = !text.is_empty()
        && text != "."
        && text != ".."
        && !text.contains(['/', '\\', ':'])
        && !text.chars().any(char::is_control);
    ok.then_some(text)
        .ok_or_else(|| format!("`{text}` cannot name a file"))
}

/// A relative path from a site's data, checked the same way part by part.
fn safe_relative(text: &str) -> Result<PathBuf, String> {
    let mut path = PathBuf::new();
    for part in text.split(['/', '\\']) {
        path.push(safe_component(part)?);
    }
    Ok(path)
}

fn save(dir: &Path, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn json(fetch: &dyn Fetch, url: &str) -> Result<Value, String> {
    let bytes = fetch.get(url)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{url}: not JSON: {e}"))
}

/// Percent-encodes a query parameter.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.trim().to_lowercase().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What a downloaded asset became in the project.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedAsset {
    /// The file a scene uses: the model, the material, or the sky.
    pub primary: PathBuf,
    /// Every file written, for undo.
    pub written: Vec<PathBuf>,
    pub warnings: Vec<String>,
    /// The `LICENSES.md` credit, from [`LibraryAsset::credit`].
    pub credit: String,
}

/// Brings a downloaded asset into `into`: a model through the import pipeline, a texture set
/// as a material, a sky copied as it is.
pub fn import_download(download: &Downloaded, into: &Path) -> Result<ImportedAsset, ImportError> {
    let asset = &download.asset;
    let absolute: Vec<PathBuf> = download
        .files
        .iter()
        .map(|f| download.dir.join(f))
        .collect();
    let credit = asset.credit();
    match asset.kind {
        AssetKind::Model => {
            let model = absolute
                .iter()
                .find(|f| crate::is_importable(f))
                .ok_or_else(|| {
                    ImportError::unsupported(&download.dir, "the download holds no model")
                })?;
            let mut request = crate::ImportRequest::new(model, into);
            request.name = Some(asset.id.clone());
            request.overwrite = true;
            let imported = crate::import(&request)?;
            Ok(ImportedAsset {
                primary: imported.model_path,
                written: imported.written,
                warnings: imported.warnings,
                credit,
            })
        }
        AssetKind::Texture => {
            use crate::texture_set::{DetectOptions, MaterialRequest, detect, write_material};
            // A download is one set; the maps the engine has no slot for are left out.
            let set = detect(&absolute, &DetectOptions::default())
                .into_iter()
                .max_by_key(|set| set.maps.len())
                .ok_or_else(|| {
                    ImportError::unsupported(&download.dir, "the download holds no texture maps")
                })?;
            let mut request = MaterialRequest::new(into);
            request.name = Some(asset.id.clone());
            request.overwrite = true;
            let written = write_material(&set, &request)?;
            Ok(ImportedAsset {
                primary: written.material,
                written: written.written,
                warnings: written.notes,
                credit,
            })
        }
        AssetKind::Hdri => {
            let sky = absolute
                .iter()
                .find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("hdr")))
                .ok_or_else(|| {
                    ImportError::unsupported(&download.dir, "the download holds no .hdr")
                })?;
            std::fs::create_dir_all(into).map_err(|e| ImportError::io(into, e))?;
            let target = into.join(format!("{}.hdr", asset.id));
            std::fs::copy(sky, &target).map_err(|e| ImportError::io(sky, e))?;
            Ok(ImportedAsset {
                primary: target.clone(),
                written: vec![target],
                warnings: Vec::new(),
                credit,
            })
        }
    }
}

mod poly_haven {
    //! <https://api.polyhaven.com>: `/search` ranks slugs, `/assets` holds their metadata,
    //! `/files/{id}` lists every file at every resolution with its size and MD5.

    use super::*;

    const API: &str = "https://api.polyhaven.com";

    fn type_key(kind: AssetKind) -> &'static str {
        match kind {
            AssetKind::Model => "models",
            AssetKind::Texture => "textures",
            AssetKind::Hdri => "hdris",
        }
    }

    pub fn search(fetch: &dyn Fetch, query: &Query) -> Result<Vec<LibraryAsset>, String> {
        let t = type_key(query.kind);
        let all = json(fetch, &format!("{API}/assets?t={t}"))?;
        let all = all.as_object().ok_or("the asset list is not an object")?;
        let ids: Vec<String> = if query.text.trim().is_empty() {
            // Most downloaded first, the way the site lists them.
            let mut ids: Vec<(&String, i64)> = all
                .iter()
                .map(|(id, a)| (id, a["download_count"].as_i64().unwrap_or(0)))
                .collect();
            ids.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            ids.into_iter().map(|(id, _)| id.clone()).collect()
        } else {
            let found = json(
                fetch,
                &format!(
                    "{API}/search?q={}&t={t}&limit={}",
                    encode(&query.text),
                    query.limit
                ),
            )?;
            found["results"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["slug"].as_str().map(str::to_owned))
                .collect()
        };
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let data = all.get(&id)?;
                Some(asset_of(&id, data, query.kind))
            })
            .take(query.limit)
            .collect())
    }

    fn asset_of(id: &str, data: &Value, kind: AssetKind) -> LibraryAsset {
        let mut authors: Vec<String> = data["authors"]
            .as_object()
            .map(|a| a.keys().cloned().collect())
            .unwrap_or_default();
        authors.sort();
        let largest = data["max_resolution"][0].as_u64().unwrap_or(4096);
        let resolutions = ["1k", "2k", "4k", "8k", "16k"]
            .iter()
            .zip([1024u64, 2048, 4096, 8192, 16384])
            .filter(|(_, size)| *size <= largest.max(1024))
            .map(|(name, _)| (*name).to_owned())
            .collect();
        LibraryAsset {
            source: Source::PolyHaven,
            id: id.to_owned(),
            name: data["name"].as_str().unwrap_or(id).to_owned(),
            kind,
            authors,
            thumbnail: data["thumbnail_url"].as_str().map(str::to_owned),
            page: format!("https://polyhaven.com/a/{id}"),
            resolutions,
        }
    }

    /// One file from the `/files` tree: where to get it, how big it is and its MD5.
    struct Remote {
        url: String,
        size: u64,
        md5: Option<String>,
    }

    fn remote(node: &Value) -> Option<Remote> {
        Some(Remote {
            url: node["url"].as_str()?.to_owned(),
            size: node["size"].as_u64().unwrap_or(0),
            md5: node["md5"].as_str().map(str::to_owned),
        })
    }

    pub fn download(
        fetch: &dyn Fetch,
        asset: &LibraryAsset,
        resolution: &str,
        dir: &Path,
    ) -> Result<(), String> {
        let tree = json(fetch, &format!("{API}/files/{}", asset.id))?;
        // (relative path, remote)
        let mut wanted: Vec<(PathBuf, Remote)> = Vec::new();
        match asset.kind {
            AssetKind::Model => {
                let gltf = &tree["gltf"][resolution]["gltf"];
                let main = remote(gltf)
                    .ok_or_else(|| format!("{} has no glTF at {resolution}", asset.id))?;
                wanted.push((PathBuf::from(format!("{}.gltf", asset.id)), main));
                if let Some(include) = gltf["include"].as_object() {
                    for (path, node) in include {
                        if let Some(file) = remote(node) {
                            wanted.push((safe_relative(path)?, file));
                        }
                    }
                }
            }
            AssetKind::Texture => {
                // The maps the engine's materials read, as PNG where there is one: the
                // OpenGL normal map rather than the DirectX one, and the packed
                // occlusion-roughness-metallic map where the set has it.
                for map in ["Diffuse", "nor_gl", "arm", "Rough", "AO", "Metal"] {
                    let Some(node) = tree[map][resolution].as_object() else {
                        continue;
                    };
                    let file = node.get("png").or_else(|| node.get("jpg")).and_then(remote);
                    if let Some(file) = file {
                        let name = file.url.rsplit('/').next().unwrap_or(map).to_owned();
                        wanted.push((safe_relative(&name)?, file));
                    }
                }
                if wanted.is_empty() {
                    return Err(format!("{} has no maps at {resolution}", asset.id));
                }
            }
            AssetKind::Hdri => {
                let file = remote(&tree["hdri"][resolution]["hdr"])
                    .ok_or_else(|| format!("{} has no .hdr at {resolution}", asset.id))?;
                wanted.push((
                    PathBuf::from(format!("{}_{resolution}.hdr", asset.id)),
                    file,
                ));
            }
        }
        let total: u64 = wanted.iter().map(|(_, r)| r.size).sum();
        if total > MAX_DOWNLOAD {
            return Err(format!(
                "{} at {resolution} is {} MB; pick a smaller resolution",
                asset.id,
                total >> 20
            ));
        }
        for (relative, file) in wanted {
            let bytes = fetch.get(&file.url)?;
            if let Some(expected) = &file.md5 {
                let actual = super::md5_hex(&bytes);
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(format!(
                        "{} arrived damaged (its MD5 is {actual}, not {expected})",
                        relative.display()
                    ));
                }
            }
            save(dir, &relative, &bytes)?;
        }
        Ok(())
    }
}

mod ambient_cg {
    //! <https://ambientcg.com/api/v3/assets>: one call answers a search with titles,
    //! thumbnails and every download, each a zip of the maps at one resolution.

    use super::*;

    const API: &str = "https://ambientcg.com/api/v3/assets";

    fn type_key(kind: AssetKind) -> &'static str {
        match kind {
            AssetKind::Model => "3d-model",
            AssetKind::Texture => "material",
            AssetKind::Hdri => "hdri",
        }
    }

    fn url(query: &Query) -> String {
        let mut url = format!(
            "{API}?type={}&limit={}&include=title,downloads,thumbnails",
            type_key(query.kind),
            query.limit.clamp(1, 500)
        );
        if !query.text.trim().is_empty() {
            url.push_str(&format!("&q={}", encode(&query.text)));
        }
        url
    }

    pub fn search(fetch: &dyn Fetch, query: &Query) -> Result<Vec<LibraryAsset>, String> {
        let found = json(fetch, &url(query))?;
        Ok(found["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| asset_of(a, query.kind))
            .collect())
    }

    fn asset_of(data: &Value, kind: AssetKind) -> Option<LibraryAsset> {
        let id = data["id"].as_str()?.to_owned();
        let mut resolutions: Vec<String> = data["downloads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["extension"].as_str() == Some("zip"))
            .filter_map(|d| d["attributes"].as_str().map(str::to_owned))
            .collect();
        resolutions.sort_by_key(|r| resolution_order(r));
        resolutions.dedup();
        Some(LibraryAsset {
            source: Source::AmbientCg,
            name: data["title"].as_str().unwrap_or(&id).to_owned(),
            kind,
            authors: Vec::new(),
            thumbnail: data["thumbnails"]["256-PNG"].as_str().map(str::to_owned),
            page: format!("https://ambientcg.com/a/{id}"),
            resolutions,
            id,
        })
    }

    /// `1K-JPG` before `1K-PNG` before `2K-JPG`: size first, then JPG, the smaller download.
    fn resolution_order(attributes: &str) -> (u32, bool, String) {
        let size = attributes
            .split('-')
            .next()
            .and_then(|s| s.trim_end_matches(['K', 'k']).parse().ok())
            .unwrap_or(u32::MAX);
        (size, !attributes.ends_with("JPG"), attributes.to_owned())
    }

    pub fn download(
        fetch: &dyn Fetch,
        asset: &LibraryAsset,
        resolution: &str,
        dir: &Path,
    ) -> Result<(), String> {
        let found = json(
            fetch,
            &format!("{API}?id={}&include=title,downloads", asset.id),
        )?;
        let entry = found["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|a| a["downloads"].as_array().into_iter().flatten())
            .find(|d| d["attributes"].as_str() == Some(resolution))
            .ok_or_else(|| format!("{} has no {resolution} download", asset.id))?;
        if entry["size"].as_u64().unwrap_or(0) > MAX_DOWNLOAD {
            return Err(format!("{} at {resolution} is too large", asset.id));
        }
        let url = entry["url"].as_str().ok_or("the download has no URL")?;
        let bytes = fetch.get(url)?;
        super::unzip(&bytes, dir)
    }
}

/// Extracts a zip into `dir`, refusing any entry that would land outside it.
fn unzip(bytes: &[u8], dir: &Path) -> Result<(), String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip: {e}"))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() {
            continue;
        }
        let relative = safe_relative(file.name())?;
        let mut data = Vec::with_capacity(file.size() as usize);
        std::io::Read::read_to_end(&mut file, &mut data).map_err(|e| e.to_string())?;
        save(dir, &relative, &data)?;
    }
    Ok(())
}

fn md5_hex(bytes: &[u8]) -> String {
    use md5::Digest;
    let digest = md5::Md5::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The real network, through ureq, with the User-Agent Poly Haven's terms ask for.
#[derive(Debug)]
pub struct HttpFetch {
    agent: ureq::Agent,
}

impl Default for HttpFetch {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(600)))
            .user_agent(USER_AGENT)
            .build();
        Self {
            agent: config.into(),
        }
    }
}

impl Fetch for HttpFetch {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        if !url.starts_with("https://") {
            return Err(format!("{url}: only https is fetched"));
        }
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_DOWNLOAD)
            .read_to_vec()
            .map_err(|e| format!("{url}: {e}"))
    }
}

/// The folder downloads are cached in: per user, beside nothing in any project, so two
/// projects share a download and none of them commits it.
pub fn default_cache() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("Ackee").join("library")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A recording: URL to bytes.
    struct Recording(HashMap<String, Vec<u8>>);

    impl Fetch for Recording {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            self.0
                .get(url)
                .cloned()
                .ok_or_else(|| format!("not recorded: {url}"))
        }
    }

    fn png(color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(color));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ackee-library-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn poly_haven() -> Recording {
        let diff = png([200, 100, 50, 255]);
        let normal = png([128, 128, 255, 255]);
        let arm = png([255, 128, 0, 255]);
        let mut r = HashMap::new();
        r.insert(
            "https://api.polyhaven.com/assets?t=textures".into(),
            serde_json::to_vec(&serde_json::json!({
                "aerial_asphalt_01": {"name": "Aerial Asphalt 01", "download_count": 10,
                    "authors": {"Rob Tuytel": "All"}, "max_resolution": [8192, 8192],
                    "thumbnail_url": "https://cdn.polyhaven.com/a.png"},
                "brick_wall_02": {"name": "Brick Wall 02", "download_count": 50,
                    "authors": {"Someone": "All"}, "max_resolution": [2048, 2048]}
            }))
            .unwrap(),
        );
        r.insert(
            "https://api.polyhaven.com/search?q=asphalt&t=textures&limit=5".into(),
            serde_json::to_vec(&serde_json::json!({
                "results": [{"slug": "aerial_asphalt_01", "score": 0.6}, {"slug": "gone", "score": 0.5}]
            }))
            .unwrap(),
        );
        let file = |name: &str, bytes: &[u8]| {
            serde_json::json!({"png": {"url": format!("https://dl.polyhaven.org/{name}"),
                "size": bytes.len(), "md5": md5_hex(bytes)}})
        };
        r.insert(
            "https://api.polyhaven.com/files/aerial_asphalt_01".into(),
            serde_json::to_vec(&serde_json::json!({
                "Diffuse": {"1k": file("aerial_asphalt_01_diff_1k.png", &diff)},
                "nor_gl": {"1k": file("aerial_asphalt_01_nor_gl_1k.png", &normal)},
                "nor_dx": {"1k": file("aerial_asphalt_01_nor_dx_1k.png", &normal)},
                "arm": {"1k": file("aerial_asphalt_01_arm_1k.png", &arm)}
            }))
            .unwrap(),
        );
        r.insert(
            "https://dl.polyhaven.org/aerial_asphalt_01_diff_1k.png".into(),
            diff,
        );
        r.insert(
            "https://dl.polyhaven.org/aerial_asphalt_01_nor_gl_1k.png".into(),
            normal,
        );
        r.insert(
            "https://dl.polyhaven.org/aerial_asphalt_01_arm_1k.png".into(),
            arm,
        );
        Recording(r)
    }

    #[test]
    fn poly_haven_search_ranks_by_the_api_and_lists_popular_without_words() {
        let fetch = poly_haven();
        let mut query = Query {
            source: Source::PolyHaven,
            kind: AssetKind::Texture,
            text: "Asphalt".into(),
            limit: 5,
        };
        let found = search(&fetch, &query).unwrap();
        assert_eq!(found.len(), 1, "a slug the list does not have is dropped");
        assert_eq!(found[0].name, "Aerial Asphalt 01");
        assert_eq!(found[0].resolutions, ["1k", "2k", "4k", "8k"]);
        assert_eq!(found[0].page, "https://polyhaven.com/a/aerial_asphalt_01");
        assert!(found[0].credit().contains("Rob Tuytel"));
        assert!(found[0].credit().contains("CC0-1.0"));

        query.text.clear();
        let popular = search(&fetch, &query).unwrap();
        assert_eq!(popular[0].id, "brick_wall_02");
    }

    #[test]
    fn a_download_is_checked_cached_and_takes_the_opengl_normal_map() {
        let fetch = poly_haven();
        let asset = search(
            &fetch,
            &Query {
                source: Source::PolyHaven,
                kind: AssetKind::Texture,
                text: "asphalt".into(),
                limit: 5,
            },
        )
        .unwrap()
        .remove(0);
        let cache = scratch("download");
        let first = download(&fetch, &asset, "1k", &cache).unwrap();
        assert_eq!(first.files.len(), 3);
        assert!(
            first
                .files
                .iter()
                .all(|f| !f.to_string_lossy().contains("nor_dx"))
        );
        // The second time comes from the cache: an empty recording would fail otherwise.
        let again = download(&Recording(HashMap::new()), &asset, "1k", &cache).unwrap();
        assert_eq!(again.files, first.files);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_downloaded_set_becomes_a_material_with_its_credit() {
        let fetch = poly_haven();
        let asset = search(
            &fetch,
            &Query {
                source: Source::PolyHaven,
                kind: AssetKind::Texture,
                text: "asphalt".into(),
                limit: 5,
            },
        )
        .unwrap()
        .remove(0);
        let root = scratch("material");
        let downloaded = download(&fetch, &asset, "1k", &root.join("cache")).unwrap();
        let imported = import_download(&downloaded, &root.join("assets")).unwrap();
        assert!(
            imported
                .primary
                .to_string_lossy()
                .ends_with("aerial_asphalt_01.material.ron"),
            "{}",
            imported.primary.display()
        );
        assert!(imported.written.contains(&imported.primary));
        assert!(
            imported
                .credit
                .starts_with("Aerial Asphalt 01 by Rob Tuytel, Poly Haven")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let mut fetch = poly_haven();
        fetch.0.insert(
            "https://dl.polyhaven.org/aerial_asphalt_01_arm_1k.png".into(),
            b"not what was promised".to_vec(),
        );
        let asset = search(
            &fetch,
            &Query {
                source: Source::PolyHaven,
                kind: AssetKind::Texture,
                text: "asphalt".into(),
                limit: 5,
            },
        )
        .unwrap()
        .remove(0);
        let cache = scratch("damaged");
        let error = download(&fetch, &asset, "1k", &cache).unwrap_err();
        assert!(error.contains("MD5"), "{error}");
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn ambient_cg_search_and_zip_download() {
        let mut zip_bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_bytes));
            let options = zip::write::SimpleFileOptions::default();
            for (name, color) in [
                ("Bricks105_1K-PNG_Color.png", [180, 90, 60, 255]),
                ("Bricks105_1K-PNG_NormalGL.png", [128, 128, 255, 255]),
                ("Bricks105_1K-PNG_Roughness.png", [200, 200, 200, 255]),
            ] {
                writer.start_file(name, options).unwrap();
                std::io::Write::write_all(&mut writer, &png(color)).unwrap();
            }
            writer.finish().unwrap();
        }
        let listing = serde_json::json!({"assets": [{
            "id": "Bricks105", "title": "Bricks 105",
            "downloads": [
                {"attributes": "2K-JPG", "extension": "zip", "url": "https://ambientcg.com/get?file=Bricks105_2K-JPG.zip", "size": 10},
                {"attributes": "1K-PNG", "extension": "zip", "url": "https://ambientcg.com/get?file=Bricks105_1K-PNG.zip", "size": zip_bytes.len()},
                {"attributes": "1K-JPG", "extension": "zip", "url": "https://ambientcg.com/get?file=Bricks105_1K-JPG.zip", "size": 10}
            ],
            "thumbnails": {"256-PNG": "https://acg-media.struffelproductions.com/t.png"}
        }]});
        let mut r = HashMap::new();
        r.insert(
            "https://ambientcg.com/api/v3/assets?type=material&limit=10&include=title,downloads,thumbnails&q=bricks".into(),
            serde_json::to_vec(&listing).unwrap(),
        );
        r.insert(
            "https://ambientcg.com/api/v3/assets?id=Bricks105&include=title,downloads".into(),
            serde_json::to_vec(&listing).unwrap(),
        );
        r.insert(
            "https://ambientcg.com/get?file=Bricks105_1K-PNG.zip".into(),
            zip_bytes,
        );
        let fetch = Recording(r);
        let found = search(
            &fetch,
            &Query {
                source: Source::AmbientCg,
                kind: AssetKind::Texture,
                text: "bricks".into(),
                limit: 10,
            },
        )
        .unwrap();
        assert_eq!(found[0].resolutions, ["1K-JPG", "1K-PNG", "2K-JPG"]);
        let cache = scratch("ambientcg");
        let downloaded = download(&fetch, &found[0], "1K-PNG", &cache).unwrap();
        assert_eq!(downloaded.files.len(), 3);
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn nothing_from_a_response_can_escape_the_cache() {
        assert!(safe_relative("textures/a.png").is_ok());
        assert!(safe_relative("../a.png").is_err());
        assert!(safe_relative("C:/a.png").is_err());
        assert!(safe_component("..").is_err());
    }
}
