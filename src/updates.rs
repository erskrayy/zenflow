use crate::{
    config::{ApplicationLock, Config},
    privilege::Privilege,
};
use semver::Version;
use std::{
    env, fs,
    io::{self, Read, Write},
    path::PathBuf,
    process::Command,
    time::Duration,
};

pub const INSTALL: &str =
    "curl -fsSL https://raw.githubusercontent.com/erskrayy/zenflow/master/install.sh | bash";
const RELEASES: &str = "https://api.github.com/repos/erskrayy/zenflow/releases?per_page=30";

fn version(tag: &str) -> Option<Version> {
    if tag.len() > 64 {
        return None;
    }
    let parsed = Version::parse(tag.strip_prefix('v')?).ok()?;
    if !parsed.build.is_empty()
        || (!parsed.pre.is_empty()
            && !parsed
                .pre
                .as_str()
                .strip_prefix("dev.")
                .is_some_and(|s| s.bytes().all(|c| c.is_ascii_digit())))
    {
        return None;
    }
    Some(parsed)
}

fn newer(tag: &str) -> Option<String> {
    (version(tag)? > Version::parse(env!("CARGO_PKG_VERSION")).ok()?).then(|| tag.to_owned())
}

fn latest(body: &[u8], asset: &str) -> Option<String> {
    let releases: serde_json::Value = serde_json::from_slice(body).ok()?;
    releases
        .as_array()?
        .iter()
        .filter_map(|release| {
            let tag = release["tag_name"].as_str()?;
            let files = release["assets"].as_array()?;
            if release["draft"] != false
                || ![asset, "SHA256SUMS"]
                    .iter()
                    .all(|name| files.iter().any(|f| f["name"] == *name))
            {
                return None;
            }
            Some((version(tag)?, tag))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, tag)| tag.to_owned())
}

fn fetch() -> Option<String> {
    let mut body = Vec::new();
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .user_agent("release-check")
        .build()
        .ok()?
        .get(RELEASES)
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .take(4_194_305)
        .read_to_end(&mut body)
        .ok()?;
    if body.len() > 4_194_304 {
        return None;
    }
    latest(
        &body,
        &format!("zenflow-{}-unknown-linux-musl.tar.gz", env::consts::ARCH),
    )
}

fn config_flag(name: &str) -> PathBuf {
    Config::config_path().with_file_name(name)
}

pub fn notice(refresh: bool) -> Option<String> {
    if Privilege::is_root() {
        // Never fetch or read user files with elevated privileges.
        return newer(&env::var("ZENFLOW_PANEL_UPDATE").ok()?);
    }
    if config_flag("no-updates").exists() {
        return None;
    }
    let dir = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".cache")))?
        .join("zenflow");
    let release = dir.join("release");
    let cached = fs::read_to_string(&release)
        .ok()
        .and_then(|t| newer(t.trim()));
    if !refresh {
        return cached;
    }
    let Ok(_lock) = ApplicationLock::acquire(&release) else {
        return cached;
    };
    let stamp = dir.join("checked");
    if fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(86400))
    {
        return cached;
    }
    if fs::write(stamp, b"").is_err() {
        return cached;
    }
    let Some(tag) = fetch() else {
        return cached;
    };
    let _ = fs::write(release, &tag);
    let tag = newer(&tag)?;
    if cached.as_ref() != Some(&tag) {
        let _ = Command::new("notify-send")
            .args([
                "ZenFlow",
                &format!("Доступно обновление {tag}. Команда — в панели ZenFlow."),
            ])
            .output();
    }
    Some(tag)
}

pub fn setup() -> io::Result<()> {
    println!(
        "ZenFlow • Настройка\n1 Chill — экономия энергии  2 Active — штатная производительность\n3 Turbo — только после калибровки  4 Auto — выбор по нагрузке при открытой панели\nОбновить: {INSTALL}"
    );
    let flag = config_flag("no-updates");
    let state = if flag.exists() { "выкл" } else { "вкл" };
    print!("Проверять обновления на GitHub раз в сутки? [д/н, Enter — оставить {state}] ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    match input.trim().to_lowercase().as_str() {
        "д" | "y" if flag.exists() => fs::remove_file(flag)?,
        "н" | "n" => {
            fs::create_dir_all(flag.parent().unwrap())?;
            fs::write(flag, b"")?;
        }
        "" | "д" | "y" => (),
        _ => println!("Настройки не изменены."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_order_and_assets() {
        let body = br#"[
          {"tag_name":"v9.0.0","draft":true,"assets":[{"name":"bin"},{"name":"SHA256SUMS"}]},
          {"tag_name":"v2.0.0","draft":false,"assets":[{"name":"bin"}]},
          {"tag_name":"v1.0.0-dev.9","draft":false,"assets":[{"name":"bin"},{"name":"SHA256SUMS"}]},
          {"tag_name":"v1.0.0-dev.10","draft":false,"assets":[{"name":"bin"},{"name":"SHA256SUMS"}]}]"#;
        assert_eq!(latest(body, "bin").as_deref(), Some("v1.0.0-dev.10"));
        assert_eq!(latest(body, "other"), None);
        assert_eq!(latest(b"oops", "bin"), None);
        assert!(version("v1.0.0") > version("v1.0.0-dev.10"));
        assert!(version("v1.0.0-dev.2.extra").is_none());
        assert!(newer(concat!("v", env!("CARGO_PKG_VERSION"))).is_none());
    }
}
