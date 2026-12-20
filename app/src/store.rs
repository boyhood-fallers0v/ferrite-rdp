use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail, ensure};
use directories::ProjectDirs;
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::i18n::LanguagePreference;

pub const STORE_VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    #[default]
    Dynamic,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardColor {
    #[default]
    Neutral,
    Blue,
    Green,
    Purple,
    Orange,
    Pink,
    Teal,
}

impl CardColor {
    pub const ALL: [Self; 7] = [
        Self::Neutral,
        Self::Blue,
        Self::Green,
        Self::Purple,
        Self::Orange,
        Self::Pink,
        Self::Teal,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

impl Theme {
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[default]
    Blue,
    Green,
    Teal,
    Purple,
    Orange,
    Pink,
}

impl Accent {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Green,
        Self::Teal,
        Self::Purple,
        Self::Orange,
        Self::Pink,
    ];
}

/// Where a connection opened from the manager goes: a window of its own, the way every
/// session used to open, or a tab of the one window that holds all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenMode {
    #[default]
    Window,
    Tab,
}

impl OpenMode {
    pub const ALL: [Self; 2] = [Self::Window, Self::Tab];
}

/// Settings that pick colors; the theme is re-applied when they change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub theme: Theme,
    pub dark_brightness: u8,
    pub accent: Accent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub domain: String,
    pub password: String,
    pub allow_invalid_cert: bool,
    pub display_mode: DisplayMode,
    pub desktop_width: u16,
    pub desktop_height: u16,
    pub window_width: f32,
    pub window_height: f32,
    pub notes: String,
    /// This card's own color; `None` falls back to the default card color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<CardColor>,
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: String::new(),
            host: String::new(),
            port: 3389,
            username: String::new(),
            domain: String::new(),
            password: String::new(),
            allow_invalid_cert: false,
            display_mode: DisplayMode::Dynamic,
            desktop_width: 1920,
            desktop_height: 1080,
            window_width: 1280.0,
            window_height: 800.0,
            notes: String::new(),
            color: None,
        }
    }
}

impl Connection {
    pub fn display_name(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.host
        } else {
            &self.name
        }
    }

    pub fn endpoint(&self) -> String {
        if self.port == 3389 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn initial_window_size(&self) -> (f32, f32) {
        if self.display_mode == DisplayMode::Fixed {
            (
                self.desktop_width.max(640) as f32,
                self.desktop_height.max(480) as f32,
            )
        } else {
            (
                self.window_width.clamp(640.0, 3840.0),
                self.window_height.clamp(480.0, 2160.0),
            )
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.id.is_empty(), "the connection has no identifier");
        ensure!(
            !self.host.trim().chars().any(char::is_whitespace),
            "the server address must not contain spaces"
        );
        ensure!(self.port != 0, "the port must be between 1 and 65535");
        ensure!(
            (640..=7680).contains(&self.desktop_width),
            "the screen width must be between 640 and 7680"
        );
        ensure!(
            (480..=4320).contains(&self.desktop_height),
            "the screen height must be between 480 and 4320"
        );
        ensure!(
            (640.0..=3840.0).contains(&self.window_width),
            "the window width must be between 640 and 3840"
        );
        ensure!(
            (480.0..=2160.0).contains(&self.window_height),
            "the window height must be between 480 and 2160"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Lifts the dark theme, 0–100.
    pub dark_brightness: u8,
    pub accent: Accent,
    pub card_size: u8,
    /// The color of the cards that have no color of their own.
    pub card_color: CardColor,
    pub language: LanguagePreference,
    pub clipboard_enabled: bool,
    pub map_cmd_to_ctrl: bool,
    /// A new connection opens in a window of its own (`Window`) or in a tab of the one
    /// window that holds every session (`Tab`).
    pub open_mode: OpenMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Light,
            dark_brightness: 55,
            accent: Accent::Blue,
            card_size: 55,
            card_color: CardColor::Neutral,
            language: LanguagePreference::En,
            clipboard_enabled: true,
            map_cmd_to_ctrl: true,
            open_mode: OpenMode::Window,
        }
    }
}

impl Settings {
    pub fn appearance(&self) -> Appearance {
        Appearance {
            theme: self.theme,
            dark_brightness: self.dark_brightness,
            accent: self.accent,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreData {
    pub version: u32,
    pub connections: Vec<Connection>,
    pub settings: Settings,
}

impl Default for StoreData {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            connections: Vec::new(),
            settings: Settings::default(),
        }
    }
}

pub struct Store {
    path: PathBuf,
    data_dir: PathBuf,
    data: StoreData,
    saved: StoreData,
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
    pub files: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ExportReport {
    pub exported: usize,
}

impl Store {
    pub fn load_or_default(path: PathBuf, data_dir: PathBuf) -> Result<Self> {
        if path.exists() {
            Self::load(path, data_dir)
        } else {
            Ok(Self {
                path,
                data_dir,
                data: StoreData::default(),
                saved: StoreData::default(),
            })
        }
    }

