mod launch;
mod state;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use openbnet_account::{Account, GameToken, Library};
use openbnet_core::catalog::{self, TITLES, Title, Variant};
use openbnet_core::cdn::fetch_product_config;
use openbnet_core::install::{Install, unfinished};
use openbnet_core::product_config::ProductConfig;
use openbnet_core::ribbit::{Region, Ribbit};
use openbnet_core::transport::HttpTransport;
use openbnet_install::{Job, Order, State};
use serde_json::{Value, json};

use state::{Installed, Paths, load_installed, save_installed};

#[derive(Parser)]
#[command(name = "lazypeon", version, about = "Command-line Battle.net client, built on openbnet")]
struct Cli {
    #[arg(long, global = true)]
    config_path: Option<PathBuf>,
    #[arg(long, global = true)]
    region: Option<String>,
    #[arg(short = 'y', long = "yes", global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Auth {
        #[arg(long)]
        url: bool,
        #[arg(long, alias = "code")]
        token: Option<String>,
        #[arg(long)]
        delete: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
    List {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        refresh: bool,
    },
    Info {
        product: String,
        #[arg(long)]
        json: bool,
    },
    Install {
        product: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        base_path: Option<PathBuf>,
        #[arg(long)]
        locale: Option<String>,
    },
    Update {
        product: String,
    },
    Repair {
        product: String,
    },
    Import {
        product: String,
        path: PathBuf,
    },
    Uninstall {
        product: String,
        #[arg(long)]
        keep_files: bool,
    },
    Installed {
        #[arg(long)]
        json: bool,
    },
    Licenses {
        product: String,
        #[arg(long)]
        json: bool,
    },
    Launch {
        product: String,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        prefix: Option<PathBuf>,
        #[arg(long)]
        license: Option<String>,
        #[arg(long)]
        login: Option<String>,
    },
}

struct Context {
    paths: Paths,
    region: Option<Region>,
    transport: HttpTransport,
}

impl Context {
    fn account(&self) -> Account {
        let account = Account::in_files(&self.paths.config);
        account.use_services(true);
        account
    }

    fn region_for(&self, installed: Option<&Installed>) -> Region {
        self.region
            .or_else(|| installed.and_then(|entry| parse_region(&entry.region)))
            .unwrap_or(Region::Us)
    }

    fn product_config(&self, product: &str, region: Region) -> Result<(String, ProductConfig), String> {
        let ribbit = Ribbit::new(self.transport.clone(), region);
        let version = ribbit.version(product).map_err(|error| error.to_string())?;
        let cdn = ribbit.cdn(product).map_err(|error| error.to_string())?;
        let config = fetch_product_config(&self.transport, &cdn, &version.product_config)
            .map_err(|error| error.to_string())?;
        Ok((version.versions_name, config))
    }
}

fn parse_region(code: &str) -> Option<Region> {
    Region::ALL.into_iter().find(|region| region.code().eq_ignore_ascii_case(code))
}

fn error(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("[cli] ERROR: {message}");
    ExitCode::FAILURE
}

fn print_json(value: &Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_default());
}

fn full_name(name: &str) -> String {
    match name.strip_prefix("WoW: ") {
        Some(rest) => format!("World of Warcraft: {rest}"),
        None => name.to_owned(),
    }
}

fn resolve(product: &str) -> Result<(&'static Title, &'static Variant), String> {
    if let Some(found) = catalog::title_for_product(product) {
        return Ok(found);
    }
    if let Some(title) = catalog::title(product) {
        return Ok((title, title.default_variant()));
    }
    Err(format!("unknown product: {product}"))
}

