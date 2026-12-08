//! Saving, in %APPDATA%\ShockyOSC: config.toml is personal (the API key is in there), triggers.toml is shareable.
use crate::rules::{ALL, Rules, TOUCH};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const MIN_MS: u32 = 300;
pub const MAX_MS: u32 = 30_000;
pub const MAX_INTENSITY: u32 = 99;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: String,
    pub api_key: String,
    /// Hard ceiling for everything this app sends. Only the window can change it, never the game.
    pub max_intensity: u32,
    pub max_duration_ms: u32,
    /// VRChat's OSC input port.
    pub send_port: u16,
    /// 0 = any free port, announced to VRChat with OSCQuery. Otherwise listen here (VRChat's default is 9001).
    pub listen_port: u16,
    /// Shocker ID -> its name on the avatar. Can be several, with commas.
    pub names: BTreeMap<i64, String>,
    /// Numbers set in game: avatar parameter -> its last value.
    pub values: BTreeMap<String, f64>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            server: "https://shocky.app".into(),
            api_key: String::new(),
            max_intensity: 25,
            max_duration_ms: 2000,
            send_port: 9000,
            listen_port: 0,
            names: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn names_of(&self, id: i64) -> impl Iterator<Item = &str> {
        self.names.get(&id).into_iter().flat_map(|s| split_names(s))
    }

    pub fn all_names(&self) -> BTreeSet<String> {
        self.names.values().flat_map(|s| split_names(s)).map(String::from).collect()
    }
}

/// "all" can't be a name: touching that one contact would set off every shocker.
fn split_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|n| !n.is_empty() && *n != ALL)
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// SHOCKY_OSC_DIR overrides the folder, for development.
    pub fn open() -> io::Result<Self> {
        let dir = std::env::var_os("SHOCKY_OSC_DIR").map(PathBuf::from).unwrap_or_else(|| {
            let home = std::env::var_os("APPDATA").or(std::env::var_os("HOME")).unwrap_or_default();
            let dir = Path::new(&home).join("ShockyOSC");
            // The folder's name before the rename. Fails harmlessly when there isn't one.
            if !dir.exists() {
                let _ = fs::rename(Path::new(&home).join("ShockyHub-OSC"), &dir);
            }
            dir
        });
        fs::create_dir_all(&dir)?;
        Ok(Store { dir })
    }

    /// Settings, triggers, and a note for each file that was damaged. New installs start with Touch.
    pub fn load(&self) -> Result<(Config, Rules, Vec<String>), String> {
        let mut notes = vec![];
        let cfg = self.read("config.toml", "", |t| toml::from_str(t).map_err(|e| e.message().into()), &mut notes)?;
        let rules = self.read("triggers.toml", TOUCH, Rules::parse, &mut notes)?;
        Ok((cfg, rules, notes))
    }

    /// A file that can't be parsed is set aside, not overwritten.
    fn read<T: Default>(
        &self,
        file: &str,
        new: &str,
        parse: impl Fn(&str) -> Result<T, String>,
        notes: &mut Vec<String>,
    ) -> Result<T, String> {
        let path = self.dir.join(file);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => new.into(),
            Err(e) => return Err(format!("Couldn't read {}: {e}", path.display())),
        };
        parse(&text).or_else(|e| {
            let aside = path.with_extension("broken.toml");
            fs::rename(&path, &aside).map_err(|e| e.to_string())?;
            notes.push(format!("{file} was damaged, so it was renamed to {}: {e}", aside.display()));
            Ok(T::default())
        })
    }

    pub fn save(&self, cfg: &Config, rules: &Rules) -> Result<(), String> {
        write(&self.dir.join("config.toml"), cfg)?;
        write(&self.dir.join("triggers.toml"), rules)
    }
}

/// Goes through a temp file, so a crash mid-write can't leave half a file.
pub fn write<T: Serialize>(path: &Path, data: &T) -> Result<(), String> {
    let text = toml::to_string(data).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let saved = fs::write(&tmp, text).and_then(|()| fs::rename(&tmp, path));
    saved.map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_survives_damage() {
        let dir = std::env::temp_dir().join(format!("shocky-osc-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let store = Store { dir: dir.clone() };
        let (new, touch, _) = store.load().unwrap();
        assert_eq!((new.server.as_str(), touch.triggers[0].name.as_str()), ("https://shocky.app", "Touch"));

        let mut c = Config { api_key: "ss_x".into(), ..Default::default() };
        c.names = [(3, "leftleg, tail".into()), (4, "tail, all,".into())].into();
        c.values.insert("Menu/Min".into(), 0.125);
        assert_eq!(c.all_names(), ["leftleg", "tail"].map(String::from).into());
        store.save(&c, &Rules::default()).unwrap();
        assert_eq!(store.load(), Ok((c.clone(), Rules::default(), vec![])), "a deleted Touch stays deleted");

        fs::write(dir.join("triggers.toml"), "triggers = [").unwrap();
        let (cfg, rules, notes) = store.load().unwrap();
        assert_eq!((cfg, rules, notes.len()), (c, Rules::default(), 1));
        assert!(dir.join("triggers.broken.toml").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