    pub fn empty(path: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            path,
            data_dir,
            data: StoreData::default(),
            saved: StoreData::default(),
        }
    }

    pub fn load(path: PathBuf, data_dir: PathBuf) -> Result<Self> {
        let metadata =
            fs::metadata(&path).with_context(|| format!("could not open {}", path.display()))?;
        ensure!(
            metadata.len() <= 16 * 1024 * 1024,
            "the connections file is too large"
        );
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let mut data: StoreData = serde_json::from_str(&raw)
            .with_context(|| format!("corrupted file {}", path.display()))?;
        ensure!(
            data.version <= STORE_VERSION,
            "unsupported connections file version"
        );
        data.version = STORE_VERSION;
        for connection in &mut data.connections {
            if connection.id.trim().is_empty() {
                connection.id = Uuid::new_v4().to_string();
            }
        }
        Ok(Self {
            path,
            data_dir,
            saved: data.clone(),
            data,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn previews_dir(&self) -> PathBuf {
        self.data_dir.join("previews")
    }

    pub fn preview_path(&self, id: &str) -> PathBuf {
        self.previews_dir().join(format!("{id}.png"))
    }

    pub fn preview_modified(&self, id: &str) -> Option<SystemTime> {
        fs::metadata(self.preview_path(id))
            .and_then(|metadata| metadata.modified())
            .ok()
    }

    pub fn settings(&self) -> &Settings {
        &self.data.settings
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.data.settings
    }

    pub fn connections(&self) -> &[Connection] {
        &self.data.connections
    }

    pub fn connection(&self, id: &str) -> Option<&Connection> {
        self.data
            .connections
            .iter()
            .find(|connection| connection.id == id)
    }

    #[cfg(test)]
    pub fn connection_mut(&mut self, id: &str) -> Option<&mut Connection> {
        self.data
            .connections
            .iter_mut()
            .find(|connection| connection.id == id)
    }

    #[cfg(test)]
    pub fn add_connection(&mut self) -> String {
        let connection = Connection::default();
        let id = connection.id.clone();
        self.data.connections.push(connection);
        id
    }

    pub fn duplicate_connection(&mut self, id: &str) -> Option<String> {
        let mut copy = self.connection(id)?.clone();
        copy.id = Uuid::new_v4().to_string();
        let name = copy.display_name().to_owned();
        copy.name = format!("{name} (copy)");
        let id = copy.id.clone();
        self.data.connections.push(copy);
        Some(id)
    }

    /// Moves a connection before another one; `None` puts it at the end. Returns whether the
    /// order changed. The order is the order of `connections.json`, so saving keeps it.
    pub fn move_connection_before(&mut self, id: &str, before: Option<&str>) -> bool {
        if before == Some(id) {
            return false;
        }
        let Some(from) = self
            .data
            .connections
            .iter()
            .position(|connection| connection.id == id)
        else {
            return false;
        };
        let connection = self.data.connections.remove(from);
        let to = match before {
            Some(before) => self
                .data
                .connections
                .iter()
                .position(|connection| connection.id == before)
                .unwrap_or(self.data.connections.len()),
            None => self.data.connections.len(),
        };
        let changed = to != from;
        self.data.connections.insert(to, connection);
        changed
    }

    /// Gives one card its own color; `None` returns it to the default card color.
    pub fn set_card_color(&mut self, id: &str, color: Option<CardColor>) -> bool {
        match self
            .data
            .connections
            .iter_mut()
            .find(|connection| connection.id == id)
        {
            Some(connection) => {
                connection.color = color;
                true
            }
            None => false,
        }
    }

    pub fn remove_connection(&mut self, id: &str) -> bool {
        let before = self.data.connections.len();
        self.data
            .connections
            .retain(|connection| connection.id != id);
        if self.data.connections.len() != before {
            let _ = fs::remove_file(self.preview_path(id));
            true
        } else {
            false
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.data != self.saved
    }

    pub fn modified(&self) -> Option<SystemTime> {
        fs::metadata(&self.path)
            .and_then(|metadata| metadata.modified())
            .ok()
    }

    pub fn upsert_connection(&mut self, connection: Connection, is_new: bool) {
        if is_new {
            self.data.connections.push(connection);
        } else if let Some(existing) = self
            .data
            .connections
            .iter_mut()
            .find(|existing| existing.id == connection.id)
        {
            *existing = connection;
        }
    }

    pub fn save_credentials(
        store_path: &Path,
        id: &str,
        username: &str,
        password: &str,
    ) -> Result<()> {
        Self::update_connection(store_path, id, |connection| {
            connection.username = username.to_owned();
            connection.password = password.to_owned();
        })
    }

    /// Remembers how large the window of the session was, for the next session of the same
    /// connection. A size the editor would not accept is cut to the nearest one it would.
    pub fn save_window_size(store_path: &Path, id: &str, width: f32, height: f32) -> Result<()> {
        Self::update_connection(store_path, id, |connection| {
            connection.window_width = width.clamp(640.0, 3840.0);
            connection.window_height = height.clamp(480.0, 2160.0);
        })
    }

    /// Changes one connection of the saved store. The file is read again under its lock and
    /// written back whole, so whatever was changed in it in the meantime is kept.
    fn update_connection(
        store_path: &Path,
        id: &str,
        change: impl FnOnce(&mut Connection),
    ) -> Result<()> {
        let parent = store_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let lock_path = store_path.with_extension("lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)?;
        lock.lock_exclusive()?;

        let result = (|| -> Result<()> {
            let mut data = load_data(store_path)?;
            let connection = data
                .connections
                .iter_mut()
                .find(|connection| connection.id == id)
                .ok_or_else(|| anyhow::anyhow!("connection not found"))?;
            change(connection);
            let encoded =
                serde_json::to_vec_pretty(&data).context("could not serialize the connections")?;
            write_private(store_path, &encoded)
        })();

        let _ = lock.unlock();
        result
    }

    pub fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for connection in &self.data.connections {
            connection.validate()?;
            ensure!(
                ids.insert(connection.id.as_str()),
                "duplicate connection identifier"
            );
        }
        Ok(())
    }

    pub fn save(&mut self) -> Result<()> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let lock_path = self.path.with_extension("lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)?;
        lock.lock_exclusive()?;

        let result = (|| -> Result<()> {
            self.validate()?;
            let encoded = serde_json::to_vec_pretty(&self.data)
                .context("could not serialize the connections")?;
            write_private(&self.path, &encoded)?;
            self.saved = self.data.clone();
            Ok(())
        })();

        let _ = lock.unlock();
        result
    }

    /// Writes one `.rdp` file per connection into `dir`. The files are the ones the RDP
    /// clients of other systems open: Windows App and mstsc on Windows, FreeRDP and Remmina
    /// on Linux. Passwords are not a part of the format, so none is written; the client asks
    /// for one on the first connection.
    pub fn export_rdp_dir(&self, dir: &Path) -> Result<ExportReport> {
        fs::create_dir_all(dir)
            .with_context(|| format!("could not create directory {}", dir.display()))?;
        let mut used = HashSet::new();
        let mut report = ExportReport::default();
        for connection in &self.data.connections {
            // A card without an address never reaches the store; one that did would make a
            // file no client could open.
            if connection.host.trim().is_empty() {
                continue;
            }
            let stem = unique_rdp_stem(connection, &mut used);
            let path = dir.join(format!("{stem}.rdp"));
            write_export(&path, render_rdp_file(connection).as_bytes())?;
            report.exported += 1;
        }
        Ok(report)
    }

    pub fn import_rdp_dir(&mut self, dir: &Path) -> Result<ImportReport> {
        let mut report = ImportReport::default();
        let mut files = Vec::new();
        for entry in fs::read_dir(dir)
            .with_context(|| format!("could not read directory {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rdp"))
            {
                files.push(path);
            }
        }
        files.sort();

        let mut known: HashSet<String> = self
            .data
            .connections
            .iter()
            .map(|connection| endpoint_key(&connection.host, connection.port))
            .collect();
        let mut imported = Vec::new();

        for path in files {
            report.files += 1;
            match parse_rdp_file(&path) {
                Ok(mut connection) => {
                    connection.name = connection
                        .name
                        .strip_suffix(" 1")
                        .unwrap_or(&connection.name)
                        .trim()
                        .to_owned();
                    let key = endpoint_key(&connection.host, connection.port);
                    if known.insert(key) {
                        if connection.name.trim().is_empty() {
                            connection.name = connection.host.clone();
                        }
                        imported.push(connection);
                        report.imported += 1;
                    } else {
                        report.skipped += 1;
                    }
                }
                Err(error) => {
                    report.skipped += 1;
                    tracing::warn!(path = %path.display(), %error, "Skipping RDP file");
                }
            }
        }

        imported.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.host.cmp(&right.host))
        });
        self.data.connections.extend(imported);
        Ok(report)
    }
}

fn load_data(path: &Path) -> Result<StoreData> {
    let metadata =
        fs::metadata(path).with_context(|| format!("could not open {}", path.display()))?;
    ensure!(
        metadata.len() <= 16 * 1024 * 1024,
        "the connections file is too large"
    );
    let raw =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let mut data: StoreData =
        serde_json::from_str(&raw).with_context(|| format!("corrupted file {}", path.display()))?;
    ensure!(
        data.version <= STORE_VERSION,
        "unsupported connections file version"
    );
    data.version = STORE_VERSION;
    for connection in &mut data.connections {
        if connection.id.trim().is_empty() {
            connection.id = Uuid::new_v4().to_string();
        }
    }
    Ok(data)
}

pub fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("FERRITE_RDP_DATA") {
        return PathBuf::from(path);
    }
    ProjectDirs::from("io", "ferrite", "FerriteRDP")
        .map(|dirs| dirs.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("ferrite-rdp-data"))
}