fn check_supported(product: &str) -> Result<(), String> {
    if launch::is_classic(product) {
        return Err(format!("{product} is a classic game, which is not supported yet"));
    }
    if launch::has_ricochet(product) {
        return Err(format!("{product} uses Ricochet anti-cheat, which does not run on Linux"));
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let _ = cli.yes;
    let region = match cli.region.as_deref().map(|code| (code, parse_region(code))) {
        Some((code, None)) => return error(format!("unknown region: {code}")),
        Some((_, region)) => region,
        None => None,
    };
    let context = Context {
        paths: Paths::resolve(cli.config_path),
        region,
        transport: HttpTransport::new(),
    };
    let result = match cli.command {
        Command::Auth { url, token, delete } => auth(&context, url, token, delete),
        Command::Status { json } => status(&context, json),
        Command::List { json, all, offline, refresh } => list(&context, json, all, offline, refresh),
        Command::Info { product, json } => info(&context, &product, json),
        Command::Install { product, path, base_path, locale } => {
            install(&context, &product, path, base_path, locale)
        }
        Command::Update { product } => update(&context, &product, false),
        Command::Repair { product } => update(&context, &product, true),
        Command::Import { product, path } => import(&context, &product, &path),
        Command::Uninstall { product, keep_files } => uninstall(&context, &product, keep_files),
        Command::Installed { json } => installed(&context, json),
        Command::Licenses { product, json } => licenses(&context, &product, json),
        Command::Launch { product, json, offline, prefix, license, login } => {
            launch_game(&context, &product, json, offline, prefix, license, login)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => error(message),
    }
}

fn auth(context: &Context, url: bool, token: Option<String>, delete: bool) -> Result<(), String> {
    let account = context.account();
    if delete {
        account.sign_out().map_err(|error| error.to_string())?;
        eprintln!("[cli] INFO: Signed out");
        return Ok(());
    }
    if url {
        println!("{}", openbnet_account::SIGN_IN_URL);
        return Ok(());
    }
    let Some(given) = token else {
        println!("{}", openbnet_account::SIGN_IN_URL);
        eprintln!("[cli] INFO: Sign in at the address above, then run: lazypeon auth --token <ST or final address>");
        return Ok(());
    };
    let login = parse_login(&given)?;
    let profile = account.sign_in_with_login(login).map_err(|error| match error {
        openbnet_account::Error::Checkpoint(page) => format!("CHECKPOINT {page}"),
        other => other.to_string(),
    })?;
    print_json(&json!({
        "signed_in": true,
        "battle_tag": profile.battle_tag,
        "account_id": profile.account_id,
    }));
    Ok(())
}

fn parse_login(given: &str) -> Result<GameToken, String> {
    token_in(given)
        .and_then(|secret| GameToken::parse(&secret))
        .ok_or_else(|| "that is not a Battle.net sign-in token".to_owned())
}

fn token_in(given: &str) -> Option<String> {
    let given = given.trim();
    if !given.contains("ST=") {
        return Some(given.to_owned());
    }
    let query = given.split('#').next()?.split_once('?').map_or(given, |(_, query)| query);
    query.split('&').find_map(|pair| pair.strip_prefix("ST=")).map(str::to_owned)
}

fn status(context: &Context, as_json: bool) -> Result<(), String> {
    let account = context.account();
    let profile = account.saved_profile();
    let library = account.cached_library();
    let value = json!({
        "signed_in": profile.is_some() && account.has_login(),
        "battle_tag": profile.as_ref().and_then(|profile| profile.battle_tag.clone()),
        "account_id": profile.as_ref().and_then(|profile| profile.account_id),
        "library_fetched_at": library.as_ref().map(|library| library.fetched_at),
        "games_installed": load_installed(&context.paths).len(),
        "config_directory": context.paths.config,
    });
    if as_json {
        print_json(&value);
    } else {
        match &profile {
            Some(profile) => println!(
                "Signed in as {}",
                profile.battle_tag.as_deref().unwrap_or("(unknown BattleTag)")
            ),
            None => println!("Not signed in"),
        }
    }
    Ok(())
}

const LIBRARY_LIFETIME: u64 = 60 * 60;

fn library(context: &Context, offline: bool, refresh: bool) -> Option<Library> {
    let account = context.account();
    account.saved_profile()?;
    let cached = account.cached_library();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let fresh = cached.as_ref().is_some_and(|library| now.saturating_sub(library.fetched_at) < LIBRARY_LIFETIME);
    if offline || (fresh && !refresh) {
        return cached;
    }
    match account.refresh_library() {
        Ok(library) => Some(library),
        Err(error) => {
            eprintln!("[cli] WARNING: using the saved library: {error}");
            account.cached_library()
        }
    }
}

fn list(context: &Context, as_json: bool, all: bool, offline: bool, refresh: bool) -> Result<(), String> {
    let library = library(context, offline, refresh);
    let installed = load_installed(&context.paths);
    let mut games = Vec::new();
    for title in TITLES {
        let owned = title.free_to_play
            || library.as_ref().is_some_and(|library| title.is_owned(|id| library.owns(id)));
        if !owned && !all {
            continue;
        }
        let product = title.default_variant().product;
        let variants: Vec<Value> = title
            .own_variants()
            .map(|variant| {
                json!({
                    "product": variant.product,
                    "label": full_name(variant.label),
                    "test": variant.test,
                    "installed": installed.contains_key(variant.product),
                })
            })
            .collect();
        games.push(json!({
            "id": title.id,
            "name": full_name(title.name),
            "product": product,
            "free_to_play": title.free_to_play,
            "owned": owned,
            "supported": check_supported(product).is_ok(),
            "installed": title.own_variants().any(|variant| installed.contains_key(variant.product)),
            "variants": variants,
        }));
    }
    if as_json {
        print_json(&Value::Array(games));
    } else {
        for game in &games {
            println!("{} ({})", game["name"].as_str().unwrap_or(""), game["product"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}

fn folder_name(config: &ProductConfig, product: &str) -> String {
    config
        .install_dir_name
        .clone()
        .filter(|name| {
            !name.starts_with('.') && !name.contains(['/', '\\', '\0', ':']) && !name.trim().is_empty()
        })
        .unwrap_or_else(|| product.to_owned())
}

fn info(context: &Context, product: &str, as_json: bool) -> Result<(), String> {
    let (title, variant) = resolve(product)?;
    let product = variant.product;
    let installed = load_installed(&context.paths);
    let region = context.region_for(installed.get(product));
    let (version, config) = context.product_config(product, region)?;
    let packs: Vec<Value> = config
        .packs
        .iter()
        .map(|pack| json!({ "tags": pack.tags, "title": pack.title("enUS"), "default": pack.is_default }))
        .collect();
    let value = json!({
        "product": product,
        "id": title.id,
        "title": full_name(title.name),
        "label": full_name(variant.label),
        "version": version,
        "region": region.code(),
        "folder_name": folder_name(&config, product),
        "shared_folder": config.shared_subfolder,
        "locales": config.supported_locales,
        "required_space": config.required_space,
        "executable": config.game().map(|game| config.path_in_install(game)),
        "packs": packs,
        "supported": check_supported(product).is_ok(),
        "installed": installed.get(product),
    });
    if as_json {
        print_json(&value);
    } else {
        println!("{} {} ({version})", title.name, variant.label);
    }
    Ok(())
}

fn choose_locale(supported: &[String], wanted: Option<&str>) -> String {
    let system = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default()
        .replace('_', "");
    [wanted.unwrap_or_default().replace(['_', '-'], ""), system, "enUS".to_owned()]
        .into_iter()
        .find_map(|wish| supported.iter().find(|locale| locale.eq_ignore_ascii_case(&wish)).cloned())
        .or_else(|| supported.first().cloned())
        .unwrap_or_else(|| "enUS".to_owned())
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

fn run_job(order: Order, transport: &HttpTransport) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT, signal_hook::consts::SIGHUP] {
        let _ = signal_hook::flag::register(signal, Arc::clone(&stop));
    }
    let job = Job::start(order, Arc::new(transport.clone()));
    let started = Instant::now();
    let mut told_size = false;
    let mut last_state = None;
    let outcome = loop {
        std::thread::sleep(Duration::from_millis(500));
        if stop.load(Ordering::Relaxed) {
            job.pause();
        }
        let progress = job.progress();
        if last_state.as_ref() != Some(&progress.state) {
            match &progress.state {
                State::Preparing => eprintln!("[DLManager] INFO: Preparing download"),
                State::Finishing => eprintln!("[DLManager] INFO: Finishing"),
                _ => {}
            }
            last_state = Some(progress.state.clone());
        }
        if progress.state.is_over() {
            break progress.state;
        }
        if progress.state != State::Downloading || progress.download_total + progress.write_total == 0 {
            continue;
        }
        if !told_size {
            eprintln!("[DLManager] INFO: Download size: {:.2} MiB", mib(progress.download_total));
            told_size = true;
        }
        let eta = progress.seconds_left.map_or_else(|| "--:--:--".to_owned(), clock);
        eprintln!(
            "[DLManager] INFO: = Progress: {:.2}% ({}/{}), Running for {}, ETA: {}",
            progress.fraction() * 100.0,
            progress.downloaded,
            progress.download_total,
            clock(started.elapsed().as_secs()),
            eta
        );
        eprintln!(
            "[DLManager] INFO:  - Downloaded: {:.2} MiB, Written: {:.2} MiB",
            mib(progress.downloaded),
            mib(progress.written)
        );
        eprintln!(
            "[DLManager] INFO:  + Download\t- {:.2} MiB/s (raw) / {:.2} MiB/s (decompressed)",
            mib(progress.download_rate),
            mib(progress.write_rate)
        );
    };
    drop(job);
    openbnet_install::wait_for_jobs(Duration::from_secs(30));
    match outcome {
        State::Done => Ok(()),
        State::Paused => Err("the download was stopped; run the same command again to continue".to_owned()),
        State::Failed(message) => Err(message),
        _ => Err("the download ended unexpectedly".to_owned()),
    }
}

fn record(
    context: &Context,
    title: &Title,
    product: &str,
    root: &Path,
    region: Region,
    locale: &str,
    config: Option<&ProductConfig>,
) -> Result<Installed, String> {
    let install = Install::detect(root)
        .map_err(|error| error.to_string())?
        .filter(|install| install.build(product).is_some())
        .ok_or_else(|| format!("{} does not hold {product}", root.display()))?;
    openbnet_install::complete(&install);
    let build = install.build(product).ok_or("the installation lost its build")?;
    let mut installed = load_installed(&context.paths);
    let previous = installed.get(product).cloned();
    let game = config.and_then(|config| config.game().map(|game| (config, game)));
    let entry = Installed {
        product: product.to_owned(),
        title: full_name(title.name),
        install_path: install.root.clone(),
        version: build.version.clone(),
        region: region.code().to_owned(),
        locale: build.languages().map_or_else(|| locale.to_owned(), |languages| languages.text),
        executable: game
            .map(|(config, game)| config.program_in(&install.root, game))
            .or_else(|| previous.as_ref().and_then(|entry| entry.executable.clone())),
        launch_arguments: game
            .map(|(_, game)| game.launch_arguments.clone())
            .or_else(|| previous.as_ref().map(|entry| entry.launch_arguments.clone()))
            .unwrap_or_default(),
        sso_arguments: config
            .map(|config| config.sso_arguments.clone())
            .or_else(|| previous.as_ref().map(|entry| entry.sso_arguments.clone()))
            .unwrap_or_default(),
    };
    installed.insert(product.to_owned(), entry.clone());
    save_installed(&context.paths, &installed).map_err(|error| error.to_string())?;
    Ok(entry)
}

fn install(
    context: &Context,
    product: &str,
    path: Option<PathBuf>,
    base_path: Option<PathBuf>,
    locale: Option<String>,
) -> Result<(), String> {
    let (title, variant) = resolve(product)?;
    let product = variant.product;
    check_supported(product)?;
    let installed = load_installed(&context.paths);
    if let Some(entry) = installed.get(product).filter(|entry| entry.install_path.is_dir()) {
        eprintln!("[cli] INFO: {product} is already installed at {}", entry.install_path.display());
        return update(context, product, false);
    }
    let region = context.region_for(None);
    let (_, config) = context.product_config(product, region)?;
    let root = path.unwrap_or_else(|| {
        base_path
            .unwrap_or_else(|| state::home().join("Games"))
            .join(folder_name(&config, product))
    });
    let locale = choose_locale(&config.supported_locales, locale.as_deref());
    eprintln!("[cli] INFO: Installing {} to {} ({locale})", title.name, root.display());
    let order = Order {
        product: product.to_owned(),
        region,
        root: root.clone(),
        locale: locale.clone(),
        languages: None,
        packs: None,
        ahead: false,
    };
    run_job(order, &context.transport)?;
    let entry = record(context, title, product, &root, region, &locale, Some(&config))?;
    eprintln!("[cli] INFO: Finished installing {} {}", title.name, entry.version);
    Ok(())
}

fn update(context: &Context, product: &str, repair: bool) -> Result<(), String> {
    let (title, variant) = resolve(product)?;
    let product = variant.product;
    check_supported(product)?;
    let installed = load_installed(&context.paths);
    let entry = installed.get(product).ok_or_else(|| format!("{product} is not installed"))?;
    let root = entry.install_path.clone();
    let region = context.region_for(Some(entry));
    let (version, config) = context.product_config(product, region)?;
    let current = Install::detect(&root)
        .ok()
        .flatten()
        .and_then(|install| install.build(product).map(|build| build.version.clone()));
    let pending = unfinished(&root, product).is_some() || root.join(".openbnet-install.json").exists();
    if !repair && !pending && current.as_deref() == Some(version.as_str()) {
        eprintln!("[cli] INFO: {} is up to date ({version})", title.name);
        record(context, title, product, &root, region, &entry.locale, Some(&config))?;
        return Ok(());
    }
    let what = if repair { "Repairing" } else { "Updating" };
    eprintln!("[cli] INFO: {what} {} to {version}", title.name);
    let order = Order {
        product: product.to_owned(),
        region,
        root: root.clone(),
        locale: entry.locale.clone(),
        languages: None,
        packs: None,
        ahead: false,
    };
    run_job(order, &context.transport)?;
    let entry = record(context, title, product, &root, region, &entry.locale, Some(&config))?;
    eprintln!("[cli] INFO: {} is at {}", title.name, entry.version);
    Ok(())
}

fn import(context: &Context, product: &str, path: &Path) -> Result<(), String> {
    let (title, variant) = resolve(product)?;
    let product = variant.product;
    check_supported(product)?;
    let install = Install::locate(path)
        .map_err(|error| error.to_string())?
        .filter(|install| install.build(product).is_some())
        .ok_or_else(|| format!("no installation of {product} was found in {}", path.display()))?;
    let region = context.region_for(None);
    let config = context.product_config(product, region).ok().map(|(_, config)| config);
    let entry = record(context, title, product, &install.root, region, "enUS", config.as_ref())?;
    eprintln!("[cli] INFO: Imported {} {} from {}", title.name, entry.version, entry.install_path.display());
    Ok(())
}

fn uninstall(context: &Context, product: &str, keep_files: bool) -> Result<(), String> {
    let (_, variant) = resolve(product)?;
    let product = variant.product;
    let mut installed = load_installed(&context.paths);
    let entry = installed.get(product).cloned().ok_or_else(|| format!("{product} is not installed"))?;
    if !keep_files && entry.install_path.exists() {
        let region = context.region_for(Some(&entry));
        openbnet_install::remove::remove(&entry.install_path, product, region, &context.transport)
            .map_err(|error| error.to_string())?;
    }
    installed.remove(product);
    save_installed(&context.paths, &installed).map_err(|error| error.to_string())?;
    eprintln!("[cli] INFO: Uninstalled {product}");
    Ok(())
}

fn installed(context: &Context, as_json: bool) -> Result<(), String> {
    let installed = load_installed(&context.paths);
    if as_json {
        print_json(&serde_json::to_value(&installed).unwrap_or_default());
    } else {
        for entry in installed.values() {
            println!("{} ({}) {} at {}", entry.title, entry.product, entry.version, entry.install_path.display());
        }
    }
    Ok(())
}

fn licenses(context: &Context, product: &str, as_json: bool) -> Result<(), String> {
    let (title, variant) = resolve(product)?;
    let library = library(context, false, false).ok_or("not signed in")?;
    let found: Vec<Value> = launch::licenses(&library, title, variant)
        .into_iter()
        .map(|license| {
            json!({
                "key": license.key,
                "name": license.name,
                "region": license.region,
                "label": license.label_with_edition(),
                "trial": license.is_trial(),
            })
        })
        .collect();
    if as_json {
        print_json(&Value::Array(found));
    } else {
        for license in &found {
            println!("{} {}", license["key"].as_str().unwrap_or(""), license["label"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}

fn game_token(
    account: &Account,
    program: &str,
    renewed: Option<&GameToken>,
) -> Result<Option<GameToken>, openbnet_account::Error> {
    match renewed {
        Some(login) => account.game_token_with_login(program, login),
        None => account.game_token(program),
    }
}

fn launch_game(
    context: &Context,
    product: &str,
    as_json: bool,
    offline: bool,
    prefix: Option<PathBuf>,
    chosen: Option<String>,
    renewed: Option<String>,
) -> Result<(), String> {
    let renewed = renewed.as_deref().map(parse_login).transpose()?;
    let (title, variant) = resolve(product)?;
    let product = variant.product;
    check_supported(product)?;
    let installed = load_installed(&context.paths);
    let entry = installed.get(product).ok_or_else(|| format!("{product} is not installed"))?;
    let root = &entry.install_path;
    let install = Install::detect(root)
        .map_err(|error| error.to_string())?
        .filter(|install| install.build(product).is_some())
        .ok_or_else(|| format!("the installation at {} no longer contains {product}", root.display()))?;
    let region = context.region_for(Some(entry));
    let config = if offline {
        None
    } else {
        match context.product_config(product, region) {
            Ok((_, config)) => Some(config),
            Err(message) => {
                eprintln!("[cli] WARNING: starting offline: {message}");
                None
            }
        }
    };
    let (exe, mut args, sso) = match &config {
        Some(config) => {
            if let Err(error) = openbnet_install::mend(root, config) {
                eprintln!("[cli] WARNING: could not look at the index files: {error}");
            }
            let game = config.game().ok_or_else(|| format!("Battle.net does not say which program {product} starts with"))?;
            (config.program_in(root, game), game.launch_arguments.clone(), config.sso_arguments.clone())
        }
        None => (
            entry.executable.clone().ok_or("the program of this game is not known offline")?,
            entry.launch_arguments.clone(),
            entry.sso_arguments.clone(),
        ),
    };
    if config.is_some() {
        let _ = record(context, title, product, root, region, &entry.locale, config.as_ref());
    }
    if !exe.is_file() {
        return Err(format!("game executable not found: {}", exe.display()));
    }
    let game_id = openbnet_runner::game_id(product);
    let launch_dir = context.paths.launch();
    let mut registry_file = None;
    if let Some(config) = &config
        && !config.registry.is_empty()
        && !prefix.as_deref().is_some_and(|prefix| launch::has_keys(prefix, &config.registry))
    {
        let file = launch::write_registry(&launch_dir, &game_id, &config.registry)
            .map_err(|error| error.to_string())?;
        registry_file = Some(file);
    }

    let account = context.account();
    let signed_in = account.saved_profile().is_some();
    let mut login = None;
    if !offline && signed_in {
        let library = account.cached_library().or_else(|| account.refresh_library().ok());
        let license = library
            .as_ref()
            .and_then(|library| launch::license_for(library, title, variant, product, region, chosen.as_deref()));
        let handoff = license.as_ref().and_then(|license| launch::handoff(license, product));
        match handoff {
            Some(handoff) => match openbnet_runner::login::install_helper(&context.paths.config) {
                None => eprintln!("[cli] WARNING: {} is missing, the game will ask to sign in", openbnet_runner::login::HELPER),
                Some(helper) => match game_token(&account, &handoff.program, renewed.as_ref()) {
                    Ok(Some(token)) => login = Some((helper, handoff, token)),
                    Ok(None) => return Err("SIGN_IN required: the login server no longer takes the saved login".to_owned()),
                    Err(openbnet_account::Error::SessionExpired) => return Err("SIGN_IN required: the login server refused the new login".to_owned()),
                    Err(openbnet_account::Error::Checkpoint(page)) => return Err(format!("CHECKPOINT {page}")),
                    Err(error) => eprintln!("[cli] WARNING: no login for the game: {error}"),
                },
            },
            None => eprintln!("[cli] INFO: {} is started without signing in", title.name),
        }
    }

    let (program, parameters) = match login {
        Some((helper, mut handoff, token)) => {
            if let Some(languages) = install.build(product).and_then(|build| build.languages()) {
                handoff.values.insert("LOCALE".to_owned(), languages.text);
                handoff.values.insert("LOCALE_AUDIO".to_owned(), languages.speech);
            }
            let mut all: Vec<String> = sso.iter().filter(|argument| !args.contains(argument)).cloned().collect();
            all.append(&mut args);
            all.extend(handoff.extra.clone());
            let request = launch::write_request(&launch_dir, &game_id, &handoff, token.secret(), &exe, &all)
                .map_err(|error| error.to_string())?;
            (helper, vec![openbnet_runner::login::windows_path(&request)])
        }
        None if !signed_in => {
            if product == "d3" {
                (exe.clone(), vec!["-launch".to_owned()])
            } else {
                let names_a_file = args.iter().any(|argument| !argument.starts_with('-'));
                (exe.clone(), if names_a_file { args } else { Vec::new() })
            }
        }
        None => (exe.clone(), args),
    };
    let signed = program != exe;
    let game_directory = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let value = json!({
        "product": product,
        "title": full_name(title.name),
        "game_directory": game_directory,
        "game_executable": program,
        "game_parameters": parameters,
        "user_parameters": Vec::<String>::new(),
        "working_directory": game_directory,
        "environment": BTreeMap::<String, String>::new(),
        "game_id": game_id,
        "store": openbnet_runner::STORE,
        "signed_in": signed,
        "real_executable": exe,
        "registry_file": registry_file,
    });
    if as_json {
        print_json(&value);
    } else {
        let mut line = vec![value["game_executable"].as_str().unwrap_or_default().to_owned()];
        line.extend(value["game_parameters"].as_array().into_iter().flatten().filter_map(|argument| argument.as_str().map(str::to_owned)));
        println!("{}", line.join(" "));
    }
    Ok(())
}
