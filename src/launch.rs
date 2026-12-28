use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use openbnet_account::{Library, License};
use openbnet_core::catalog::{Title, Variant};
use openbnet_core::product_config::{RegistryKey, RegistryValue};
use openbnet_core::ribbit::Region;
use openbnet_runner::login::{self, windows_path};
use openbnet_runner::prefix::registry_texts;

const MULTI_ACCOUNT_TITLE: &str = "wow";
const MULTI_ACCOUNT_PROGRAM: &str = "WoW";
const TEST_REGION: &str = "XX";
const LOGIN_REGIONS: [&str; 3] = ["US", "EU", "KR"];

pub fn is_classic(product: &str) -> bool {
    openbnet_core::classic::find(product).is_some() || matches!(product, "w2bn" | "drtl")
}

pub fn takes_no_login(product: &str) -> bool {
    is_classic(product) || matches!(product, "war1" | "drtl2")
}

pub fn has_ricochet(product: &str) -> bool {
    matches!(product, "auks" | "btlr" | "pinta" | "nina" | "fore" | "odin")
}

pub fn licenses<'a>(library: &'a Library, title: &Title, variant: &Variant) -> Vec<&'a License> {
    if title.library_id != MULTI_ACCOUNT_TITLE {
        return Vec::new();
    }
    library
        .licenses_for(MULTI_ACCOUNT_PROGRAM)
        .filter(|license| (license.catalog_region() == TEST_REGION) == variant.test)
        .collect()
}

fn regions(product: &str) -> &'static [Region] {
    match product {
        "osi" | "osit" => &[Region::Us, Region::Eu, Region::Kr],
        _ => &[],
    }
}

fn unbound_license(product: &str, region: &str) -> Option<License> {
    let (program, region) = match product {
        "gryphon" => ("GRY", "GLOBAL"),
        "w1r" => ("W1R", "GLOBAL"),
        "w2r" => ("W2R", "GLOBAL"),
        "ark" => ("ARK", "GLOBAL"),
        "rtro" => ("RTRO", region),
        "osit" => ("OSI", region),
        _ => return None,
    };
    Some(License {
        program: program.to_owned(),
        title: None,
        name: String::new(),
        region: region.to_owned(),
        game: String::new(),
        status: None,
        key: format!("{program}-{region}"),
    })
}

pub fn license_for(
    library: &Library,
    title: &Title,
    variant: &Variant,
    product: &str,
    region: Region,
    chosen: Option<&str>,
) -> Option<License> {
    if takes_no_login(product) {
        return None;
    }
    let client = region.code().to_ascii_uppercase();
    let choices = licenses(library, title, variant);
    let selected = choices
        .iter()
        .find(|license| chosen == Some(license.key.as_str()))
        .or_else(|| {
            choices.iter().min_by_key(|license| {
                (license.is_trial(), !license.region.eq_ignore_ascii_case(region.code()))
            })
        })
        .map(|license| (*license).clone());
    let single = || {
        let is_single = !variant.test && title.library_id != MULTI_ACCOUNT_TITLE;
        library
            .licenses
            .iter()
            .find(|license| is_single && license.title.as_deref() == Some(title.library_id))
            .cloned()
    };
    let owned = title.free_to_play || title.is_owned(|id| library.owns(id));
    let mut license = selected
        .or_else(single)
        .or_else(|| owned.then(|| unbound_license(product, &client)).flatten())?;
    let allowed = regions(product);
    if let Some(chosen) = [region].into_iter().find(|region| allowed.contains(region)).or(allowed.last().copied()) {
        license.region = chosen.code().to_ascii_uppercase();
    }
    Some(license)
}

pub struct Handoff {
    pub program: String,
    pub values: BTreeMap<String, String>,
    pub extra: Vec<String>,
}