pub fn default_store_path() -> PathBuf {
    if let Some(path) = std::env::var_os("FERRITE_RDP_STORE") {
        return PathBuf::from(path);
    }
    default_data_dir().join("connections.json")
}

pub fn parse_rdp_file(path: &Path) -> Result<Connection> {
    let raw = fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    let text = decode_rdp_bytes(&raw);
    let fields = parse_rdp_fields(&text);

    // mstsc prefers the alternate address, and falls back to the plain one; Windows App
    // exports the plain one. Either can be quoted.
    let address = ["alternate full address", "full address"]
        .iter()
        .filter_map(|key| fields.get(*key))
        .map(|value| unquote(value))
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let (host, mut port) = parse_address(&address)?;
    ensure!(
        !host.is_empty(),
        "the file does not specify a server address"
    );
    // An old mstsc export keeps the port apart from the address.
    if !address_has_port(&address)
        && let Some(port_from_key) = parse_u16(fields.get("server port"))
    {
        port = port_from_key;
    }

    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(&host)
        .trim()
        .to_owned();

    let mut username = fields
        .get("username")
        .map(|value| unquote(value))
        .unwrap_or_default();
    let mut domain = fields
        .get("domain")
        .map(|value| unquote(value))
        .unwrap_or_default();
    // "CONTOSO\alice" in the user name is the older way to say the same thing.
    if domain.is_empty()
        && let Some((name, user)) = username.split_once('\\')
        && !name.trim().is_empty()
        && !user.trim().is_empty()
    {
        domain = name.trim().to_owned();
        username = user.trim().to_owned();
    }
    let dynamic = fields
        .get("dynamic resolution")
        .is_some_and(|value| value.trim() == "1");
    let desktop_width = parse_u16(fields.get("desktopwidth")).unwrap_or(0);
    let desktop_height = parse_u16(fields.get("desktopheight")).unwrap_or(0);
    let auth_level = parse_u32(fields.get("authentication level")).unwrap_or(2);
    let allow_invalid_cert = auth_level != 1;

    let display_mode = if dynamic {
        DisplayMode::Dynamic
    } else {
        DisplayMode::Fixed
    };
    let (desktop_width, desktop_height) = if desktop_width >= 640 && desktop_height >= 480 {
        (desktop_width, desktop_height)
    } else {
        (1920, 1080)
    };

    Ok(Connection {
        id: Uuid::new_v4().to_string(),
        name,
        host,
        port,
        username,
        domain,
        password: String::new(),
        allow_invalid_cert,
        display_mode,
        desktop_width,
        desktop_height,
        window_width: 1280.0,
        window_height: 800.0,
        notes: String::new(),
        color: None,
    })
}

/// The text of one connection as a `.rdp` file. The keys are the ones mstsc, Windows App and
/// FreeRDP share; `dynamic resolution` and `smart sizing` make a session follow its window.
fn render_rdp_file(connection: &Connection) -> String {
    let mut lines = Vec::new();
    lines.push(format!("full address:s:{}", rdp_address(connection)));
    if !connection.username.trim().is_empty() {
        lines.push(format!("username:s:{}", connection.username.trim()));
    }
    if !connection.domain.trim().is_empty() {
        lines.push(format!("domain:s:{}", connection.domain.trim()));
    }
    lines.push("screen mode id:i:1".to_owned());
    lines.push("use multimon:i:0".to_owned());
    lines.push(format!(
        "desktopwidth:i:{}",
        connection.desktop_width.max(640)
    ));
    lines.push(format!(
        "desktopheight:i:{}",
        connection.desktop_height.max(480)
    ));
    lines.push("session bpp:i:32".to_owned());
    let dynamic = connection.display_mode == DisplayMode::Dynamic;
    lines.push(format!("dynamic resolution:i:{}", u8::from(dynamic)));
    lines.push(format!("smart sizing:i:{}", u8::from(dynamic)));
    // 0 connects past a certificate the client cannot verify; 1 refuses it. 2 would ask,
    // and the window of another client has nothing to ask with here.
    lines.push(format!(
        "authentication level:i:{}",
        if connection.allow_invalid_cert { 0 } else { 1 }
    ));
    lines.push("prompt for credentials:i:0".to_owned());
    lines.push("promptcredentialonce:i:1".to_owned());
    lines.push("enablecredsspsupport:i:1".to_owned());
    lines.push("redirectclipboard:i:1".to_owned());
    lines.push("audiomode:i:0".to_owned());
    lines.push("autoreconnection enabled:i:1".to_owned());
    lines.push("bandwidthautodetect:i:1".to_owned());
    lines.push("networkautodetect:i:1".to_owned());
    lines.push("connection type:i:7".to_owned());
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    text
}

/// The address as mstsc writes it: the port always, an IPv6 host in brackets.
fn rdp_address(connection: &Connection) -> String {
    if connection.host.contains(':') {
        format!("[{}]:{}", connection.host, connection.port)
    } else {
        format!("{}:{}", connection.host, connection.port)
    }
}