pub fn handoff(license: &License, product: &str) -> Option<Handoff> {
    let id = openbnet_install::identifier(product);
    let (program, region, account, extra) = if license.program.eq_ignore_ascii_case("Fen") {
        ("Fen".to_owned(), "GLOBAL".to_owned(), String::new(), login::diablo4_arguments(&id))
    } else if license.program.eq_ignore_ascii_case("WoW") {
        if license.name.is_empty() {
            return None;
        }
        ("WoW".to_owned(), license.catalog_region(), license.name.clone(), login::wow_arguments(&id))
    } else {
        let code = &license.program;
        if code.is_empty() || code.len() > 8 || !code.is_ascii() {
            return None;
        }
        let region = Some(license.catalog_region())
            .filter(|region| !region.is_empty())
            .unwrap_or_else(|| "GLOBAL".to_owned());
        (code.clone(), region, license.name.clone(), login::game_arguments(&id))
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
        .to_string();
    let values = [
        ("REGION", region),
        ("GAME_ACCOUNT", account),
        ("LOCALE", "enUS".to_owned()),
        ("LOCALE_AUDIO", "enUS".to_owned()),
        ("LAUNCH_64BIT", "false".to_owned()),
        ("CONNECTION_STRING", String::new()),
        ("ACCOUNT_TS", now),
    ];
    Some(Handoff {
        program,
        values: values.into_iter().map(|(name, value)| (name.to_owned(), value)).collect(),
        extra,
    })
}

/// Hearthstone reads the login servers from the Battle.net app's launch options
/// and does not start without them.
fn login_servers() -> BTreeMap<String, String> {
    LOGIN_REGIONS
        .iter()
        .map(|region| {
            let host = format!("{}.actual.battle.net", region.to_ascii_lowercase());
            (format!("CONNECTION_STRING_{region}"), host)
        })
        .collect()
}

pub fn write_request(
    dir: &Path,
    game_id: &str,
    handoff: &Handoff,
    token: &str,
    exe: &Path,
    args: &[String],
) -> io::Result<PathBuf> {
    let request = serde_json::json!({
        "key": handoff.program,
        "values": handoff.values,
        "secrets": { "WEB_TOKEN": token },
        "shared": { "BNA": login_servers() },
        "exe": windows_path(exe),
        "args": args,
    });
    let path = dir.join(format!("login-{game_id}.json"));
    fs::create_dir_all(dir)?;
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(request.to_string().as_bytes())?;
    Ok(path)
}

pub fn has_keys(prefix: &Path, keys: &[RegistryKey]) -> bool {
    keys.iter().all(|key| {
        key.values.iter().all(|(name, value)| {
            let wanted = match value {
                RegistryValue::Text(text) => text.clone(),
                RegistryValue::Texts(texts) => texts.join("\0"),
                RegistryValue::Number(_) => return true,
            };
            let found = registry_texts(prefix, &key.path, name);
            found.iter().any(|text| text.trim_end_matches('\0') == wanted)
        })
    })
}

pub fn keys_text(keys: &[RegistryKey]) -> String {
    let escaped = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let mut written = "Windows Registry Editor Version 5.00\r\n".to_owned();
    for key in keys {
        let hive = match key.is_machine {
            true => "HKEY_LOCAL_MACHINE\\Software\\Wow6432Node",
            false => "HKEY_CURRENT_USER\\Software",
        };
        written += &format!("\r\n[{hive}\\{}]\r\n", key.path);
        for (name, value) in &key.values {
            let value = match value {
                RegistryValue::Text(text) => format!("\"{}\"", escaped(text)),
                RegistryValue::Number(number) => format!("dword:{number:08x}"),
                RegistryValue::Texts(texts) => {
                    let all = texts.iter().flat_map(|text| text.encode_utf16().chain([0]));
                    let bytes = all.chain([0]).flat_map(u16::to_le_bytes);
                    let bytes: Vec<_> = bytes.map(|byte| format!("{byte:02x}")).collect();
                    format!("hex(7):{}", bytes.join(","))
                }
            };
            written += &format!("\"{}\"={value}\r\n", escaped(name));
        }
    }
    written
}

pub fn write_registry(dir: &Path, game_id: &str, keys: &[RegistryKey]) -> io::Result<PathBuf> {
    let path = dir.join(format!("{game_id}.reg"));
    fs::create_dir_all(dir)?;
    let text = keys_text(keys);
    let utf16 = std::iter::once(0xfeff).chain(text.encode_utf16());
    let bytes: Vec<u8> = utf16.flat_map(u16::to_le_bytes).collect();
    let _ = fs::remove_file(&path);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(&bytes)?;
    Ok(path)
}