/// A file name a Windows client can open: no character a path forbids, no reserved device
/// name, and no two connections fighting for one file.
fn unique_rdp_stem(connection: &Connection, used: &mut HashSet<String>) -> String {
    let base = safe_file_stem(connection.display_name());
    let mut stem = base.clone();
    let mut index = 2;
    while !used.insert(stem.to_lowercase()) {
        stem = format!("{base}-{index}");
        index += 1;
    }
    stem
}

fn safe_file_stem(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '-'
            } else {
                character
            }
        })
        .collect();
    stem = stem.trim().trim_end_matches('.').trim().to_owned();
    if stem.chars().count() > 80 {
        stem = stem
            .chars()
            .take(80)
            .collect::<String>()
            .trim_end()
            .to_owned();
    }
    if stem.is_empty() {
        stem = "connection".to_owned();
    }
    // CON, PRN, NUL, COM1, LPT1 and their siblings are devices on Windows, not files.
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper[3..].parse::<u8>().is_ok_and(|number| number >= 1));
    if reserved {
        stem.push_str("-connection");
    }
    stem
}

fn write_export(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("connection.rdp");
    let temporary = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let result = (|| -> Result<()> {
        fs::write(&temporary, bytes)
            .with_context(|| format!("could not write {}", temporary.display()))?;
        #[cfg(windows)]
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&temporary, path)
            .with_context(|| format!("could not replace {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches('"').trim().to_owned()
}

/// Whether the address carries its port itself, or is only a host name.
fn address_has_port(address: &str) -> bool {
    if address.starts_with('[') {
        return address.contains("]:");
    }
    address
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.contains(':') && port.parse::<u16>().is_ok())
}

fn decode_rdp_bytes(raw: &[u8]) -> String {
    if raw.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}

fn parse_rdp_fields(text: &str) -> std::collections::HashMap<String, String> {
    let mut fields = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let value = rest.split_once(':').map(|(_, value)| value).unwrap_or(rest);
        fields.insert(key.trim().to_lowercase(), value.trim().to_owned());
    }
    fields
}

fn parse_address(address: &str) -> Result<(String, u16)> {
    let address = address.trim();
    if address.is_empty() {
        bail!("empty server address");
    }
    if let Some(stripped) = address.strip_prefix('[') {
        if let Some((host, rest)) = stripped.split_once(']') {
            let port = rest
                .strip_prefix(':')
                .and_then(|port| port.parse::<u16>().ok())
                .unwrap_or(3389);
            return Ok((host.to_owned(), port));
        }
        bail!("invalid IPv6 address");
    }
    if let Some((host, port)) = address.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port.parse::<u16>()
    {
        return Ok((host.to_owned(), port));
    }
    Ok((address.to_owned(), 3389))
}

fn parse_u16(value: Option<&String>) -> Option<u16> {
    value.and_then(|value| value.trim().parse::<u16>().ok())
}

fn parse_u32(value: Option<&String>) -> Option<u32> {
    value.and_then(|value| value.trim().parse::<u32>().ok())
}

fn endpoint_key(host: &str, port: u16) -> String {
    format!("{}:{}", host.trim().to_lowercase(), port)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("could not create directory {}", parent.display()))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("connections.json");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .with_context(|| format!("could not write {}", tmp.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("could not write {}", tmp.display()))?;
    file.sync_all()
        .with_context(|| format!("could not sync {}", tmp.display()))?;
    drop(file);

    if let Err(rename_error) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                fs::remove_file(path)
                    .with_context(|| format!("could not replace {}", path.display()))?;
                fs::rename(&tmp, path)
                    .with_context(|| format!("could not replace {}", path.display()))?;
            } else {
                return Err(rename_error)
                    .with_context(|| format!("could not replace {}", path.display()));
            }
        }
        #[cfg(not(windows))]
        {
            return Err(rename_error)
                .with_context(|| format!("could not replace {}", path.display()));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rdp_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("Office.rdp");
        fs::write(
            &path,
            "full address:s:rdp.example.com:3991\r\nusername:s:alice\r\ndomain:s:CONTOSO\r\ndynamic resolution:i:1\r\nauthentication level:i:2\r\n",
        )
        .expect("write");

        let connection = parse_rdp_file(&path).expect("parse");
        assert_eq!(connection.name, "Office");
        assert_eq!(connection.host, "rdp.example.com");
        assert_eq!(connection.port, 3991);
        assert_eq!(connection.username, "alice");
        assert_eq!(connection.domain, "CONTOSO");
        assert_eq!(connection.display_mode, DisplayMode::Dynamic);
        assert!(connection.allow_invalid_cert);
    }

    fn exported_files(dir: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)
            .expect("export folder")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "rdp"))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn exported_rdp_files_come_back_with_the_same_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let export = dir.path().join("export");
        let mut store = Store::empty(
            dir.path().join("connections.json"),
            dir.path().to_path_buf(),
        );

        let id = store.add_connection();
        {
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = "Office".to_owned();
            connection.host = "rdp.example.com".to_owned();
            connection.port = 3991;
            connection.username = "alice".to_owned();
            connection.domain = "CONTOSO".to_owned();
            connection.allow_invalid_cert = true;
            connection.display_mode = DisplayMode::Dynamic;
            connection.desktop_width = 1600;
            connection.desktop_height = 900;
        }
        let id = store.add_connection();
        {
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = "Lab / fixed: PC".to_owned();
            connection.host = "10.0.0.5".to_owned();
            connection.username = "bob".to_owned();
            connection.display_mode = DisplayMode::Fixed;
            connection.desktop_width = 1920;
            connection.desktop_height = 1080;
        }
        let id = store.add_connection();
        {
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = "IPv6 lab".to_owned();
            connection.host = "2001:db8::1".to_owned();
            connection.port = 3390;
        }

        let report = store.export_rdp_dir(&export).expect("export");
        assert_eq!(report.exported, 3);
        let files = exported_files(&export);
        assert_eq!(files.len(), 3, "{files:?}");
        for file in &files {
            let name = file.file_name().expect("name").to_string_lossy();
            assert!(
                !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']),
                "{name}"
            );
        }

        let office = fs::read_to_string(export.join("Office.rdp")).expect("office");
        assert!(
            office.contains("full address:s:rdp.example.com:3991\r\n"),
            "{office}"
        );
        assert!(office.contains("username:s:alice\r\n"), "{office}");
        assert!(office.contains("domain:s:CONTOSO\r\n"), "{office}");
        assert!(office.contains("dynamic resolution:i:1\r\n"), "{office}");
        assert!(office.contains("smart sizing:i:1\r\n"), "{office}");
        assert!(office.contains("authentication level:i:0\r\n"), "{office}");
        assert!(office.contains("desktopwidth:i:1600\r\n"), "{office}");

        let fixed = fs::read_to_string(export.join("Lab - fixed- PC.rdp")).expect("fixed");
        assert!(fixed.contains("dynamic resolution:i:0\r\n"), "{fixed}");
        assert!(fixed.contains("authentication level:i:1\r\n"), "{fixed}");
        assert!(fixed.contains("desktopwidth:i:1920\r\n"), "{fixed}");

        let ipv6 = fs::read_to_string(export.join("IPv6 lab.rdp")).expect("ipv6");
        assert!(
            ipv6.contains("full address:s:[2001:db8::1]:3390\r\n"),
            "{ipv6}"
        );

        // The same folder goes back into a store of its own: every field that a `.rdp` file
        // can carry is where it was.
        let mut fresh = Store::empty(dir.path().join("fresh.json"), dir.path().to_path_buf());
        let imported = fresh.import_rdp_dir(&export).expect("import");
        assert_eq!(imported.imported, 3, "{imported:?}");
        let office = fresh
            .connections()
            .iter()
            .find(|connection| connection.host == "rdp.example.com")
            .expect("office");
        assert_eq!(office.port, 3991);
        assert_eq!(office.username, "alice");
        assert_eq!(office.domain, "CONTOSO");
        assert_eq!(office.display_mode, DisplayMode::Dynamic);
        assert_eq!((office.desktop_width, office.desktop_height), (1600, 900));
        assert!(office.allow_invalid_cert);

        let fixed = fresh
            .connections()
            .iter()
            .find(|connection| connection.host == "10.0.0.5")
            .expect("fixed");
        assert_eq!(fixed.username, "bob");
        assert_eq!(fixed.display_mode, DisplayMode::Fixed);
        assert_eq!((fixed.desktop_width, fixed.desktop_height), (1920, 1080));
        assert!(!fixed.allow_invalid_cert);

        let ipv6 = fresh
            .connections()
            .iter()
            .find(|connection| connection.host == "2001:db8::1")
            .expect("ipv6");
        assert_eq!(ipv6.port, 3390);
    }

    #[test]
    fn the_files_of_other_clients_are_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("Other.rdp");
        fs::write(
            &path,
            "alternate full address:s:\"rdp.example.com\"\r\nserver port:i:3390\r\nusername:s:CONTOSO\\alice\r\nauthentication level:i:1\r\ndesktopwidth:i:1600\r\ndesktopheight:i:900\r\n",
        )
        .expect("write");
        let connection = parse_rdp_file(&path).expect("parse");
        assert_eq!(connection.host, "rdp.example.com");
        assert_eq!(connection.port, 3390);
        assert_eq!(connection.username, "alice");
        assert_eq!(connection.domain, "CONTOSO");
        assert!(!connection.allow_invalid_cert);
        assert_eq!(connection.display_mode, DisplayMode::Fixed);
        assert_eq!(
            (connection.desktop_width, connection.desktop_height),
            (1600, 900)
        );

        // The port in the address wins over the old separate key.
        fs::write(
            &path,
            "full address:s:rdp.example.com:3991\r\nserver port:i:3390\r\n",
        )
        .expect("write");
        assert_eq!(parse_rdp_file(&path).expect("parse").port, 3991);
    }

    #[test]
    fn exported_names_are_safe_and_distinct() {
        let dir = tempfile::tempdir().expect("tempdir");
        let export = dir.path().join("export");
        let mut store = Store::empty(
            dir.path().join("connections.json"),
            dir.path().to_path_buf(),
        );
        for (name, host) in [
            ("Same", "one.example.com"),
            ("Same", "two.example.com"),
            ("NUL", "three.example.com"),
        ] {
            let id = store.add_connection();
            let connection = store.connection_mut(&id).expect("connection");
            connection.name = name.to_owned();
            connection.host = host.to_owned();
        }
        assert_eq!(store.export_rdp_dir(&export).expect("export").exported, 3);
        let names: Vec<String> = exported_files(&export)
            .iter()
            .map(|path| {
                path.file_stem()
                    .expect("stem")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().any(|name| name == "Same"), "{names:?}");
        assert!(names.iter().any(|name| name == "Same-2"), "{names:?}");
        assert!(!names.iter().any(|name| name == "NUL"), "{names:?}");
    }

    #[test]
    fn import_is_deduplicated_by_endpoint() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("one.rdp"),
            "full address:s:10.0.0.1\r\nusername:s:user\r\n",
        )
        .expect("write");
        fs::write(
            dir.path().join("two.rdp"),
            "full address:s:10.0.0.1\r\nusername:s:other\r\n",
        )
        .expect("write");
        let data_dir = dir.path().join("data");
        let mut store =
            Store::load_or_default(data_dir.join("connections.json"), data_dir).expect("store");
        let report = store.import_rdp_dir(dir.path()).expect("import");
        assert_eq!(report.imported, 1);
        assert_eq!(report.skipped, 1);
        assert_eq!(store.connections().len(), 1);
    }

    #[test]
    fn saves_credentials_without_losing_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(path.clone(), dir.path().to_path_buf()).expect("store");
        let id = store.add_connection();
        let connection = store.connection_mut(&id).expect("connection");
        connection.name = "Office".to_owned();
        connection.host = "10.0.0.1".to_owned();
        store.save().expect("save");

        Store::save_credentials(&path, &id, "alice", "secret").expect("credentials");
        let store = Store::load(path, dir.path().to_path_buf()).expect("load");
        let connection = store.connection(&id).expect("connection");
        assert_eq!(connection.username, "alice");
        assert_eq!(connection.password, "secret");
        assert_eq!(connection.host, "10.0.0.1");
    }

    #[test]
    fn saves_the_window_size_without_losing_the_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(path.clone(), dir.path().to_path_buf()).expect("store");
        let id = store.add_connection();
        let connection = store.connection_mut(&id).expect("connection");
        connection.name = "Office".to_owned();
        connection.host = "10.0.0.1".to_owned();
        store.save().expect("save");

        // The size the session window was left with is the size the next one opens with.
        Store::save_window_size(&path, &id, 1440.5, 900.25).expect("size");
        let store = Store::load(path.clone(), dir.path().to_path_buf()).expect("load");
        let connection = store.connection(&id).expect("connection");
        assert_eq!(connection.initial_window_size(), (1440.5, 900.25));
        assert_eq!(connection.name, "Office");

        // A window outside what the editor accepts is cut to the nearest size it does, so
        // the store stays valid.
        Store::save_window_size(&path, &id, 9000.0, 100.0).expect("size");
        let store = Store::load(path.clone(), dir.path().to_path_buf()).expect("load");
        store.validate().expect("still a valid store");
        assert_eq!(
            store
                .connection(&id)
                .expect("connection")
                .initial_window_size(),
            (3840.0, 480.0)
        );

        // A connection that is gone is not brought back by its window.
        Store::save_window_size(&path, "missing", 800.0, 600.0).expect_err("no such connection");
        assert_eq!(store.connections().len(), 1);
    }

    #[test]
    fn duplicates_and_removes_connections() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::load_or_default(
            dir.path().join("connections.json"),
            dir.path().to_path_buf(),
        )
        .expect("store");
        let id = store.add_connection();
        store.connection_mut(&id).expect("connection").name = "Office".to_owned();
        let copy = store.duplicate_connection(&id).expect("duplicate");
        assert_ne!(copy, id);
        assert_eq!(store.connections().len(), 2);
        assert!(store.connections()[1].name.contains("copy"));
        assert!(store.remove_connection(&id));
        assert_eq!(store.connections().len(), 1);
        assert!(!store.remove_connection(&id));
    }

    #[test]
    fn connections_move_and_the_order_survives_a_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(path.clone(), dir.path().to_path_buf()).expect("store");
        let mut ids = Vec::new();
        for name in ["One", "Two", "Three"] {
            let id = store.add_connection();
            store.connection_mut(&id).expect("connection").name = name.to_owned();
            ids.push(id);
        }
        let names = |store: &Store| {
            store
                .connections()
                .iter()
                .map(|connection| connection.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&store), ["One", "Two", "Three"]);

        // Before a neighbour, before the first, and at the end.
        assert!(store.move_connection_before(&ids[2], Some(&ids[0])));
        assert_eq!(names(&store), ["Three", "One", "Two"]);
        assert!(!store.move_connection_before(&ids[2], Some(&ids[0])));
        assert!(store.move_connection_before(&ids[0], None));
        assert_eq!(names(&store), ["Three", "Two", "One"]);
        assert!(!store.move_connection_before("missing", Some(&ids[0])));
        assert!(!store.move_connection_before(&ids[0], Some(&ids[0])));

        store.save().expect("save");
        let store = Store::load(path, dir.path().to_path_buf()).expect("reload");
        assert_eq!(names(&store), ["Three", "Two", "One"]);
    }

    #[test]
    fn store_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("connections.json");
        let mut store =
            Store::load_or_default(path.clone(), dir.path().to_path_buf()).expect("store");
        let id = store.add_connection();
        let connection = store.connection_mut(&id).expect("connection");
        connection.name = "Office".to_owned();
        connection.host = "10.0.0.1".to_owned();
        connection.username = "user".to_owned();
        store.save().expect("save");
        assert!(!store.is_dirty());
        drop(store);

        let store = Store::load(path, dir.path().to_path_buf()).expect("load");
        let connection = store.connection(&id).expect("connection");
        assert_eq!(connection.name, "Office");
        assert_eq!(connection.host, "10.0.0.1");
    }

    #[test]
    fn card_color_is_per_connection_and_optional() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("connections.json");
        // A file written before cards had a color of their own.
        fs::write(
            &path,
            r#"{"version":2,"connections":[{"id":"one","name":"Office","host":"10.0.0.1","port":3389,"username":"","domain":"","password":"","allow_invalid_cert":false,"display_mode":"dynamic","desktop_width":1920,"desktop_height":1080,"window_width":1280.0,"window_height":800.0,"notes":""}],"settings":{}}"#,
        )
        .expect("write");
        let data_dir = dir.path().to_path_buf();
        let mut store = Store::load(path.clone(), data_dir.clone()).expect("load");
        assert_eq!(store.connection("one").expect("connection").color, None);

        assert!(store.set_card_color("one", Some(CardColor::Green)));
        assert!(!store.set_card_color("missing", Some(CardColor::Green)));
        let copy = store.duplicate_connection("one").expect("duplicate");
        assert_eq!(
            store.connection(&copy).expect("copy").color,
            Some(CardColor::Green)
        );
        store.remove_connection(&copy);
        store.save().expect("save");
        assert_eq!(saved_connection(&path)["color"], "green");

        // Back to the default color leaves nothing behind in the file.
        assert!(store.set_card_color("one", None));
        store.save().expect("save");
        let connection = saved_connection(&path);
        assert!(
            connection
                .as_object()
                .expect("connection")
                .get("color")
                .is_none()
        );
        let store = Store::load(path, data_dir).expect("reload");
        assert_eq!(store.connection("one").expect("connection").color, None);
    }

    /// The only connection of the saved file, read back as plain JSON.
    fn saved_connection(path: &Path) -> serde_json::Value {
        let text = fs::read_to_string(path).expect("read");
        let json: serde_json::Value = serde_json::from_str(&text).expect("json");
        json["connections"][0].clone()
    }

    #[test]
    fn fresh_settings_default_to_english() {
        assert_eq!(Settings::default().language, LanguagePreference::En);
        let settings: Settings = serde_json::from_str("{}").expect("settings");
        assert_eq!(settings.language, LanguagePreference::En);
    }

    #[test]
    fn settings_without_theme_options_load_with_defaults() {
        let settings: Settings =
            serde_json::from_str(r#"{"theme":"dark","card_size":80}"#).expect("settings");
        assert_eq!(
            settings,
            Settings {
                theme: Theme::Dark,
                card_size: 80,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn theme_options_survive_roundtrip() {
        let settings = Settings {
            dark_brightness: 90,
            accent: Accent::Teal,
            ..Settings::default()
        };
        let text = serde_json::to_string(&settings).expect("encode");
        assert!(text.contains(r#""accent":"teal""#));
        assert!(text.contains(r#""dark_brightness":90"#));
        let loaded: Settings = serde_json::from_str(&text).expect("decode");
        assert_eq!(loaded, settings);
    }

    #[test]
    fn a_saved_file_without_an_open_mode_opens_connections_in_a_window() {
        // Every store written before the choice existed opens a window, as it always did.
        let settings: Settings = serde_json::from_str(r#"{"theme":"dark"}"#).expect("settings");
        assert_eq!(settings.open_mode, OpenMode::Window);

        // The choice is kept in the file.
        let settings = Settings {
            open_mode: OpenMode::Tab,
            ..Settings::default()
        };
        let text = serde_json::to_string(&settings).expect("encode");
        assert!(text.contains(r#""open_mode":"tab""#), "{text}");
        let loaded: Settings = serde_json::from_str(&text).expect("decode");
        assert_eq!(loaded.open_mode, OpenMode::Tab);
    }
}
